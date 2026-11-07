//! A generated in-memory index, for timings without a real disk.

use crate::classify::Category;
use crate::index::{Index, IndexBuilder, NodeId};
use crate::scan::attrs::{ObjType, RawEntry};
use std::path::Path;

/// About `nodes` nodes below `/System/Volumes/Data`: folders of 8 to 23
/// children, one in eight children a folder (while folders are under an
/// eighth of the nodes), names `n0000001`…, sizes 1 KB to 4 MB and mtimes
/// over about three years from a fixed seed; categories and groups spread
/// round-robin over all 17 and 26, so every scope reaches every folder (the
/// worst case for a projection's frontier). Deterministic.
pub fn generated_index(nodes: usize) -> Index {
    let mut b = IndexBuilder::new(Path::new("/System/Volumes/Data"));
    let mut state: u64 = 42;
    let mut next = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        state >> 33
    };
    let mut folders = vec![b.root()];
    let mut count = 1;
    let mut i = 0;
    while count < nodes {
        let parent = folders[i % folders.len()];
        i += 1;
        let kids = 8 + next() % 16;
        for k in 0..kids {
            let is_dir = folders.len() < nodes / 8 && k % 8 == 0;
            let kind = if is_dir { ObjType::Dir } else { ObjType::File };
            let name = format!("n{count:07}");
            let size = 1_000 + next() % 4_000_000;
            let mtime = 1_700_000_000 - (next() % 100_000_000) as i64;
            let id = b.add(parent, &entry(name.as_bytes(), kind, size, mtime), 0);
            if is_dir {
                folders.push(id);
            }
            count += 1;
        }
    }
    let mut index = b.finish();
    let ids: Vec<NodeId> = index.ids().collect();
    for (k, id) in ids.into_iter().enumerate() {
        let node = index.node_mut(id);
        node.category = Category::ALL[k % 17] as u8;
        node.group = (k % 26) as u8;
    }
    index
}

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
