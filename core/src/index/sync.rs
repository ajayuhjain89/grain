//! Applying one folder's fresh listing to the index without moving ids
//! ([`Index::sync_children`]), and renumbering the live nodes densely
//! ([`Index::compacted`]). The live-update path uses the first, snapshot
//! saves the second.

use super::names::NameArena;
use super::{flags, kind_byte, Index, Node, NodeId, KIND_DIR, NONE};
use crate::scan::attrs::{ObjType, RawEntry};
use crate::{GrainError, Result};
use std::collections::{HashMap, HashSet};

/// What [`Index::sync_children`] did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SyncOutcome {
    /// New children (including the new folders).
    pub added: Vec<NodeId>,
    /// Children taken out of the tree (gone, or replaced by another kind).
    pub removed: Vec<NodeId>,
    /// Children kept under their id whose size, mtime or inode changed.
    pub changed: Vec<NodeId>,
    /// The new folders among `added`: empty, for the caller to fill with
    /// [`Index::attach_children`].
    pub new_dirs: Vec<NodeId>,
    /// Change of the root's `allocated` bytes.
    pub allocated_delta: i64,
}

/// What a node adds to its folders' totals: nothing for a
/// [`flags::HARDLINK_DUP`], no private bytes for a [`flags::HARDLINKED`]
/// file (as [`super::IndexBuilder::finish`] counts them).
fn counted(n: &Node) -> (u64, u64, u64) {
    if n.has(flags::HARDLINK_DUP) {
        (0, 0, 0)
    } else if n.has(flags::HARDLINKED) {
        (n.allocated, n.logical, 0)
    } else {
        (n.allocated, n.logical, n.private)
    }
}

