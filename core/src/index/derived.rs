//! Per-folder facts derived from an [`Index`]: the newest file mtime and the
//! file count at or below every node, for the map's "modified" column and
//! filters.
//!
//! [`Derived`] is a snapshot of the index it was built from. It is invalid
//! after [`Index::detach`] or [`Index::replace_children`]; callers rebuild
//! it, which takes about 20 ms at 2.66M nodes.

use super::{flags, Index, NodeId, NONE};

/// The newest mtime and the file count below every node, parallel to the
/// index's arena: 12 bytes per node.
#[derive(Debug, Clone, Default)]
pub struct Derived {
    newest: Vec<i64>,
    files: Vec<u32>,
}

impl Derived {
    /// One pass over the ids in descending order. A child's id is always
    /// greater than its parent's, so that order is bottom-up: every node is
    /// final before it is folded into its parent. [`flags::REMOVED`] nodes
    /// count nowhere.
    pub fn build(index: &Index) -> Derived {
        let n = index.len();
        // `i64::MIN` marks "no live file below yet" until a node is final.
        let mut newest = vec![i64::MIN; n];
        let mut files = vec![0u32; n];
        for i in (0..n).rev() {
            let node = index.node(NodeId(i as u32));
            if node.has(flags::REMOVED) {
                newest[i] = node.mtime;
                files[i] = 0;
                continue;
            }
            if node.is_file() {
                newest[i] = newest[i].max(node.mtime);
                if !node.has(flags::HARDLINK_DUP) {
                    files[i] = files[i].saturating_add(1);
                }
            }
            let parent = node.parent;
            if parent != NONE && (parent as usize) < i {
                let p = parent as usize;
                newest[p] = newest[p].max(newest[i]);
                files[p] = files[p].saturating_add(files[i]);
            }
            if newest[i] == i64::MIN {
                newest[i] = node.mtime;
            }
        }
        Derived { newest, files }
    }

    /// The newest `mtime` of any live file at or below `id` (hard-link
    /// duplicates included: their mtime is real), else the node's own mtime.
    /// 0 for an id the build did not see.
    pub fn newest(&self, id: NodeId) -> i64 {
        self.newest.get(id.index()).copied().unwrap_or(0)
    }

    /// Live files at or below `id`, [`flags::HARDLINK_DUP`] sightings left
    /// out (counted once, like the size rollup). Folders, symlinks and other
    /// entries are not files. 0 for an id the build did not see.
    pub fn files(&self, id: NodeId) -> u64 {
        self.files.get(id.index()).map_or(0, |&f| u64::from(f))
    }

    /// Heap bytes held: 12 per node (`i64` + `u32`).
    pub fn heap_bytes(&self) -> usize {
        self.newest.capacity() * std::mem::size_of::<i64>()
            + self.files.capacity() * std::mem::size_of::<u32>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::{flags, IndexBuilder, NodeId};
    use crate::scan::attrs::{ObjType, RawEntry};
    use std::path::Path;

    fn entry(name: &[u8], kind: ObjType, allocated: u64, mtime: i64) -> RawEntry {
        RawEntry {
            name: name.to_vec(),
            kind,
            dev: 1,
            inode: 1,
            link_count: 1,
            logical: allocated,
            allocated,
            private_size: None,
            clone_id: None,
            mtime,
            flags: 0,
            mount_point: false,
        }
    }

    fn file(name: &[u8], mtime: i64) -> RawEntry {
        entry(name, ObjType::File, 10, mtime)
    }

    fn dir(name: &[u8], mtime: i64) -> RawEntry {
        entry(name, ObjType::Dir, 0, mtime)
    }

    #[test]
    fn derived_newest_is_the_max_mtime_below() {
        let mut b = IndexBuilder::new(Path::new("/root"));
        let root = b.root();
        let a = b.add(root, &file(b"a", 3), 0);
        let bd = b.add(root, &dir(b"b", 100), 0);
        b.add(bd, &file(b"f5", 5), 0);
        let deep = b.add(bd, &dir(b"deep", 50), 0);
        let f9 = b.add(deep, &file(b"f9", 9), 0);
        let empty = b.add(root, &dir(b"empty", 42), 0);
        // A symlink is not a file: its mtime does not count.
        b.add(bd, &entry(b"link", ObjType::Symlink, 0, 1_000), 0);
        let idx = b.finish();
        let d = Derived::build(&idx);
        assert_eq!(d.newest(bd), 9);
        assert_eq!(d.newest(deep), 9);
        assert_eq!(d.newest(idx.root()), 9);
        assert_eq!(d.newest(f9), 9);
        assert_eq!(d.newest(a), 3);
        // No file below: the folder's own mtime.
        assert_eq!(d.newest(empty), 42);
        assert_eq!(d.newest(NodeId(idx.len() as u32)), 0);
        assert_eq!(d.heap_bytes(), 12 * idx.len());
    }

    #[test]
    fn derived_files_skips_dirs_hardlink_dups_and_removed() {
        let mut b = IndexBuilder::new(Path::new("/root"));
        let root = b.root();
        let bd = b.add(root, &dir(b"b", 1), 0);
        b.add(bd, &file(b"c", 1), 0);
        b.add(bd, &file(b"dup", 1), flags::HARDLINK_DUP);
        let sub = b.add(bd, &dir(b"sub", 1), 0);
        b.add(sub, &file(b"d", 1), 0);
        b.add(sub, &dir(b"empty", 1), 0);
        let gone = b.add(root, &dir(b"gone", 1), 0);
        let g = b.add(gone, &file(b"g", 70), 0);
        b.add(gone, &file(b"h", 1), 0);
        b.add(root, &entry(b"link", ObjType::Symlink, 0, 1), 0);
        let mut idx = b.finish();

        let d = Derived::build(&idx);
        assert_eq!((d.files(root), d.files(bd), d.files(sub)), (4, 2, 1));
        assert_eq!((d.newest(root), d.files(gone), d.files(g)), (70, 2, 1));

        idx.detach(gone).unwrap();
        let d = Derived::build(&idx);
        assert_eq!((d.files(root), d.files(bd), d.files(gone)), (2, 2, 0));
        // The removed file no longer sets the newest mtime.
        assert_eq!(d.newest(root), 1);
        assert_eq!(d.files(NodeId(u32::MAX)), 0);
    }
}
