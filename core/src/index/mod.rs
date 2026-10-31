//! Flat in-memory tree of the scanned volume.
//!
//! Every entry is a fixed-size [`Node`] in one `Vec`; parent, first child and
//! next sibling are `u32` indices into it, so the whole tree is a single
//! allocation (plus the [`names::NameArena`]) and serialises cheaply. The
//! scanner fills an [`IndexBuilder`], [`IndexBuilder::finish`] rolls folder
//! totals up, and the resulting [`Index`] is immutable apart from the
//! classification fields ([`Index::node_mut`]).
//!
//! "Size" everywhere means allocated bytes.

pub mod fsevents;
pub mod names;
pub mod snapshot;

use crate::scan::attrs::{ObjType, RawEntry};
use names::NameArena;
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

/// Bit values for [`Node::flags`].
pub mod flags {
    /// A bundle directory such as `Foo.app`.
    pub const PACKAGE: u16 = 1;
    /// Inside a [`PACKAGE`].
    pub const IN_PACKAGE: u16 = 2;
    /// iCloud placeholder whose data is not on disk.
    pub const DATALESS: u16 = 4;
    /// Second or later sighting of a hard-linked file; counted once only.
    pub const HARDLINK_DUP: u16 = 8;
    /// APFS clone that shares blocks with another file.
    pub const CLONE: u16 = 16;
    /// Protected by the system (SIP, read-only system area).
    pub const PROTECTED: u16 = 32;
    /// Not scanned (permission denied, other volume, excluded).
    pub const SKIPPED: u16 = 64;
    /// A file with more than one hard link, on every sighting (the counted
    /// one too); the second and later sightings also carry [`HARDLINK_DUP`].
    pub const HARDLINKED: u16 = 128;
}

/// Sentinel for "no node" in the `u32` link fields.
const NONE: u32 = u32::MAX;

/// The prefix macOS puts in front of the user-visible tree on the Data volume.
const DATA_VOLUME: &str = "/System/Volumes/Data";

const KIND_FILE: u8 = 0;
const KIND_DIR: u8 = 1;
const KIND_SYMLINK: u8 = 2;
const KIND_OTHER: u8 = 3;

/// Index of a node in an [`Index`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct NodeId(pub u32);

impl NodeId {
    /// The id as a `usize` for slice indexing.
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// One file system entry. Fixed size; links are indices into the index.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Node {
    /// Parent node, `u32::MAX` for the root.
    pub parent: u32,
    /// First child, `u32::MAX` when there are none.
    pub first_child: u32,
    /// Next sibling under the same parent, `u32::MAX` for the last.
    pub next_sibling: u32,
    /// Handle into the [`NameArena`].
    pub name: u32,
    /// Allocated bytes. For a folder: the sum over its children.
    pub allocated: u64,
    /// Logical bytes. For a folder: the sum over its children.
    pub logical: u64,
    /// Bytes not shared with a clone. For a folder: the sum over its children.
    pub private: u64,
    /// Modification time, seconds since the Unix epoch.
    pub mtime: i64,
    pub inode: u64,
    /// Entry type; see [`Node::obj_type`].
    pub kind: u8,
    /// Category, filled by classify.
    pub category: u8,
    /// Safety level, filled by safety.
    pub safety: u8,
    /// Group index, filled by classify.
    pub group: u8,
    /// Project part, filled by classify.
    pub part: u8,
    /// Bits from [`flags`].
    pub flags: u16,
}

impl Node {
    pub fn is_dir(&self) -> bool {
        self.kind == KIND_DIR
    }

    pub fn is_file(&self) -> bool {
        self.kind == KIND_FILE
    }

    /// True when every bit of `mask` is set in [`Node::flags`].
    pub fn has(&self, mask: u16) -> bool {
        self.flags & mask == mask
    }

    /// The entry type this node was created from.
    pub fn obj_type(&self) -> ObjType {
        match self.kind {
            KIND_FILE => ObjType::File,
            KIND_DIR => ObjType::Dir,
            KIND_SYMLINK => ObjType::Symlink,
            _ => ObjType::Other,
        }
    }
}

fn kind_byte(kind: ObjType) -> u8 {
    match kind {
        ObjType::File => KIND_FILE,
        ObjType::Dir => KIND_DIR,
        ObjType::Symlink => KIND_SYMLINK,
        ObjType::Other => KIND_OTHER,
    }
}

