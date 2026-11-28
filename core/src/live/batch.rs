//! [`plan_batch`]: which folders a batch of change records reads again.

use super::{fsflags, Fences, FsChange};
use crate::index::{flags, Index, NodeId};
use std::collections::{HashMap, HashSet};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

/// The most files a deep folder may hold (in the index) to be rescanned
/// whole; a bigger one is split (see [`plan_batch`]).
pub const DEEP_MAX_FILES: u64 = 100_000;

/// A folder that more distinct changed paths than this map to in one batch
/// is rescanned deep: one walk is cheaper than that many lookups.
pub const BURST_DEEP: usize = 1_000;

/// What one batch reads again.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Batch {
    /// Folders whose own entries are read again, ascending, none inside a
    /// [`Batch::deep`] folder.
    pub shallow: Vec<NodeId>,
    /// Folders whose whole subtree is read again, ascending, none inside
    /// another.
    pub deep: Vec<NodeId>,
    /// A record said the stream can't be trusted
    /// ([`super::fsflags::EVENT_IDS_WRAPPED`] or
    /// [`super::fsflags::ROOT_CHANGED`]): only a full scan is exact.
    pub needs_rescan: bool,
    /// A [`super::fsflags::HISTORY_DONE`] record was seen.
    pub history_done: bool,
}

/// Plan `changes`: which folders to read again, and how deep.
///
/// - Each record's path goes to its nearest live folder: the path itself
///   when it is a folder in the index, else the closest folder above it
///   that is (a new item's folder, a file's folder). A path outside the
///   index's root, in or below an `excluded` or `ignored` folder (Grain's
///   own support folder, caches), or whose nearest folder was not read by
///   the scan ([`flags::SKIPPED`]: another volume, unreadable;
///   [`flags::DATALESS`]) is dropped.
/// - [`fsflags::MUST_SCAN_SUB_DIRS`], [`fsflags::USER_DROPPED`] or
///   [`fsflags::KERNEL_DROPPED`] reads that folder [`Batch::deep`]; so does
///   a folder more than [`BURST_DEEP`] distinct paths map to. Any other
///   record reads its folder [`Batch::shallow`].
/// - A deep folder holding more than [`DEEP_MAX_FILES`] files (in the
///   index) is split: it is read shallow, and each folder below it is read
///   deep where it is under the cap, else split the same way.
/// - A deep folder covers every folder below it, deep or shallow.
/// - [`fsflags::EVENT_IDS_WRAPPED`] or [`fsflags::ROOT_CHANGED`] sets
///   [`Batch::needs_rescan`]; [`fsflags::HISTORY_DONE`] sets
///   [`Batch::history_done`]. Those records, and
///   [`fsflags::MOUNT`] / [`fsflags::UNMOUNT`] (another volume, which the
///   scan does not read), plan nothing themselves.
pub fn plan_batch(
    index: &Index,
    changes: &[FsChange],
    excluded: &[PathBuf],
    ignored: &[PathBuf],
) -> Batch {
    plan(index, changes, excluded, ignored, DEEP_MAX_FILES)
}

/// [`plan_batch`] with the file cap for a deep folder as `cap`.
fn plan(
    index: &Index,
    changes: &[FsChange],
    excluded: &[PathBuf],
    ignored: &[PathBuf],
    cap: u64,
) -> Batch {
    let mut batch = Batch::default();
    let fences = Fences::new(excluded.iter().chain(ignored));
    let mut lookup = Lookup::new(index);
    let mut shallow: HashSet<NodeId> = HashSet::new();
    let mut deep: HashSet<NodeId> = HashSet::new();
    // Distinct paths below each folder, for the burst rule.
    let mut below: HashMap<NodeId, HashSet<&Path>> = HashMap::new();
    for c in changes {
        if c.flags & (fsflags::EVENT_IDS_WRAPPED | fsflags::ROOT_CHANGED) != 0 {
            batch.needs_rescan = true;
            continue;
        }
        if c.flags & fsflags::HISTORY_DONE != 0 {
            batch.history_done = true;
            continue;
        }
        if c.flags & (fsflags::MOUNT | fsflags::UNMOUNT) != 0 || fences.holds(&c.path) {
            continue;
        }
        let Some((folder, exact)) = lookup.nearest_folder(&c.path) else {
            continue;
        };
        if index.node(folder).flags & (flags::SKIPPED | flags::DATALESS) != 0 {
            continue;
        }
        let must = fsflags::MUST_SCAN_SUB_DIRS | fsflags::USER_DROPPED | fsflags::KERNEL_DROPPED;
        if c.flags & must != 0 {
            deep.insert(folder);
            continue;
        }
        shallow.insert(folder);
        if !exact {
            let paths = below.entry(folder).or_default();
            paths.insert(c.path.as_path());
            if paths.len() > BURST_DEEP {
                deep.insert(folder);
            }
        }
    }

    // Split deep folders over the cap.
    let mut todo: Vec<NodeId> = deep.into_iter().collect();
    let mut deep = Vec::new();
    while let Some(d) = todo.pop() {
        if files_over(index, d, cap) {
            shallow.insert(d);
            todo.extend(index.children(d).filter(|&c| {
                let n = index.node(c);
                n.is_dir() && n.flags & (flags::SKIPPED | flags::DATALESS) == 0
            }));
        } else {
            deep.push(d);
        }
    }
    deep.sort_unstable();
    deep.dedup();
    let deep_set: HashSet<NodeId> = deep.iter().copied().collect();
    // Inside another deep folder: covered.
    let covered = |id: NodeId, strict: bool| {
        let mut cur = if strict { parent(index, id) } else { Some(id) };
        while let Some(p) = cur {
            if deep_set.contains(&p) {
                return true;
            }
            cur = parent(index, p);
        }
        false
    };
    batch.deep = deep
        .iter()
        .copied()
        .filter(|&d| !covered(d, true))
        .collect();
    let mut shallow: Vec<NodeId> = shallow
        .into_iter()
        .filter(|&s| !covered(s, false))
        .collect();
    shallow.sort_unstable();
    batch.shallow = shallow;
    batch
}