fn signed(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

impl Index {
    /// Make the live children of the folder `parent` match `listed`, the
    /// folder's entries as [`crate::scan::attrs::read_dir`] lists them,
    /// keeping the [`NodeId`] of every child that is still there.
    ///
    /// Children are matched by name. A file whose size, mtime or inode
    /// changed is updated in place and its ancestors adjusted; a folder
    /// whose mtime changed takes the new one (its contents are the caller's
    /// business: it learns of them from their own events). A child that is
    /// gone is detached ([`Index::detach_all`]). A new entry is appended
    /// after the arena's end, so the child-after-parent id order holds; a
    /// new folder is empty (see [`SyncOutcome::new_dirs`]). An entry of
    /// another kind than the child of its name (file to folder, or the
    /// reverse), or a folder with another inode, replaces it: the old
    /// subtree is removed and a new node added. `flags_for` gives the
    /// [`flags`] of a new entry, as the scan would; a kept child keeps its
    /// flags (only [`flags::CLONE`] follows its sizes). New children inherit
    /// [`flags::IN_PACKAGE`] from `parent`. Classification is not run:
    /// call [`crate::classify::apply_subtree`] and
    /// [`crate::safety::apply_subtree`] on the added nodes.
    ///
    /// Errors, with nothing changed: [`GrainError::NotFound`] when `parent`
    /// is not live or not a folder; [`GrainError::IndexFull`] when the index
    /// would exceed its node limit.
    pub fn sync_children(
        &mut self,
        parent: NodeId,
        listed: &[RawEntry],
        flags_for: impl Fn(&RawEntry) -> u16,
    ) -> Result<SyncOutcome> {
        if !self.is_live(parent) || !self.node(parent).is_dir() {
            let path = self.try_path(parent).unwrap_or_default();
            return Err(GrainError::NotFound(path));
        }
        if self.nodes.len().saturating_add(listed.len()) >= (NONE - 1) as usize {
            return Err(GrainError::IndexFull(self.path(parent)));
        }
        let mut out = SyncOutcome::default();

        // Match by name; the first live child of a name wins.
        let mut by_name: HashMap<&[u8], &RawEntry> = HashMap::with_capacity(listed.len());
        for e in listed {
            by_name.entry(e.name.as_slice()).or_insert(e);
        }
        let mut seen: HashSet<Vec<u8>> = HashSet::new();
        let mut gone = Vec::new();
        let mut kept: Vec<(NodeId, &RawEntry)> = Vec::new();
        for c in self.children(parent) {
            let n = self.node(c);
            let name = self.name(c);
            let same = by_name.get(name).filter(|e| {
                kind_byte(e.kind) == n.kind && (n.kind != KIND_DIR || e.inode == n.inode)
            });
            match same {
                // A duplicate sibling name cannot happen on disk.
                Some(e) if seen.insert(name.to_vec()) => kept.push((c, e)),
                _ => gone.push(c),
            }
        }
        let mut delta: i64 = 0;

        let (removed, freed) = self.detach_all(&gone);
        delta -= signed(freed);
        out.removed = removed;

        for (c, e) in kept {
            if let Some(d) = self.update_in_place(c, e) {
                delta += d;
                out.changed.push(c);
            } else if self.touch_dir(c, e) {
                out.changed.push(c);
            }
        }

        let present = seen;
        let inherited = if self.node(parent).flags & (flags::PACKAGE | flags::IN_PACKAGE) != 0 {
            flags::IN_PACKAGE
        } else {
            0
        };
        let mut tail = self.links(parent).last();
        let mut fresh: Vec<&RawEntry> = Vec::new();
        for e in listed {
            if !present.contains(&e.name) && !fresh.iter().any(|f| f.name == e.name) {
                fresh.push(e);
            }
        }
        for e in fresh {
            let id = self.push_node(parent, e, flags_for(e) | inherited);
            match tail {
                Some(t) => self.nodes[t.index()].next_sibling = id.0,
                None => self.nodes[parent.index()].first_child = id.0,
            }
            tail = Some(id);
            let (a, l, p) = counted(self.node(id));
            self.adjust_ancestors(id, (a, l, p), true);
            // The parent's own totals are in `adjust_ancestors` of the
            // child: it adds to every proper ancestor, `parent` included.
            delta += signed(a);
            out.added.push(id);
            if e.kind == ObjType::Dir {
                out.new_dirs.push(id);
            }
        }
        out.allocated_delta = delta;
        Ok(out)
    }

    /// Whether [`Index::sync_children`] of `parent` with `listed` would
    /// change anything: a child gone, added, or kept with other sizes,
    /// mtime or inode. Read-only, so a caller can skip the write lock (and
    /// everything after a change) for a folder that lists as the index has
    /// it. False when `parent` is not a live folder (the sync would fail).
    pub fn sync_would_change(&self, parent: NodeId, listed: &[RawEntry]) -> bool {
        if !self.is_live(parent) || !self.node(parent).is_dir() {
            return false;
        }
        let mut by_name: HashMap<&[u8], &RawEntry> = HashMap::with_capacity(listed.len());
        for e in listed {
            by_name.entry(e.name.as_slice()).or_insert(e);
        }
        let mut kept = 0usize;
        for c in self.children(parent) {
            let n = self.node(c);
            let Some(e) = by_name.get(self.name(c)) else {
                return true;
            };
            if kind_byte(e.kind) != n.kind || (n.kind == KIND_DIR && e.inode != n.inode) {
                return true;
            }
            let differs = if n.is_dir() {
                n.mtime != e.mtime
            } else {
                let private = e.private_size.unwrap_or(e.allocated);
                (n.allocated, n.logical, n.private, n.mtime, n.inode)
                    != (e.allocated, e.logical, private, e.mtime, e.inode)
            };
            if differs {
                return true;
            }
            kept += 1;
        }
        // A name listed that no child has (duplicates listed once).
        kept != by_name.len()
    }

    /// Append a node for `e` under `parent` (the caller links it into the
    /// child list). Folder totals start at 0; a file's private size and
    /// [`flags::CLONE`] follow [`super::IndexBuilder::add`].
    fn push_node(&mut self, parent: NodeId, e: &RawEntry, mut node_flags: u16) -> NodeId {
        let is_dir = e.kind == ObjType::Dir;
        if e.kind == ObjType::File && e.private_size.is_some_and(|p| p < e.allocated) {
            node_flags |= flags::CLONE;
        }
        let name = self.names.push(&e.name);
        let id = NodeId(self.nodes.len() as u32);
        self.nodes.push(Node {
            parent: parent.0,
            first_child: NONE,
            next_sibling: NONE,
            name,
            allocated: if is_dir { 0 } else { e.allocated },
            logical: if is_dir { 0 } else { e.logical },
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
            flags: node_flags,
        });
        id
    }

    /// Update the file `id` from `e` when its sizes, mtime or inode differ.
    /// Returns the change of the root's `allocated` (`None` when nothing
    /// differs, or for a folder).
    fn update_in_place(&mut self, id: NodeId, e: &RawEntry) -> Option<i64> {
        let n = self.node(id);
        if n.is_dir() {
            return None;
        }
        let private = e.private_size.unwrap_or(e.allocated);
        if (n.allocated, n.logical, n.private, n.mtime, n.inode)
            == (e.allocated, e.logical, private, e.mtime, e.inode)
        {
            return None;
        }
        let before = counted(n);
        let n = &mut self.nodes[id.index()];
        n.allocated = e.allocated;
        n.logical = e.logical;
        n.private = private;
        n.mtime = e.mtime;
        n.inode = e.inode;
        if e.kind == ObjType::File {
            if private < e.allocated {
                n.flags |= flags::CLONE;
            } else {
                n.flags &= !flags::CLONE;
            }
        }
        let after = counted(n);
        let up = (
            after.0.saturating_sub(before.0),
            after.1.saturating_sub(before.1),
            after.2.saturating_sub(before.2),
        );
        let down = (
            before.0.saturating_sub(after.0),
            before.1.saturating_sub(after.1),
            before.2.saturating_sub(after.2),
        );
        self.adjust_ancestors(id, up, true);
        self.adjust_ancestors(id, down, false);
        Some(signed(after.0) - signed(before.0))
    }

    /// A kept folder takes the listed mtime; true when it differed.
    fn touch_dir(&mut self, id: NodeId, e: &RawEntry) -> bool {
        let n = &mut self.nodes[id.index()];
        if n.is_dir() && n.mtime != e.mtime {
            n.mtime = e.mtime;
            return true;
        }
        false
    }

    /// Whether any node of the arena is flagged [`flags::REMOVED`].
    pub(crate) fn has_removed(&self) -> bool {
        self.nodes.iter().any(|n| n.has(flags::REMOVED))
    }

    /// Old id to new id when the removed nodes are squeezed out, in arena
    /// order (so a child still follows its parent); `u32::MAX` for a removed
    /// node.
    pub(crate) fn live_remap(&self) -> Vec<u32> {
        let mut next = 0u32;
        self.nodes
            .iter()
            .map(|n| {
                if n.has(flags::REMOVED) {
                    NONE
                } else {
                    next += 1;
                    next - 1
                }
            })
            .collect()
    }

    /// Node `i` as the compacted arena holds it: links renumbered by
    /// `remap`, skipping removed siblings. The name handle is unchanged.
    pub(crate) fn compact_node(&self, i: usize, remap: &[u32]) -> Node {
        let live = |mut c: u32| {
            while c != NONE && remap[c as usize] == NONE {
                c = self.nodes[c as usize].next_sibling;
            }
            if c == NONE {
                NONE
            } else {
                remap[c as usize]
            }
        };
        let n = &self.nodes[i];
        Node {
            parent: if n.parent == NONE {
                NONE
            } else {
                remap[n.parent as usize]
            },
            first_child: live(n.first_child),
            next_sibling: live(n.next_sibling),
            ..n.clone()
        }
    }

    /// A copy without the removed nodes, and the map from old ids to new
    /// ones (`u32::MAX` for a removed node). Live nodes keep their order, so
    /// every child's id is above its parent's; names of removed nodes are
    /// dropped; bundle infos and the built-in classification follow their
    /// nodes. Not needed to save a snapshot ([`super::snapshot::save`]
    /// writes the same nodes straight from `self`).
    pub fn compacted(&self) -> (Index, Vec<u32>) {
        let remap = self.live_remap();
        let mut names = NameArena::new();
        let mut nodes = Vec::with_capacity(self.nodes.len());
        let mut builtin = Vec::new();
        for (i, n) in self.nodes.iter().enumerate() {
            if remap[i] == NONE {
                continue;
            }
            let mut c = self.compact_node(i, &remap);
            c.name = names.push(self.names.get(n.name));
            nodes.push(c);
            if !self.builtin.is_empty() {
                // Shorter than the arena: later nodes' own values are built-in.
                builtin.push(
                    self.builtin
                        .get(i)
                        .copied()
                        .unwrap_or((n.category, n.group)),
                );
            }
        }
        let bundles = self
            .bundles
            .iter()
            .filter(|(&id, _)| remap[id as usize] != NONE)
            .map(|(&id, b)| (remap[id as usize], b.clone()))
            .collect();
        let ix = Index {
            nodes,
            names,
            root_path: self.root_path.clone(),
            root_dev: self.root_dev,
            bundles,
            builtin,
        };
        (ix, remap)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::attrs::read_dir;
    use crate::scan::{scan, CancelToken, NoProgress, ScanOptions};
    use crate::testkit::Fixture;
    use std::fs;

    fn scanned(f: &Fixture) -> Index {
        scan(
            &ScanOptions::new(f.root()),
            &NoProgress,
            &CancelToken::new(),
        )
        .unwrap()
        .index
    }

    fn plain(_: &RawEntry) -> u16 {
        0
    }

    fn id_of(ix: &Index, parent: NodeId, name: &str) -> NodeId {
        ix.children(parent)
            .find(|&c| ix.name(c) == name.as_bytes())
            .unwrap_or_else(|| panic!("no child {name}"))
    }

    fn sync_root(ix: &mut Index, flags_for: impl Fn(&RawEntry) -> u16) -> SyncOutcome {
        let listed = read_dir(&ix.root_path()).unwrap();
        ix.sync_children(ix.root(), &listed, flags_for).unwrap()
    }

    #[test]
    fn unchanged_children_keep_their_ids() {
        let mut f = Fixture::new();
        f.file("a.bin", 5000).file("b.bin", 7000).dir("d");
        let mut ix = scanned(&f);
        let ids: Vec<_> = ix.children(ix.root()).collect();
        let total = ix.node(ix.root()).allocated;
        let out = sync_root(&mut ix, plain);
        assert_eq!(out, SyncOutcome::default());
        assert_eq!(ix.children(ix.root()).collect::<Vec<_>>(), ids);
        assert_eq!(ix.node(ix.root()).allocated, total);
        assert_eq!(ix.len(), ids.len() + 1);
    }

    #[test]
    fn a_grown_file_updates_sizes_up_to_the_root() {
        let mut f = Fixture::new();
        f.file("d/a.bin", 5000).file("b.bin", 100);
        let mut ix = scanned(&f);
        let d = id_of(&ix, ix.root(), "d");
        let a = id_of(&ix, d, "a.bin");
        let before = ix.node(ix.root()).allocated;
        let d_before = ix.node(d).allocated;
        f.file("d/a.bin", 50_000);
        let listed = read_dir(&ix.root_path().join("d")).unwrap();
        let out = ix.sync_children(d, &listed, plain).unwrap();
        assert_eq!(out.changed, vec![a]);
        let grew = ix.node(a).allocated - 5000_u64.next_multiple_of(4096);
        assert!(grew > 0);
        assert_eq!(ix.node(ix.root()).allocated, before + grew);
        assert_eq!(ix.node(d).allocated, d_before + grew);
        assert_eq!(out.allocated_delta, grew as i64);
        assert_eq!(id_of(&ix, d, "a.bin"), a);
    }

    #[test]
    fn a_deleted_file_is_detached_and_counted_in_delta() {
        let mut f = Fixture::new();
        f.file("a.bin", 20_000).file("b.bin", 100);
        let mut ix = scanned(&f);
        let a = id_of(&ix, ix.root(), "a.bin");
        let b = id_of(&ix, ix.root(), "b.bin");
        let size = ix.node(a).allocated;
        let before = ix.node(ix.root()).allocated;
        fs::remove_file(f.root().join("a.bin")).unwrap();
        let out = sync_root(&mut ix, plain);
        assert_eq!(out.removed, vec![a]);
        assert_eq!(out.allocated_delta, -(size as i64));
        assert!(!ix.is_live(a));
        assert!(ix.is_live(b));
        assert_eq!(ix.node(ix.root()).allocated, before - size);
    }

    #[test]
    fn a_new_dir_is_reported_in_new_dirs_and_has_no_children_yet() {
        let mut f = Fixture::new();
        f.file("a.bin", 100);
        let mut ix = scanned(&f);
        f.file("fresh/x.bin", 9000).file("new.bin", 100);
        let before = ix.node(ix.root()).allocated;
        let out = sync_root(&mut ix, plain);
        let fresh = id_of(&ix, ix.root(), "fresh");
        assert_eq!(out.new_dirs, vec![fresh]);
        assert_eq!(out.added.len(), 2);
        assert_eq!(ix.children(fresh).count(), 0);
        assert!(out.added.iter().all(|&i| i > ix.root()));
        let new = id_of(&ix, ix.root(), "new.bin");
        assert_eq!(
            ix.node(ix.root()).allocated,
            before + ix.node(new).allocated
        );
        // The caller fills the folder.
        let sub = scan(
            &ScanOptions::new(f.root().join("fresh")),
            &NoProgress,
            &CancelToken::new(),
        )
        .unwrap()
        .index;
        ix.attach_children(fresh, sub).unwrap();
        assert!(ix.children(fresh).all(|c| c > fresh));
        assert_eq!(ix.children(fresh).count(), 1);
    }

    #[test]
    fn a_file_replaced_by_a_dir_of_the_same_name_is_readded() {
        let mut f = Fixture::new();
        f.file("x", 20_000).file("keep", 100);
        let mut ix = scanned(&f);
        let old = id_of(&ix, ix.root(), "x");
        let size = ix.node(old).allocated;
        let before = ix.node(ix.root()).allocated;
        fs::remove_file(f.root().join("x")).unwrap();
        f.dir("x");
        let out = sync_root(&mut ix, plain);
        assert_eq!(out.removed, vec![old]);
        let new = id_of(&ix, ix.root(), "x");
        assert_ne!(new, old);
        assert!(ix.node(new).is_dir());
        assert_eq!(out.added, vec![new]);
        assert_eq!(out.new_dirs, vec![new]);
        assert_eq!(ix.node(ix.root()).allocated, before - size);
    }

    #[test]
    fn hardlink_dups_count_nothing() {
        let mut f = Fixture::new();
        f.file("a.bin", 20_000);
        let mut ix = scanned(&f);
        let before = ix.node(ix.root()).allocated;
        f.hardlink("a.bin", "b.bin");
        let out = sync_root(&mut ix, |e| {
            if e.name == b"b.bin" {
                flags::HARDLINK_DUP | flags::HARDLINKED
            } else {
                0
            }
        });
        assert_eq!(out.added.len(), 1);
        assert_eq!(out.allocated_delta, 0);
        assert_eq!(ix.node(ix.root()).allocated, before);
        // Removing the dup again changes nothing either.
        fs::remove_file(f.root().join("b.bin")).unwrap();
        let out = sync_root(&mut ix, plain);
        assert_eq!(out.removed.len(), 1);
        assert_eq!(out.allocated_delta, 0);
        assert_eq!(ix.node(ix.root()).allocated, before);
    }

    #[test]
    fn sync_on_a_removed_parent_is_not_found() {
        let mut f = Fixture::new();
        f.file("d/a.bin", 100).file("f.bin", 100);
        let mut ix = scanned(&f);
        let d = id_of(&ix, ix.root(), "d");
        let file = id_of(&ix, ix.root(), "f.bin");
        ix.detach(d).unwrap();
        assert!(matches!(
            ix.sync_children(d, &[], plain),
            Err(GrainError::NotFound(_))
        ));
        assert!(matches!(
            ix.sync_children(file, &[], plain),
            Err(GrainError::NotFound(_))
        ));
        assert!(matches!(
            ix.sync_children(NodeId(9999), &[], plain),
            Err(GrainError::NotFound(_))
        ));
    }

    #[test]
    fn compacted_drops_removed_nodes_and_keeps_parent_before_child() {
        let mut f = Fixture::new();
        f.file("a/x.bin", 9000)
            .file("a/y.bin", 100)
            .file("b/z.bin", 300)
            .file("c.bin", 50);
        let mut ix = scanned(&f);
        let a = id_of(&ix, ix.root(), "a");
        ix.detach(a).unwrap();
        fs::remove_dir_all(f.root().join("a")).unwrap();
        f.file("late/new.bin", 10);
        let out = sync_root(&mut ix, plain);
        let late = out.new_dirs[0];
        let sub = scan(
            &ScanOptions::new(f.root().join("late")),
            &NoProgress,
            &CancelToken::new(),
        )
        .unwrap()
        .index;
        ix.attach_children(late, sub).unwrap();

        let (c, remap) = ix.compacted();
        assert_eq!(remap.len(), ix.len());
        assert_eq!(remap[a.index()], u32::MAX);
        assert!(c.ids().all(|i| c.is_live(i)));
        assert_eq!(c.node(c.root()).allocated, ix.node(ix.root()).allocated);
        assert_eq!(c.node(c.root()).logical, ix.node(ix.root()).logical);
        for i in c.ids().skip(1) {
            let p = c.node(i).parent;
            assert!(p < i.0, "child {} not after parent {p}", i.0);
        }
        let live = ix.ids().filter(|&i| ix.is_live(i)).count();
        assert_eq!(c.len(), live);
        for i in ix.ids().filter(|&i| ix.is_live(i)) {
            let n = NodeId(remap[i.index()]);
            assert_eq!(c.path(n), ix.path(i));
        }
        assert!(c.validate().is_ok());
    }
}