/// Ordering for [`Index::children_sorted`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    /// Allocated bytes, largest first; ties by name.
    Size,
    /// Raw name bytes, ascending.
    Name,
    /// Modification time, newest first; ties by name.
    Modified,
}

fn root_name(root: &Path) -> &[u8] {
    root.file_name().map_or(&b"/"[..], OsStr::as_bytes)
}

/// Collects nodes while a scan runs. Parents must be added before their
/// children.
#[derive(Debug)]
pub struct IndexBuilder {
    nodes: Vec<Node>,
    names: NameArena,
    /// Tail of each node's child list, parallel to `nodes`, so children keep
    /// insertion order in O(1).
    last_child: Vec<u32>,
    root_path: Vec<u8>,
    root_dev: i32,
}

impl IndexBuilder {
    /// Start an index whose root node stands for `root_path`.
    pub fn new(root_path: &Path) -> Self {
        // Re-collecting the components drops trailing slashes and `.` parts.
        let root_path: PathBuf = root_path.components().collect();
        let mut names = NameArena::new();
        let name = names.push(root_name(&root_path));
        let root = Node {
            parent: NONE,
            first_child: NONE,
            next_sibling: NONE,
            name,
            allocated: 0,
            logical: 0,
            private: 0,
            mtime: 0,
            inode: 0,
            kind: KIND_DIR,
            category: 0,
            safety: 0,
            group: 0,
            part: 0,
            flags: 0,
        };
        IndexBuilder {
            nodes: vec![root],
            names,
            last_child: vec![NONE],
            root_path: root_path.as_os_str().as_bytes().to_vec(),
            root_dev: 0,
        }
    }

    /// Record the device (`st_dev`) of the scan root; see [`Index::root_dev`].
    pub fn set_root_dev(&mut self, dev: i32) {
        self.root_dev = dev;
    }

    /// The root node, always present.
    pub fn root(&self) -> NodeId {
        NodeId(0)
    }

    /// Append `e` as the last child of `parent` and return its id. `flags`
    /// are [`flags`] bits; [`flags::CLONE`] is added for a file whose private
    /// size is below its allocated size.
    ///
    /// `parent` must be an id returned by this builder (an unknown id panics
    /// like slice indexing). The index holds at most `u32::MAX - 1` nodes;
    /// beyond that `add` stores nothing and returns `parent`.
    pub fn add(&mut self, parent: NodeId, e: &RawEntry, flags: u16) -> NodeId {
        let parent_ix = parent.index();
        let len = self.nodes.len();
        if len >= (NONE - 1) as usize {
            return parent;
        }
        let id = len as u32;
        let mut flags = flags;
        if e.kind == ObjType::File {
            if let Some(p) = e.private_size {
                if p < e.allocated {
                    flags |= self::flags::CLONE;
                }
            }
        }
        let is_dir = e.kind == ObjType::Dir;
        let name = self.names.push(&e.name);
        self.nodes.push(Node {
            parent: parent.0,
            first_child: NONE,
            next_sibling: NONE,
            name,
            allocated: e.allocated,
            logical: e.logical,
            private: if is_dir {
                0
            } else {
                e.private_size.unwrap_or(e.allocated)
            },
            mtime: e.mtime,
            inode: e.inode,
            kind: kind_byte(e.kind),
            category: 0,
            safety: 0,
            group: 0,
            part: 0,
            flags,
        });
        self.last_child.push(NONE);
        let tail = self.last_child[parent_ix];
        if tail == NONE {
            self.nodes[parent_ix].first_child = id;
        } else {
            self.nodes[tail as usize].next_sibling = id;
        }
        self.last_child[parent_ix] = id;
        NodeId(id)
    }

    /// OR `bits` ([`flags`]) into the flags of a node already added. `id`
    /// must come from this builder, like `parent` in [`IndexBuilder::add`].
    /// Bits set before [`IndexBuilder::finish`] take part in the rollup (a
    /// [`flags::HARDLINK_DUP`] node then contributes nothing).
    pub fn add_flags(&mut self, id: NodeId, bits: u16) {
        self.nodes[id.index()].flags |= bits;
    }