/// `id`'s folder, `None` for the root.
fn parent(index: &Index, id: NodeId) -> Option<NodeId> {
    let p = index.node(id).parent;
    (p != u32::MAX).then_some(NodeId(p))
}

/// Whether more than `cap` live files (hard-link duplicates left out, as
/// [`crate::index::derived::Derived::files`] counts them) are at or below
/// `id`. Stops counting past `cap`.
fn files_over(index: &Index, id: NodeId, cap: u64) -> bool {
    let mut count = 0u64;
    let mut stack = vec![id];
    while let Some(cur) = stack.pop() {
        for c in index.children(cur) {
            let n = index.node(c);
            if n.is_dir() {
                stack.push(c);
            } else if n.is_file() && !n.has(flags::HARDLINK_DUP) {
                count += 1;
                if count > cap {
                    return true;
                }
            }
        }
    }
    false
}

/// Path lookups in one index, with each visited folder's children by name
/// so a batch of many paths in one big folder stays linear.
struct Lookup<'a> {
    index: &'a Index,
    children: HashMap<NodeId, HashMap<&'a [u8], NodeId>>,
}

impl<'a> Lookup<'a> {
    fn new(index: &'a Index) -> Self {
        Lookup {
            index,
            children: HashMap::new(),
        }
    }

    fn child(&mut self, parent: NodeId, name: &[u8]) -> Option<NodeId> {
        let index = self.index;
        self.children
            .entry(parent)
            .or_insert_with(|| {
                let mut map = HashMap::new();
                for c in index.children(parent) {
                    // The first live child of a name wins, as in `find`.
                    map.entry(index.name(c)).or_insert(c);
                }
                map
            })
            .get(name)
            .copied()
    }

