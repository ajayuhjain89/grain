//! Live updates: `apply_changes` (the app's FSEvents batches, about every
//! 1.5 s), the live state, the save cadence and idle compaction.
//!
//! A batch is planned under the content's read lock
//! ([`grain_core::live::plan_batch`]), read from disk with no lock held
//! ([`grain_core::live::read_batch`]) and applied under the write lock
//! ([`grain_core::live::apply_listings`]). The index stays the same
//! generation, so every `NodeRef` to a node still there stays valid. What
//! follows an apply is spread out:
//!
//! - the snapshot is saved at most every [`LIVE_SAVE_EVERY`] (with the
//!   latest applied event id), see [`crate::trash::schedule_live_save`];
//! - the name index is only marked stale: it is rebuilt when a search asks
//!   or the search field opens ([`Engine::prepare_search`]), at most once
//!   per [`SEARCH_GAP`], and the one in place answers meanwhile; a window
//!   that someone can see again builds it only when there is none;
//! - the lens cache is only marked cold: the app's next layout or
//!   inspector read builds what is on screen, on demand; when someone can
//!   see a window again ([`Engine::set_viewing`]) it is warmed once
//!   (on-screen finding F5, and its window-open follow-up);
//! - growth goes to Live activity and alerts, except for changes replayed
//!   from the stream's history (CatchingUp, before its HistoryDone record):
//!   those happened while Grain wasn't watching, so they update the index
//!   but are not growth "now" (on-screen finding F1);
//! - the duplicate check is stopped when changes come in and started again
//!   only after [`DUPES_QUIET`] without any;
//! - Suggestions and Junk are recomputed lazily (their results are dropped).
//!
//! A batch the stream can't be trusted for (event ids wrapped, the root
//! moved, or a change that needs the whole disk read again) is not applied:
//! the state becomes [`LiveState::NeedsRescan`] until the next scan. A
//! snapshot saved meanwhile carries a `.rescan` marker, so the state comes
//! back with it on the next launch ([`crate::trash::save_current`]).
//!
//! Lock order: [`LiveShared::apply`] (one apply or compaction at a time),
//! then the engine's (`during_scan`, `state`, a generation's `content`).
//! Compaction holds the old generation's content read lock while it
//! installs the new generation (the state's write lock): nothing takes a
//! content lock while holding the state lock, so that can't deadlock.

#![deny(unsafe_code)]

use crate::checked;
use crate::engine::{lock, now_secs, read, write, Content, Loaded, Shared};
use crate::trash::{Clock, Debounce};
use crate::{guard_ffi, ChangeSummary, Engine, FfiError, FsChangeRecord, LiveState};
use grain_core::index::Index;
use grain_core::live::{self, Batch, FsChange};
use grain_core::GrainError;
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// The most often the snapshot is saved while changes come in.
pub(crate) const LIVE_SAVE_EVERY: Duration = Duration::from_secs(10 * 60);
/// The most often a stale name index is rebuilt while someone searches.
const SEARCH_GAP: Duration = Duration::from_secs(10);
/// How long without changes before the duplicate check runs again.
const DUPES_QUIET: Duration = Duration::from_secs(120);
/// Compaction is worth it once removed nodes are this share (1 / n) of the
/// arena: 5 %.
const COMPACT_SHARE: usize = 20;

/// What a NeedsRescan says, by cause.
const UNTRUSTED: &str = "The change history can't be trusted (it restarted or the disk moved)";
const WHOLE_DISK: &str = "Changes reached the whole disk";
const FULL: &str = "The index is full";
const UNREADABLE: &str = "Some changes couldn't be read";

/// The clock of the engine's timers: the real one, or (tests) one that moves
/// only when told.
pub(crate) struct EngineClock {
    start: Instant,
    /// `Some(time since start)` in manual mode.
    manual: Mutex<Option<Duration>>,
    moved: Condvar,
}

impl EngineClock {
    fn new() -> EngineClock {
        EngineClock {
            start: Instant::now(),
            manual: Mutex::new(None),
            moved: Condvar::new(),
        }
    }

