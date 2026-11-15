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
use cache::{CacheKey, HashCache};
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
    let cands = scope::candidates(index, scope);
    let found = find::find_files(index, &cands, &path_of, dev, cache, cancel, progress);
    let mut files = found.groups;
    let (folders, similar) = if found.cancelled || cancel.is_cancelled() {
        (Vec::new(), Vec::new())
    } else {
        let folders = folders::find_folders(index, scope, &path_of, dev, cache, cancel);
        folders::subtract_folder_members(&mut files, &folders, index);
        let similar = projects::find_similar_projects(index, scope, &files, &folders);
        (folders, similar)
    };
    let cancelled = found.cancelled || cancel.is_cancelled();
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
/// [`cache_dev`]. A file edited since is hashed again next time anyway.
pub fn retain_live(cache: &mut HashCache, index: &Index) {
    let dev = cache_dev(index);
    let live: HashSet<CacheKey> = index
        .ids()
        .map(|id| index.node(id))
        .filter(|n| n.is_file() && n.flags & flags::REMOVED == 0)
        .map(|n| CacheKey {
            dev,
            inode: n.inode,
            size: n.logical,
            mtime: n.mtime,
        })
        .collect();
    cache.retain(|k| live.contains(k));
}

#[cfg(test)]
mod tests {
    use super::*;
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
        };
        cache.put_partial(stale, [0; 32]);
        retain_live(&mut cache, &index);
        assert_eq!(cache.len(), written);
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
