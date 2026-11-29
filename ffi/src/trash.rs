//! Trash, Cleanup history and Put back: `plan_trash`, `verify_target`,
//! `record_trashed`, `history`, `record_put_back`, `refresh_folder` and
//! `freed_since`.
//!
//! The app moves items to the Trash itself (`FileManager.trashItem`); the
//! engine plans the move, rechecks each item right before it, and records
//! what happened: the action log (`history.jsonl`) and the index, from
//! which trashed items are detached. A Put back is the reverse: the app
//! moves the item home, records it, and asks for its folder to be read
//! again.

#![deny(unsafe_code)]

use crate::checked;
use crate::engine::{lock, now_secs, read, spawn_named, write, Content, Loaded, Shared};
use crate::map::with_cx;
use crate::{
    guard_ffi, shown, Engine, FfiError, HistoryEntry, HistoryKind, NodeRef, Refusal, RefusalCode,
    TrashItem, TrashPlan, TrashedItem, VerifiedTarget,
};
use grain_core::actions::{self, NewEntry};
use grain_core::index::{Index, NodeId};
use grain_core::scan::{self, CancelToken, NoProgress, ScanOptions};
use grain_core::{classify, safety, store, GrainError};
use std::collections::{HashMap, HashSet};
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long after the last change the snapshot is saved.
const SAVE_AFTER: Duration = Duration::from_secs(10);

/// What a refused item says, by reason.
const CHANGED: &str = "Changed since the scan";
const GONE: &str = "No longer there";
const PROTECTED: &str = "Grain never touches this";
const MANAGED: &str = "Managed by macOS";
const NOT_DOWNLOADED: &str = "Not downloaded";
const UNNAMEABLE: &str = "Its name can't be handed over exactly";

/// A refresh is refused (a full rescan is needed) once removed nodes are
/// more than 1 / `RESCAN_SHARE` of the arena and at least
/// [`RESCAN_MIN_REMOVED`]: the arena only grows until the next scan.
const RESCAN_SHARE: usize = 4;
const RESCAN_MIN_REMOVED: usize = 100_000;

/// Whether an arena of `len` nodes, `removed` of them removed, should be
/// rebuilt by a full scan before it grows any further.
fn needs_rescan(removed: usize, len: usize) -> bool {
    removed >= RESCAN_MIN_REMOVED && removed.saturating_mul(RESCAN_SHARE) > len
}

/// What `refresh_folder` answers when the index has to be read again from
/// scratch: the app starts a full rescan.
fn rescan_needed(folder: &Path) -> FfiError {
    FfiError::RescanNeeded {
        path: shown(folder),
    }
}

/// The time [`Debounce`] reads and waits on: the real one, or a manual one
/// in tests.
pub(crate) trait Clock: Send + Sync {
    fn now(&self) -> Instant;
    fn sleep(&self, d: Duration);
}

/// [`Instant::now`] and [`std::thread::sleep`].
struct RealClock;

impl Clock for RealClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&self, d: Duration) {
        std::thread::sleep(d);
    }
}

/// Runs a function once, a delay after the last [`Debounce::poke`], on a
/// thread of its own.
pub(crate) struct Debounce {
    state: Mutex<DebounceState>,
    clock: Arc<dyn Clock>,
}

impl Default for Debounce {
    fn default() -> Self {
        Debounce::with_clock(Arc::new(RealClock))
    }
}

#[derive(Default)]
struct DebounceState {
    due: Option<Instant>,
    running: bool,
}

impl Debounce {
    pub(crate) fn with_clock(clock: Arc<dyn Clock>) -> Self {
        Debounce {
            state: Mutex::default(),
            clock,
        }
    }

    /// Run `f` `delay` after now, unless another poke comes first (then
    /// `delay` after that one). A poke while `f` runs runs it once more.
    pub(crate) fn poke(
        self: &Arc<Self>,
        name: &str,
        delay: Duration,
        f: impl Fn() + Send + 'static,
    ) {
        let mut state = lock(&self.state);
        state.due = Some(self.clock.now() + delay);
        if state.running {
            return;
        }
        state.running = true;
        drop(state);
        let this = Arc::clone(self);
        if spawn_named(name, move || this.run(f)).is_err() {
            lock(&self.state).running = false;
        }
    }

    /// Run `f` `delay` after now, unless it is due sooner already: a
    /// steady stream of pokes runs it at most every `delay` (the live
    /// cadence: the first change since the last run sets the time; later
    /// ones don't push it back). A plain [`Debounce::poke`] can still bring
    /// it forward.
    pub(crate) fn poke_within(
        self: &Arc<Self>,
        name: &str,
        delay: Duration,
        f: impl Fn() + Send + 'static,
    ) {
        let mut state = lock(&self.state);
        let at = self.clock.now() + delay;
        state.due = Some(state.due.map_or(at, |due| due.min(at)));
        if state.running {
            return;
        }
        state.running = true;
        drop(state);
        let this = Arc::clone(self);
        if spawn_named(name, move || this.run(f)).is_err() {
            lock(&self.state).running = false;
        }
    }