    /// From now on the clock moves only by [`EngineClock::advance`].
    #[cfg(feature = "test-hooks")]
    fn set_manual(&self) {
        let mut m = lock(&self.manual);
        if m.is_none() {
            *m = Some(self.start.elapsed());
        }
    }

    #[cfg(feature = "test-hooks")]
    fn advance(&self, d: Duration) {
        if let Some(at) = lock(&self.manual).as_mut() {
            *at += d;
        }
        self.moved.notify_all();
    }
}

impl Clock for EngineClock {
    fn now(&self) -> Instant {
        match *lock(&self.manual) {
            Some(at) => self.start + at,
            None => Instant::now(),
        }
    }

    /// Sleeps at most a second (manual: until the clock moves, or 20 ms);
    /// [`Debounce`] checks the time again after every sleep.
    fn sleep(&self, d: Duration) {
        let m = lock(&self.manual);
        if m.is_some() {
            let _ = self
                .moved
                .wait_timeout(m, Duration::from_millis(20))
                .unwrap_or_else(|e| e.into_inner());
        } else {
            drop(m);
            std::thread::sleep(d.min(Duration::from_secs(1)));
        }
    }
}

/// The live state as the engine keeps it.
#[derive(Debug)]
struct StateInner {
    /// What the app reported last (Watching, CatchingUp, Paused).
    app: LiveState,
    /// Why a full scan is needed; set until the next scan or load.
    rescan: Option<String>,
}

/// What live updates share across calls (in [`Shared::live`]).
pub(crate) struct LiveShared {
    pub(crate) clock: Arc<EngineClock>,
    state: Mutex<StateInner>,
    /// One apply or compaction at a time.
    apply: Mutex<()>,
    searcher: Arc<Debounce>,
    dupes_restart: Arc<Debounce>,
    /// Snapshot saves done, and name-index builds started by live updates
    /// (tests).
    pub(crate) saves: AtomicU64,
    /// The (generation, content version) the snapshot on disk was last
    /// saved from: a save of the same content is skipped (a quit rewrote
    /// the whole 100+ MB snapshot even when nothing had changed).
    pub(crate) last_saved: std::sync::Mutex<Option<(u64, u64)>>,
    search_builds: AtomicU64,
    /// Someone can see a window that shows the index (the app says so;
    /// true until it does).
    viewing: AtomicBool,
    /// Live changes the name index doesn't have yet, with no rebuild
    /// started (a search or the search field starts it).
    search_stale: AtomicBool,
    /// When the last catch-up build of the name index started (engine
    /// clock): the next one waits until [`SEARCH_GAP`] after it.
    last_search_build: Mutex<Option<Instant>>,
    /// The lens cache was cleared by a live change and not warmed again.
    cold: AtomicBool,
    /// Lens warms after live changes (tests).
    warms: AtomicU64,
    /// Test hooks: compaction waits after building while `hold_compact`;
    /// `compact_parked` says it waits.
    #[cfg(feature = "test-hooks")]
    hold_compact: std::sync::atomic::AtomicBool,
    #[cfg(feature = "test-hooks")]
    compact_parked: std::sync::atomic::AtomicBool,
}

impl LiveShared {
    pub(crate) fn new() -> LiveShared {
        let clock = Arc::new(EngineClock::new());
        let dyn_clock: Arc<dyn Clock> = clock.clone();
        LiveShared {
            clock,
            state: Mutex::new(StateInner {
                app: LiveState::Watching,
                rescan: None,
            }),
            apply: Mutex::new(()),
            searcher: Arc::new(Debounce::with_clock(Arc::clone(&dyn_clock))),
            dupes_restart: Arc::new(Debounce::with_clock(dyn_clock)),
            saves: AtomicU64::new(0),
            last_saved: std::sync::Mutex::new(None),
            search_builds: AtomicU64::new(0),
            viewing: AtomicBool::new(true),
            search_stale: AtomicBool::new(false),
            last_search_build: Mutex::new(None),
            cold: AtomicBool::new(false),
            warms: AtomicU64::new(0),
            #[cfg(feature = "test-hooks")]
            hold_compact: Default::default(),
            #[cfg(feature = "test-hooks")]
            compact_parked: Default::default(),
        }
    }

