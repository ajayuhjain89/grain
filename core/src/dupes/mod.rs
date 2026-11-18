//! Duplicate finding (spec §A1, §A2, §A4): which files are looked at,
//! hashing and the hash cache, duplicate folders and similar projects,
//! which copy is kept and the checks before acting (spec §A3, §A5).

pub mod cache;
pub mod find;
pub mod folders;
pub mod hash;
pub mod keep;
pub mod plan;
pub mod projects;
pub mod scope;

use crate::index::{flags, Index, NodeId};
use crate::overrides::{Overrides, SystemClock};
use crate::scan::CancelToken;
use crate::totals::Totals;
use cache::HashCache;
use find::FindProgress;
use keep::{CopyPersonal, Group, Strategy};
use projects::SimilarProjects;
use scope::DupeScope;
use std::collections::HashSet;
use std::sync::Arc;

/// One whole duplicates check.
#[derive(Debug, Default)]
pub struct DupeReport {
    /// File groups (largest size first), then folder groups, arranged with
    /// [`Strategy::Recommended`]: keeper and ticks for each.
    pub groups: Vec<Group>,
    /// Sibling projects that look like versions of one another.
    pub similar: Vec<SimilarProjects>,
    /// Files that couldn't be read: "Couldn't read N files".
    pub unreadable: u32,
    /// The cancel token fired: `groups` holds what was confirmed before,
    /// and the folder and project passes were not run.
    pub cancelled: bool,
    /// The Duplicates total ([`plan::duplicates_total`]).
    pub total: Totals,
}

/// The whole-index passes (candidates, folder shapes, project roots, the
/// cache's live keys) check the cancel token once per this many nodes, so a
/// cancel lets go of the index within a few milliseconds.
pub(crate) const CANCEL_EVERY: u32 = 4096;

/// Whether a whole-index pass at node `id` should stop: every
/// [`CANCEL_EVERY`] nodes, the token is read.
pub(crate) fn stop_at(id: NodeId, cancel: &CancelToken) -> bool {
    id.0.is_multiple_of(CANCEL_EVERY) && cancel.is_cancelled()
}

/// The device every cache key of `index` uses: [`Index::root_dev`], the same
/// one the passes in [`run`] are given, so [`retain_live`] can rebuild them.
pub fn cache_dev(index: &Index) -> u64 {
    index.root_dev() as u64
}

/// Run the whole check (spec §A1–§A3) on `index`: the file pass, the folder
/// pass, file groups inside folder groups taken out, similar projects, then
/// keepers and ticks with [`Strategy::Recommended`] and no remembered
/// choices. `personal` says what is known about each copy's content (the
/// CLI passes [`CopyPersonal::No`]; the app the real states). `progress` is
/// the file pass's, called on this thread. The cache is updated, not saved:
/// call [`retain_live`] and [`HashCache::save`] after.
pub fn run(
    index: &Index,
    scope: &DupeScope,
    cache: &mut HashCache,
    cancel: &CancelToken,
    progress: &dyn Fn(FindProgress),
    personal: &dyn Fn(NodeId) -> CopyPersonal,
) -> DupeReport {
    let dev = cache_dev(index);
    let path_of = |id: NodeId| index.path(id);
    let cands = scope::candidates(index, scope, cancel);
    if cancel.is_cancelled() {
        return DupeReport {
            cancelled: true,
            ..DupeReport::default()
        };
    }
    let found = find::find_files(index, &cands, &path_of, dev, cache, cancel, progress);
    let mut files = found.groups;
    let (folders, similar) = if found.cancelled || cancel.is_cancelled() {
        (Vec::new(), Vec::new())
    } else {
        let folders = folders::find_folders(index, scope, &path_of, dev, cache, cancel);
        folders::subtract_folder_members(&mut files, &folders, index);
        let similar = projects::find_similar_projects(index, scope, &files, &folders, cancel);
        (folders, similar)
    };
    let cancelled = found.cancelled || cancel.is_cancelled();
    if cancelled {
        // Never installed: arranging is skipped so the index is let go now.
        return DupeReport {
            unreadable: found.unreadable,
            cancelled,
            ..DupeReport::default()
        };
    }
    let ov = Overrides::empty(Arc::new(SystemClock));
    let groups = keep::arrange(
        index,
        scope,
        files,
        folders,
        Strategy::Recommended,
        &ov,
        personal,
    );
    let total = plan::duplicates_total(index, &groups);
    DupeReport {
        groups,
        similar,
        unreadable: found.unreadable,
        cancelled,
        total,
    }
}