    /// Whether its thread is running (waiting, or running `f`).
    #[cfg(test)]
    fn running(&self) -> bool {
        lock(&self.state).running
    }

    fn run(&self, f: impl Fn()) {
        loop {
            let wait = {
                let mut state = lock(&self.state);
                match state.due {
                    None => {
                        state.running = false;
                        return;
                    }
                    Some(due) => {
                        let now = self.clock.now();
                        if due > now {
                            Some(due - now)
                        } else {
                            state.due = None;
                            None
                        }
                    }
                }
            };
            match wait {
                Some(d) => self.clock.sleep(d),
                None => {
                    let _ = std::panic::catch_unwind(AssertUnwindSafe(&f));
                }
            }
        }
    }
}

/// Save the current generation as the snapshot, [`SAVE_AFTER`] after the
/// last change, when it is saved at all (a whole-volume scan outside
/// fixture mode). A failed save only means the next launch loads an older
/// snapshot, whose trashed items then fail their recheck.
fn schedule_save(shared: &Arc<Shared>) {
    let worker = Arc::clone(shared);
    shared.saver.poke("grain-save", SAVE_AFTER, move || {
        let _ = save_current(&worker);
    });
}

/// After a live update: save the snapshot at most every
/// [`crate::live::LIVE_SAVE_EVERY`] (the first change since the last save
/// sets the time), on the same debounce as [`schedule_save`].
pub(crate) fn schedule_live_save(shared: &Arc<Shared>) {
    let worker = Arc::clone(shared);
    shared
        .saver
        .poke_within("grain-save", crate::live::LIVE_SAVE_EVERY, move || {
            let _ = save_current(&worker);
        });
}

/// Save the current generation as the snapshot, with the latest applied
/// event id, if it is saved at all. True when it was saved. The save writes
/// live nodes only and holds the read lock: it never changes the arena.
pub(crate) fn save_current(shared: &Shared) -> Result<bool, FfiError> {
    let Some(loaded) = shared.loaded() else {
        return Ok(false);
    };
    let content = read(&loaded.content);
    let Some(path) = &content.source.snapshot else {
        return Ok(false);
    };
    // A NeedsRescan outlives a relaunch: the snapshot's event id moves past
    // the changes that weren't applied (final review 2). So the marker is
    // durable BEFORE a snapshot that advances the id is written, and it is
    // removed only AFTER a snapshot that no longer needs it. When it can't
    // be written the snapshot is not saved at all (the id never advances
    // unmarked): the error is returned and the older snapshot stays.
    let marker = rescan_marker(path);
    let io = |source: std::io::Error| GrainError::Io {
        path: marker.clone(),
        source,
    };
    let reason = shared.live.rescan_reason();
    // Nothing changed since the last save: the snapshot on disk already holds
    // this index. Batches that changed nothing are replayed at the next
    // launch's catch-up instead. A rescan marker always saves.
    let key = (loaded.generation, content.version);
    if reason.is_none() && *lock(&shared.live.last_saved) == Some(key) {
        return Ok(false);
    }
    if let Some(reason) = &reason {
        write_marker(&marker, reason).map_err(io)?;
    }
    store::save_snapshot(&content.index, content.applied_id(), path)?;
    *lock(&shared.live.last_saved) = Some(key);
    if reason.is_none() {
        match std::fs::remove_file(&marker) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(io(e).into()),
            _ => {}
        }
    }
    shared
        .live
        .saves
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    Ok(true)
}

/// Write the marker (mode 0600) and make it durable: the file, then its
/// folder entry.
fn write_marker(marker: &Path, reason: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(marker)?;
    f.write_all(reason.as_bytes())?;
    f.sync_all()?;
    if let Some(dir) = marker.parent() {
        // Best effort: not every file system syncs a folder.
        let _ = std::fs::File::open(dir).and_then(|d| d.sync_all());
    }
    Ok(())
}

/// Next to a snapshot: why its index needs a full scan, when it does.
pub(crate) fn rescan_marker(snapshot: &Path) -> PathBuf {
    let mut p = snapshot.as_os_str().to_owned();
    p.push(".rescan");
    PathBuf::from(p)
}

/// After `loaded`'s index changed in place, under its write lock: rederive,
/// bump the version and drop every cache. The caller then drops the write
/// lock and calls [`rewarm`].
pub(crate) fn after_change(loaded: &Loaded, content: &mut Content) {
    content.changed();
    loaded.projections.clear();
    loaded.caches.clear();
    *lock(&loaded.reclaim_base) = None;
    *lock(&loaded.reclaim) = None;
}

/// Warm the lens cache again (the next layout is a level's first) under a
/// read lock, so inspector and list reads don't queue behind it (final
/// review 2, M1). A writer in between cleared the cache under its write
/// lock first, so whatever this warms is of the content it reads.
pub(crate) fn rewarm(shared: &Shared, loaded: &Loaded) {
    let content = read(&loaded.content);
    crate::engine::warm(shared, &loaded.projections, &content);
}

