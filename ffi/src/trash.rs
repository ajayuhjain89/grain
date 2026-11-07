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
use crate::engine::{lock, now_secs, read, spawn_named, write, Loaded, Shared};
use crate::map::with_cx;
use crate::{
    guard_ffi, shown, Engine, FfiError, HistoryEntry, NodeRef, Refusal, RefusalCode, TrashItem,
    TrashPlan, TrashedItem, VerifiedTarget,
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

/// Runs a function once, a delay after the last [`Debounce::poke`], on a
/// thread of its own.
#[derive(Default)]
pub(crate) struct Debounce {
    state: Mutex<DebounceState>,
}

#[derive(Default)]
struct DebounceState {
    due: Option<Instant>,
    running: bool,
}

impl Debounce {
    /// Run `f` `delay` after now, unless another poke comes first (then
    /// `delay` after that one). A poke while `f` runs runs it once more.
    pub(crate) fn poke(
        self: &Arc<Self>,
        name: &str,
        delay: Duration,
        f: impl Fn() + Send + 'static,
    ) {
        let mut state = lock(&self.state);
        state.due = Some(Instant::now() + delay);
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
                        let now = Instant::now();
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
                Some(d) => std::thread::sleep(d),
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
        let Some(loaded) = worker.loaded() else {
            return;
        };
        let content = read(&loaded.content);
        if let Some(path) = &content.source.snapshot {
            let _ = store::save_snapshot(&content.index, content.source.fsevents_id, path);
        }
    });
}

/// After `loaded`'s index changed in place, under its write lock: rederive,
/// bump the version and drop every cache.
fn after_change(loaded: &Loaded, content: &mut crate::engine::Content) {
    content.changed();
    loaded.projections.clear();
    loaded.caches.clear();
}

fn refusal(node: NodeRef, name: String, code: RefusalCode, message: &str) -> Refusal {
    Refusal {
        node,
        name,
        code,
        message: message.into(),
    }
}

fn plan_trash(shared: &Shared, nodes: Vec<NodeRef>) -> Result<TrashPlan, FfiError> {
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
            refused: refused.into_iter().map(|(_, r)| r).collect(),
        })
    })
}