/// Keep only the cache entries of files still in `index` as it was
/// scanned: `(dev, inode, size, mtime)` of every file node, with `dev` from
/// [`cache_dev`] (the index has no nanoseconds or ctime: an entry matching
/// these is kept, whatever its finer fields). A file edited since is hashed again next time anyway.
/// Nothing is dropped when `cancel` fires during the walk.
pub fn retain_live(cache: &mut HashCache, index: &Index, cancel: &CancelToken) {
    let dev = cache_dev(index);
    let mut live: HashSet<(u64, u64, u64, i64)> = HashSet::new();
    for id in index.ids() {
        if stop_at(id, cancel) {
            return;
        }
        let n = index.node(id);
        if n.is_file() && n.flags & flags::REMOVED == 0 {
            live.insert((dev, n.inode, n.logical, n.mtime));
        }
    }
    cache.retain(|k| live.contains(&(k.dev, k.inode, k.size, k.mtime)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dupes::cache::CacheKey;
    use crate::dupes::folders::tests::world;
    use crate::testkit::Fixture;

    #[test]
    fn run_groups_files_and_folders_and_totals_them() {
        let mut fx = Fixture::new();
        fx.file("Documents/a.bin", 300_000)
            .file("Downloads/a.bin", 300_000)
            .file("Desktop/one/x.bin", 200_000)
            .file("Desktop/one/y.bin", 210_000)
            .file("Downloads/one/x.bin", 200_000)
            .file("Downloads/one/y.bin", 210_000);
        let (index, scope) = world(&fx);
        let mut cache = HashCache::default();
        let r = run(
            &index,
            &scope,
            &mut cache,
            &CancelToken::new(),
            &|_| {},
            &|_| CopyPersonal::No,
        );
        assert!(!r.cancelled);
        assert_eq!(r.unreadable, 0);
        let kinds: Vec<_> = r.groups.iter().map(|g| g.kind).collect();
        assert_eq!(kinds, vec![keep::GroupKind::File, keep::GroupKind::Folder]);
        // The files inside the folder copies are not a group of their own.
        for g in &r.groups {
            assert_eq!(g.members.len(), 2);
            assert_eq!(g.ticked.len(), 1);
        }
        let file = &r.groups[0];
        assert!(index
            .display_path(file.keeper)
            .ends_with("/Documents/a.bin"));
        assert_eq!(r.total, plan::duplicates_total(&index, &r.groups));
        assert!(r.total.reclaimable >= 300_000 + 410_000);

        // Every key the run wrote survives the retain; a stale one doesn't.
        let written = cache.len();
        assert!(written > 0);
        let stale = CacheKey {
            dev: cache_dev(&index),
            inode: u64::MAX,
            size: 1,
            mtime: 0,
            ..CacheKey::default()
        };
        cache.put_partial(stale, [0; 32]);
        retain_live(&mut cache, &index, &CancelToken::new());
        assert_eq!(cache.len(), written);
    }

    #[test]
    fn whole_index_passes_stop_when_cancelled() {
        // Enough nodes that every pass meets its cancel point.
        let mut fx = Fixture::new();
        fx.many_files("Documents/many", 9_000, 10)
            .file("Documents/a.bin", 300_000)
            .file("Downloads/a.bin", 300_000);
        for root in ["code/app", "code/app-copy"] {
            fx.file(&format!("{root}/Cargo.toml"), 10)
                .file(&format!("{root}/src/a.bin"), 200_000)
                .file(&format!("{root}/src/b.bin"), 200_000);
        }
        let (index, scope) = world(&fx);
        let live = CancelToken::new();
        let gone = CancelToken::new();
        gone.cancel();
        assert!(!scope::candidates(&index, &scope, &live).is_empty());
        assert!(scope::candidates(&index, &scope, &gone).is_empty());
        let path_of = |id: NodeId| index.path(id);
        let dev = cache_dev(&index);
        let mut cache = HashCache::default();
        assert!(folders::find_folders(&index, &scope, &path_of, dev, &mut cache, &gone).is_empty());
        assert!(!projects::find_similar_projects(&index, &scope, &[], &[], &live).is_empty());
        assert!(projects::find_similar_projects(&index, &scope, &[], &[], &gone).is_empty());
        // A cancelled retain drops nothing.
        let stale = CacheKey {
            dev,
            inode: u64::MAX,
            size: 1,
            mtime: 0,
            ..CacheKey::default()
        };
        cache.put_partial(stale, [0; 32]);
        retain_live(&mut cache, &index, &gone);
        assert!(cache.get(&stale).is_some());
        retain_live(&mut cache, &index, &live);
        assert!(cache.get(&stale).is_none());
    }

    #[test]
    fn a_cancelled_run_stops_after_the_file_pass() {
        let mut fx = Fixture::new();
        fx.file("Documents/a.bin", 300_000)
            .file("Downloads/a.bin", 300_000);
        let (index, scope) = world(&fx);
        let cancel = CancelToken::new();
        cancel.cancel();
        let r = run(
            &index,
            &scope,
            &mut HashCache::default(),
            &cancel,
            &|_| {},
            &|_| CopyPersonal::No,
        );
        assert!(r.cancelled);
        assert!(r.groups.is_empty());
        assert!(r.similar.is_empty());
    }
}