    /// Test hook: wait while compaction is held.
    #[cfg(feature = "test-hooks")]
    fn park_compaction(&self) {
        self.compact_parked.store(true, Ordering::SeqCst);
        while self.hold_compact.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(2));
        }
        self.compact_parked.store(false, Ordering::SeqCst);
    }

    /// The clock for the engine's other timers (the save debounce).
    pub(crate) fn dyn_clock(&self) -> Arc<dyn Clock> {
        self.clock.clone()
    }

    pub(crate) fn state(&self) -> LiveState {
        let s = lock(&self.state);
        match &s.rescan {
            Some(reason) => LiveState::NeedsRescan {
                reason: reason.clone(),
            },
            None => s.app.clone(),
        }
    }

    pub(crate) fn needs_rescan(&self, reason: &str) {
        lock(&self.state).rescan = Some(reason.to_string());
    }

    /// Why a full scan is needed, if one is.
    pub(crate) fn rescan_reason(&self) -> Option<String> {
        lock(&self.state).rescan.clone()
    }

    /// Whether the app's stream replays its history (CatchingUp).
    fn catching_up(&self) -> bool {
        lock(&self.state).app == LiveState::CatchingUp
    }

    /// Whether a window shows the index.
    fn viewing(&self) -> bool {
        self.viewing.load(Ordering::SeqCst)
    }

    /// The name index is behind and nothing rebuilds it: take that (a
    /// search or a window then starts the build).
    fn take_search_stale(&self) -> bool {
        self.search_stale.swap(false, Ordering::SeqCst)
    }

    /// The stream's HistoryDone record came in: CatchingUp ends.
    fn history_done(&self) {
        let mut s = lock(&self.state);
        if s.app == LiveState::CatchingUp {
            s.app = LiveState::Watching;
        }
    }

    /// A new index (scan, snapshot): what it says is exact again.
    pub(crate) fn clear_rescan(&self) {
        lock(&self.state).rescan = None;
    }
}

/// Grain's own folders, whose changes are its own writes: the support
/// folder (snapshot, history, caches of hashes) and its caches folders.
fn ignored_dirs(shared: &Shared) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(d) = shared.config.support_dir() {
        out.push(d);
    }
    if let Some(home) = &shared.home {
        let caches = PathBuf::from(home).join("Library/Caches");
        out.push(caches.join("dev.grain.Grain"));
        out.push(caches.join("Grain"));
    }
    out
}

/// Why `batch` can't be applied to `index`, if it can't.
fn rescan_reason(index: &Index, batch: &Batch) -> Option<&'static str> {
    if batch.needs_rescan {
        Some(UNTRUSTED)
    } else if batch.deep.contains(&index.root()) {
        Some(WHOLE_DISK)
    } else {
        None
    }
}

fn to_changes(events: Vec<FsChangeRecord>) -> Vec<FsChange> {
    events
        .into_iter()
        .map(|e| FsChange {
            path: PathBuf::from(e.path),
            flags: e.flags,
            id: e.id,
        })
        .collect()
}

/// Apply `changes` (recorded while a scan ran) to that scan's `content`,
/// not yet shared, before it is installed. Changes from before the scan
/// started (its walk saw them) are dropped. Returns why a full scan is
/// needed, if the batch says so (then nothing is applied).
pub(crate) fn replay(
    content: &mut Content,
    changes: &[FsChange],
    last_event_id: u64,
    ignored: &[PathBuf],
) -> Option<&'static str> {
    let started = content.source.fsevents_id;
    let kept: Vec<FsChange> = changes
        .iter()
        .filter(|c| started == 0 || c.id == 0 || c.id >= started)
        .cloned()
        .collect();
    let excluded = content.source.excluded.clone();
    let batch = live::plan_batch(&content.index, &kept, &excluded, ignored);
    if let Some(reason) = rescan_reason(&content.index, &batch) {
        return Some(reason);
    }
    if batch.shallow.is_empty() && batch.deep.is_empty() {
        content.advance_applied(last_event_id);
        return None;
    }
    // The id moves only past changes that were applied (final review 14).
    match live::apply_batch(content.index_mut(), &batch, &excluded) {
        Ok(_) => {
            content.advance_applied(last_event_id);
            None
        }
        Err(GrainError::IndexFull(_)) => Some(FULL),
        Err(_) => Some(UNREADABLE),
    }
}

