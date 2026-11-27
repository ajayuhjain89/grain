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
//! - the name index is rebuilt at most once per [`SEARCH_EVERY`];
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
use crate::engine::{lock, now_secs, read, write, Content, Shared};
use crate::trash::{Clock, Debounce};
use crate::{guard_ffi, ChangeSummary, Engine, FfiError, FsChangeRecord, LiveState};
use grain_core::index::Index;
use grain_core::live::{self, Batch, FsChange};
use grain_core::GrainError;
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// The most often the snapshot is saved while changes come in.
pub(crate) const LIVE_SAVE_EVERY: Duration = Duration::from_secs(10 * 60);
/// The most often the name index is rebuilt while changes come in.
const SEARCH_EVERY: Duration = Duration::from_secs(30);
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
    search_builds: AtomicU64,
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
            search_builds: AtomicU64::new(0),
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
    // The catch-up ended, even in a batch that needs a rescan or before
    // anything is loaded: after that scan the state is Watching, not
    // CatchingUp (final review 3).
    if changes
        .iter()
        .any(|c| c.flags & live::fsflags::HISTORY_DONE != 0)
    {
        live.history_done();
    }
    // A running scan gets them too, replayed onto its index before it is
    // installed (or this is that index already).
    let loaded = crate::trash::loaded_after_queueing(shared, || {
        vec![scan_change(shared, &changes, last_event_id)]
    })
    .ok_or_else(FfiError::gone)?;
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
        let batch = live::plan_batch(&content.index, &changes, &content.source.excluded, &ignored);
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
    let growth: Vec<(grain_core::index::NodeId, i64)> = applied
        .as_ref()
        .map(|a| a.growth.clone())
        .unwrap_or_default();
    content.advance_applied(last_event_id);
    if applied.as_ref().is_some_and(|a| !a.changed_anything()) {
        // Changed meanwhile back to what the index had: nothing to redo.
        drop(content);
        schedule_dupes(shared);
        return Ok(summary(shared));
    }
    crate::categories::overlay(shared, &mut content);
    crate::trash::after_change(&loaded, &mut content);
    let out = ChangeSummary {
        content_version: content.version,
        applied_event_id: content.applied_id(),
        grew,
        state: live.state(),
    };
    let save = content.source.snapshot.is_some();
    drop(content);
    crate::trash::rewarm(shared, &loaded);
    crate::over_time::record_growth(shared, now_secs(), &growth, grew);
    schedule_search(shared);
    schedule_dupes(shared);
    if save {
        crate::trash::schedule_live_save(shared);
    }
    Ok(out)
}

/// Rebuild the name index [`SEARCH_EVERY`] after the first change not yet
/// in it (later changes don't push it back).
fn schedule_search(shared: &Arc<Shared>) {
    let worker = Arc::clone(shared);
    shared
        .live
        .searcher
        .poke_within("grain-live-search", SEARCH_EVERY, move || {
            if let Some(loaded) = worker.loaded() {
                worker.live.search_builds.fetch_add(1, Ordering::SeqCst);
                crate::search::start_build(&worker, &loaded);
            }
        });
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
    crate::search::start_build(shared, &installed);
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

    /// [snapshot saves, name-index builds started by live updates].
    pub fn debug_live_counts(&self) -> Result<Vec<u64>, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            let live = &self.shared.live;
            Ok(vec![
                live.saves.load(Ordering::SeqCst),
                live.search_builds.load(Ordering::SeqCst),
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
