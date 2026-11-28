//! Flat in-memory tree of the scanned volume.
//!
//! Every entry is a fixed-size [`Node`] in one `Vec`; parent, first child and
//! next sibling are `u32` indices into it, so the whole tree is a single
//! allocation (plus the [`names::NameArena`]) and serialises cheaply. The
//! scanner fills an [`IndexBuilder`], [`IndexBuilder::finish`] rolls folder
//! totals up, and the resulting [`Index`] changes only through the
//! classification fields ([`Index::node_mut`]) and two tree edits:
//! [`Index::detach`] (a trashed item) and [`Index::replace_children`] (a
//! rescanned folder). Neither moves a node: removed nodes stay in the arena,
//! flagged [`flags::REMOVED`], so every [`NodeId`] handed out stays valid.
//!
//! "Size" everywhere means allocated bytes.

pub mod derived;
pub mod fsevents;
pub mod names;
pub mod snapshot;
mod sync;

pub use sync::SyncOutcome;

use crate::scan::attrs::{ObjType, RawEntry};
use crate::{GrainError, Result};
use names::NameArena;
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::BTreeMap;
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
    /// Taken out of the tree by [`super::Index::detach`] or
    /// [`super::Index::replace_children`], together with its subtree: no
    /// longer linked from its parent or counted in any total, but kept in the
    /// arena so ids stay valid. Not [`super::Index::is_live`].
    pub const REMOVED: u16 = 256;
}

/// Sentinel for "no node" in the `u32` link fields.
pub(crate) const NONE: u32 = u32::MAX;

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

/// What a top-level `.app` bundle's `Contents/Info.plist` says, read once at
/// scan time ([`crate::scan`]): `CFBundleIdentifier`, `CFBundleName` and
/// `CFBundleDisplayName`, each empty when missing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleInfo {
    pub id: String,
    pub name: String,
    pub display_name: String,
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
    /// its children; [`flags::HARDLINK_DUP`] children contribute nothing, and
    /// [`flags::HARDLINKED`] files nothing to `private`: trashing one link
    /// frees nothing while another remains.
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
                    if n.has(flags::HARDLINKED) {
                        0
                    } else {
                        n.private
                    },
                    n.has(flags::HARDLINK_DUP),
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
            bundles: BTreeMap::new(),
            builtin: Vec::new(),
        }
    }
}

/// An [`Index`] encoded as its own `Serialize` encodes it, but with every
/// node's built-in category and group ([`Index::builtin_category`]) in place
/// of the shown ones: what a snapshot stores. Same fields, same order, so the
/// bytes decode as an [`Index`].
///
/// With a `remap` (from [`Index::live_remap`]) only the live nodes are
/// written, renumbered and relinked in arena order: what [`Index::compacted`]
/// would hold, without building it.
pub(crate) struct BuiltinView<'a>(pub(crate) &'a Index, pub(crate) Option<&'a [u32]>);

struct BuiltinNodes<'a>(&'a Index, Option<&'a [u32]>);

impl Serialize for BuiltinNodes<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let index = self.0;
        let live = self.1.map_or(index.nodes.len(), |r| {
            r.iter().filter(|&&m| m != NONE).count()
        });
        let mut seq = s.serialize_seq(Some(live))?;
        for (i, n) in index.nodes.iter().enumerate() {
            let mut node = match self.1 {
                Some(remap) => {
                    if remap[i] == NONE {
                        continue;
                    }
                    index.compact_node(i, remap)
                }
                None => n.clone(),
            };
            if let Some(&(category, group)) = index.builtin.get(i) {
                node.category = category;
                node.group = group;
            }
            seq.serialize_element(&node)?;
        }
        seq.end()
    }
}