    /// Roll folder totals up and return the finished index.
    ///
    /// A folder's `allocated`, `logical` and `private` become the sums over
    /// its children; [`flags::HARDLINK_DUP`] children contribute nothing.
    pub fn finish(mut self) -> Index {
        for n in &mut self.nodes {
            if n.kind == KIND_DIR {
                n.allocated = 0;
                n.logical = 0;
                n.private = 0;
            }
        }
        // A child always has a higher id than its parent, so walking ids
        // downwards finishes every folder before it is added to its parent.
        for i in (1..self.nodes.len()).rev() {
            let (parent, a, l, p, dup) = {
                let n = &self.nodes[i];
                (
                    n.parent as usize,
                    n.allocated,
                    n.logical,
                    n.private,
                    n.flags & flags::HARDLINK_DUP != 0,
                )
            };
            if dup {
                continue;
            }
            let pn = &mut self.nodes[parent];
            pn.allocated = pn.allocated.saturating_add(a);
            pn.logical = pn.logical.saturating_add(l);
            pn.private = pn.private.saturating_add(p);
        }
        Index {
            nodes: self.nodes,
            names: self.names,
            root_path: self.root_path,
            root_dev: self.root_dev,
        }
    }
}

/// The finished, queryable tree.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Index {
    nodes: Vec<Node>,
    names: NameArena,
    /// Raw bytes of the scan root (not necessarily UTF-8).
    root_path: Vec<u8>,
    /// `st_dev` of the scan root, 0 when not recorded.
    root_dev: i32,
}

impl Index {
    pub fn root(&self) -> NodeId {
        NodeId(0)
    }

    /// The device (`st_dev`) the scan root was on, as
    /// [`IndexBuilder::set_root_dev`] recorded it; 0 when nothing did.
    pub fn root_dev(&self) -> i32 {
        self.root_dev
    }

    /// Check the structural invariants every index built by
    /// [`IndexBuilder`] has, for an index that came from untrusted bytes
    /// (a snapshot). On success, walking parents, children and siblings
    /// terminates and name lookups stay in range.
    ///
    /// The builder numbers nodes in add order, so a parent has a lower id
    /// than its children and a child or sibling link always points forward.
    /// Requiring that rules out cycles. The error text names the first
    /// offending node.
    pub(crate) fn validate(&self) -> std::result::Result<(), String> {
        let n = self.nodes.len();
        if n == 0 {
            return Err("index has no root node".into());
        }
        if n >= NONE as usize {
            return Err(format!("index has too many nodes ({n})"));
        }
        self.names.validate().map_err(str::to_owned)?;
        if self.names.is_empty() {
            return Err("name table is empty".into());
        }
        let names = self.names.len();
        for (i, node) in self.nodes.iter().enumerate() {
            let id = i as u32;
            if i == 0 {
                if node.parent != NONE {
                    return Err("root node has a parent".into());
                }
            } else if node.parent >= id {
                return Err(format!(
                    "node {i}: parent {} is not before the node",
                    node.parent
                ));
            }
            if node.first_child != NONE {
                let c = node.first_child;
                if c <= id || c as usize >= n {
                    return Err(format!("node {i}: first_child {c} is out of range"));
                }
                if self.nodes[c as usize].parent != id {
                    return Err(format!("node {i}: first_child {c} has another parent"));
                }
            }
            if node.next_sibling != NONE {
                let s = node.next_sibling;
                if s <= id || s as usize >= n {
                    return Err(format!("node {i}: next_sibling {s} is out of range"));
                }
                if self.nodes[s as usize].parent != node.parent {
                    return Err(format!("node {i}: next_sibling {s} has another parent"));
                }
            }
            if node.name as usize >= names {
                return Err(format!("node {i}: name handle {} is invalid", node.name));
            }
        }
        Ok(())
    }

    /// Number of nodes, including the root.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// The scan root path.
    pub fn root_path(&self) -> PathBuf {
        PathBuf::from(OsStr::from_bytes(&self.root_path))
    }