fn refusal(node: NodeRef, name: String, code: RefusalCode, message: &str) -> Refusal {
    Refusal {
        node,
        name,
        code,
        message: message.into(),
    }
}

pub(crate) fn plan_trash(shared: &Shared, nodes: Vec<NodeRef>) -> Result<TrashPlan, FfiError> {
    with_cx(shared, |cx| {
        let index = &cx.content.index;
        // Refusals keep the order they were asked in.
        let mut refused: Vec<(usize, Refusal)> = Vec::new();
        let mut asked: Vec<(NodeId, NodeRef, usize)> = Vec::new();
        let mut seen = HashSet::new();
        for (at, r) in nodes.into_iter().enumerate() {
            if !seen.insert((r.generation, r.id)) {
                continue;
            }
            let name = || checked::name(index, NodeId(r.id));
            match cx.resolve(r) {
                Ok(id) => match checked::trash_facts(index, id) {
                    Some(f) if f.dataless => refused.push((
                        at,
                        refusal(r, f.name, RefusalCode::Protected, NOT_DOWNLOADED),
                    )),
                    Some(f) if f.path.is_none() => {
                        refused.push((at, refusal(r, f.name, RefusalCode::Protected, UNNAMEABLE)))
                    }
                    Some(_) => asked.push((id, r, at)),
                    None => refused.push((at, refusal(r, name(), RefusalCode::NotFound, GONE))),
                },
                Err(FfiError::Changed { .. }) => {
                    refused.push((at, refusal(r, String::new(), RefusalCode::Changed, CHANGED)))
                }
                Err(_) => refused.push((at, refusal(r, name(), RefusalCode::NotFound, GONE))),
            }
        }
        let ids: Vec<NodeId> = asked.iter().map(|(id, ..)| *id).collect();
        let plan = safety::plan_cleanup(index, &ids);
        let by_id: HashMap<NodeId, (NodeRef, usize)> =
            asked.iter().map(|&(id, r, at)| (id, (r, at))).collect();
        let asked_as = |id: NodeId| by_id.get(&id).copied();
        for (id, err) in &plan.refused {
            let Some((r, at)) = asked_as(*id) else {
                continue;
            };
            let facts = checked::trash_facts(index, *id);
            let name = facts
                .as_ref()
                .map_or_else(|| checked::name(index, *id), |f| f.name.clone());
            let (code, message) = match err {
                GrainError::Protected(_) if facts.as_ref().is_some_and(|f| f.managed) => {
                    (RefusalCode::Protected, MANAGED)
                }
                GrainError::Protected(_) => (RefusalCode::Protected, PROTECTED),
                GrainError::NotFound(_) => (RefusalCode::NotFound, GONE),
                _ => (RefusalCode::Changed, CHANGED),
            };
            refused.push((at, refusal(r, name, code, message)));
        }
        refused.sort_by_key(|(at, _)| *at);
        let items = plan
            .targets
            .iter()
            .filter_map(|&id| {
                let (node, _) = asked_as(id)?;
                let f = checked::trash_facts(index, id)?;
                Some(TrashItem {
                    node,
                    path: f.path?,
                    display_path: f.display_path,
                    name: f.name,
                    bytes: f.bytes,
                    reclaimable: f.reclaimable,
                })
            })
            .collect();
        Ok(TrashPlan {
            items,
            bytes: plan.bytes,
            reclaimable: plan.reclaimable,
            on_disk: plan.on_disk,
            shared: plan.shared,
            refused: refused.into_iter().map(|(_, r)| r).collect(),
        })
    })
}

pub(crate) fn verify_target(shared: &Shared, node: NodeRef) -> Result<VerifiedTarget, FfiError> {
    with_cx(shared, |cx| {
        let id = cx.resolve(node)?;
        let v = safety::recheck(&cx.content.index, id)?;
        let path = v.path.to_str().ok_or_else(|| FfiError::Protected {
            path: shown(&v.path),
        })?;
        Ok(VerifiedTarget {
            path: path.to_string(),
            dev: i64::from(v.dev),
            inode: v.inode,
        })
    })
}

/// A history entry as Swift sees it: paths as strings (invalid UTF-8,
/// which only another tool could have written, replaced).
pub(crate) fn entry(e: actions::HistoryEntry) -> HistoryEntry {
    let (kind, command, exit, stopped) = match e.command {
        Some(run) => (
            HistoryKind::Command,
            run.command,
            Some(run.exit),
            run.stopped,
        ),
        None => (HistoryKind::Trash, Vec::new(), None, false),
    };
    HistoryEntry {
        kind,
        command,
        exit,
        stopped,
        id: e.id,
        time: e.time,
        source: e.source,
        original_path: e.original.to_string_lossy().into_owned(),
        trash_path: e.trash.to_string_lossy().into_owned(),
        bytes: e.bytes,
        reclaimable: e.reclaimable,
        dev: i64::from(e.dev),
        inode: e.inode,
        put_back_at: e.put_back_at,
    }
}

