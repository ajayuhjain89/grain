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
//!
//! That pass reads every node, about 10–16 ms at 2.66M nodes, and a level's
//! first layout can need a dozen projections (the safety of each block of a
//! virtual level lists that block's level). So the index is read once per
//! index into a [`FileTable`]: the counted files grouped by (category,
//! group), and the folders in descending order. A projection then visits
//! only its scope's files and the folders ([`projected`]), with the same
//! result as the full pass (`project`, kept in the tests as the reference).

use super::{
    age_bucket, category_bit, counts_as_file, AgeSums, GroupSums, Lens, LensCtx, Scope, View,
    AGE_BUCKETS, GROUP_SLOTS,
};
use crate::classify::Category;
use crate::index::{flags, Index, NodeId};
use crate::safety::Safety;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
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
    entries: Mutex<Vec<(Scope, Arc<Projection>)>>,
    contained: Mutex<Option<Arc<Vec<u32>>>>,
    safety: Mutex<HashMap<View, Option<Safety>>>,
    groups: Mutex<Option<Arc<GroupSums>>>,
    ages: Mutex<Option<Arc<AgeSums>>>,
    table: Mutex<Option<Arc<FileTable>>>,
    app_set: Mutex<Option<Arc<super::apps::AppSet>>>,
    /// The last [`CACHED_COUNTS`] file counts, most recently used first.
    counts: Mutex<Vec<(Scope, Arc<FileCounts>)>>,
}