/// A queued replay for the running scan.
pub(crate) fn scan_change(
    shared: &Shared,
    changes: &[FsChange],
    last_event_id: u64,
) -> crate::trash::ScanChange {
    crate::trash::ScanChange::Live {
        changes: changes.to_vec(),
        last_event_id,
        ignored: ignored_dirs(shared),
    }
}

fn apply_changes(
    shared: &Arc<Shared>,
    events: Vec<FsChangeRecord>,
    last_event_id: u64,
) -> Result<ChangeSummary, FfiError> {
    let live = &shared.live;
    let _one = lock(&live.apply);
    let changes = to_changes(events);
    // Replayed history: the records of a catch-up up to its HistoryDone
    // (or all of them, while it isn't there yet). Read before the record
    // ends the catch-up.
    let done_at = changes
        .iter()
        .position(|c| c.flags & live::fsflags::HISTORY_DONE != 0);
    let replayed = if live.catching_up() {
        done_at.map_or(changes.len(), |i| i + 1)
    } else {
        0
    };
    // The catch-up ended, even in a batch that needs a rescan or before
    // anything is loaded: after that scan the state is Watching, not
    // CatchingUp (final review 3).
    if done_at.is_some() {
        live.history_done();
    }
    // A running scan gets them too, replayed onto its index before it is
    // installed (or this is that index already).
    let loaded = crate::trash::loaded_after_queueing(shared, || {
        vec![scan_change(shared, &changes, last_event_id)]
    })
    .ok_or_else(FfiError::gone)?;
    let (history, now) = changes.split_at(replayed);
    if now.is_empty() {
        return apply_part(shared, &loaded, history, last_event_id, false);
    }
    if history.is_empty() {
        return apply_part(shared, &loaded, now, last_event_id, true);
    }
    // Both in one batch: the history first, as what changed while Grain
    // wasn't watching, then the rest as growth now.
    let history_last = history.iter().map(|c| c.id).max().unwrap_or(0);
    let first = apply_part(shared, &loaded, history, history_last, false)?;
    let mut out = apply_part(shared, &loaded, now, last_event_id, true)?;
    out.grew = out.grew.saturating_add(first.grew);
    Ok(out)
}