/// The live node `item` was: its ref, or (from an older generation, when a
/// rescan finished in between) the node at its path with its inode.
fn trashed_node(loaded: &Loaded, index: &Index, item: &TrashedItem) -> Option<NodeId> {
    checked::resolve(loaded.generation, index, item.node)
        .ok()
        .or_else(|| checked::find_live(index, Path::new(&item.original_path), item.inode))
}

/// A trash or a Put back recorded while a scan ran: the scan's walker may
/// have read the item before it moved, so its index is changed the same
/// way before it is installed ([`install_scanned`]).
#[derive(Debug, Clone)]
pub(crate) enum ScanChange {
    Trashed {
        /// The key in [`crate::engine::Content::trashed`].
        key: String,
        original: PathBuf,
        trash: PathBuf,
        inode: u64,
        reclaimable: u64,
    },
    PutBack {
        id: String,
        original: PathBuf,
        trash: PathBuf,
        inode: u64,
    },
    /// A live batch (`crate::live`), replayed onto the scan's index.
    Live {
        changes: Vec<grain_core::live::FsChange>,
        last_event_id: u64,
        /// Grain's own folders, left out.
        ignored: Vec<PathBuf>,
    },
}

/// Install a finished scan's `content`, after applying to it the trashes
/// and Put backs recorded while the scan ran. Under the queue's lock, so
/// nothing is recorded between the two.
pub(crate) fn install_scanned(shared: &Shared, mut content: Content) -> Arc<Loaded> {
    let mut queue = lock(&shared.during_scan);
    let changes = queue.take().unwrap_or_default();
    // A new index: exact again, unless a replayed batch says otherwise.
    shared.live.clear_rescan();
    if !changes.is_empty() {
        if let Some(reason) = apply_scan_changes(&mut content, &changes) {
            shared.live.needs_rescan(reason);
        }
    }
    shared.install(content)
}

/// Apply `changes`, in order, to an index built while they happened.
///
/// - A trash: the item leaves the index if the walker saw it at home, and
///   its bytes count as free unless the walker saw it in the Trash (where
///   it is counted already).
/// - A Put back: it stops counting as free, leaves the Trash's place in
///   the index, and is read again at home unless the walker saw it there.
/// - A live batch: applied as `apply_changes` would ([`crate::live::replay`]).
///
/// Returns why a full scan is needed, when a live batch says so.
fn apply_scan_changes(content: &mut Content, changes: &[ScanChange]) -> Option<&'static str> {
    let mut rescan = None;
    for change in changes {
        match change {
            ScanChange::Trashed {
                key,
                original,
                trash,
                inode,
                reclaimable,
            } => {
                if let Some(id) = checked::find_live(&content.index, original, *inode) {
                    content.index_mut().detach_all(&[id]);
                }
                if checked::find_live(&content.index, trash, *inode).is_none() {
                    content.trashed.insert(key.clone(), *reclaimable);
                }
            }
            ScanChange::PutBack {
                id,
                original,
                trash,
                inode,
            } => {
                content.trashed.remove(id);
                if let Some(at) = checked::find_live(&content.index, trash, *inode) {
                    content.index_mut().detach_all(&[at]);
                }
                if checked::find_live(&content.index, original, *inode).is_none() {
                    // Not found again only means the next scan finds it.
                    let _ = reread_item(content, original);
                }
            }
            ScanChange::Live {
                changes,
                last_event_id,
                ignored,
            } => {
                if let Some(reason) = crate::live::replay(content, changes, *last_event_id, ignored)
                {
                    rescan = Some(reason);
                }
            }
        }
    }
    content.changed();
    rescan
}

/// Read the one item at `path` into `content` (not yet shared) when its
/// folder is in the index.
fn reread_item(content: &mut Content, path: &Path) -> Result<(), FfiError> {
    let Refresh::Item { parent, real, name } = refresh_plan(content, path)? else {
        return Ok(());
    };
    let mut opts = ScanOptions::new(&real);
    opts.excluded = content.source.excluded.clone();
    opts.only = Some(name);
    let fresh = scan::scan(&opts, &NoProgress, &CancelToken::new())?.index;
    for id in content.index_mut().attach_children(parent, fresh)? {
        classify::apply_subtree(content.index_mut(), id);
        safety::apply_subtree(content.index_mut(), id);
    }
    Ok(())
}

/// The generation to change, after queueing `changes` for the running
/// scan, if one runs (under the queue's lock: either the scan's index gets
/// them, or it is installed already and is the one returned).
pub(crate) fn loaded_after_queueing(
    shared: &Shared,
    changes: impl FnOnce() -> Vec<ScanChange>,
) -> Option<Arc<Loaded>> {
    let mut queue = lock(&shared.during_scan);
    if let Some(q) = queue.as_mut() {
        q.extend(changes());
    }
    shared.loaded()
}