/// How many [`FileCounts`] the cache keeps.
const CACHED_COUNTS: usize = 4;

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
        *guard(&self.table) = None;
        *guard(&self.app_set) = None;
        guard(&self.counts).clear();
    }

    /// Heap bytes held by the cached projections and category masks.
    pub fn heap_bytes(&self) -> usize {
        let projections: usize = guard(&self.entries)
            .iter()
            .map(|(_, v)| v.heap_bytes())
            .sum();
        let masks = guard(&self.contained)
            .as_ref()
            .map_or(0, |v| v.capacity() * std::mem::size_of::<u32>());
        let table = guard(&self.table).as_ref().map_or(0, |t| t.heap_bytes());
        let counts: usize = guard(&self.counts)
            .iter()
            .map(|(_, v)| v.folders.capacity() * std::mem::size_of::<u32>())
            .sum();
        projections + masks + table + counts
    }

    fn get(&self, scope: &Scope) -> Option<Arc<Projection>> {
        let mut entries = guard(&self.entries);
        let at = entries.iter().position(|(s, _)| s == scope)?;
        let hit = entries.remove(at);
        let value = Arc::clone(&hit.1);
        entries.insert(0, hit);
        Some(value)
    }

    fn put(&self, scope: Scope, value: Arc<Projection>) {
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

    /// The cached apps of the Apps category ([`super::apps`]), found with
    /// `find` when missing. The lock is held while `find` runs, so two
    /// threads asking at once (the warm and a layout) find them once, the
    /// second waiting for the first (final review 2, M6); `find` never asks
    /// for the app set itself.
    pub(crate) fn app_set_or(
        &self,
        find: impl FnOnce() -> super::apps::AppSet,
    ) -> Arc<super::apps::AppSet> {
        let mut slot = guard(&self.app_set);
        if let Some(hit) = slot.as_ref() {
            return Arc::clone(hit);
        }
        let set = Arc::new(find());
        *slot = Some(Arc::clone(&set));
        set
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

/// The allocated bytes of `scope`'s files at or below every node
/// ([`Projection::get`]). From `ctx.cache` when it holds the scope;
/// otherwise computed from the index's [`FileTable`] and cached. The lock is
/// not held while it is computed, so two threads may compute the same scope
/// at once.
pub fn projected(ctx: &LensCtx, scope: &Scope) -> Arc<Projection> {
    if let Some(hit) = ctx.cache.get(scope) {
        return hit;
    }
    let value = Arc::new(Projection::new(file_table(ctx), *scope, ctx.now));
    ctx.cache.put(*scope, Arc::clone(&value));
    value
}

/// The number of `scope`'s files at or below every node
/// ([`FileCounts::get`]): what the inspector's Items counts for a subtree
/// in a scope, without walking it. From `ctx.cache` when it holds the
/// scope; otherwise one pass over the scope's files and the folders of the
/// index's [`FileTable`], cached.
pub fn counted(ctx: &LensCtx, scope: &Scope) -> Arc<FileCounts> {
    {
        let mut entries = guard(&ctx.cache.counts);
        if let Some(at) = entries.iter().position(|(s, _)| s == scope) {
            let hit = entries.remove(at);
            let value = Arc::clone(&hit.1);
            entries.insert(0, hit);
            return value;
        }
    }
    let value = Arc::new(FileCounts::new(file_table(ctx), *scope));
    let mut entries = guard(&ctx.cache.counts);
    entries.retain(|(s, _)| s != scope);
    entries.insert(0, (*scope, Arc::clone(&value)));
    entries.truncate(CACHED_COUNTS);
    value
}

/// Group slots per category in a [`FileTable`]: the mask groups, then one
/// for group ids no mask can hold (counted by category and age, in no
/// scope).
const SLOT_GROUPS: usize = GROUP_SLOTS + 1;
/// Slots in a [`FileTable`]: one per (category, group).
const SLOTS: usize = 17 * SLOT_GROUPS;
const NONE: u32 = u32::MAX;

/// The index read once for projections. The counted files a scope can
/// hold, by (category, group) slot, as columns: the folder each file's bytes
/// go to, its bytes and its age bucket. The folders sums move up through,
/// numbered in descending id order (so a folder's parent has a higher
/// number). And the file bytes per category, per (category, group) and per
/// (age, category). Built from one index and one `now` (the ages): cleared
/// with the rest of [`ProjectionCache`]. About 13 bytes per file and 8 per
/// folder.
#[derive(Debug)]
pub struct FileTable {
    /// Per file, slot by slot (`category.index() * SLOT_GROUPS + group`):
    /// the number of the folder its bytes are added to (its parent's; its
    /// own for a file with children, never seen in a scan), `NONE` when
    /// that folder is removed.
    file_folder: Vec<u32>,
    /// Per file: its allocated bytes.
    file_bytes: Vec<u64>,
    /// Per file: its [`age_bucket`] at the table's `now`.
    file_age: Vec<u8>,
    /// Where each slot starts in the file columns; `SLOTS + 1` entries.
    starts: Vec<u32>,
    /// Per folder number: the folder's id (live nodes with children; a
    /// removed folder holds nothing, as in a full pass), descending.
    folder_ids: Vec<u32>,
    /// Per folder number: its parent's folder number, `NONE` at the root.
    folder_parent: Vec<u32>,
    pub(crate) categories: [u64; 17],
    pub(crate) groups: GroupSums,
    pub(crate) ages: AgeSums,
}

/// The cached [`FileTable`] of `ctx`'s index, built on first use (two
/// passes over the nodes). Built under the lock, so threads asking at once
/// build it once (final review 2, M6); the build reads only the index.
pub fn file_table(ctx: &LensCtx) -> Arc<FileTable> {
    let mut slot = guard(&ctx.cache.table);
    if let Some(hit) = slot.as_ref() {
        return Arc::clone(hit);
    }
    let table = Arc::new(FileTable::build(ctx.index, ctx.now));
    *slot = Some(Arc::clone(&table));
    table
}

/// Read `ctx`'s index into its [`FileTable`] and per-index sums now, and
/// find the safety level of every virtual block of the three lens roots
/// (each lists that block's level), so the first layout after a load or a
/// change does none of it. The engine calls this while installing or
/// changing an index, before the name index starts building on every core;
/// about 30 ms at 2.66M nodes.
pub fn warm(ctx: &LensCtx) {
    let table = file_table(ctx);
    ctx.cache.groups_or(|| table.groups);
    ctx.cache.ages_or(|| table.ages);
    for lens in [Lens::Type, Lens::App, Lens::Age] {
        let root = super::list(ctx, &View::Root(lens), super::Names::Defer);
        for e in root.entries.iter().filter(|e| e.node.is_none()) {
            super::filter::safety_of(ctx, e);
        }
    }
}

impl FileTable {
    /// One pass over the nodes in descending order (folders, slots, sums),
    /// then one over the files in ascending order filling their columns.
    pub fn build(index: &Index, now: i64) -> FileTable {
        let n = index.len();
        let mut slot_of = vec![u16::MAX; n];
        let mut counts = vec![0u32; SLOTS];
        let mut folder_of = vec![NONE; n];
        let mut folder_ids: Vec<u32> = Vec::new();
        let mut categories = [0u64; 17];
        let mut groups = [[0u64; GROUP_SLOTS]; 17];
        let mut ages = [[0u64; 17]; AGE_BUCKETS];
        for i in (0..n).rev() {
            let node = index.node(NodeId(i as u32));
            if node.first_child != NONE && !node.has(flags::REMOVED) {
                folder_of[i] = folder_ids.len() as u32;
                folder_ids.push(i as u32);
            }
            if !counts_as_file(node) {
                continue;
            }
            let Some(c) = Category::from_u8(node.category) else {
                continue;
            };
            let g = usize::from(node.group).min(GROUP_SLOTS);
            let slot = c.index() * SLOT_GROUPS + g;
            slot_of[i] = slot as u16;
            counts[slot] += 1;
            let bytes = node.allocated;
            let category = &mut categories[c.index()];
            *category = category.saturating_add(bytes);
            if let Some(sum) = groups[c.index()].get_mut(g) {
                *sum = sum.saturating_add(bytes);
            }
            let age = &mut ages[usize::from(age_bucket(now, node.mtime))][c.index()];
            *age = age.saturating_add(bytes);
        }
        let mut starts = Vec::with_capacity(SLOTS + 1);
        let mut at = 0u32;
        for count in &counts {
            starts.push(at);
            at += count;
        }
        starts.push(at);
        let files = at as usize;
        let mut next = starts.clone();
        let mut file_folder = vec![NONE; files];
        let mut file_bytes = vec![0u64; files];
        let mut file_age = vec![0u8; files];
        for (i, &slot) in slot_of.iter().enumerate() {
            if slot == u16::MAX {
                continue;
            }
            let node = index.node(NodeId(i as u32));
            let at = &mut next[usize::from(slot)];
            let j = *at as usize;
            *at += 1;
            file_folder[j] = if folder_of[i] != NONE {
                folder_of[i]
            } else if (node.parent as usize) < i {
                folder_of[node.parent as usize]
            } else {
                NONE
            };
            file_bytes[j] = node.allocated;
            file_age[j] = age_bucket(now, node.mtime);
        }
        let folder_parent = folder_ids
            .iter()
            .map(|&id| {
                let parent = index.node(NodeId(id)).parent;
                if parent < id {
                    folder_of[parent as usize]
                } else {
                    NONE
                }
            })
            .collect();
        FileTable {
            file_folder,
            file_bytes,
            file_age,
            starts,
            folder_ids,
            folder_parent,
            categories,
            groups,
            ages,
        }
    }

    /// Heap bytes held.
    pub fn heap_bytes(&self) -> usize {
        self.file_folder.capacity() * 4
            + self.file_bytes.capacity() * 8
            + self.file_age.capacity()
            + self.starts.capacity() * 4
            + self.folder_ids.capacity() * 4
            + self.folder_parent.capacity() * 4
    }

    /// The file column ranges of `scope`'s (category, group) slots; their
    /// age is not looked at.
    fn matched(&self, scope: &Scope) -> Vec<std::ops::Range<usize>> {
        let mut slots = Vec::new();
        for c in scope.categories() {
            let mask = scope.groups[c.index()];
            for g in (0..GROUP_SLOTS).filter(|&g| mask & super::group_bit(g as u8) != 0) {
                let slot = c.index() * SLOT_GROUPS + g;
                slots.push(self.starts[slot] as usize..self.starts[slot + 1] as usize);
            }
        }
        slots
    }

    /// The number of `scope`'s files (every one, with bytes or not), as
    /// the inspector counts a whole-index scope.
    pub fn count(&self, scope: &Scope) -> u64 {
        self.matched(scope)
            .into_iter()
            .map(|r| match scope.age {
                None => r.len() as u64,
                Some(b) => self.file_age[r].iter().filter(|&&a| a == b).count() as u64,
            })
            .sum()
    }

    /// The number of folder `id`, if it is a live node with children.
    fn folder(&self, id: NodeId) -> Option<usize> {
        // Descending: search for the reversed order.
        self.folder_ids
            .binary_search_by(|probe| id.0.cmp(probe))
            .ok()
    }
}

/// One scope's bytes at or below every node of an index: the same numbers
/// as the full pass (`project`, the tests' reference), kept per folder only (a file's are its
/// own bytes when it is in the scope).
#[derive(Debug)]
pub struct Projection {
    table: Arc<FileTable>,
    scope: Scope,
    now: i64,
    /// Per folder number of `table`.
    folders: Vec<u64>,
}

impl Projection {
    /// `scope`'s sums over the index `table` was built from: its files'
    /// bytes added to their folders, then one pass moving the folders' sums
    /// up. Reads the table only.
    pub fn new(table: Arc<FileTable>, scope: Scope, now: i64) -> Projection {
        let files: usize = table.matched(&scope).iter().map(|r| r.len()).sum();
        // A small scope fills few folders: move sums up from those alone,
        // in ascending folder numbers (children before parents). A larger
        // one moves them through every folder, which is faster from about
        // one file per 64 folders (a heap step and its ancestors cost that
        // many folder steps).
        let sparse = files.saturating_mul(64) < table.folder_ids.len();
        Projection::new_as(table, scope, now, sparse)
    }

    /// [`Projection::new`], moving sums up from the filled folders alone
    /// (`sparse`) or through every folder.
    fn new_as(table: Arc<FileTable>, scope: Scope, now: i64, sparse: bool) -> Projection {
        let mut folders = vec![0u64; table.folder_ids.len()];
        let matched = table.matched(&scope);
        let mut filled: Vec<Reverse<u32>> = Vec::new();
        for range in matched {
            let to = &table.file_folder[range.clone()];
            let bytes = &table.file_bytes[range.clone()];
            let age = &table.file_age[range];
            for j in 0..to.len() {
                if to[j] == NONE || bytes[j] == 0 || !scope.age.is_none_or(|b| b == age[j]) {
                    continue;
                }
                let sum = &mut folders[to[j] as usize];
                if sparse && *sum == 0 {
                    filled.push(Reverse(to[j]));
                }
                *sum = sum.saturating_add(bytes[j]);
            }
        }
        if sparse {
            // Every folder in the heap holds bytes, and enters it once: when
            // its sum leaves 0.
            let mut heap = BinaryHeap::from(filled);
            while let Some(Reverse(k)) = heap.pop() {
                let parent = table.folder_parent[k as usize];
                if parent != NONE {
                    let s = folders[k as usize];
                    let sum = &mut folders[parent as usize];
                    if *sum == 0 {
                        heap.push(Reverse(parent));
                    }
                    *sum = sum.saturating_add(s);
                }
            }
        } else {
            for k in 0..folders.len() {
                let s = folders[k];
                let parent = table.folder_parent[k];
                if s != 0 && parent != NONE {
                    let sum = &mut folders[parent as usize];
                    *sum = sum.saturating_add(s);
                }
            }
        }
        Projection {
            table,
            scope,
            now,
            folders,
        }
    }

    /// The scope's bytes at or below `id` in `index`, the index the table
    /// was built from (0 for a removed node or one out of range).
    pub fn get(&self, index: &Index, id: NodeId) -> u64 {
        let Some(node) = index.try_node(id) else {
            return 0;
        };
        if node.first_child != NONE {
            if let Some(k) = self.table.folder(id) {
                return self.folders[k];
            }
        }
        let bucket = match self.scope.age {
            Some(_) => age_bucket(self.now, node.mtime),
            None => 0,
        };
        if counts_as_file(node) && self.scope.matches(node, bucket) {
            node.allocated
        } else {
            0
        }
    }

    /// The live nodes with children holding bytes of the scope, with those
    /// bytes, in descending id order: [`Projection::get`] of each, without
    /// looking any up.
    pub fn filled_folders(&self) -> impl Iterator<Item = (NodeId, u64)> + '_ {
        self.table
            .folder_ids
            .iter()
            .zip(&self.folders)
            .filter(|&(_, &bytes)| bytes > 0)
            .map(|(&id, &bytes)| (NodeId(id), bytes))
    }

    /// Heap bytes held (the table is counted on its own).
    pub fn heap_bytes(&self) -> usize {
        self.folders.capacity() * std::mem::size_of::<u64>()
    }
}

/// One scope's file count at or below every folder of an index (every
/// file of the scope, with bytes or not, as the inspector's Items counts):
/// [`Projection`]'s pass with a count for the bytes.
#[derive(Debug)]
pub struct FileCounts {
    table: Arc<FileTable>,
    scope: Scope,
    /// Per folder number of `table`.
    folders: Vec<u32>,
}

impl FileCounts {
    fn new(table: Arc<FileTable>, scope: Scope) -> FileCounts {
        let mut folders = vec![0u32; table.folder_ids.len()];
        for range in table.matched(&scope) {
            let to = &table.file_folder[range.clone()];
            let age = &table.file_age[range];
            for j in 0..to.len() {
                if to[j] != NONE && scope.age.is_none_or(|b| b == age[j]) {
                    folders[to[j] as usize] += 1;
                }
            }
        }
        for k in 0..folders.len() {
            let c = folders[k];
            let parent = table.folder_parent[k];
            if c != 0 && parent != NONE {
                folders[parent as usize] += c;
            }
        }
        FileCounts {
            table,
            scope,
            folders,
        }
    }

    /// The scope's files at or below `id` in `index`, the index the table
    /// was built from (0 for a removed node or one out of range).
    pub fn get(&self, index: &Index, id: NodeId, now: i64) -> u64 {
        let Some(node) = index.try_node(id) else {
            return 0;
        };
        if node.first_child != NONE {
            if let Some(k) = self.table.folder(id) {
                return u64::from(self.folders[k]);
            }
        }
        let bucket = match self.scope.age {
            Some(_) => age_bucket(now, node.mtime),
            None => 0,
        };
        u64::from(counts_as_file(node) && self.scope.matches(node, bucket))
    }
}

/// The projection as one pass over every node, uncached: the reference
/// [`FileTable::project`] is tested against.
#[cfg(test)]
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

    /// The scopes the equivalence tests try: everything, nothing, one
    /// category, one group, a mixed mask, and ages.
    fn scopes() -> Vec<Scope> {
        let mut mixed = Scope::none();
        mixed.groups[Category::Apps.index()] = 0b1011;
        mixed.groups[Category::Videos.index()] = crate::lens::ALL_GROUPS;
        vec![
            Scope::all(),
            Scope::none(),
            Scope::category(Category::Developer),
            Scope::group(Category::Photos, 3),
            Scope::group(Category::Audio, 0),
            mixed,
            Scope {
                age: Some(2),
                ..Scope::all()
            },
            Scope {
                age: Some(0),
                ..Scope::group(Category::Documents, 5)
            },
        ]
    }

    /// A generated index with removed subtrees, a removed file, hard-link
    /// second sightings and groups no mask holds.
    fn edited(nodes: usize) -> Index {
        let mut index = generated(nodes);
        let ids: Vec<NodeId> = index.ids().collect();
        for (k, &id) in ids.iter().enumerate() {
            let node = index.node_mut(id);
            match k % 997 {
                5 => node.flags |= flags::REMOVED,
                11 => node.flags |= flags::HARDLINK_DUP,
                17 => node.group = 40,
                _ => {}
            }
        }
        // A whole subtree removed, as a trash leaves it.
        let folder = ids
            .iter()
            .copied()
            .find(|&id| id.0 > 100 && index.node(id).is_dir())
            .unwrap();
        let mut stack = vec![folder];
        while let Some(id) = stack.pop() {
            index.node_mut(id).flags |= flags::REMOVED;
            stack.extend(index.children(id).collect::<Vec<_>>());
        }
        // Folders removed while what they hold is not (as a pass sees them
        // before every child is marked).
        let marked: Vec<NodeId> = ids
            .iter()
            .copied()
            .filter(|&id| {
                let n = index.node(id);
                n.is_dir() && !n.has(flags::REMOVED) && n.first_child != NONE
            })
            .step_by(97)
            .collect();
        for id in marked {
            index.node_mut(id).flags |= flags::REMOVED;
        }
        index
    }

    /// Every node's bytes in `p`.
    fn all_of(p: &Projection, index: &Index) -> Vec<u64> {
        (0..index.len() as u32 + 2)
            .map(|i| p.get(index, NodeId(i)))
            .collect()
    }

    #[test]
    fn file_table_projections_match_the_full_pass() {
        let index = edited(20_000);
        let now = 1_700_000_000;
        let table = Arc::new(FileTable::build(&index, now));
        for scope in scopes() {
            let mut expect = project(&index, &scope, now);
            expect.extend([0, 0]);
            let got = Projection::new(Arc::clone(&table), scope, now);
            assert_eq!(all_of(&got, &index), expect, "{scope:?}");
            for sparse in [false, true] {
                let got = Projection::new_as(Arc::clone(&table), scope, now, sparse);
                assert_eq!(all_of(&got, &index), expect, "{scope:?}, sparse {sparse}");
            }
        }
    }

    #[test]
    fn file_table_sums_match_counting_every_node() {
        let index = edited(20_000);
        let w = crate::lens::testing::World::new(index);
        let ctx = w.ctx();
        let sums = crate::lens::Sums::new(&ctx);
        let table = FileTable::build(&w.index, ctx.now);
        assert_eq!(
            table.categories,
            crate::classify::category_totals(&w.index).into_iter().fold(
                [0u64; 17],
                |mut a, (c, b)| {
                    a[c.index()] = b;
                    a
                }
            )
        );
        assert_eq!(table.groups, sums.count_groups());
        assert_eq!(table.ages, sums.count_ages());
    }

    #[test]
    fn warm_fills_the_cache_and_clear_empties_it() {
        let w = crate::lens::testing::World::new(generated(2_000));
        let ctx = w.ctx();
        warm(&ctx);
        let table = guard(&ctx.cache.table).clone().expect("built");
        assert!(guard(&ctx.cache.groups).is_some());
        assert!(guard(&ctx.cache.ages).is_some());
        assert!(Arc::ptr_eq(&table, &file_table(&ctx)));
        assert!(ctx.cache.heap_bytes() >= table.heap_bytes());
        // Every lens root's blocks have their safety: the first layout of a
        // root lists nothing more.
        for lens in [Lens::Type, Lens::App, Lens::Age] {
            let root = crate::lens::children(&ctx, &View::Root(lens));
            assert!(!root.entries.is_empty());
            for e in &root.entries {
                assert!(crate::lens::safety_known(&ctx, e), "{lens:?}: {}", e.name);
            }
        }
        ctx.cache.clear();
        assert!(guard(&ctx.cache.table).is_none());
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