    /// The node for `id`. `id` must come from this index: an out-of-range id
    /// panics like slice indexing. Panics on a foreign id; code reachable
    /// from the FFI uses the `try_` variants.
    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id.index()]
    }

    /// The node for `id`, or `None` when `id` is out of range.
    pub fn try_node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(id.index())
    }

    /// Whether `id` names a node of this index: in range. (Nodes removed
    /// later in the index's life are not live either.)
    pub fn is_live(&self, id: NodeId) -> bool {
        self.try_node(id).is_some()
    }

    /// Mutable access, for later passes that fill `category`, `safety`,
    /// `group`, `part` and flag bits. Same validity rule as [`Index::node`].
    pub fn node_mut(&mut self, id: NodeId) -> &mut Node {
        &mut self.nodes[id.index()]
    }

    /// Every node id, in creation order (parents before children).
    pub fn ids(&self) -> impl Iterator<Item = NodeId> {
        (0..self.nodes.len() as u32).map(NodeId)
    }

    /// The raw name bytes of `id`. For the root: the last component of the
    /// scan root, or `/`. Same validity rule as [`Index::node`]. Panics on a
    /// foreign id; code reachable from the FFI uses the `try_` variants.
    pub fn name(&self, id: NodeId) -> &[u8] {
        self.names.get(self.node(id).name)
    }

    /// [`Index::name`], or `None` when `id` is out of range.
    pub fn try_name(&self, id: NodeId) -> Option<&[u8]> {
        self.try_node(id).map(|n| self.names.get(n.name))
    }

    /// The real path of `id` (root path joined with the names down to it).
    /// Panics on a foreign id; code reachable from the FFI uses the `try_`
    /// variants.
    pub fn path(&self, id: NodeId) -> PathBuf {
        let mut parts = Vec::new();
        let mut cur = id;
        while self.node(cur).parent != NONE {
            parts.push(self.name(cur));
            cur = NodeId(self.node(cur).parent);
        }
        let mut path = self.root_path();
        for part in parts.into_iter().rev() {
            path.push(OsStr::from_bytes(part));
        }
        path
    }

    /// [`Index::path`], or `None` when `id` is out of range.
    pub fn try_path(&self, id: NodeId) -> Option<PathBuf> {
        self.is_live(id).then(|| self.path(id))
    }

    /// The path as Finder shows it: a leading `/System/Volumes/Data` is
    /// removed (the Data volume root becomes `/`). Non-UTF-8 bytes are
    /// replaced, so this is for display only. Panics on a foreign id; code
    /// reachable from the FFI uses the `try_` variants.
    pub fn display_path(&self, id: NodeId) -> String {
        let path = self.path(id);
        let bytes = path.as_os_str().as_bytes();
        let prefix = DATA_VOLUME.as_bytes();
        let shown: &[u8] = match bytes.strip_prefix(prefix) {
            Some([]) => b"/",
            Some(rest) if rest[0] == b'/' => rest,
            _ => bytes,
        };
        String::from_utf8_lossy(shown).into_owned()
    }

    /// [`Index::display_path`], or `None` when `id` is out of range.
    pub fn try_display_path(&self, id: NodeId) -> Option<String> {
        self.is_live(id).then(|| self.display_path(id))
    }

    /// The children of `id` in insertion order.
    pub fn children(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let first = self.node(id).first_child;
        std::iter::successors((first != NONE).then_some(NodeId(first)), move |&c| {
            let next = self.node(c).next_sibling;
            (next != NONE).then_some(NodeId(next))
        })
    }

    /// Up to `limit` children of `id`, ordered by `key` (see [`SortKey`]).
    /// Pass `usize::MAX` for all of them.
    pub fn children_sorted(&self, id: NodeId, key: SortKey, limit: usize) -> Vec<NodeId> {
        let mut ids: Vec<NodeId> = self.children(id).collect();
        let cmp = |a: &NodeId, b: &NodeId| {
            let (na, nb) = (self.node(*a), self.node(*b));
            let by_name = || self.name(*a).cmp(self.name(*b));
            match key {
                SortKey::Size => nb.allocated.cmp(&na.allocated).then_with(by_name),
                SortKey::Name => by_name(),
                SortKey::Modified => nb.mtime.cmp(&na.mtime).then_with(by_name),
            }
        };
        if limit < ids.len() {
            if limit == 0 {
                return Vec::new();
            }
            ids.select_nth_unstable_by(limit - 1, cmp);
            ids.truncate(limit);
        }
        ids.sort_by(cmp);
        ids
    }

    /// The `n` largest files by allocated bytes, largest first. Directories,
    /// symlinks and [`flags::HARDLINK_DUP`] nodes are left out.
    pub fn largest_files(&self, n: usize) -> Vec<NodeId> {
        let mut ids: Vec<NodeId> = self
            .ids()
            .filter(|&i| {
                let node = self.node(i);
                node.is_file() && node.flags & flags::HARDLINK_DUP == 0
            })
            .collect();
        let key = |i: &NodeId| (Reverse(self.node(*i).allocated), *i);
        if n < ids.len() {
            if n == 0 {
                return Vec::new();
            }
            ids.select_nth_unstable_by_key(n - 1, key);
            ids.truncate(n);
        }
        ids.sort_by_key(key);
        ids
    }

    /// Look `path` up by walking components from the root. Accepts an
    /// absolute path under the scan root, or, when the root is the Data
    /// volume, the display path without `/System/Volumes/Data`.
    pub fn find(&self, path: &Path) -> Option<NodeId> {
        let root = self.root_path();
        let rel = match path.strip_prefix(&root) {
            Ok(rel) => rel.to_path_buf(),
            Err(_) if root.starts_with(DATA_VOLUME) && path.is_absolute() => {
                let mut full = PathBuf::from(DATA_VOLUME);
                full.extend(path.components().skip(1));
                full.strip_prefix(&root).ok()?.to_path_buf()
            }
            Err(_) => return None,
        };
        let mut cur = self.root();
        for comp in rel.components() {
            match comp {
                Component::CurDir => {}
                Component::Normal(name) => {
                    cur = self
                        .children(cur)
                        .find(|&c| self.name(c) == name.as_bytes())?;
                }
                _ => return None,
            }
        }
        Some(cur)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::attrs::{ObjType, RawEntry};
    use std::path::{Path, PathBuf};

    fn entry(name: &[u8], kind: ObjType, allocated: u64) -> RawEntry {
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
            mtime: 0,
            flags: 0,
            mount_point: false,
        }
    }

    fn file(name: &[u8], allocated: u64) -> RawEntry {
        entry(name, ObjType::File, allocated)
    }

    fn dir(name: &[u8]) -> RawEntry {
        entry(name, ObjType::Dir, 0)
    }

    /// `/root` with a folder `d` holding `f`, and `g` beside it.
    fn small_index() -> Index {
        let mut b = IndexBuilder::new(Path::new("/root"));
        let root = b.root();
        let d = b.add(root, &dir(b"d"), 0);
        b.add(d, &file(b"f", 10), 0);
        b.add(root, &file(b"g", 5), 0);
        b.finish()
    }

    #[test]
    fn try_accessors_are_none_out_of_range() {
        let ix = small_index();
        let bad = NodeId(ix.len() as u32);
        assert!(
            ix.try_node(bad).is_none()
                && ix.try_name(bad).is_none()
                && ix.try_path(bad).is_none()
                && ix.try_display_path(bad).is_none()
                && !ix.is_live(bad)
        );
        assert!(!ix.is_live(NodeId(u32::MAX)));
        assert_eq!(ix.try_path(ix.root()), Some(ix.root_path()));
        for id in ix.ids() {
            assert!(ix.is_live(id));
            assert_eq!(ix.try_name(id), Some(ix.name(id)));
            assert_eq!(ix.try_path(id), Some(ix.path(id)));
            assert_eq!(ix.try_display_path(id), Some(ix.display_path(id)));
            assert_eq!(ix.try_node(id).map(|n| n.name), Some(ix.node(id).name));
        }
    }

    #[test]
    fn node_fits_in_80_bytes() {
        assert!(std::mem::size_of::<Node>() <= 80);
        assert_eq!(std::mem::size_of::<Node>(), 64);
    }

    #[test]
    fn rollup_sums_children() {
        let mut b = IndexBuilder::new(Path::new("/root"));
        let root = b.root();
        let _a = b.add(root, &file(b"a", 10), 0);
        let bd = b.add(root, &dir(b"b"), 0);
        let _c = b.add(bd, &file(b"c", 5), 0);
        let _d = b.add(bd, &file(b"d", 7), 0);
        let idx = b.finish();
        assert_eq!(idx.node(bd).allocated, 12);
        assert_eq!(idx.node(bd).logical, 12);
        assert_eq!(idx.node(bd).private, 12);
        assert_eq!(idx.node(idx.root()).allocated, 22);
        assert_eq!(idx.len(), 5);
    }

    #[test]
    fn clone_flag_and_private_size_from_entry() {
        let mut b = IndexBuilder::new(Path::new("/root"));
        let root = b.root();
        let mut shared = file(b"shared", 100);
        shared.private_size = Some(40);
        let mut unshared = file(b"unshared", 100);
        unshared.private_size = Some(100);
        let plain = file(b"plain", 100);
        let s = b.add(root, &shared, 0);
        let u = b.add(root, &unshared, 0);
        let p = b.add(root, &plain, 0);
        let idx = b.finish();
        assert_eq!(idx.node(s).flags & flags::CLONE, flags::CLONE);
        assert_eq!(idx.node(s).private, 40);
        assert_eq!(idx.node(u).flags & flags::CLONE, 0);
        assert_eq!(idx.node(u).private, 100);
        assert_eq!(idx.node(p).private, 100);
        assert_eq!(idx.node(idx.root()).private, 240);
        assert_eq!(idx.node(idx.root()).allocated, 300);
    }

    #[test]
    fn children_sorted_by_size_desc_then_name() {
        let mut b = IndexBuilder::new(Path::new("/root"));
        let root = b.root();
        b.add(root, &file(b"zeta", 5), 0);
        b.add(root, &file(b"alpha", 5), 0);
        b.add(root, &file(b"big", 100), 0);
        b.add(root, &file(b"small", 1), 0);
        let idx = b.finish();
        let names = |ids: Vec<NodeId>| -> Vec<Vec<u8>> {
            ids.into_iter().map(|i| idx.name(i).to_vec()).collect()
        };
        let sorted = names(idx.children_sorted(idx.root(), SortKey::Size, usize::MAX));
        assert_eq!(
            sorted,
            vec![
                b"big".to_vec(),
                b"alpha".to_vec(),
                b"zeta".to_vec(),
                b"small".to_vec()
            ]
        );
        let limited = names(idx.children_sorted(idx.root(), SortKey::Size, 2));
        assert_eq!(limited, vec![b"big".to_vec(), b"alpha".to_vec()]);
        let by_name = names(idx.children_sorted(idx.root(), SortKey::Name, usize::MAX));
        assert_eq!(
            by_name,
            vec![
                b"alpha".to_vec(),
                b"big".to_vec(),
                b"small".to_vec(),
                b"zeta".to_vec()
            ]
        );
    }

    #[test]
    fn largest_files_excludes_dirs_and_hardlink_dups() {
        let mut b = IndexBuilder::new(Path::new("/root"));
        let root = b.root();
        let d = b.add(root, &dir(b"d"), 0);
        b.add(d, &file(b"f1", 30), 0);
        b.add(root, &file(b"f2", 20), 0);
        b.add(root, &file(b"dup", 999), flags::HARDLINK_DUP);
        b.add(root, &file(b"f3", 10), 0);
        let idx = b.finish();
        let top = idx.largest_files(10);
        let names: Vec<&[u8]> = top.iter().map(|&i| idx.name(i)).collect();
        assert_eq!(names, vec![&b"f1"[..], b"f2", b"f3"]);
        assert_eq!(idx.largest_files(1).len(), 1);
        // The duplicate contributes nothing to its parent's totals.
        assert_eq!(idx.node(idx.root()).allocated, 60);
    }

    #[test]
    fn names_round_trip_exactly() {
        let long = vec![b'x'; 255];
        let names: Vec<Vec<u8>> = vec![
            "émoji 🚀".as_bytes().to_vec(),
            b"a\nb".to_vec(),
            long,
            "e\u{301}".as_bytes().to_vec(),
            vec![0xff, 0xfe, b'z'],
        ];
        let mut b = IndexBuilder::new(Path::new("/root"));
        let root = b.root();
        let ids: Vec<NodeId> = names.iter().map(|n| b.add(root, &file(n, 1), 0)).collect();
        let idx = b.finish();
        for (id, n) in ids.iter().zip(&names) {
            assert_eq!(idx.name(*id), n.as_slice());
            let p: PathBuf = idx.path(*id);
            use std::os::unix::ffi::OsStrExt;
            let mut expect = b"/root/".to_vec();
            expect.extend_from_slice(n);
            assert_eq!(p.as_os_str().as_bytes(), expect.as_slice());
            assert_eq!(idx.find(&p), Some(*id));
        }
    }

    #[test]
    fn display_path_strips_data_volume_prefix() {
        let mut b = IndexBuilder::new(Path::new("/System/Volumes/Data"));
        let root = b.root();
        let users = b.add(root, &dir(b"Users"), 0);
        let me = b.add(users, &dir(b"me"), 0);
        let idx = b.finish();
        assert_eq!(idx.display_path(me), "/Users/me");
        assert_eq!(idx.display_path(idx.root()), "/");
        // find accepts the display path when the root is the Data volume.
        assert_eq!(idx.find(Path::new("/Users/me")), Some(me));
        assert_eq!(
            idx.find(Path::new("/System/Volumes/Data/Users")),
            Some(users)
        );
        assert_eq!(idx.find(Path::new("/Users/nobody")), None);

        // A prefix that merely shares leading characters is not stripped.
        let mut b = IndexBuilder::new(Path::new("/System/Volumes/DataX"));
        let root = b.root();
        b.add(root, &dir(b"a"), 0);
        let idx = b.finish();
        assert_eq!(idx.display_path(idx.root()), "/System/Volumes/DataX");
    }
}
