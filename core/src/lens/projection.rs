//! Scope projection: the bytes of one [`Scope`]'s files at or below every
//! node, and a small cache of the last two projections.
//!
//! A projection is one pass over the ids in descending order. A child's id is
//! always greater than its parent's (the builder adds parents first and
//! [`crate::index::Index::replace_children`] appends), so that order is
//! bottom-up: a node's sum is final before it is added to its parent.

use super::{age_bucket, counts_as_file, LensCtx, Scope};
use crate::index::{flags, Index, NodeId};
use std::sync::{Arc, Mutex};

/// How many projections the cache keeps.
const CACHED: usize = 2;

/// The last [`CACHED`] projections, most recently used first, keyed by
/// [`Scope`]. A projection belongs to the index (and, for a scope with an
/// age, the `now`) it was computed from: whoever swaps or edits the index,
/// or moves `now`, calls [`ProjectionCache::clear`].
#[derive(Debug, Default)]
pub struct ProjectionCache {
    entries: Mutex<Vec<(Scope, Arc<Vec<u64>>)>>,
}

impl ProjectionCache {
    /// Drop every cached projection.
    pub fn clear(&self) {
        self.lock().clear();
    }

    /// Heap bytes held by the cached projections.
    pub fn heap_bytes(&self) -> usize {
        self.lock()
            .iter()
            .map(|(_, v)| v.capacity() * std::mem::size_of::<u64>())
            .sum()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<(Scope, Arc<Vec<u64>>)>> {
        // A panic while holding the lock leaves a valid list behind.
        self.entries.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn get(&self, scope: &Scope) -> Option<Arc<Vec<u64>>> {
        let mut entries = self.lock();
        let at = entries.iter().position(|(s, _)| s == scope)?;
        let hit = entries.remove(at);
        let value = Arc::clone(&hit.1);
        entries.insert(0, hit);
        Some(value)
    }

    fn put(&self, scope: Scope, value: Arc<Vec<u64>>) {
        let mut entries = self.lock();
        entries.retain(|(s, _)| *s != scope);
        entries.insert(0, (scope, value));
        entries.truncate(CACHED);
    }
}

/// The allocated bytes of `scope`'s files at or below every node, indexed by
/// [`NodeId::index`] (0 for removed nodes). From `ctx.cache` when it holds
/// the scope; otherwise computed and cached. The lock is not held while the
/// pass runs, so two threads may compute the same scope at once.
pub fn projected(ctx: &LensCtx, scope: &Scope) -> Arc<Vec<u64>> {
    if let Some(hit) = ctx.cache.get(scope) {
        return hit;
    }
    let value = Arc::new(project(ctx.index, scope, ctx.now));
    ctx.cache.put(*scope, Arc::clone(&value));
    value
}

/// The projection pass itself, uncached.
pub(crate) fn project(index: &Index, scope: &Scope, now: i64) -> Vec<u64> {
    let n = index.len();
    let mut sums = vec![0u64; n];
    for i in (0..n).rev() {
        let node = index.node(NodeId(i as u32));
        if node.has(flags::REMOVED) {
            // Its subtree is removed too, and nothing of it is counted.
            sums[i] = 0;
            continue;
        }
        if counts_as_file(node) {
            let bucket = match scope.age {
                Some(_) => age_bucket(now, node.mtime),
                None => 0,
            };
            if scope.matches(node, bucket) {
                sums[i] = sums[i].saturating_add(node.allocated);
            }
        }
        let s = sums[i];
        let parent = node.parent as usize;
        if s != 0 && parent < i {
            sums[parent] = sums[parent].saturating_add(s);
        }
    }
    sums
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classify::Category;
    use crate::index::IndexBuilder;
    use crate::lens::testing::entry;
    use crate::scan::attrs::ObjType;
    use std::path::Path;
    use std::time::Instant;

    /// About `nodes` nodes: folders of 8 to 23 children, nested 6 deep below
    /// 64 top-level folders, one in eight children a folder; categories and
    /// groups spread over all 17 and 26.
    fn generated(nodes: usize) -> Index {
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

    #[test]
    fn projection_counts_only_live_matching_files() {
        let index = generated(5_000);
        let scope = Scope::category(Category::Developer);
        let sums = project(&index, &scope, 0);
        let expect: u64 = index
            .ids()
            .map(|id| index.node(id))
            .filter(|n| counts_as_file(n) && n.category == Category::Developer as u8)
            .map(|n| n.allocated)
            .sum();
        assert_eq!(sums[0], expect);
        let all = project(&index, &Scope::all(), 0);
        assert_eq!(all[0], index.node(index.root()).allocated);
    }

    #[test]
    #[ignore = "release timing: cargo test --release -p grain-core --features testkit projection_pass -- --ignored"]
    fn projection_pass_2_5m_nodes_under_40ms() {
        let index = generated(2_500_000);
        assert!(index.len() >= 2_500_000);
        let scopes = [
            Scope::category(Category::Developer),
            Scope {
                age: Some(2),
                ..Scope::all()
            },
        ];
        for scope in scopes {
            let mut best = f64::MAX;
            let mut root = 0;
            for _ in 0..5 {
                let t = Instant::now();
                let sums = project(&index, &scope, 1_700_000_000);
                best = best.min(t.elapsed().as_secs_f64() * 1e3);
                root = sums[0];
            }
            eprintln!(
                "projection of {} nodes ({scope:?}): best of 5 {best:.1} ms, root {root}",
                index.len()
            );
            assert!(best < 40.0, "projection took {best:.1} ms");
        }
    }
}