    /// The nearest live folder at or above `path` (as [`Index::find`]
    /// reads paths), and whether it is `path` itself. `None` outside the
    /// root.
    fn nearest_folder(&mut self, path: &Path) -> Option<(NodeId, bool)> {
        let rel = self.index.relative_path(path)?;
        let mut cur = self.index.root();
        for comp in rel.components() {
            match comp {
                Component::CurDir => {}
                Component::Normal(name) => match self.child(cur, name.as_bytes()) {
                    Some(c) if self.index.node(c).is_dir() => cur = c,
                    _ => return Some((cur, false)),
                },
                _ => return Some((cur, false)),
            }
        }
        Some((cur, true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{scan, CancelToken, NoProgress, ScanOptions};
    use crate::testkit::Fixture;

    fn scanned(f: &Fixture) -> Index {
        scan(
            &ScanOptions::new(f.root()),
            &NoProgress,
            &CancelToken::new(),
        )
        .unwrap()
        .index
    }

    fn at(ix: &Index, rel: &str, flags: u32) -> FsChange {
        FsChange::new(ix.root_path().join(rel), flags)
    }

    fn id(ix: &Index, rel: &str) -> NodeId {
        ix.find(&ix.root_path().join(rel)).unwrap()
    }

    #[test]
    fn a_parent_covers_its_children_in_one_batch() {
        let mut f = Fixture::new();
        f.file("a/b/x", 100).file("a/y", 100);
        let ix = scanned(&f);
        let (a, b) = (id(&ix, "a"), id(&ix, "a/b"));

        let deep = plan_batch(
            &ix,
            &[at(&ix, "a", fsflags::MUST_SCAN_SUB_DIRS), at(&ix, "a/b", 0)],
            &[],
            &[],
        );
        assert_eq!(deep.deep, vec![a]);
        assert!(deep.shallow.is_empty());

        let shallow = plan_batch(
            &ix,
            &[
                at(&ix, "a/b", 0),
                at(&ix, "a", 0),
                at(&ix, "a/b", 0),
                at(&ix, "a/b/x", 0),
            ],
            &[],
            &[],
        );
        assert_eq!(shallow.shallow, vec![a, b]);
        assert!(shallow.deep.is_empty());

        // A dropped-events record below a deep one adds nothing.
        let nested = plan_batch(
            &ix,
            &[
                at(&ix, "a/b", fsflags::KERNEL_DROPPED),
                at(&ix, "a", fsflags::USER_DROPPED),
            ],
            &[],
            &[],
        );
        assert_eq!(nested.deep, vec![a]);
        assert!(nested.shallow.is_empty());
    }

    #[test]
    fn ids_wrapped_or_root_changed_need_a_rescan() {
        let mut f = Fixture::new();
        f.file("a/x", 100);
        let ix = scanned(&f);
        for flag in [fsflags::EVENT_IDS_WRAPPED, fsflags::ROOT_CHANGED] {
            let b = plan_batch(&ix, &[at(&ix, "", flag)], &[], &[]);
            assert!(b.needs_rescan, "flag {flag:#x}");
        }
        let plain = plan_batch(&ix, &[at(&ix, "a", 0)], &[], &[]);
        assert!(!plain.needs_rescan);
        assert!(!plain.history_done);

        let done = plan_batch(&ix, &[at(&ix, "", fsflags::HISTORY_DONE)], &[], &[]);
        assert!(done.history_done);
        assert!(!done.needs_rescan);
        assert!(done.shallow.is_empty() && done.deep.is_empty());
    }

    #[test]
    fn paths_outside_the_root_or_in_fenced_folders_are_dropped() {
        let mut f = Fixture::new();
        f.file("keep/x", 100)
            .file("cache/y", 100)
            .file("own/z", 100);
        let ix = scanned(&f);
        let b = plan_batch(
            &ix,
            &[
                FsChange::new("/definitely/not/under/the/root", 0),
                at(&ix, "cache/y", 0),
                at(&ix, "cache", fsflags::MUST_SCAN_SUB_DIRS),
                at(&ix, "own/new/deeper", 0),
            ],
            &[ix.root_path().join("own")],
            &[ix.root_path().join("cache")],
        );
        assert_eq!(b, Batch::default());
    }

    #[test]
    fn a_new_path_maps_to_its_nearest_live_folder() {
        let mut f = Fixture::new();
        f.file("a/x", 100);
        let ix = scanned(&f);
        let b = plan_batch(&ix, &[at(&ix, "a/new/deeper/still", 0)], &[], &[]);
        assert_eq!(b.shallow, vec![id(&ix, "a")]);
        // A file's record reads its folder.
        let b = plan_batch(&ix, &[at(&ix, "a/x", 0)], &[], &[]);
        assert_eq!(b.shallow, vec![id(&ix, "a")]);
    }

    #[test]
    fn a_burst_in_one_folder_is_read_deep() {
        let mut f = Fixture::new();
        f.file("a/x", 100);
        let ix = scanned(&f);
        let changes: Vec<FsChange> = (0..=BURST_DEEP)
            .map(|i| at(&ix, &format!("a/f{i}"), 0))
            .collect();
        let b = plan_batch(&ix, &changes, &[], &[]);
        assert_eq!(b.deep, vec![id(&ix, "a")]);
        assert!(b.shallow.is_empty());
        // The same folder path again and again is no burst.
        let same: Vec<FsChange> = (0..=BURST_DEEP).map(|_| at(&ix, "a", 0)).collect();
        let b = plan_batch(&ix, &same, &[], &[]);
        assert_eq!(b.shallow, vec![id(&ix, "a")]);
        assert!(b.deep.is_empty());
    }

    #[test]
    fn a_deep_folder_over_the_cap_is_split_into_folders_under_it() {
        let mut f = Fixture::new();
        f.file("big/x1", 10)
            .file("big/x2", 10)
            .file("big/x3", 10)
            .file("big/small/y", 10)
            .file("big/mid/z1", 10)
            .file("big/mid/z2", 10)
            .file("big/mid/z3", 10)
            .file("big/mid/inner/w", 10);
        let ix = scanned(&f);
        // Cap 2: `big` (8 files) and `big/mid` (4) are over it.
        let b = plan(
            &ix,
            &[at(&ix, "big", fsflags::MUST_SCAN_SUB_DIRS)],
            &[],
            &[],
            2,
        );
        let mut want_shallow = vec![id(&ix, "big"), id(&ix, "big/mid")];
        want_shallow.sort();
        let mut want_deep = vec![id(&ix, "big/small"), id(&ix, "big/mid/inner")];
        want_deep.sort();
        assert_eq!(b.shallow, want_shallow);
        assert_eq!(b.deep, want_deep);
    }
}
