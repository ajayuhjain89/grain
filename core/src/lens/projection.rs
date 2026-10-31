//! Scope projection: the bytes of one [`Scope`]'s files at or below every
//! node, and a small cache of the last two projections, plus what the lens
//! functions ask for again and again: the file bytes per (category, group)
//! and per (age, category), the categories held below every node, and the
//! safety level of virtual levels.
//!
//! A projection is one pass over the ids in descending order. A child's id is
//! always greater than its parent's (the builder adds parents first and
//! [`crate::index::Index::replace_children`] appends), so that order is
//! bottom-up: a node's sum is final before it is added to its parent.

use super::{age_bucket, category_bit, counts_as_file, AgeSums, GroupSums, LensCtx, Scope, View};
use crate::classify::Category;
use crate::index::{flags, Index, NodeId};
use crate::safety::Safety;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

/// How many projections the cache keeps.
const CACHED: usize = 2;

/// The last [`CACHED`] projections, most recently used first, keyed by
/// [`Scope`]; the per-index totals behind every virtual level; the
/// categories below every node ([`contained_categories`]); and the safety
/// level of every virtual level asked about
/// ([`super::filter::view_safety`]). All of it belongs to the index (and,
/// for a scope with an age, the `now`) it was computed from: whoever swaps
/// or edits the index, or moves `now`, calls [`ProjectionCache::clear`].
#[derive(Debug, Default)]
pub struct ProjectionCache {
    entries: Mutex<Vec<(Scope, Arc<Vec<u64>>)>>,
    contained: Mutex<Option<Arc<Vec<u32>>>>,
    safety: Mutex<HashMap<View, Option<Safety>>>,
    groups: Mutex<Option<Arc<GroupSums>>>,
    ages: Mutex<Option<Arc<AgeSums>>>,
}

/// A guard that survives a poisoned lock: a panic while holding one of the
/// cache's locks leaves a valid value behind.
fn guard<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl ProjectionCache {
    /// Drop everything cached.
    pub fn clear(&self) {
        guard(&self.entries).clear();
        *guard(&self.contained) = None;
        guard(&self.safety).clear();
        *guard(&self.groups) = None;
        *guard(&self.ages) = None;
    }

    /// Heap bytes held by the cached projections and category masks.
    pub fn heap_bytes(&self) -> usize {
        let projections: usize = guard(&self.entries)
            .iter()
            .map(|(_, v)| v.capacity() * std::mem::size_of::<u64>())
            .sum();
        let masks = guard(&self.contained)
            .as_ref()
            .map_or(0, |v| v.capacity() * std::mem::size_of::<u32>());
        projections + masks
    }

    fn get(&self, scope: &Scope) -> Option<Arc<Vec<u64>>> {
        let mut entries = guard(&self.entries);
        let at = entries.iter().position(|(s, _)| s == scope)?;
        let hit = entries.remove(at);
        let value = Arc::clone(&hit.1);
        entries.insert(0, hit);
        Some(value)
    }

    fn put(&self, scope: Scope, value: Arc<Vec<u64>>) {
        let mut entries = guard(&self.entries);
        entries.retain(|(s, _)| *s != scope);
        entries.insert(0, (scope, value));
        entries.truncate(CACHED);
    }

    /// The cached safety of virtual level `view`, if computed.
    pub(crate) fn safety_of(&self, view: &View) -> Option<Option<Safety>> {
        guard(&self.safety).get(view).copied()
    }

    pub(crate) fn put_safety(&self, view: View, level: Option<Safety>) {
        guard(&self.safety).insert(view, level);
    }

    /// The cached file bytes per category and group, computed with `count`
    /// when missing. The lock is not held while `count` runs.
    pub(crate) fn groups_or(&self, count: impl FnOnce() -> GroupSums) -> Arc<GroupSums> {
        if let Some(hit) = guard(&self.groups).as_ref() {
            return Arc::clone(hit);
        }
        let sums = Arc::new(count());
        *guard(&self.groups) = Some(Arc::clone(&sums));
        sums
    }

    /// [`ProjectionCache::groups_or`] for the bytes per age bucket.
    pub(crate) fn ages_or(&self, count: impl FnOnce() -> AgeSums) -> Arc<AgeSums> {
        if let Some(hit) = guard(&self.ages).as_ref() {
            return Arc::clone(hit);
        }
        let sums = Arc::new(count());
        *guard(&self.ages) = Some(Arc::clone(&sums));
        sums
    }
}

/// The categories of the files with bytes at or below every node, as masks
/// (bit [`Category::index`]), indexed by [`NodeId::index`] (0 for removed
/// nodes). One pass, cached in `ctx.cache` until it is cleared.
pub fn contained_categories(ctx: &LensCtx) -> Arc<Vec<u32>> {
    if let Some(hit) = guard(&ctx.cache.contained).as_ref() {
        return Arc::clone(hit);
    }
    let index = ctx.index;
    let n = index.len();
    let mut masks = vec![0u32; n];
    for i in (0..n).rev() {
        let node = index.node(NodeId(i as u32));
        if node.has(flags::REMOVED) {
            masks[i] = 0;
            continue;
        }
        if counts_as_file(node) && node.allocated > 0 {
            if let Some(c) = Category::from_u8(node.category) {
                masks[i] |= category_bit(c);
            }
        }
        let m = masks[i];
        let parent = node.parent as usize;
        if m != 0 && parent < i {
            masks[parent] |= m;
        }
    }
    let masks = Arc::new(masks);
    *guard(&ctx.cache.contained) = Some(Arc::clone(&masks));
    masks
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
    use crate::lens::testing::generated;
    use std::time::Instant;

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