fn verify_target(shared: &Shared, node: NodeRef) -> Result<VerifiedTarget, FfiError> {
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
fn entry(e: actions::HistoryEntry) -> HistoryEntry {
    HistoryEntry {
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

fn record_trashed(
    shared: &Arc<Shared>,
    items: Vec<TrashedItem>,
) -> Result<Vec<HistoryEntry>, FfiError> {
    if items.is_empty() {
        return Ok(Vec::new());
    }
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
        .collect::<Result<Vec<_>, FfiError>>()?;
    // The items are in the Trash already: the index forgets them even when
    // the log can't be written, and the error is reported after.
    let appended = shared
        .history()
        .and_then(|h| h.append(&new, now_secs()).map_err(FfiError::from));
    if let Some(loaded) = shared.loaded() {
        let mut content = write(&loaded.content);
        let mut ids: Vec<NodeId> = Vec::new();
        for (at, item) in items.iter().enumerate() {
            let Some(id) = trashed_node(&loaded, &content.index, item) else {
                continue;
            };
            ids.push(id);
            // Its bytes count as free from now on (until a Put back or the
            // next index); keyed by its history id, or without a log entry
            // by its identity.
            let key = match &appended {
                Ok(entries) if at < entries.len() => entries[at].id.clone(),
                _ => format!("unlogged:{}:{}", item.dev, item.inode),
            };
            content.trashed.insert(key, item.reclaimable);
        }
        let (detached, _) = content.index.detach_all(&ids);
        if !detached.is_empty() {
            after_change(&loaded, &mut content);
            let save = content.source.snapshot.is_some();
            drop(content);
            if save {
                schedule_save(shared);
            }
        }
    }
    Ok(appended?.into_iter().map(entry).collect())
}

fn record_put_back(shared: &Shared, ids: &[String]) -> Result<(), FfiError> {
    // The items are home already: Free shrinks back even when the log
    // can't be written. A trash from before this index (an earlier scan or
    // launch) was never counted, so it changes nothing here.
    let marked = shared
        .history()
        .and_then(|h| h.mark_put_back(ids, now_secs()).map_err(FfiError::from));
    if let Some(loaded) = shared.loaded() {
        let mut content = write(&loaded.content);
        let mut any = false;
        for id in ids {
            any |= content.trashed.remove(id).is_some();
        }
        if any {
            after_change(&loaded, &mut content);
        }
    }
    marked
}

fn refresh_folder(shared: &Arc<Shared>, path: &str) -> Result<(), FfiError> {
    let loaded = shared.current()?;
    let asked = Path::new(path);
    let (folder, real, excluded) = {
        let content = read(&loaded.content);
        let index = &content.index;
        let (folder, real) = checked::nearest_live_folder(index, asked)
            .ok_or_else(|| FfiError::NotFound { path: shown(asked) })?;
        if needs_rescan(checked::removed_count(index), index.len()) {
            return Err(rescan_needed(&real));
        }
        (folder, real, content.source.excluded.clone())
    };
    // Read without any lock held; the index's own path form, so the fresh
    // root matches the folder's path byte for byte.
    let mut opts = ScanOptions::new(&real);
    opts.excluded = excluded;
    let fresh = scan::scan(&opts, &NoProgress, &CancelToken::new())?.index;
    let mut content = write(&loaded.content);
    content
        .index
        .replace_children(folder, fresh)
        .map_err(|e| match e {
            GrainError::Io { source, .. } if source.to_string() == "the index is full" => {
                rescan_needed(&real)
            }
            e => FfiError::from(e),
        })?;
    classify::apply_subtree(&mut content.index, folder);
    safety::apply_subtree(&mut content.index, folder);
    after_change(&loaded, &mut content);
    let save = content.source.snapshot.is_some();
    drop(content);
    crate::search::start_build(shared, &loaded);
    if save {
        schedule_save(shared);
    }
    Ok(())
}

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

    /// Every trash in the action log, newest first.
    pub fn history(&self) -> Result<Vec<HistoryEntry>, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            Ok(history(&self.shared)?.into_iter().map(entry).collect())
        }))
    }

    /// Record that the trashes `ids` were put back.
    /// Their bytes stop counting as free (the folder refresh that follows
    /// puts them back in the index).
    pub fn record_put_back(&self, ids: Vec<String>) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| record_put_back(&self.shared, &ids)))
    }

    /// Read the nearest folder of the index at or above `path` again (after
    /// a Put back to `path`). `RescanNeeded` when the index has grown too
    /// much since the scan: start a full rescan instead.
    pub fn refresh_folder(&self, path: String) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| refresh_folder(&self.shared, &path)))
    }

    /// The bytes trashed and not put back, over the whole log.
    pub fn freed_since(&self) -> Result<u64, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            Ok(history(&self.shared)?
                .iter()
                .filter(|e| e.put_back_at.is_none())
                .fold(0u64, |sum, e| sum.saturating_add(e.bytes)))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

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

    #[test]
    fn debounce_runs_once_after_the_last_poke() {
        let d = Arc::new(Debounce::default());
        let runs = Arc::new(AtomicU32::new(0));
        // Long next to the gaps between pokes, so a loaded machine doesn't
        // split the burst.
        let delay = Duration::from_millis(400);
        let poke = || {
            let r = Arc::clone(&runs);
            d.poke("test-debounce", delay, move || {
                r.fetch_add(1, Ordering::SeqCst);
            });
        };
        let wait_for = |n: u32| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while runs.load(Ordering::SeqCst) < n {
                assert!(Instant::now() < deadline, "never ran {n} times");
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        for _ in 0..5 {
            poke();
            std::thread::sleep(Duration::from_millis(5));
        }
        let last = Instant::now();
        wait_for(1);
        assert!(last.elapsed() >= delay - Duration::from_millis(50));
        std::thread::sleep(delay + delay / 2);
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        // A later poke runs it again.
        poke();
        wait_for(2);
        std::thread::sleep(delay + delay / 2);
        assert_eq!(runs.load(Ordering::SeqCst), 2);
    }
}