/// Apply `changes` (the part of one batch that is history, or not, as
/// `record` says: only growth now goes to Live activity and alerts).
fn apply_part(
    shared: &Arc<Shared>,
    loaded: &Arc<Loaded>,
    changes: &[FsChange],
    last_event_id: u64,
    record: bool,
) -> Result<ChangeSummary, FfiError> {
    let live = &shared.live;
    let ignored = ignored_dirs(shared);
    let summary = |shared: &Shared| {
        let content = read(&loaded.content);
        ChangeSummary {
            content_version: content.version,
            applied_event_id: content.applied_id(),
            grew: 0,
            state: shared.live.state(),
        }
    };
    let (batch, excluded, index) = {
        let content = read(&loaded.content);
        let batch = live::plan_batch(&content.index, changes, &content.source.excluded, &ignored);
        if let Some(reason) = rescan_reason(&content.index, &batch) {
            drop(content);
            live.needs_rescan(reason);
            return Ok(summary(shared));
        }
        (
            batch,
            content.source.excluded.clone(),
            Arc::clone(&content.index),
        )
    };
    // Read with no lock held.
    let listings = live::read_batch(&index, &batch, &excluded);
    // Folders that list as the index has them (a log rewritten in place,
    // a temp file come and gone) change nothing: no write lock, no new
    // version, no timers. `index` is this content's own (a writer since
    // would have copied it), so the answer holds for it.
    let changes = !listings.is_empty() && listings.would_change(&index);
    drop(index);
    if !changes {
        read(&loaded.content).advance_applied(last_event_id);
        return Ok(summary(shared));
    }
    // The check holds the index: stopped, so it is changed in place. It
    // starts again after a quiet spell, not after each apply.
    crate::dupes::stop(shared);
    let mut content = write(&loaded.content);
    let before = checked::root_bytes(&content.index);
    let applied = match live::apply_listings(content.index_mut(), listings) {
        Ok(a) => Some(a),
        Err(GrainError::IndexFull(_)) => {
            live.needs_rescan(FULL);
            None
        }
        Err(e) => return Err(e.into()),
    };
    let grew = i64::try_from(checked::root_bytes(&content.index)).unwrap_or(i64::MAX)
        - i64::try_from(before).unwrap_or(i64::MAX);
    // Split by place: a new folder's bytes are its own, not its parent's
    // (on-screen finding F2).
    let growth: Vec<(grain_core::index::NodeId, i64)> = applied
        .as_ref()
        .map(|a| a.places.clone())
        .unwrap_or_default();
    content.advance_applied(last_event_id);
    if applied.as_ref().is_some_and(|a| !a.changed_anything()) {
        // Changed meanwhile back to what the index had: nothing to redo.
        drop(content);
        schedule_dupes(shared);
        return Ok(summary(shared));
    }
    crate::categories::overlay(shared, &mut content);
    crate::trash::after_change(loaded, &mut content);
    let out = ChangeSummary {
        content_version: content.version,
        applied_event_id: content.applied_id(),
        grew,
        state: live.state(),
    };
    let save = content.source.snapshot.is_some();
    drop(content);
    // The lens cache and the name index wait until something reads them:
    // the app's next layout builds the lens on screen, a search (or the
    // search field) the name index. Rebuilding them per batch cost a core
    // with the window open and nobody looking (on-screen finding F5).
    live.cold.store(true, Ordering::SeqCst);
    live.search_stale.store(true, Ordering::SeqCst);
    if record {
        crate::over_time::record_growth(shared, now_secs(), &growth, grew);
    }
    schedule_dupes(shared);
    if save {
        crate::trash::schedule_live_save(shared);
    }
    Ok(out)
}

/// The name index is behind live changes: build it now, or (a catch-up
/// build started less than [`SEARCH_GAP`] ago, someone is typing) once
/// that much has passed. The one in place answers meanwhile. Called by a
/// search and by [`Engine::prepare_search`]; nothing to do when it isn't
/// behind.
pub(crate) fn catch_up_search(shared: &Arc<Shared>) {
    let live = &shared.live;
    if !live.take_search_stale() {
        return;
    }
    let Some(loaded) = shared.loaded() else {
        return;
    };
    let now = live.clock.now();
    let wait = {
        let mut last = lock(&live.last_search_build);
        let wait = last.map_or(Duration::ZERO, |at| {
            SEARCH_GAP.saturating_sub(now.saturating_duration_since(at))
        });
        if wait.is_zero() {
            *last = Some(now);
        }
        wait
    };
    if wait.is_zero() {
        live.search_builds.fetch_add(1, Ordering::SeqCst);
        crate::search::start_build(shared, &loaded);
        return;
    }
    // Still behind until the delayed build takes it.
    live.search_stale.store(true, Ordering::SeqCst);
    let worker = Arc::clone(shared);
    live.searcher
        .poke_within("grain-live-search", wait, move || catch_up_search(&worker));
}

/// Someone can see a window now (or no longer can). Seeing one again
/// warms the lens cache a live change cleared (once: the screen is fresh
/// at once), and builds the name index only if there is none; a stale one
/// waits for a search.
fn set_viewing(shared: &Arc<Shared>, viewing: bool) {
    let live = &shared.live;
    let was = live.viewing.swap(viewing, Ordering::SeqCst);
    if !viewing || was {
        return;
    }
    let Some(loaded) = shared.loaded() else {
        return;
    };
    if live.cold.swap(false, Ordering::SeqCst) {
        crate::trash::rewarm(shared, &loaded);
        live.warms.fetch_add(1, Ordering::SeqCst);
    }
    if read(&loaded.search).is_none() {
        catch_up_search(shared);
    }
}

