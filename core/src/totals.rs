//! The three numbers over a set of items (spec §3.7).
//!
//! [`of`] sums the **distinct** files under the given nodes: each node is
//! descended into, and a file reached twice (two selected nodes where one is
//! inside the other, or two hard links to it) counts once.
//!
//! - `on_disk`: the allocated bytes of those files.
//! - `reclaimable`: what removing them would give back. A clone counts only
//!   its private (unshared) bytes, since the blocks it shares stay with the
//!   other file; a hard-linked file counts nothing, as in [`crate::safety::Plan`]
//!   and the folder rollups: the index doesn't know whether every link is
//!   among the items (another may be outside the scan), and trashing one link
//!   frees nothing while another remains.
//! - `shared = on_disk - reclaimable`.
//!
//! Purgeable space and the Trash are never part of these (they are reported
//! on their own).

use crate::index::{flags, Index, NodeId};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// What a set of items takes and frees.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Totals {
    /// Allocated bytes of the distinct files.
    pub on_disk: u64,
    /// Bytes removing them would actually free.
    pub reclaimable: u64,
    /// `on_disk - reclaimable`: blocks shared with clones or kept by other
    /// hard links.
    pub shared: u64,
}

impl Totals {
    fn new(on_disk: u64, reclaimable: u64) -> Totals {
        Totals {
            on_disk,
            reclaimable,
            shared: on_disk.saturating_sub(reclaimable),
        }
    }
}

/// [`Totals`] over the distinct files at or below `nodes`. Ids that are not
/// [`Index::is_live`] count nothing.
///
/// Linear in the number of nodes below the selected ones. A file is counted
/// once per `(device, inode)`: the index holds one volume, so its device is
/// [`Index::root_dev`] for every node.
pub fn of(index: &Index, nodes: &[NodeId]) -> Totals {
    // Selected nodes inside another selected node are reached by its walk.
    let selected: HashSet<NodeId> = nodes
        .iter()
        .copied()
        .filter(|&id| index.is_live(id))
        .collect();
    let dev = index.root_dev() as u64;
    let mut linked: HashSet<(u64, u64)> = HashSet::new();
    let (mut on_disk, mut reclaimable) = (0u64, 0u64);
    let mut stack = Vec::new();
    for &top in &selected {
        if has_selected_ancestor(index, top, &selected) {
            continue;
        }
        stack.push(top);
        while let Some(id) = stack.pop() {
            let node = index.node(id);
            if node.is_dir() {
                stack.extend(index.children(id));
                continue;
            }
            if node.has(flags::HARDLINKED) {
                if linked.insert((dev, node.inode)) {
                    on_disk = on_disk.saturating_add(node.allocated);
                }
            } else {
                on_disk = on_disk.saturating_add(node.allocated);
                reclaimable = reclaimable.saturating_add(node.private.min(node.allocated));
            }
        }
    }
    Totals::new(on_disk, reclaimable)
}

fn has_selected_ancestor(index: &Index, id: NodeId, selected: &HashSet<NodeId>) -> bool {
    let mut cur = index.node(id).parent;
    while cur != u32::MAX {
        if selected.contains(&NodeId(cur)) {
            return true;
        }
        cur = index.node(NodeId(cur)).parent;
    }
    false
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
        .expect("scan")
        .index
    }

    fn at(index: &Index, rel: &str) -> NodeId {
        index
            .find(&index.root_path().join(rel))
            .unwrap_or_else(|| panic!("no node {rel}"))
    }

    #[test]
    fn a_folder_and_a_file_inside_it_count_once() {
        let mut f = Fixture::new();
        f.file("d/a.bin", 100_000).file("d/sub/b.bin", 200_000);
        let index = scanned(&f);
        let (d, b) = (at(&index, "d"), at(&index, "d/sub/b.bin"));
        let folder = of(&index, &[d]);
        assert_eq!(folder.on_disk, index.node(d).allocated);
        assert_eq!(folder.reclaimable, index.node(d).private);
        assert_eq!(of(&index, &[d, b]), folder);
        assert_eq!(of(&index, &[b, d, d]), folder);
        assert_eq!(of(&index, &[b]).on_disk, index.node(b).allocated);
        assert_eq!(of(&index, &[]), Totals::default());
    }

    #[test]
    fn two_hard_links_count_once() {
        let mut f = Fixture::new();
        f.file("a/one.bin", 300_000)
            .hardlink("a/one.bin", "b/two.bin")
            .file("b/plain.bin", 100_000);
        let index = scanned(&f);
        let (one, two, plain) = (
            at(&index, "a/one.bin"),
            at(&index, "b/two.bin"),
            at(&index, "b/plain.bin"),
        );
        let size = index.node(one).allocated;
        let both = of(&index, &[one, two]);
        assert_eq!(both.on_disk, size, "the linked file counts once");
        assert_eq!(both.reclaimable, 0);
        assert_eq!(both.shared, size);
        let folders = of(&index, &[at(&index, "a"), at(&index, "b")]);
        assert_eq!(folders.on_disk, size + index.node(plain).allocated);
        assert_eq!(folders.reclaimable, index.node(plain).private);
        assert_eq!(folders.shared, size);
    }

    #[test]
    fn a_clone_frees_only_its_private_bytes() {
        let mut f = Fixture::new();
        f.file("a/big.bin", 1_000_000)
            .clone_file("a/big.bin", "c/clone.bin");
        let index = scanned(&f);
        let clone = at(&index, "c/clone.bin");
        let node = index.node(clone);
        if !node.has(flags::CLONE) {
            // Not APFS (or no private size): nothing to check.
            eprintln!("skipped: the fixture volume made no clone");
            return;
        }
        let t = of(&index, &[clone]);
        assert_eq!(t.on_disk, node.allocated);
        assert_eq!(t.reclaimable, node.private);
        assert!(t.reclaimable < t.on_disk, "{t:?}");
        assert_eq!(t.shared, node.allocated - node.private);
        assert_eq!(t.on_disk, t.reclaimable + t.shared);
    }
}