fn record_trashed(
    shared: &Arc<Shared>,
    items: Vec<TrashedItem>,
) -> Result<Vec<HistoryEntry>, FfiError> {
    if items.is_empty() {
        return Ok(Vec::new());
    }
    // The smart items' learning groups, read before the index forgets the
    // nodes (ruling F31): the same generation's ids only.
    let groups: Vec<Option<grain_core::relevance::baseline::GroupKey>> = items
        .iter()
        .map(|i| {
            crate::relevance::groups_of_nodes(shared, i.node.generation, &[i.node.id])
                .pop()
                .flatten()
        })
        .collect();
    let new = items
        .iter()
        .map(|i| {
            Ok(NewEntry {
                source: i.source.clone(),
                original: PathBuf::from(&i.original_path),
                trash: PathBuf::from(&i.trash_path),
                bytes: i.bytes,
                reclaimable: i.reclaimable,
                dev: i32::try_from(i.dev)
                    .map_err(|_| FfiError::other(format!("device {} out of range", i.dev)))?,
                inode: i.inode,
            })
        })
        .collect::<Result<Vec<_>, FfiError>>();
    // The items are in the Trash already: the index forgets them even when
    // the log can't be written (or an entry can't be made), and the error
    // is reported after.
    let appended = new.and_then(|new| {
        shared
            .history()
            .and_then(|h| h.append(&new, now_secs()).map_err(FfiError::from))
    });
    // Its bytes count as free from now on (until a Put back or the next
    // index); keyed by its history id, or without a log entry by its
    // identity.
    let keys: Vec<String> = items
        .iter()
        .enumerate()
        .map(|(at, item)| match &appended {
            Ok(entries) if at < entries.len() => entries[at].id.clone(),
            _ => format!("unlogged:{}:{}", item.dev, item.inode),
        })
        .collect();
    let queued = || {
        items
            .iter()
            .zip(&keys)
            .map(|(item, key)| ScanChange::Trashed {
                key: key.clone(),
                original: PathBuf::from(&item.original_path),
                trash: PathBuf::from(&item.trash_path),
                inode: item.inode,
                reclaimable: item.reclaimable,
            })
            .collect()
    };
    if let Some(loaded) = loaded_after_queueing(shared, queued) {
        // The duplicate check lets go of the index first (and runs again
        // after).
        crate::dupes::stop(shared);
        let mut content = write(&loaded.content);
        let mut ids: Vec<NodeId> = Vec::new();
        for (item, key) in items.iter().zip(&keys) {
            let Some(id) = trashed_node(&loaded, &content.index, item) else {
                continue;
            };
            ids.push(id);
            content.trashed.insert(key.clone(), item.reclaimable);
        }
        let (detached, _) = content.index_mut().detach_all(&ids);
        if !detached.is_empty() {
            after_change(&loaded, &mut content);
            let save = content.source.snapshot.is_some();
            drop(content);
            rewarm(shared, &loaded);
            if save {
                schedule_save(shared);
            }
        } else {
            drop(content);
        }
        crate::dupes::start(shared, &loaded);
    }
    // The Trash grows by what went in: Grain's own doing, not the user's
    // apps' (Live activity takes it out).
    for item in &items {
        crate::over_time::note_own_change(
            shared,
            Path::new(&item.trash_path).parent(),
            i64::try_from(item.bytes).unwrap_or(i64::MAX),
        );
    }
    // Learn from the trash ("Trash ×1.1"), and remember each group for a
    // Put back.
    if let Ok(entries) = &appended {
        let learned: Vec<(String, grain_core::relevance::baseline::GroupKey)> = entries
            .iter()
            .zip(&groups)
            .filter_map(|(e, g)| g.clone().map(|g| (e.id.clone(), g)))
            .collect();
        crate::relevance::learn_trashed(shared, &learned);
    }
    Ok(appended?.into_iter().map(entry).collect())
}

fn record_put_back(shared: &Shared, ids: &[String]) -> Result<(), FfiError> {
    // The items are home already: Free shrinks back even when the log
    // can't be written. A trash from before this index (an earlier scan or
    // launch) was never counted, so it changes nothing here.
    let history = shared.history();
    let marked = history
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|h| h.mark_put_back(ids, now_secs()).map_err(FfiError::from));
    // A command run can't be put back: the log refuses the whole call
    // (writing nothing), and nothing changes here either.
    if let Err(refused @ FfiError::Protected { .. }) = &marked {
        return Err(refused.clone());
    }
    // A scan running now may have read the item in the Trash, or not at
    // home: its index is fixed up too (from the log's paths).
    let queued = || {
        let Ok(entries) = history.as_ref().map(|h| h.entries()) else {
            return Vec::new();
        };
        entries
            .unwrap_or_default()
            .into_iter()
            .filter(|e| ids.contains(&e.id))
            .map(|e| ScanChange::PutBack {
                id: e.id,
                original: e.original,
                trash: e.trash,
                inode: e.inode,
            })
            .collect()
    };
    if let Some(loaded) = loaded_after_queueing(shared, queued) {
        // The index isn't changed (only the freed bytes are): the duplicate
        // check keeps running and its results stay. The refresh of the item's
        // folder that follows changes the index and runs it again.
        let mut content = write(&loaded.content);
        let mut any = false;
        for id in ids {
            any |= content.trashed.remove(id).is_some();
        }
        if any {
            after_change(&loaded, &mut content);
            drop(content);
            rewarm(shared, &loaded);
        } else {
            drop(content);
        }
    }
    if marked.is_ok() {
        crate::relevance::learn_put_back(shared, ids);
        // The Trash shrinks by what came back: Grain's own doing.
        let entries = history.as_ref().ok().and_then(|h| h.entries().ok());
        for e in entries.unwrap_or_default() {
            if ids.contains(&e.id) && e.can_put_back() {
                let bytes = i64::try_from(e.bytes).unwrap_or(i64::MAX);
                crate::over_time::note_own_change(shared, e.trash.parent(), -bytes);
            }
        }
    }
    marked
}