/// Start the duplicate check again [`DUPES_QUIET`] after the last change.
fn schedule_dupes(shared: &Arc<Shared>) {
    let worker = Arc::clone(shared);
    shared
        .live
        .dupes_restart
        .poke("grain-live-dupes", DUPES_QUIET, move || {
            if let Some(loaded) = worker.loaded() {
                crate::dupes::start(&worker, &loaded);
            }
        });
}

fn compact_if_idle(shared: &Arc<Shared>) -> Result<bool, FfiError> {
    let _one = lock(&shared.live.apply);
    if lock(&shared.scan).is_some() {
        // The scan's index replaces this one anyway.
        return Ok(false);
    }
    let old = shared.current()?;
    // Built under the read lock (the app's reads go on)...
    let (fresh, version) = {
        let content = read(&old.content);
        let removed = checked::removed_count(&content.index);
        if removed == 0 || removed.saturating_mul(COMPACT_SHARE) < content.index.len() {
            return Ok(false);
        }
        let (index, _) = content.index.compacted();
        let mut fresh = Content::new(
            index,
            content.accounting.clone(),
            content.source.clone(),
            content.info.name.clone(),
        );
        fresh.trashed = content.trashed.clone();
        // The trashed bytes count as free again.
        fresh.changed();
        (fresh, content.version)
    };
    #[cfg(feature = "test-hooks")]
    shared.live.park_compaction();
    // ...installed under the write lock, only if nothing changed the index
    // meanwhile (a trash, a Put back, a refresh): else it would be lost.
    // Live applies wait on the apply lock; the next idle call tries again.
    let content = write(&old.content);
    if content.version != version || content.trashed != fresh.trashed {
        return Ok(false);
    }
    fresh.advance_applied(content.applied_id());
    let installed = shared.install(fresh);
    drop(content);
    // Compaction runs with no window open: the name index waits for one
    // (or a search), unless the app still says one is open.
    if shared.live.viewing() {
        crate::search::start_build(shared, &installed);
    } else {
        shared.live.search_stale.store(true, Ordering::SeqCst);
    }
    crate::dupes::start(shared, &installed);
    Ok(true)
}

fn live_start_id(shared: &Shared) -> u64 {
    shared.loaded().map_or(0, |l| read(&l.content).applied_id())
}

fn set_live_state(shared: &Shared, state: LiveState) {
    match state {
        LiveState::NeedsRescan { reason } => shared.live.needs_rescan(&reason),
        other => lock(&shared.live.state).app = other,
    }
}