impl Serialize for BuiltinView<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let index = self.0;
        // The fields `#[derive(Serialize)]` writes for `Index`, in order
        // (`bundles` and `builtin` are skipped there too).
        let mut st = s.serialize_struct("Index", 4)?;
        st.serialize_field("nodes", &BuiltinNodes(index, self.1))?;
        st.serialize_field("names", &index.names)?;
        st.serialize_field("root_path", &index.root_path)?;
        st.serialize_field("root_dev", &index.root_dev)?;
        st.end()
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
    /// What the scan read from the Info.plist of each top-level `.app`
    /// bundle, by node id. Not part of the index's own encoding: a snapshot
    /// stores it beside the index (`snapshot`, format 3), so an older
    /// snapshot still decodes, with none.
    #[serde(skip)]
    bundles: BTreeMap<u32, BundleInfo>,
    /// The built-in `(category, group)` of every node while a user-rules
    /// overlay is applied ([`crate::classify::user_rules::apply_overlay`]):
    /// `Node.category` / `Node.group` then hold what is *shown*, and every
    /// decision reads these through [`Index::builtin_category`] /
    /// [`Index::builtin_group`]. Empty when no overlay was ever applied. May
    /// be shorter than the arena (nodes appended since): those nodes' own
    /// values are built-in. Never saved: a snapshot stores the built-in
    /// values ([`snapshot`]).
    #[serde(skip)]
    builtin: Vec<(u8, u8)>,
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

    /// Take the scan root's device number from the disk now, when the root
    /// is still the folder the scan saw (same inode, a folder). macOS
    /// numbers devices at mount time, so after a restart a saved index's
    /// [`Index::root_dev`] can name no device at all, and every recheck
    /// would refuse every item as changed. Another volume mounted at the
    /// root, a replaced root or an unreadable one keeps the stored number,
    /// so rechecks still refuse. Called by [`snapshot::load_with_meta`].
    pub(crate) fn refresh_root_dev(&mut self) {
        use std::os::unix::fs::MetadataExt;
        let Ok(m) = std::fs::symlink_metadata(self.root_path()) else {
            return;
        };
        if m.is_dir() && m.ino() == self.node(self.root()).inode {
            self.root_dev = m.dev() as i32;
        }
    }

    /// Overwrite [`Index::root_dev`], so tests can fake another device.
    #[cfg(test)]
    pub(crate) fn set_root_dev(&mut self, dev: i32) {
        self.root_dev = dev;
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

    /// Heap bytes held: the node arena, the names, the root path and the
    /// bundle infos (roughly).
    pub fn heap_bytes(&self) -> usize {
        let bundles: usize = self
            .bundles
            .values()
            .map(|b| 64 + b.id.capacity() + b.name.capacity() + b.display_name.capacity())
            .sum();
        self.nodes.capacity() * std::mem::size_of::<Node>()
            + self.builtin.capacity() * 2
            + self.names.heap_bytes()
            + self.root_path.capacity()
            + bundles
    }

    /// What the Info.plist of the bundle `id` says, if the scan read it.
    pub fn bundle(&self, id: NodeId) -> Option<&BundleInfo> {
        self.bundles.get(&id.0)
    }

    /// Record what the Info.plist of the bundle `id` says. Ignored for an id
    /// out of range.
    pub fn set_bundle(&mut self, id: NodeId, info: BundleInfo) {
        if id.index() < self.nodes.len() {
            self.bundles.insert(id.0, info);
        }
    }

    /// Every bundle info, by node id, ascending.
    pub fn bundles(&self) -> impl Iterator<Item = (NodeId, &BundleInfo)> {
        self.bundles.iter().map(|(&id, b)| (NodeId(id), b))
    }

    /// Copy `fresh`'s bundle infos in, each id rewritten by `map`.
    fn take_bundles(&mut self, fresh: &Index, map: impl Fn(u32) -> u32) {
        for (&id, info) in &fresh.bundles {
            self.bundles.insert(map(id), info.clone());
        }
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

    /// Whether `id` names a node of this index that is still in the tree: in
    /// range and not [`flags::REMOVED`].
    pub fn is_live(&self, id: NodeId) -> bool {
        self.try_node(id).is_some_and(|n| !n.has(flags::REMOVED))
    }

    /// Mutable access, for later passes that fill `category`, `safety`,
    /// `group`, `part` and flag bits. Same validity rule as [`Index::node`].
    pub fn node_mut(&mut self, id: NodeId) -> &mut Node {
        &mut self.nodes[id.index()]
    }

    /// The built-in category of `id` (a [`crate::classify::Category`]
    /// discriminant), whatever user rules show: what every decision (safety,
    /// junk, suggestions, System Data) reads. The node's own
    /// `Node.category` when no overlay is applied.
    pub fn builtin_category(&self, id: NodeId) -> u8 {
        match self.builtin.get(id.index()) {
            Some(&(c, _)) => c,
            None => self.node(id).category,
        }
    }

    /// The built-in group id of `id`, like [`Index::builtin_category`].
    pub fn builtin_group(&self, id: NodeId) -> u8 {
        match self.builtin.get(id.index()) {
            Some(&(_, g)) => g,
            None => self.node(id).group,
        }
    }

    /// Whether a user-rules overlay is applied (the side array exists).
    pub fn has_overlay(&self) -> bool {
        !self.builtin.is_empty()
    }

    /// Write the built-in classification of `id`: `Node.category`,
    /// `Node.group` and `Node.part`, and the side array when it holds `id`,
    /// so a later overlay restores the new values. For
    /// [`crate::classify::apply`]; the overlay must be applied again after.
    pub(crate) fn set_builtin(&mut self, id: NodeId, category: u8, group: u8, part: u8) {
        let node = &mut self.nodes[id.index()];
        node.category = category;
        node.group = group;
        node.part = part;
        if let Some(slot) = self.builtin.get_mut(id.index()) {
            *slot = (category, group);
        }
    }

    /// Start an overlay: make the side array cover every node (created from
    /// the nodes' values on first use, appended nodes taken as they are),
    /// then put every node back to its built-in category and group.
    pub(crate) fn restore_builtin(&mut self) {
        let have = self.builtin.len();
        if have < self.nodes.len() {
            self.builtin.reserve(self.nodes.len() - have);
            for n in &self.nodes[have..] {
                self.builtin.push((n.category, n.group));
            }
        }
        for (n, &(c, g)) in self.nodes.iter_mut().zip(&self.builtin) {
            n.category = c;
            n.group = g;
        }
    }

    /// Set what `id` is *shown* as (`Node.category` / `Node.group`), leaving
    /// its built-in values in the side array. Only after
    /// [`Index::restore_builtin`].
    pub(crate) fn set_shown(&mut self, id: NodeId, category: u8, group: u8) {
        let node = &mut self.nodes[id.index()];
        node.category = category;
        node.group = group;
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

    /// [`Index::path`], or `None` when `id` is not [`Index::is_live`].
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

    /// [`Index::display_path`], or `None` when `id` is not
    /// [`Index::is_live`].
    pub fn try_display_path(&self, id: NodeId) -> Option<String> {
        self.is_live(id).then(|| self.display_path(id))
    }

    /// The children of `id` in insertion order. [`flags::REMOVED`] nodes are
    /// left out, so a removed folder has none.
    pub fn children(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        self.links(id)
            .filter(move |&c| !self.node(c).has(flags::REMOVED))
    }

    /// Every node on `id`'s child list, removed or not.
    fn links(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let first = self.node(id).first_child;
        std::iter::successors((first != NONE).then_some(NodeId(first)), move |&c| {
            let next = self.node(c).next_sibling;
            (next != NONE).then_some(NodeId(next))
        })
    }

    /// The ids from the root down to `id`, both included. Same validity rule
    /// as [`Index::node`].
    pub(crate) fn lineage(&self, id: NodeId) -> Vec<NodeId> {
        let mut ids = vec![id];
        let mut cur = self.node(id).parent;
        // A valid index has no cycles; the bound keeps a corrupt one finite.
        while cur != NONE && ids.len() <= self.nodes.len() {
            ids.push(NodeId(cur));
            cur = self.node(NodeId(cur)).parent;
        }
        ids.reverse();
        ids
    }

    /// Add `(allocated, logical, private)` to every proper ancestor of `id`,
    /// or subtract it when `add` is false.
    fn adjust_ancestors(&mut self, id: NodeId, (a, l, p): (u64, u64, u64), add: bool) {
        let mut cur = self.node(id).parent;
        let mut steps = 0;
        while cur != NONE && steps < self.nodes.len() {
            let n = &mut self.nodes[cur as usize];
            if add {
                n.allocated = n.allocated.saturating_add(a);
                n.logical = n.logical.saturating_add(l);
                n.private = n.private.saturating_add(p);
            } else {
                n.allocated = n.allocated.saturating_sub(a);
                n.logical = n.logical.saturating_sub(l);
                n.private = n.private.saturating_sub(p);
            }
            cur = n.parent;
            steps += 1;
        }
    }

    /// Flag `id` and everything below it [`flags::REMOVED`]. An explicit
    /// stack, so depth costs no call frames.
    fn mark_removed(&mut self, id: NodeId) {
        let mut stack = vec![id];
        let drop_bundles = !self.bundles.is_empty();
        while let Some(cur) = stack.pop() {
            self.nodes[cur.index()].flags |= flags::REMOVED;
            // A removed bundle's info is never read again (final review 2,
            // M5): don't keep it, or save it in the snapshot.
            if drop_bundles {
                self.bundles.remove(&cur.0);
            }
            stack.extend(self.links(cur));
        }
    }

    /// Take `id` and its subtree out of the tree, as after moving it to the
    /// Trash: unlink it from its parent's child list, subtract its
    /// `allocated`, `logical` and `private` from every ancestor and flag it
    /// and everything below it [`flags::REMOVED`]. Ids stay valid; the names
    /// stay readable ([`Index::try_name`]).
    ///
    /// Returns the allocated bytes taken off the root: 0 for a
    /// [`flags::HARDLINK_DUP`], which was never counted.
    ///
    /// Errors: [`GrainError::Protected`] for the root,
    /// [`GrainError::NotFound`] for an id that is not [`Index::is_live`]
    /// (out of range: with an empty path).
    pub fn detach(&mut self, id: NodeId) -> Result<u64> {
        if id == self.root() {
            return Err(GrainError::Protected(self.root_path()));
        }
        if !self.is_live(id) {
            let path = self.try_node(id).map(|_| self.path(id)).unwrap_or_default();
            return Err(GrainError::NotFound(path));
        }
        let node = self.node(id);
        let (parent, next) = (node.parent, node.next_sibling);
        let sizes = if node.has(flags::HARDLINK_DUP) {
            (0, 0, 0)
        } else if node.has(flags::HARDLINKED) {
            // Never in the folders' private sizes (see `finish`).
            (node.allocated, node.logical, 0)
        } else {
            (node.allocated, node.logical, node.private)
        };
        let prev = self.links(NodeId(parent)).take_while(|&c| c != id).last();
        match prev {
            Some(p) => self.nodes[p.index()].next_sibling = next,
            None => self.nodes[parent as usize].first_child = next,
        }
        self.nodes[id.index()].next_sibling = NONE;
        self.adjust_ancestors(id, sizes, false);
        self.mark_removed(id);
        Ok(sizes.0)
    }

    /// [`Index::detach`] for many nodes at once: each parent's child list is
    /// rewritten once, so trashing k siblings costs O(k) plus the parent's
    /// list, not O(k²). Ids that are not live (out of range, removed, or
    /// below another id of the batch) and the root are skipped. Returns the
    /// ids detached, in ascending order, and the allocated bytes taken off
    /// the root.
    pub fn detach_all(&mut self, ids: &[NodeId]) -> (Vec<NodeId>, u64) {
        let mut ids: Vec<NodeId> = ids.to_vec();
        // Ancestors first (a parent's id is below its children's): a node
        // below one detached earlier is no longer live and is skipped.
        ids.sort_unstable();
        ids.dedup();
        let mut done = Vec::new();
        let mut freed = 0u64;
        let mut parents = Vec::new();
        for id in ids {
            if id == self.root() || !self.is_live(id) {
                continue;
            }
            let node = self.node(id);
            let sizes = if node.has(flags::HARDLINK_DUP) {
                (0, 0, 0)
            } else if node.has(flags::HARDLINKED) {
                (node.allocated, node.logical, 0)
            } else {
                (node.allocated, node.logical, node.private)
            };
            parents.push(NodeId(node.parent));
            self.adjust_ancestors(id, sizes, false);
            self.mark_removed(id);
            freed = freed.saturating_add(sizes.0);
            done.push(id);
        }
        parents.sort_unstable();
        parents.dedup();
        for parent in parents {
            // Relink the parent's remaining children, in their order.
            let kept: Vec<NodeId> = self
                .links(parent)
                .filter(|&c| !self.node(c).has(flags::REMOVED))
                .collect();
            let mut next = NONE;
            for &c in kept.iter().rev() {
                self.nodes[c.index()].next_sibling = next;
                next = c.0;
            }
            self.nodes[parent.index()].first_child = next;
        }
        for &id in &done {
            self.nodes[id.index()].next_sibling = NONE;
        }
        (done, freed)
    }

    /// Replace the children of the folder `parent` with those of `fresh`, a
    /// scan rooted at `parent`'s own path (a rescanned folder).
    ///
    /// The current children are flagged [`flags::REMOVED`] with their
    /// subtrees (as [`Index::detach`] does). `fresh`'s root maps onto
    /// `parent`, which keeps only its id, its name and its place in the tree
    /// ([`flags::IN_PACKAGE`], which a scan rooted at the folder can't see)
    /// and takes everything the scan found about the folder itself from
    /// `fresh`'s root: inode, mtime, type, flags and totals. So a folder that
    /// was deleted and made again at the same path passes
    /// [`crate::safety::recheck`] after the refresh. `fresh`'s other nodes
    /// are appended after the arena's end with ids rebased, names re-pushed
    /// and links rewritten. So every existing [`NodeId`] stays valid. When
    /// `parent` is a package or inside one, every appended node gets
    /// [`flags::IN_PACKAGE`], as a full scan would have given it. `parent`'s
    /// ancestors are fixed up by the difference. [`Index::root_dev`] is
    /// kept. Classification is copied as `fresh` has it: run
    /// [`crate::classify::apply_subtree`] and [`crate::safety::apply_subtree`]
    /// on `parent` next.
    ///
    /// [`flags::HARDLINK_DUP`] in `fresh` was decided within that scan: a
    /// file hard-linked from inside and outside the folder can be counted
    /// twice until the next full scan.
    ///
    /// Errors, with nothing changed: [`GrainError::Changed`] when
    /// `fresh.root_path()` is not `parent`'s path (or `parent` is not live,
    /// or not a folder), or `fresh.root_dev()` is not [`Index::root_dev`]
    /// (another volume is mounted there now); [`GrainError::IndexFull`] when
    /// the index would exceed its node limit.
    pub fn replace_children(&mut self, parent: NodeId, fresh: Index) -> Result<()> {
        let fresh_root = fresh.root_path();
        if self.try_path(parent).as_deref() != Some(fresh_root.as_path())
            || !self.node(parent).is_dir()
            || fresh.nodes.is_empty()
            || fresh.root_dev() != self.root_dev()
        {
            return Err(GrainError::Changed(fresh_root));
        }
        let base = self.nodes.len();
        let added = fresh.nodes.len().saturating_sub(1);
        if base.saturating_add(added) >= (NONE - 1) as usize {
            return Err(GrainError::IndexFull(fresh_root));
        }

        let old: Vec<NodeId> = self.children(parent).collect();
        for c in old {
            self.mark_removed(c);
        }
        let p = self.node(parent);
        let old_sizes = (p.allocated, p.logical, p.private);
        let fr = &fresh.nodes[0];
        let new_sizes = (fr.allocated, fr.logical, fr.private);
        // A fresh id maps to `parent` for the root and shifts down by one
        // (the root is not appended) for everything else.
        let map = |f: u32| match f {
            NONE => NONE,
            0 => parent.0,
            f => (base + f as usize - 1) as u32,
        };
        let p = &mut self.nodes[parent.index()];
        p.first_child = map(fr.first_child);
        p.inode = fr.inode;
        p.mtime = fr.mtime;
        p.kind = fr.kind;
        // A scan rooted inside a package sees no package around its root.
        p.flags = fr.flags | (p.flags & flags::IN_PACKAGE);
        (p.allocated, p.logical, p.private) = new_sizes;
        let inherited = if p.flags & (flags::PACKAGE | flags::IN_PACKAGE) != 0 {
            flags::IN_PACKAGE
        } else {
            0
        };

        self.nodes.reserve(added);
        for n in &fresh.nodes[1..] {
            let name = self.names.push(fresh.names.get(n.name));
            self.nodes.push(Node {
                parent: map(n.parent),
                first_child: map(n.first_child),
                next_sibling: map(n.next_sibling),
                name,
                flags: n.flags | inherited,
                ..n.clone()
            });
        }
        self.take_bundles(&fresh, map);
        self.adjust_ancestors(parent, old_sizes, false);
        self.adjust_ancestors(parent, new_sizes, true);
        Ok(())
    }

    /// Add the children of `fresh`, a scan rooted at the folder `parent`'s
    /// own path that read only some of its entries (a Put back reads the one
    /// item that came back, [`crate::scan::ScanOptions::only`]), to
    /// `parent`'s children. A live child of `parent` with the name of one of
    /// `fresh`'s is detached first (it is replaced). `parent` keeps its other
    /// children, its id and its place; it takes its modification time from
    /// `fresh`'s root, and its totals and its ancestors' grow by `fresh`'s.
    /// `fresh`'s nodes are appended as [`Index::replace_children`] appends
    /// them (ids rebased, names re-pushed, [`flags::IN_PACKAGE`] inherited),
    /// so every existing [`NodeId`] stays valid. Returns the ids of the
    /// children added, to classify ([`crate::classify::apply_subtree`] and
    /// [`crate::safety::apply_subtree`] on each).
    ///
    /// Errors, with nothing changed: [`GrainError::Changed`] as for
    /// [`Index::replace_children`], and also when `fresh`'s root is another
    /// folder than `parent` (its inode differs); [`GrainError::IndexFull`]
    /// when the index would exceed its node limit.
    pub fn attach_children(&mut self, parent: NodeId, fresh: Index) -> Result<Vec<NodeId>> {
        let fresh_root = fresh.root_path();
        if self.try_path(parent).as_deref() != Some(fresh_root.as_path())
            || !self.node(parent).is_dir()
            || fresh.nodes.is_empty()
            || fresh.root_dev() != self.root_dev()
            || fresh.nodes[0].inode != self.node(parent).inode
        {
            return Err(GrainError::Changed(fresh_root));
        }
        let base = self.nodes.len();
        let added = fresh.nodes.len().saturating_sub(1);
        if base.saturating_add(added) >= (NONE - 1) as usize {
            return Err(GrainError::IndexFull(fresh_root));
        }
        let fresh_tops: Vec<NodeId> = fresh.children(fresh.root()).collect();
        let replaced: Vec<NodeId> = self
            .children(parent)
            .filter(|&c| fresh_tops.iter().any(|&t| fresh.name(t) == self.name(c)))
            .collect();
        self.detach_all(&replaced);

        let map = |f: u32| match f {
            NONE => NONE,
            0 => parent.0,
            f => (base + f as usize - 1) as u32,
        };
        let inherited = if self.node(parent).flags & (flags::PACKAGE | flags::IN_PACKAGE) != 0 {
            flags::IN_PACKAGE
        } else {
            0
        };
        self.nodes.reserve(added);
        for n in &fresh.nodes[1..] {
            let name = self.names.push(fresh.names.get(n.name));
            self.nodes.push(Node {
                parent: map(n.parent),
                first_child: map(n.first_child),
                next_sibling: map(n.next_sibling),
                name,
                flags: n.flags | inherited,
                ..n.clone()
            });
        }
        self.take_bundles(&fresh, map);
        // The fresh children go after the kept ones, in their order.
        let first_new = map(fresh.nodes[0].first_child);
        if first_new != NONE {
            match self.links(parent).last() {
                Some(tail) => self.nodes[tail.index()].next_sibling = first_new,
                None => self.nodes[parent.index()].first_child = first_new,
            }
        }
        let fr = &fresh.nodes[0];
        let sizes = (fr.allocated, fr.logical, fr.private);
        let mtime = fr.mtime;
        let p = &mut self.nodes[parent.index()];
        p.allocated = p.allocated.saturating_add(sizes.0);
        p.logical = p.logical.saturating_add(sizes.1);
        p.private = p.private.saturating_add(sizes.2);
        p.mtime = mtime;
        self.adjust_ancestors(parent, sizes, true);
        Ok(fresh_tops.iter().map(|t| NodeId(map(t.0))).collect())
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
    /// symlinks, [`flags::HARDLINK_DUP`] and [`flags::REMOVED`] nodes are
    /// left out.
    pub fn largest_files(&self, n: usize) -> Vec<NodeId> {
        let mut ids: Vec<NodeId> = self
            .ids()
            .filter(|&i| {
                let node = self.node(i);
                node.is_file() && node.flags & (flags::HARDLINK_DUP | flags::REMOVED) == 0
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

    /// `path` relative to the scan root, as [`Index::find`] reads it: an
    /// absolute path under the root, or, when the root is the Data volume
    /// (or inside it), the display path without `/System/Volumes/Data`.
    /// `None` for a path outside the root.
    pub fn relative_path(&self, path: &Path) -> Option<PathBuf> {
        let root = self.root_path();
        match path.strip_prefix(&root) {
            Ok(rel) => Some(rel.to_path_buf()),
            Err(_) if root.starts_with(DATA_VOLUME) && path.is_absolute() => {
                let mut full = PathBuf::from(DATA_VOLUME);
                full.extend(path.components().skip(1));
                full.strip_prefix(&root).ok().map(Path::to_path_buf)
            }
            Err(_) => None,
        }
    }

    /// Look `path` up by walking components from the root. Accepts an
    /// absolute path under the scan root, or, when the root is the Data
    /// volume, the display path without `/System/Volumes/Data`.
    pub fn find(&self, path: &Path) -> Option<NodeId> {
        let rel = self.relative_path(path)?;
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
    use crate::GrainError;
    use std::fs;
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

    /// `root/a(10)`, `root/b/c(5)`, `root/b/d(7)`.
    fn abcd() -> (Index, [NodeId; 4]) {
        let mut b = IndexBuilder::new(Path::new("/root"));
        let root = b.root();
        let a = b.add(root, &file(b"a", 10), 0);
        let bd = b.add(root, &dir(b"b"), 0);
        let c = b.add(bd, &file(b"c", 5), 0);
        let d = b.add(bd, &file(b"d", 7), 0);
        (b.finish(), [a, bd, c, d])
    }

    #[test]
    fn hardlinked_files_stay_out_of_folder_private() {
        let mut b = IndexBuilder::new(Path::new("/root"));
        let root = b.root();
        let d = b.add(root, &dir(b"d"), 0);
        let linked = b.add(d, &file(b"l", 100), flags::HARDLINKED);
        b.add(d, &file(b"p", 30), 0);
        let mut ix = b.finish();
        let sizes = |ix: &Index, id| {
            let n = ix.node(id);
            (n.allocated, n.logical, n.private)
        };
        // Allocated and logical count it; private (what trashing frees) not.
        assert_eq!(sizes(&ix, d), (130, 130, 30));
        assert_eq!(sizes(&ix, root), (130, 130, 30));
        assert_eq!(ix.node(linked).private, 100);

        // Detaching it leaves private alone, since it was never in it.
        assert_eq!(ix.detach(linked).unwrap(), 100);
        assert_eq!(sizes(&ix, d), (30, 30, 30));
        assert_eq!(sizes(&ix, root), (30, 30, 30));
    }

    #[test]
    fn detach_subtracts_sizes_and_removes_the_subtree() {
        let (mut ix, [a, b, c, d]) = abcd();
        let root = ix.root();
        assert_eq!(ix.node(root).allocated, 22);
        assert_eq!(ix.detach(b).unwrap(), 12);
        let r = ix.node(root);
        assert_eq!((r.allocated, r.logical, r.private), (10, 10, 10));
        for id in [b, c, d] {
            assert!(!ix.is_live(id), "{id:?}");
            assert!(ix.node(id).has(flags::REMOVED));
            assert!(ix.try_path(id).is_none());
            // The name is still there, for history and undo.
            assert!(ix.try_name(id).is_some());
        }
        assert!(ix.is_live(a));
        assert_eq!(ix.children(root).collect::<Vec<_>>(), vec![a]);
        assert_eq!(ix.find(Path::new("/root/b")), None);
        assert_eq!(ix.largest_files(10), vec![a]);
        assert!(ix.validate().is_ok());

        // A hard-link duplicate carried no bytes, so removing it frees none.
        let mut bld = IndexBuilder::new(Path::new("/root"));
        let root = bld.root();
        bld.add(root, &file(b"f", 10), 0);
        let dup = bld.add(root, &file(b"g", 10), flags::HARDLINK_DUP);
        let mut ix = bld.finish();
        assert_eq!(ix.detach(dup).unwrap(), 0);
        assert_eq!(ix.node(root).allocated, 10);
    }

    #[test]
    fn detach_root_is_protected_and_twice_is_not_found() {
        let (mut ix, [a, b, c, _]) = abcd();
        let root = ix.root();
        assert!(matches!(ix.detach(root), Err(GrainError::Protected(_))));
        assert_eq!(ix.detach(a).unwrap(), 10);
        assert!(matches!(ix.detach(a), Err(GrainError::NotFound(_))));
        ix.detach(b).unwrap();
        // Below a detached folder nothing is live either.
        assert!(matches!(ix.detach(c), Err(GrainError::NotFound(_))));
        let bad = NodeId(ix.len() as u32);
        assert!(matches!(ix.detach(bad), Err(GrainError::NotFound(_))));
        assert_eq!(ix.node(root).allocated, 0);
    }

    #[test]
    fn detach_all_matches_detaching_one_by_one() {
        // Root files a0..a49, folder b with files b0..b49 and folder b/c.
        let build = || {
            let mut bld = IndexBuilder::new(Path::new("/root"));
            let root = bld.root();
            let mut ids = Vec::new();
            for i in 0..50u64 {
                ids.push(bld.add(root, &file(format!("a{i}").as_bytes(), i + 1), 0));
            }
            let b = bld.add(root, &dir(b"b"), 0);
            for i in 0..50u64 {
                ids.push(bld.add(b, &file(format!("b{i}").as_bytes(), 100 + i), 0));
            }
            let c = bld.add(b, &dir(b"c"), 0);
            let cf = bld.add(c, &file(b"cf", 1000), 0);
            (bld.finish(), ids, b, c, cf)
        };
        let (mut one, ids, _b, c, cf) = build();
        // Every third file, the folder c and (below it, so skipped) its file,
        // a duplicate, and an id out of range.
        let mut picks: Vec<NodeId> = ids.iter().copied().step_by(3).collect();
        picks.extend([cf, c, ids[0], NodeId(one.len() as u32 + 5)]);
        let mut freed = 0;
        let mut expect: Vec<NodeId> = Vec::new();
        for &id in &picks {
            if let Ok(bytes) = one.detach(id) {
                freed += bytes;
                expect.push(id);
            }
        }
        let (mut all, ..) = build();
        let (done, all_freed) = all.detach_all(&picks);
        // `cf` is detached by itself one by one (before `c`), but skipped in
        // the batch (below `c`); the bytes come off the root either way.
        expect.retain(|&id| id != cf);
        expect.sort();
        assert_eq!(done, expect);
        assert_eq!(all_freed, freed);
        for id in all.ids() {
            assert_eq!(all.is_live(id), one.is_live(id), "{id:?}");
            // Removed nodes keep whatever sizes they had; live ones agree.
            if all.is_live(id) {
                let (x, y) = (all.node(id), one.node(id));
                assert_eq!(
                    (x.allocated, x.logical, x.private),
                    (y.allocated, y.logical, y.private)
                );
                assert_eq!(
                    all.children(id).collect::<Vec<_>>(),
                    one.children(id).collect::<Vec<_>>()
                );
            }
        }
        assert!(all.validate().is_ok());
        assert_eq!(all.detach_all(&[all.root()]), (Vec::new(), 0));
    }

    fn scan_of(path: &Path) -> Index {
        use crate::scan::{scan, CancelToken, NoProgress, ScanOptions};
        scan(&ScanOptions::new(path), &NoProgress, &CancelToken::new())
            .expect("scan")
            .index
    }

    /// Live nodes as (path, allocated, logical, is_dir), sorted.
    fn live_nodes(ix: &Index) -> Vec<(PathBuf, u64, u64, bool)> {
        let mut v: Vec<_> = ix
            .ids()
            .filter(|&id| ix.is_live(id))
            .map(|id| {
                let n = ix.node(id);
                (ix.path(id), n.allocated, n.logical, n.is_dir())
            })
            .collect();
        v.sort();
        v
    }

    #[test]
    fn replace_children_matches_a_fresh_full_scan() {
        let mut f = crate::testkit::Fixture::new();
        f.file("a/one.bin", 100_000)
            .file("x/old.bin", 50_000)
            .file("x/sub/s.bin", 20_000)
            .file("x/sub/deep/t.bin", 3_000)
            .file("y.bin", 7_000);
        let mut ix = scan_of(f.root());
        let dev = ix.root_dev();
        let names: Vec<Vec<u8>> = ix.ids().map(|id| ix.name(id).to_vec()).collect();
        let x_path = ix.root_path().join("x");
        let x = ix.find(&x_path).expect("x");
        let old_sub = ix.find(&x_path.join("sub")).expect("x/sub");
        let len_before = ix.len();

        f.file("x/new.bin", 1_000_000);
        fs::remove_file(f.root().join("x/sub/deep/t.bin")).unwrap();
        let fresh = scan_of(&x_path);
        let fresh_len = fresh.len();
        ix.replace_children(x, fresh).unwrap();

        let full = scan_of(f.root());
        let root = ix.root();
        assert_eq!(ix.node(root).allocated, full.node(full.root()).allocated);
        assert_eq!(
            ix.node(x).allocated,
            full.node(full.find(&x_path).unwrap()).allocated
        );
        assert_eq!(live_nodes(&ix), live_nodes(&full));
        assert!(ix.find(&x_path.join("new.bin")).is_some());
        assert!(ix.find(&x_path.join("sub/deep/t.bin")).is_none());
        // Fresh nodes are appended; every old id keeps its name.
        assert_eq!(ix.len(), len_before + fresh_len - 1);
        for (i, name) in names.iter().enumerate() {
            assert_eq!(ix.try_name(NodeId(i as u32)), Some(name.as_slice()));
        }
        assert!(ix.is_live(x) && !ix.is_live(old_sub));
        assert_ne!(ix.find(&x_path.join("sub")), Some(old_sub));
        assert_eq!(ix.root_dev(), dev);
        assert!(ix.validate().is_ok());
        crate::safety::recheck(&ix, x).expect("the refreshed folder passes");
    }

    #[test]
    fn bundle_infos_follow_their_nodes_through_refreshes() {
        let info = |id: &str| BundleInfo {
            id: id.into(),
            name: id.into(),
            display_name: String::new(),
        };
        let mut f = crate::testkit::Fixture::new();
        f.file("apps/A.app/Contents/MacOS/a", 1_000)
            .file("apps/B.app/Contents/MacOS/b", 1_000)
            .file("other/c.bin", 10);
        let mut ix = scan_of(f.root());
        let apps = ix.root_path().join("apps");
        let a = ix.find(&apps.join("A.app")).unwrap();
        ix.set_bundle(a, info("com.a"));
        ix.set_bundle(NodeId(ix.len() as u32), info("out of range"));
        assert_eq!(ix.bundle(a).map(|b| b.id.as_str()), Some("com.a"));
        assert_eq!(ix.bundles().count(), 1);

        // A rescanned folder brings its bundles' infos, at their new ids.
        let mut fresh = scan_of(&apps);
        let fresh_b = fresh.find(&apps.join("B.app")).unwrap();
        fresh.set_bundle(fresh_b, info("com.b"));
        ix.replace_children(ix.find(&apps).unwrap(), fresh).unwrap();
        let b = ix.find(&apps.join("B.app")).unwrap();
        assert_eq!(ix.bundle(b).map(|i| i.id.as_str()), Some("com.b"));
        assert!(!ix.is_live(a));
        // The replaced A's info is dropped with it, a trashed B's too.
        assert_eq!(ix.bundle(a), None);
        assert_eq!(ix.bundles().count(), 1);
        ix.detach_all(&[b]);
        assert_eq!(ix.bundles().count(), 0);

        // A Put back too.
        let other = ix.root_path().join("other");
        f.file("other/D.app/Contents/MacOS/d", 1_000);
        let mut opts = crate::scan::ScanOptions::new(&other);
        opts.only = Some("D.app".into());
        let mut fresh = crate::scan::scan(
            &opts,
            &crate::scan::NoProgress,
            &crate::scan::CancelToken::new(),
        )
        .unwrap()
        .index;
        let fresh_d = fresh.find(&other.join("D.app")).unwrap();
        fresh.set_bundle(fresh_d, info("com.d"));
        ix.attach_children(ix.find(&other).unwrap(), fresh).unwrap();
        let d = ix.find(&other.join("D.app")).unwrap();
        assert_eq!(ix.bundle(d).map(|i| i.id.as_str()), Some("com.d"));
        assert!(ix.validate().is_ok());
    }

    #[test]
    fn replace_children_refuses_another_path() {
        let mut f = crate::testkit::Fixture::new();
        f.file("x/a.bin", 1_000).file("z/b.bin", 1_000);
        let mut ix = scan_of(f.root());
        let x = ix.find(&ix.root_path().join("x")).unwrap();
        let z = scan_of(&ix.root_path().join("z"));
        let before = ix.node(ix.root()).allocated;
        assert!(matches!(
            ix.replace_children(x, z),
            Err(GrainError::Changed(_))
        ));
        let bad = NodeId(ix.len() as u32);
        let x_again = scan_of(&ix.root_path().join("x"));
        assert!(matches!(
            ix.replace_children(bad, x_again),
            Err(GrainError::Changed(_))
        ));
        assert_eq!(ix.node(ix.root()).allocated, before);
        assert!(ix.children(x).count() == 1);
    }

    #[test]
    fn replace_children_takes_the_folders_new_identity() {
        use crate::safety::recheck;
        use std::os::unix::fs::MetadataExt;
        let mut f = crate::testkit::Fixture::new();
        f.file("x/old.bin", 5_000).file("y.bin", 10);
        let mut ix = scan_of(f.root());
        let root = ix.root_path();
        let x_path = root.join("x");
        let x = ix.find(&x_path).unwrap();
        recheck(&ix, x).expect("unchanged folder passes");

        // Changed in place: the same folder, a new entry in it.
        f.file("x/more.bin", 2_000);
        ix.replace_children(x, scan_of(&x_path)).unwrap();
        recheck(&ix, x).expect("folder changed in place passes after the refresh");

        // Replaced: a new folder (another inode, since the old one still
        // exists while it is made) at the same path, as `rm -rf x; mkdir x`.
        fs::rename(&x_path, root.join("x.old")).unwrap();
        fs::create_dir(&x_path).unwrap();
        fs::write(x_path.join("new.bin"), vec![1u8; 1_000]).unwrap();
        fs::remove_dir_all(root.join("x.old")).unwrap();
        assert!(matches!(recheck(&ix, x), Err(GrainError::Changed(_))));
        ix.replace_children(x, scan_of(&x_path)).unwrap();
        let meta = fs::symlink_metadata(&x_path).unwrap();
        assert_eq!(ix.node(x).inode, meta.ino());
        assert_eq!(ix.node(x).mtime, meta.mtime());
        recheck(&ix, x).expect("replaced folder passes after the refresh");
        let new = ix.find(&x_path.join("new.bin")).expect("x/new.bin");
        recheck(&ix, new).expect("its new file passes");
        assert!(ix.validate().is_ok());
    }

    #[test]
    fn replace_children_refuses_another_device() {
        let mut f = crate::testkit::Fixture::new();
        f.file("x/a.bin", 1_000).file("y.bin", 10);
        let mut ix = scan_of(f.root());
        let x_path = ix.root_path().join("x");
        let x = ix.find(&x_path).unwrap();
        f.file("x/b.bin", 3_000);
        // Another volume mounted at the folder's path.
        let mut fresh = scan_of(&x_path);
        fresh.set_root_dev(ix.root_dev().wrapping_add(1));
        let (before, len) = (live_nodes(&ix), ix.len());
        assert!(matches!(
            ix.replace_children(x, fresh),
            Err(GrainError::Changed(p)) if p == x_path
        ));
        assert_eq!((live_nodes(&ix), ix.len()), (before, len));
    }

    /// A scan of the folder `dir` that reads only its entry `name`.
    fn scan_only(dir: &Path, name: &str) -> Index {
        use crate::scan::{scan, CancelToken, NoProgress, ScanOptions};
        let mut opts = ScanOptions::new(dir);
        opts.only = Some(name.into());
        scan(&opts, &NoProgress, &CancelToken::new())
            .expect("scan")
            .index
    }

    #[test]
    fn attach_children_adds_one_item_back_and_keeps_its_siblings() {
        let mut f = crate::testkit::Fixture::new();
        f.file("x/keep.bin", 40_000)
            .file("x/back/a.bin", 30_000)
            .file("x/back/deep/b.bin", 5_000)
            .file("x/other.bin", 9_000)
            .file("y.bin", 7_000);
        let mut ix = scan_of(f.root());
        let root = ix.root_path();
        let x_path = root.join("x");
        let x = ix.find(&x_path).unwrap();
        let keep = ix.find(&x_path.join("keep.bin")).unwrap();
        let back = ix.find(&x_path.join("back")).unwrap();
        // Trashed (detached here, moved away on disk), then put back.
        ix.detach(back).unwrap();
        let away = root.join("y.away");
        fs::rename(x_path.join("back"), &away).unwrap();
        fs::rename(&away, x_path.join("back")).unwrap();
        let len = ix.len();

        let fresh = scan_only(&x_path, "back");
        // Only the one item was read: the root totals it alone.
        assert_eq!(fresh.children(fresh.root()).count(), 1);
        let fresh_len = fresh.len();
        let added = ix.attach_children(x, fresh).unwrap();
        assert_eq!(added.len(), 1);
        assert_eq!(
            ix.len(),
            len + fresh_len - 1,
            "the item's nodes, no copy of the folder"
        );
        assert_eq!(live_nodes(&ix), live_nodes(&scan_of(f.root())));
        // The siblings are the same nodes: their ids still name them.
        assert!(ix.is_live(keep) && ix.is_live(x));
        assert_eq!(ix.find(&x_path.join("keep.bin")), Some(keep));
        assert_eq!(ix.find(&x_path.join("back")), Some(added[0]));
        assert!(!ix.is_live(back));
        // Folder sizes match a full scan all the way up.
        let full = scan_of(f.root());
        assert_eq!(
            ix.node(x).allocated,
            full.node(full.find(&x_path).unwrap()).allocated
        );
        assert_eq!(
            ix.node(ix.root()).allocated,
            full.node(full.root()).allocated
        );
        crate::safety::recheck(&ix, x).expect("its folder passes after the Put back");
        crate::safety::recheck(&ix, added[0]).expect("the item passes");
        assert!(ix.validate().is_ok());

        // Attaching it again replaces it (a live same-name child goes).
        let again = ix.attach_children(x, scan_only(&x_path, "back")).unwrap();
        assert!(!ix.is_live(added[0]) && ix.is_live(again[0]));
        assert_eq!(live_nodes(&ix), live_nodes(&full));
        assert!(ix.validate().is_ok());
    }

    #[test]
    fn attach_children_refuses_another_folder_and_changes_nothing() {
        let mut f = crate::testkit::Fixture::new();
        f.file("x/a.bin", 1_000).file("z/b.bin", 1_000);
        let mut ix = scan_of(f.root());
        let root = ix.root_path();
        let x = ix.find(&root.join("x")).unwrap();
        let (before, len) = (live_nodes(&ix), ix.len());
        assert!(matches!(
            ix.attach_children(x, scan_only(&root.join("z"), "b.bin")),
            Err(GrainError::Changed(_))
        ));
        // Another folder at the same path (another inode).
        fs::rename(root.join("x"), root.join("x.old")).unwrap();
        fs::create_dir(root.join("x")).unwrap();
        fs::write(root.join("x/c.bin"), vec![1u8; 100]).unwrap();
        assert!(matches!(
            ix.attach_children(x, scan_only(&root.join("x"), "c.bin")),
            Err(GrainError::Changed(_))
        ));
        assert_eq!((live_nodes(&ix), ix.len()), (before, len));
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

    fn file_at(name: &[u8], allocated: u64, mtime: i64) -> RawEntry {
        RawEntry {
            mtime,
            ..file(name, allocated)
        }
    }

    fn names_of(idx: &Index, ids: &[NodeId]) -> Vec<Vec<u8>> {
        ids.iter().map(|&i| idx.name(i).to_vec()).collect()
    }

    #[test]
    fn children_sorted_modified_is_newest_first_ties_by_name() {
        let mut b = IndexBuilder::new(Path::new("/root"));
        let root = b.root();
        b.add(root, &file_at(b"old", 1, 100), 0);
        b.add(root, &file_at(b"tie-b", 1, 500), 0);
        b.add(root, &file_at(b"new", 1, 900), 0);
        b.add(root, &file_at(b"tie-a", 9, 500), 0);
        b.add(root, &file_at(b"neg", 1, -5), 0);
        let idx = b.finish();
        let got = idx.children_sorted(idx.root(), SortKey::Modified, usize::MAX);
        assert_eq!(
            names_of(&idx, &got),
            [&b"new"[..], b"tie-a", b"tie-b", b"old", b"neg"].map(<[u8]>::to_vec)
        );
    }

    #[test]
    fn children_sorted_name_is_bytewise_ascending() {
        let mut b = IndexBuilder::new(Path::new("/root"));
        let root = b.root();
        for name in ["é", "a", "B", "Z", "_", "aa", "1"] {
            b.add(root, &file(name.as_bytes(), 1), 0);
        }
        let idx = b.finish();
        let got = idx.children_sorted(idx.root(), SortKey::Name, usize::MAX);
        // Raw bytes: digits < upper case < `_` < lower case < UTF-8 lead bytes.
        assert_eq!(
            names_of(&idx, &got),
            ["1", "B", "Z", "_", "a", "aa", "é"].map(|n| n.as_bytes().to_vec())
        );
    }

    #[test]
    fn children_sorted_limit_keeps_the_top_k_in_order() {
        let mut b = IndexBuilder::new(Path::new("/root"));
        let root = b.root();
        // Ties in size and mtime, so the name tie-break decides the cut.
        for (i, name) in ["j", "c", "h", "a", "f", "e", "b", "i", "d", "g"]
            .iter()
            .enumerate()
        {
            let size = [5, 9, 5, 1, 9, 5, 3, 9, 1, 5][i];
            let mtime = [7, 7, 2, 9, 7, 1, 9, 3, 3, 2][i];
            b.add(root, &file_at(name.as_bytes(), size, mtime), 0);
        }
        let idx = b.finish();
        for key in [SortKey::Size, SortKey::Name, SortKey::Modified] {
            let full = idx.children_sorted(idx.root(), key, usize::MAX);
            assert_eq!(full.len(), 10);
            for limit in [0, 1, 3, 9, 10, 11] {
                let top = idx.children_sorted(idx.root(), key, limit);
                assert_eq!(top, full[..limit.min(10)], "{key:?} limit {limit}");
            }
        }
    }

    #[test]
    fn children_skip_detached_nodes() {
        let (mut ix, [a, b, c, _]) = abcd();
        let root = ix.root();
        let mut bld = IndexBuilder::new(Path::new("/root"));
        let r = bld.root();
        let x = bld.add(r, &file(b"x", 1), 0);
        let y = bld.add(r, &file(b"y", 2), 0);
        let z = bld.add(r, &file(b"z", 3), 0);
        let mut flat = bld.finish();
        // Unlinking the first, a middle and the last child keeps the rest.
        flat.detach(y).unwrap();
        assert_eq!(flat.children(r).collect::<Vec<_>>(), vec![x, z]);
        flat.detach(x).unwrap();
        assert_eq!(flat.children(r).collect::<Vec<_>>(), vec![z]);
        flat.detach(z).unwrap();
        assert_eq!(flat.children(r).count(), 0);

        ix.detach(c).unwrap();
        assert!(ix.children(b).all(|id| id != c));
        ix.detach(b).unwrap();
        for key in [SortKey::Size, SortKey::Name, SortKey::Modified] {
            assert_eq!(ix.children_sorted(root, key, usize::MAX), vec![a]);
            // A removed folder has no children.
            assert!(ix.children_sorted(b, key, usize::MAX).is_empty());
        }
        assert_eq!(ix.children(b).count(), 0);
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