/// What `refresh_folder` reads again.
enum Refresh {
    /// The one entry `name` of the live folder `parent` (a Put back):
    /// attached under it, its siblings untouched.
    Item {
        parent: NodeId,
        real: PathBuf,
        name: std::ffi::OsString,
    },
    /// The whole live folder `folder`.
    Folder { folder: NodeId, real: PathBuf },
}

/// The most files a whole-folder refresh reads again; past it the app
/// rescans instead, off the engine's interactive calls.
const REFRESH_MAX_FILES: u64 = 100_000;

/// What to read again for `asked`: the item itself when its folder is in
/// the index and it isn't a live folder; else that live folder, or the
/// nearest live folder above it.
fn refresh_plan(content: &Content, asked: &Path) -> Result<Refresh, FfiError> {
    let index = &content.index;
    let live_dir = index.find(asked).filter(|&id| checked::is_dir(index, id));
    if live_dir.is_none() {
        if let (Some(up), Some(name)) = (asked.parent(), asked.file_name()) {
            if let Some((parent, real)) = index
                .find(up)
                .filter(|&id| checked::is_dir(index, id))
                .and_then(|id| checked::real_path(index, id).map(|real| (id, real)))
            {
                return Ok(Refresh::Item {
                    parent,
                    real,
                    name: name.to_os_string(),
                });
            }
        }
    }
    let (folder, real) = checked::nearest_live_folder(index, asked)
        .ok_or_else(|| FfiError::NotFound { path: shown(asked) })?;
    if content.derived.files(folder) > REFRESH_MAX_FILES {
        return Err(rescan_needed(&real));
    }
    Ok(Refresh::Folder { folder, real })
}

fn refresh_folder(shared: &Arc<Shared>, path: &str) -> Result<(), FfiError> {
    let loaded = shared.current()?;
    let asked = Path::new(path);
    let (plan, excluded) = {
        let content = read(&loaded.content);
        if needs_rescan(checked::removed_count(&content.index), content.index.len()) {
            let real = checked::nearest_live_folder(&content.index, asked)
                .map_or_else(|| asked.to_path_buf(), |(_, real)| real);
            return Err(rescan_needed(&real));
        }
        (
            refresh_plan(&content, asked)?,
            content.source.excluded.clone(),
        )
    };
    // Read without any lock held; the index's own path form, so the fresh
    // root matches the folder's path byte for byte.
    let (target, real, only) = match &plan {
        Refresh::Item { parent, real, name } => (*parent, real, Some(name.clone())),
        Refresh::Folder { folder, real } => (*folder, real, None),
    };
    let mut opts = ScanOptions::new(real);
    opts.excluded = excluded;
    opts.only = only;
    let fresh = scan::scan(&opts, &NoProgress, &CancelToken::new())?.index;
    crate::dupes::stop(shared);
    let mut content = write(&loaded.content);
    let attached = match plan {
        Refresh::Item { .. } => content
            .index_mut()
            .attach_children(target, fresh)
            .map(|ids| {
                for id in ids {
                    classify::apply_subtree(content.index_mut(), id);
                    safety::apply_subtree(content.index_mut(), id);
                }
            }),
        Refresh::Folder { .. } => content
            .index_mut()
            .replace_children(target, fresh)
            .map(|()| {
                classify::apply_subtree(content.index_mut(), target);
                safety::apply_subtree(content.index_mut(), target);
            }),
    };
    if let Err(e) = attached {
        drop(content);
        crate::dupes::start(shared, &loaded);
        return Err(e.into());
    }
    // The fresh nodes show with your category rules (after classify and
    // safety, which read built-in values).
    crate::categories::overlay(shared, &mut content);
    after_change(&loaded, &mut content);
    let save = content.source.snapshot.is_some();
    drop(content);
    rewarm(shared, &loaded);
    crate::search::start_build(shared, &loaded);
    crate::dupes::start(shared, &loaded);
    if save {
        schedule_save(shared);
    }
    Ok(())
}