#[uniffi::export]
impl Engine {
    /// Apply a batch of FSEvents records (`last_event_id`: the batch's
    /// latest id) to the index, in place: the same generation, so refs to
    /// nodes still there stay valid. The summary has the new content
    /// version (the app reloads what it shows when it moves), the latest
    /// applied event id, how many bytes the scanned tree grew (negative:
    /// shrank) and the live state. A batch that needs a full scan is not
    /// applied: the state is `NeedsRescan`. `NotFound` before anything is
    /// loaded.
    pub fn apply_changes(
        &self,
        events: Vec<FsChangeRecord>,
        last_event_id: u64,
    ) -> Result<ChangeSummary, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            apply_changes(&self.shared, events, last_event_id)
        }))
    }

    /// The event id to start the stream from (`sinceWhen`): the snapshot's
    /// or the scan's, or the last one applied; 0 before anything is loaded.
    pub fn live_start_id(&self) -> u64 {
        guard_ffi(AssertUnwindSafe(|| Ok(live_start_id(&self.shared)))).unwrap_or(0)
    }

    /// What the app's stream is doing (CatchingUp, Watching, Paused); a
    /// NeedsRescan stays until the next scan whatever the app reports.
    pub fn set_live_state(&self, state: LiveState) {
        let _ = guard_ffi(AssertUnwindSafe(|| {
            set_live_state(&self.shared, state);
            Ok(())
        }));
    }

    /// Whether someone can see a window that shows the index (true until
    /// the app says): open, not hidden or covered, the screen awake and
    /// unlocked. Live changes never warm the lens cache or rebuild the
    /// name index; turning this on warms the cache once.
    pub fn set_viewing(&self, viewing: bool) {
        let _ = guard_ffi(AssertUnwindSafe(|| {
            set_viewing(&self.shared, viewing);
            Ok(())
        }));
    }

    /// The search field opened: a name index behind live changes starts
    /// its rebuild now (at most once per 10 s), so the search finds them.
    /// The one in place answers meanwhile.
    pub fn prepare_search(&self) {
        let _ = guard_ffi(AssertUnwindSafe(|| {
            catch_up_search(&self.shared);
            Ok(())
        }));
    }

    /// The live state: NeedsRescan when a batch couldn't be applied, else
    /// what the app reported last (Watching at first).
    pub fn live_state(&self) -> LiveState {
        guard_ffi(AssertUnwindSafe(|| Ok(self.shared.live.state()))).unwrap_or(LiveState::Watching)
    }

    /// Rebuild the index without its removed nodes, as a new generation
    /// (every `NodeRef` and view id of the old one goes stale): call it only
    /// with no window open. False (nothing done) when removed nodes are
    /// under 5 % of the arena, or a scan runs.
    pub fn compact_if_idle(&self) -> Result<bool, FfiError> {
        guard_ffi(AssertUnwindSafe(|| compact_if_idle(&self.shared)))
    }

    /// Save the snapshot now, with the latest applied event id (on quit and
    /// before sleep), if this index is saved at all.
    pub fn save_now(&self) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            crate::trash::save_current(&self.shared).map(|_| ())
        }))
    }
}

/// Hooks for the Rust tests only.
#[cfg(feature = "test-hooks")]
#[uniffi::export]
impl Engine {
    /// From now on the engine's timers (saves, live search and duplicate
    /// restarts) move only by `debug_advance_clock`.
    pub fn debug_manual_clock(&self) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            self.shared.live.clock.set_manual();
            Ok(())
        }))
    }

    /// Move the manual clock by `ms`.
    pub fn debug_advance_clock(&self, ms: u64) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            self.shared.live.clock.advance(Duration::from_millis(ms));
            Ok(())
        }))
    }

    /// Save the current index as fixture mode's snapshot from now on
    /// (fixture mode never saves otherwise).
    pub fn debug_save_here(&self) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            let loaded = self.shared.current()?;
            let path = self.shared.snapshot_path(None);
            write(&loaded.content).source.snapshot = path;
            Ok(())
        }))
    }

    /// The save a scan makes when it ends (fixture scans never save).
    pub fn debug_save_after_scan(&self) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            crate::scan::save_after_scan(&self.shared);
            Ok(())
        }))
    }

    /// [snapshot saves, name-index builds started by live updates, lens
    /// warms after live changes].
    pub fn debug_live_counts(&self) -> Result<Vec<u64>, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            let live = &self.shared.live;
            Ok(vec![
                live.saves.load(Ordering::SeqCst),
                live.search_builds.load(Ordering::SeqCst),
                live.warms.load(Ordering::SeqCst),
            ])
        }))
    }

    /// While `hold` is true, compaction waits after building its copy.
    pub fn debug_hold_compaction(&self, hold: bool) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            self.shared.live.hold_compact.store(hold, Ordering::SeqCst);
            Ok(())
        }))
    }

    /// Whether a compaction waits (see `debug_hold_compaction`).
    pub fn debug_compaction_parked(&self) -> Result<bool, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            Ok(self.shared.live.compact_parked.load(Ordering::SeqCst))
        }))
    }

    /// [nodes in the arena, removed ones] of the current generation.
    pub fn debug_arena(&self) -> Result<Vec<u64>, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            let loaded = self.shared.current()?;
            let content = read(&loaded.content);
            Ok(vec![
                content.index.len() as u64,
                checked::removed_count(&content.index) as u64,
            ])
        }))
    }
}