/// Every trash and command run in the log, newest first.
fn history(shared: &Shared) -> Result<Vec<actions::HistoryEntry>, FfiError> {
    Ok(shared.history()?.entries()?)
}

#[uniffi::export]
impl Engine {
    /// What trashing `nodes` would do: the items (an item inside another is
    /// left out, it goes with it) and the refused ones, with the reason.
    pub fn plan_trash(&self, nodes: Vec<NodeRef>) -> Result<TrashPlan, FfiError> {
        guard_ffi(AssertUnwindSafe(|| plan_trash(&self.shared, nodes)))
    }

    /// Check `node` on disk right before it is trashed: `Changed` when it
    /// differs from the scan (or a folder on the way is a symlink now, or it
    /// is on another device), `NotFound` when it is gone.
    pub fn verify_target(&self, node: NodeRef) -> Result<VerifiedTarget, FfiError> {
        guard_ffi(AssertUnwindSafe(|| verify_target(&self.shared, node)))
    }

    /// Record items the app moved to the Trash: append them to the action
    /// log and take them out of the index (the map, the list, search).
    pub fn record_trashed(&self, items: Vec<TrashedItem>) -> Result<Vec<HistoryEntry>, FfiError> {
        guard_ffi(AssertUnwindSafe(|| record_trashed(&self.shared, items)))
    }

    /// Every trash and command run in the action log, newest first.
    pub fn history(&self) -> Result<Vec<HistoryEntry>, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            Ok(history(&self.shared)?.into_iter().map(entry).collect())
        }))
    }

    /// Record that the trashes `ids` were put back.
    /// `Protected` (naming the entry) when one is a command run, which
    /// can't be put back: then nothing is recorded.
    /// Their bytes stop counting as free (the folder refresh that follows
    /// puts them back in the index).
    pub fn record_put_back(&self, ids: Vec<String>) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| record_put_back(&self.shared, &ids)))
    }

    /// Read `path` again after a Put back to it: just that item, attached
    /// under its folder, when the folder is in the index (its siblings and
    /// their refs are untouched); a live folder at `path`, or else the
    /// nearest live folder above it, is read again whole. `RescanNeeded`
    /// when the index has grown too much since the scan, or that folder
    /// holds more than 100,000 files: start a full rescan instead.
    pub fn refresh_folder(&self, path: String) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| refresh_folder(&self.shared, &path)))
    }

    /// What the trashes not put back free (their `reclaimable`, clone- and
    /// hard-link-aware, as the map's Free counts them), plus what command
    /// runs freed (measured), over the whole log.
    pub fn freed_since(&self) -> Result<u64, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            Ok(history(&self.shared)?
                .iter()
                .filter(|e| e.put_back_at.is_none())
                .fold(0u64, |sum, e| sum.saturating_add(e.reclaimable)))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scanned fixture where the walker saw `Media/clip.mov` both at home
    /// and, as `Bin/clip.mov` (the same inode), in the Trash.
    fn content_seen_twice() -> (grain_core::testkit::Fixture, Content, PathBuf, PathBuf, u64) {
        let mut f = grain_core::testkit::Fixture::new();
        f.file("Media/clip.mov", 400_000)
            .file("Media/other.mov", 1_000)
            .file("Bin/clip.mov", 400_000);
        let mut index = scan::scan(
            &ScanOptions::new(f.root()),
            &NoProgress,
            &CancelToken::new(),
        )
        .unwrap()
        .index;
        let root = index.root_path();
        let (home, bin) = (root.join("Media/clip.mov"), root.join("Bin/clip.mov"));
        let home_id = index.find(&home).unwrap();
        let inode = index.try_node(home_id).unwrap().inode;
        let bin_id = index.find(&bin).unwrap();
        index.node_mut(bin_id).inode = inode;
        let acc = grain_core::accounting::account(
            &index,
            crate::engine::fixture_container(checked::root_bytes(&index)),
            None,
            Vec::new(),
        );
        let source = crate::engine::Source {
            fsevents_id: 0,
            excluded: Vec::new(),
            snapshot: None,
        };
        let content = Content::new(index, acc, source, "Disk".into());
        (f, content, home, bin, inode)
    }

    fn trashed(key: &str, original: &Path, trash: &Path, inode: u64) -> ScanChange {
        ScanChange::Trashed {
            key: key.into(),
            original: original.to_path_buf(),
            trash: trash.to_path_buf(),
            inode,
            reclaimable: 400_000,
        }
    }

    #[test]
    fn a_trash_during_a_scan_leaves_home_and_counts_as_free_unless_seen_in_the_trash() {
        let (_f, mut content, home, bin, inode) = content_seen_twice();
        apply_scan_changes(&mut content, &[trashed("a", &home, &bin, inode)]);
        assert!(
            checked::find_live(&content.index, &home, inode).is_none(),
            "not resurrected"
        );
        assert!(checked::find_live(&content.index, &bin, inode).is_some());
        // Counted under the Trash's folder already: not again as free.
        assert!(content.trashed.is_empty(), "{:?}", content.trashed);

        // Not seen in the Trash (the walker passed it before the move): the
        // bytes count as free, as in the index they were trashed from.
        let (_g, mut content, home, _, inode) = content_seen_twice();
        let elsewhere = Path::new("/nowhere/.Trash/clip.mov");
        let version = content.version;
        apply_scan_changes(&mut content, &[trashed("b", &home, elsewhere, inode)]);
        assert!(checked::find_live(&content.index, &home, inode).is_none());
        assert_eq!(content.trashed.get("b"), Some(&400_000));
        assert!(content.version > version, "rederived");
    }

    #[test]
    fn a_put_back_during_a_scan_leaves_the_trash_and_is_read_again_at_home() {
        let (_f, mut content, home, bin, inode) = content_seen_twice();
        let files = content.info.files;
        // Trashed, then put back, both while the scan ran.
        let back = ScanChange::PutBack {
            id: "a".into(),
            original: home.clone(),
            trash: bin.clone(),
            inode,
        };
        apply_scan_changes(&mut content, &[trashed("a", &home, &bin, inode), back]);
        assert!(content.trashed.is_empty());
        assert!(
            checked::find_live(&content.index, &bin, inode).is_none(),
            "left the Trash"
        );
        assert!(
            checked::find_live(&content.index, &home, inode).is_some(),
            "read again at home"
        );
        assert_eq!(content.info.files, files - 1);
    }

    #[test]
    fn rescan_needed_is_its_own_error_with_the_shown_path() {
        let e = rescan_needed(Path::new("/System/Volumes/Data/Users/me/Movies"));
        assert_eq!(
            e,
            FfiError::RescanNeeded {
                path: "/Users/me/Movies".into()
            }
        );
        assert_eq!(e.to_string(), "a full rescan is needed: /Users/me/Movies");
    }

    #[test]
    fn rescan_is_needed_past_a_quarter_removed_and_a_floor() {
        assert!(!needs_rescan(0, 10));
        assert!(!needs_rescan(9, 10), "a small index never");
        assert!(!needs_rescan(RESCAN_MIN_REMOVED, 4 * RESCAN_MIN_REMOVED));
        assert!(needs_rescan(RESCAN_MIN_REMOVED, 4 * RESCAN_MIN_REMOVED - 1));
        assert!(needs_rescan(1_000_000, 2_600_000));
        assert!(!needs_rescan(500_000, 2_600_000));
    }

    /// A clock that moves only when the test says so; `sleep` waits for
    /// it (bounded in real time, so a broken test fails instead of hanging).
    struct ManualClock {
        start: Instant,
        at: Mutex<Duration>,
        moved: std::sync::Condvar,
    }

    impl ManualClock {
        fn new() -> Arc<Self> {
            Arc::new(ManualClock {
                start: Instant::now(),
                at: Mutex::new(Duration::ZERO),
                moved: std::sync::Condvar::new(),
            })
        }

        fn advance(&self, d: Duration) {
            *lock(&self.at) += d;
            self.moved.notify_all();
        }
    }

    impl Clock for ManualClock {
        fn now(&self) -> Instant {
            self.start + *lock(&self.at)
        }

        fn sleep(&self, d: Duration) {
            let mut at = lock(&self.at);
            let until = *at + d;
            let deadline = Instant::now() + Duration::from_secs(30);
            while *at < until && Instant::now() < deadline {
                at = self
                    .moved
                    .wait_timeout(at, Duration::from_millis(50))
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
            }
        }
    }

    /// Wait (in real time, bounded) until `done` holds.
    fn wait_until(what: &str, done: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !done() {
            assert!(Instant::now() < deadline, "never: {what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn debounce_runs_once_after_the_last_poke() {
        let clock = ManualClock::new();
        let d = Arc::new(Debounce::with_clock(clock.clone()));
        let runs = Arc::new(Mutex::new(Vec::<Instant>::new()));
        let delay = Duration::from_millis(400);
        let poke = || {
            let (r, c) = (Arc::clone(&runs), clock.clone());
            d.poke("test-debounce", delay, move || lock(&r).push(c.now()));
        };
        // A burst of pokes 5 ms apart on the clock, however the threads are
        // scheduled in real time.
        for _ in 0..5 {
            poke();
            clock.advance(Duration::from_millis(5));
        }
        let last = clock.now() - Duration::from_millis(5);
        // Just short of the delay after the last poke: nothing yet.
        clock.advance(delay - Duration::from_millis(10));
        assert!(lock(&runs).is_empty(), "ran before the delay");
        clock.advance(Duration::from_millis(10));
        wait_until("the debounced run ends", || !d.running());
        assert_eq!(lock(&runs).len(), 1, "one run for the burst");
        assert!(lock(&runs)[0] >= last + delay, "not before the delay");
        // A later poke runs it again, once.
        poke();
        clock.advance(delay);
        wait_until("the second run ends", || !d.running());
        assert_eq!(lock(&runs).len(), 2);
    }
}
