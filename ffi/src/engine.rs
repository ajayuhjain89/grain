//! The [`Engine`] object: the loaded index and everything derived from it,
//! one generation at a time.
//!
//! State is `RwLock<Option<Arc<Loaded>>>`. A scan or a snapshot load builds a
//! whole new [`Loaded`] and swaps it in with the next generation number, so a
//! call that is running keeps the `Arc` of the generation it started with.
//! Inside a generation, the index changes only through trash, folder
//! refreshes (Task 20) and live updates (`crate::live`), under
//! [`Loaded::content`]'s write lock; each such change bumps
//! [`Content::version`].
//!
//! Lock order: the live apply lock (`crate::live`) first; then
//! `during_scan`; the state lock is held only to clone the `Arc` (or to
//! install); then a generation's `content` lock; then its small mutexes
//! (views, caches), and the over-time mutexes (`crate::over_time`), which
//! never take a content lock themselves. Nothing takes `content` twice on
//! one thread. Idle
//! compaction installs a generation while holding the old one's content
//! read lock: nothing takes a content lock while holding the state lock.

#![deny(unsafe_code)]

use crate::{checked, guard_ffi, DiskInfo, EngineConfig, FfiError, LoadInfo};
use grain_core::accounting::{self, Accounting, Container};
use grain_core::actions::History;
use grain_core::classify::Category;
use grain_core::index::derived::Derived;
use grain_core::index::{Index, IndexBuilder};
use grain_core::lens::{Children, DiskTotals, Entry, Lens, LensCtx, ProjectionCache, View};
use grain_core::scan::{self, CancelToken, NoProgress, ScanOptions};
use grain_core::search::SearchIndex;
use grain_core::{classify, store, GrainError};
use std::collections::HashMap;
use std::io::{ErrorKind, Read};
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
#[cfg(feature = "test-hooks")]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::thread::JoinHandle;
use std::time::{SystemTime, UNIX_EPOCH};

/// The name shown for the disk when the container doesn't name it, and in
/// fixture mode.
const DEFAULT_DISK_NAME: &str = "Macintosh HD";

/// The engine. One per app; every method may be called from any thread.
#[derive(uniffi::Object)]
pub struct Engine {
    pub(crate) shared: Arc<Shared>,
}

/// What the engine and its background threads share.
pub(crate) struct Shared {
    pub(crate) config: Config,
    pub(crate) state: RwLock<Option<Arc<Loaded>>>,
    /// The last generation handed out; 0 before the first load.
    pub(crate) generation: AtomicU64,
    /// The next view id. Never reset, so a view id from an earlier
    /// generation is never reused (see [`ViewRegistry`]).
    pub(crate) next_view: AtomicU64,
    /// The user's home, for `~` in paths.
    pub(crate) home: Option<String>,
    /// The running scan's cancel token; `None` when no scan runs.
    pub(crate) scan: Mutex<Option<CancelToken>>,
    /// The trashes and Put backs recorded while a scan runs (`Some` from its
    /// start until its index is installed or it fails), applied to its
    /// index before it replaces the one they changed. Lock order: this,
    /// then `state`.
    pub(crate) during_scan: Mutex<Option<Vec<crate::trash::ScanChange>>>,
    /// The debounced snapshot save after a trash or a refresh.
    pub(crate) saver: Arc<crate::trash::Debounce>,
    /// Test hook: progress blocks until the scan is cancelled.
    #[cfg(feature = "test-hooks")]
    pub(crate) hold_scan: AtomicBool,
    /// Test hook: search-index builds wait until this is false.
    #[cfg(feature = "test-hooks")]
    pub(crate) hold_search: AtomicBool,
    /// Everything Suggestions, Junk files and Settings › Cleanup read that
    /// isn't the index: the rules, the overrides, the tools and Spotlight
    /// (see `crate::reclaim`).
    pub(crate) reclaim: crate::reclaim::ReclaimShared,
    /// The duplicate check and its hash cache (see `crate::dupes`).
    pub(crate) dupes: crate::dupes::DupesShared,
    /// Your category rules (see `crate::categories`).
    pub(crate) rules: crate::categories::RulesShared,
    /// Live updates: their state, timers and clock (see `crate::live`).
    pub(crate) live: crate::live::LiveShared,
    /// History, activity, Storage Health and notifications (see
    /// `crate::over_time`).
    pub(crate) over_time: crate::over_time::OverTimeShared,
}

/// [`EngineConfig`] with paths.
#[derive(Debug, Clone)]
pub(crate) struct Config {
    pub(crate) data_dir: Option<PathBuf>,
    pub(crate) fixture_root: Option<PathBuf>,
    /// Demo mode (see `crate::demo`): fixture mode's rules (no snapshot
    /// saved, no `diskutil`), over the made-up disk.
    pub(crate) demo: bool,
}

impl Config {
    pub(crate) fn fixture(&self) -> bool {
        self.fixture_root.is_some() || self.demo
    }

    /// Grain's folder: the data dir, else
    /// `~/Library/Application Support/Grain` (`None` without a home).
    pub(crate) fn support_dir(&self) -> Option<PathBuf> {
        match &self.data_dir {
            Some(d) => Some(d.clone()),
            None => store::app_support_dir().ok(),
        }
    }
}

/// One generation: an index and everything derived from it.
pub(crate) struct Loaded {
    pub(crate) generation: u64,
    pub(crate) content: RwLock<Content>,
    /// The name index; `None` until its first build finishes.
    pub(crate) search: RwLock<Option<Arc<SearchIndex>>>,
    pub(crate) views: Mutex<ViewRegistry>,
    /// The lens projections of `content`; cleared whenever it changes.
    pub(crate) projections: ProjectionCache,
    /// Lists and details of `content`; cleared whenever it changes.
    pub(crate) caches: Caches,
    /// The prefetch queue (see `map::prefetch`).
    pub(crate) prefetch: Mutex<PrefetchQueue>,
    /// What the junk pass found over `content`, per content version.
    pub(crate) reclaim_base: Mutex<Option<Arc<crate::reclaim::Base>>>,
    /// The suggestions over that, per content version and overrides.
    pub(crate) reclaim: Mutex<Option<Arc<crate::reclaim::Reclaim>>>,
    /// The smart layer (see `crate::relevance`); kept across content
    /// versions, so a build after a trash uses the last one while a new one
    /// is computed.
    pub(crate) smart: Mutex<Option<Arc<crate::relevance::Smart>>>,
    /// The last complete duplicate check of this generation (see
    /// `crate::dupes`); `None` until one is done.
    pub(crate) dupes: Mutex<Option<Arc<crate::dupes::DupesState>>>,
}

/// The views waiting to be prefetched, and whether a thread works on them.
#[derive(Debug, Default)]
pub(crate) struct PrefetchQueue {
    pub(crate) pending: Option<Vec<u64>>,
    pub(crate) running: bool,
}

/// How many levels' entries [`Caches::lists`] keeps.
const LISTS_CACHED: usize = 24;
/// The heap bytes [`Caches::lists`] keeps at most: an entry is 144 bytes plus
/// its name, so a level of a 200,000-child folder is about 32 MB and 24 of
/// them would be 780 MB. The newest level stays even when it alone is larger.
const LISTS_BUDGET: usize = 64 << 20;
/// How many sorted lists [`Caches::sorted`] keeps (each can be 200,000
/// entries).
const SORTED_CACHED: usize = 4;
/// How many inspector details [`Caches::details`] keeps.
const DETAILS_CACHED: usize = 64;

/// What [`Caches::sorted`] is keyed by: the content version, the view id,
/// the sort, the direction and the filter.
pub(crate) type SortedKey = (
    u64,
    u64,
    grain_core::lens::pages::SortBy,
    bool,
    grain_core::lens::Filter,
);

/// What a detail was asked for: a view, or a node seen whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DetailKey {
    View(u64),
    Node(u32),
}

/// Results that are costly to compute and asked for again: the entries of a
/// level (layout, prefetch), sorted lists (the list view's pages) and the
/// inspector's details. Every key holds the content version it was computed
/// from; entries are put while that content's read lock is held, and a
/// writer clears everything under its write lock, so nothing stale survives.
pub(crate) struct Caches {
    pub(crate) lists: Mutex<Lru<(u64, View), Arc<Children>>>,
    pub(crate) sorted: Mutex<Lru<SortedKey, Arc<Vec<Entry>>>>,
    pub(crate) details: Mutex<Lru<(u64, DetailKey), crate::Detail>>,
}

impl Caches {
    fn new() -> Caches {
        Caches::with_lists_budget(LISTS_BUDGET)
    }

    /// [`Caches::new`] with `budget` heap bytes for the levels' entries.
    fn with_lists_budget(budget: usize) -> Caches {
        Caches {
            lists: Mutex::new(Lru::with_budget(LISTS_CACHED, budget)),
            sorted: Mutex::new(Lru::new(SORTED_CACHED)),
            details: Mutex::new(Lru::new(DETAILS_CACHED)),
        }
    }

    pub(crate) fn clear(&self) {
        lock(&self.lists).clear();
        lock(&self.sorted).clear();
        lock(&self.details).clear();
    }

    /// Heap bytes of the levels' entries and the sorted lists (the large
    /// ones).
    pub(crate) fn heap_bytes(&self) -> usize {
        let sorted: usize = lock(&self.sorted)
            .values()
            .map(|v| v.capacity() * std::mem::size_of::<Entry>())
            .sum();
        lock(&self.lists).weight() + sorted
    }

    /// Put `children`, the entries of `key`, weighed by their heap bytes.
    pub(crate) fn put_entries(&self, key: (u64, View), children: Arc<Children>) {
        let bytes = children_bytes(&children);
        lock(&self.lists).put_weighted(key, children, bytes);
    }
}

/// About how many heap bytes `c` holds: its entries and their strings.
fn children_bytes(c: &Children) -> usize {
    let strings: usize = c
        .entries
        .iter()
        .map(|e| {
            let more = match &e.view {
                Some(View::More(views)) => views.capacity() * std::mem::size_of::<View>(),
                _ => 0,
            };
            e.name.capacity() + e.context.as_ref().map_or(0, String::capacity) + more
        })
        .sum();
    c.entries.capacity() * std::mem::size_of::<Entry>() + strings
}

/// A small least-recently-used map: most recent first, linear lookups. It
/// keeps at most `cap` items and, past the newest, `budget` in weight.
pub(crate) struct Lru<K, V> {
    cap: usize,
    budget: usize,
    weight: usize,
    items: Vec<(K, V, usize)>,
}

impl<K: PartialEq, V: Clone> Lru<K, V> {
    pub(crate) fn new(cap: usize) -> Self {
        Lru::with_budget(cap, usize::MAX)
    }

    /// At most `cap` items, and the oldest ones go while the total weight
    /// is over `budget` (the newest stays, whatever it weighs).
    pub(crate) fn with_budget(cap: usize, budget: usize) -> Self {
        Lru {
            cap,
            budget,
            weight: 0,
            items: Vec::new(),
        }
    }

    pub(crate) fn get(&mut self, key: &K) -> Option<V> {
        let at = self.items.iter().position(|(k, _, _)| k == key)?;
        let hit = self.items.remove(at);
        let value = hit.1.clone();
        self.items.insert(0, hit);
        Some(value)
    }

    pub(crate) fn put(&mut self, key: K, value: V) {
        self.put_weighted(key, value, 0);
    }

    pub(crate) fn put_weighted(&mut self, key: K, value: V, weight: usize) {
        if let Some(at) = self.items.iter().position(|(k, _, _)| *k == key) {
            let (_, _, w) = self.items.remove(at);
            self.weight -= w;
        }
        self.items.insert(0, (key, value, weight));
        self.weight += weight;
        while self.items.len() > self.cap || (self.weight > self.budget && self.items.len() > 1) {
            if let Some((_, _, w)) = self.items.pop() {
                self.weight -= w;
            }
        }
    }

    pub(crate) fn clear(&mut self) {
        self.items.clear();
        self.weight = 0;
    }

    pub(crate) fn values(&self) -> impl Iterator<Item = &V> {
        self.items.iter().map(|(_, v, _)| v)
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.items.len()
    }

    /// The total weight of the items kept.
    pub(crate) fn weight(&self) -> usize {
        self.weight
    }
}

impl Loaded {
    /// What the lens functions read, over `content` (held by the caller).
    pub(crate) fn ctx<'a>(&'a self, content: &'a Content, home: Option<&'a str>) -> LensCtx<'a> {
        LensCtx {
            index: &content.index,
            derived: &content.derived,
            disk: &content.disk,
            home,
            now: content.now,
            cache: &self.projections,
        }
    }

    /// The level `id` names in this generation.
    pub(crate) fn view(&self, id: u64) -> Result<View, FfiError> {
        lock(&self.views).view(id)
    }

    /// The id of `view` in this generation.
    pub(crate) fn view_id(&self, view: &View, next: &AtomicU64) -> u64 {
        lock(&self.views).id_of(view, next)
    }

    /// The entries of `view`, cached per content version.
    pub(crate) fn entries(&self, ctx: &LensCtx, version: u64, view: &View) -> Arc<Children> {
        let key = (version, view.clone());
        if let Some(hit) = lock(&self.caches.lists).get(&key) {
            return hit;
        }
        let children = Arc::new(grain_core::lens::children(ctx, view));
        self.caches.put_entries(key, Arc::clone(&children));
        children
    }
}

/// Read `content`'s index into `cache` for the lens functions (one pass,
/// about 15 ms at 2.66M nodes), so a level's first layout after a load or a
/// change finds it: without it, that layout's projections and per-index
/// sums each read every node (bug 11: 90–135 ms at the root).
pub(crate) fn warm(shared: &Shared, cache: &ProjectionCache, content: &Content) {
    grain_core::lens::warm(&LensCtx {
        index: &content.index,
        derived: &content.derived,
        disk: &content.disk,
        home: shared.home.as_deref(),
        now: content.now,
        cache,
    });
}

/// What the scan saw, for saving and refreshing.
#[derive(Debug, Clone)]
pub(crate) struct Source {
    /// The FSEvents id from just before the walk.
    pub(crate) fsevents_id: u64,
    /// The folders the scan left out; a folder refresh leaves them out too.
    pub(crate) excluded: Vec<PathBuf>,
    /// Where this index is saved as the snapshot: a whole-volume scan outside
    /// fixture mode, not under `sudo`; `None` otherwise.
    pub(crate) snapshot: Option<PathBuf>,
}

/// The index of a generation and the facts derived from it, which always
/// change together.
pub(crate) struct Content {
    /// Shared with a running duplicate check, which reads it without the
    /// content lock (see `crate::dupes`); a writer goes through
    /// [`Content::index_mut`], copying it only if a check still holds it.
    pub(crate) index: Arc<Index>,
    pub(crate) derived: Derived,
    pub(crate) disk: DiskTotals,
    pub(crate) accounting: Accounting,
    pub(crate) source: Source,
    /// Bumped by every change to `index` within the generation.
    pub(crate) version: u64,
    /// The latest FSEvents id applied to `index`: the scan's or snapshot's
    /// own ([`Source::fsevents_id`]) until a live update moves it. Saved
    /// with the snapshot; the stream starts after it. Atomic, so a live
    /// batch that changed nothing moves it under the read lock.
    pub(crate) applied_event_id: AtomicU64,
    /// The clock for ages, fixed when the content was built, so cached
    /// projections and lists stay consistent.
    pub(crate) now: i64,
    pub(crate) info: DiskInfo,
    /// What trashes moved out of this index and not put back, by history
    /// id: their freeable bytes count as free (see [`Content::changed`]).
    /// A new index (scan, snapshot) reads the container again and starts
    /// empty.
    pub(crate) trashed: HashMap<String, u64>,
    /// The category rules `index` shows (see `crate::categories`).
    pub(crate) overlay: crate::categories::Overlay,
}

impl Content {
    pub(crate) fn new(index: Index, accounting: Accounting, source: Source, name: String) -> Self {
        let derived = Derived::build(&index);
        let disk = DiskTotals::from_accounting(&accounting, &index);
        let info = disk_info(&index, &derived, &disk, &accounting, name);
        let applied_event_id = AtomicU64::new(source.fsevents_id);
        Content {
            index: Arc::new(index),
            derived,
            disk,
            accounting,
            source,
            version: 0,
            applied_event_id,
            now: now_secs(),
            info,
            trashed: HashMap::new(),
            overlay: crate::categories::Overlay::default(),
        }
    }
}

impl Content {
    /// [`Content::applied_event_id`].
    pub(crate) fn applied_id(&self) -> u64 {
        self.applied_event_id.load(Ordering::SeqCst)
    }

    /// Move [`Content::applied_event_id`] up to `id` (never back).
    pub(crate) fn advance_applied(&self, id: u64) {
        self.applied_event_id.fetch_max(id, Ordering::SeqCst);
    }

    /// The index for changing in place (a trash, a refresh), under the
    /// content's write lock.
    pub(crate) fn index_mut(&mut self) -> &mut Index {
        Arc::make_mut(&mut self.index)
    }

    /// After `index` changed in place (a trash, a Put back, a folder
    /// refresh): derive the folder facts and the disk totals again and bump
    /// the version. The container isn't read again; what the trashes in
    /// [`Content::trashed`] moved out counts as free (the map's Free block,
    /// `DiskInfo::free`), taken from Unattributed (where bytes that left the
    /// index would otherwise land, never below 0), so the map, the sidebar
    /// and the inspector agree and the root still sums to the capacity.
    pub(crate) fn changed(&mut self) {
        self.derived = Derived::build(&self.index);
        let freed = self
            .trashed
            .values()
            .fold(0u64, |sum, b| sum.saturating_add(*b));
        self.disk = DiskTotals::from_accounting(&self.accounting, &self.index).with_freed(freed);
        let name = std::mem::take(&mut self.info.name);
        self.info = disk_info(
            &self.index,
            &self.derived,
            &self.disk,
            &self.accounting,
            name,
        );
        self.version += 1;
    }

    /// After the shown categories changed (a category rules overlay):
    /// count the sidebar's totals again. The folder facts and the disk's
    /// numbers read no category and stay.
    pub(crate) fn shown_changed(&mut self) {
        let name = std::mem::take(&mut self.info.name);
        self.info = disk_info(
            &self.index,
            &self.derived,
            &self.disk,
            &self.accounting,
            name,
        );
    }
}

/// The disk as [`DiskInfo`] shows it, for `index` (possibly empty).
pub(crate) fn disk_info(
    index: &Index,
    derived: &Derived,
    disk: &DiskTotals,
    acc: &Accounting,
    name: String,
) -> DiskInfo {
    let mut category_bytes = vec![0u64; 17];
    for (c, bytes) in classify::category_totals(index) {
        category_bytes[c.index()] = bytes;
    }
    let mut add = |c: Category, bytes: u64| {
        let slot = &mut category_bytes[c.index()];
        *slot = slot.saturating_add(bytes);
    };
    add(Category::SystemInternals, disk.vm);
    add(Category::MacOS, disk.macos_bytes());
    add(Category::Unattributed, disk.unattributed());
    DiskInfo {
        name,
        capacity: disk.capacity,
        free: disk.free,
        purgeable: disk.purgeable,
        used: disk.capacity.saturating_sub(disk.free),
        unattributed: disk.unattributed(),
        macos: acc.settings.macos,
        system_data: acc.settings.system_data,
        everything_else: acc.settings.everything_else,
        category_bytes,
        files: derived.files(index.root()),
    }
}

/// Seconds since the Unix epoch.
pub(crate) fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// The view id of the Free block.
pub(crate) const FREE_VIEW: u64 = 1;
/// The view id of the Unscanned strip.
pub(crate) const UNSCANNED_VIEW: u64 = 2;
/// The first id [`ViewRegistry`] hands out; below it are the fixed ids.
pub(crate) const FIRST_VIEW: u64 = 100;

/// The fixed id of a lens root.
pub(crate) fn root_view_id(lens: Lens) -> u64 {
    match lens {
        Lens::Type => 10,
        Lens::App => 11,
        Lens::Age => 12,
    }
}

/// Map levels by id, for one generation. Ids 1 and 2 are Free and Unscanned
/// (no level), 10, 11 and 12 the lens roots; the rest are handed out from
/// [`Shared::next_view`], which never goes back, so an id from an earlier
/// generation is recognised as stale (`Changed`) instead of naming another
/// level.
pub(crate) struct ViewRegistry {
    /// The first id this generation handed out.
    first: u64,
    by_id: HashMap<u64, View>,
    by_view: HashMap<View, u64>,
}

impl ViewRegistry {
    pub(crate) fn new(first: u64) -> Self {
        ViewRegistry {
            first,
            by_id: HashMap::new(),
            by_view: HashMap::new(),
        }
    }

    /// The id of `view`, registering it with the next id from `next`.
    pub(crate) fn id_of(&mut self, view: &View, next: &AtomicU64) -> u64 {
        if let View::Root(lens) = view {
            return root_view_id(*lens);
        }
        if let Some(&id) = self.by_view.get(view) {
            return id;
        }
        let id = next.fetch_add(1, Ordering::Relaxed);
        self.by_view.insert(view.clone(), id);
        self.by_id.insert(id, view.clone());
        id
    }

    /// The level `id` names: `Changed` for an id from an earlier
    /// generation, `NotFound` for one no generation handed out (or Free and
    /// Unscanned, which are no level).
    pub(crate) fn view(&self, id: u64) -> Result<View, FfiError> {
        match id {
            10 => return Ok(View::Root(Lens::Type)),
            11 => return Ok(View::Root(Lens::App)),
            12 => return Ok(View::Root(Lens::Age)),
            _ => {}
        }
        if let Some(v) = self.by_id.get(&id) {
            return Ok(v.clone());
        }
        if (FIRST_VIEW..self.first).contains(&id) {
            Err(FfiError::stale())
        } else {
            Err(FfiError::gone())
        }
    }
}

/// A read guard that survives a poisoned lock: the engine's state stays
/// valid if a caught panic happened while it was held.
pub(crate) fn read<T>(l: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    l.read().unwrap_or_else(|e| e.into_inner())
}

/// [`read`] for writing.
pub(crate) fn write<T>(l: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    l.write().unwrap_or_else(|e| e.into_inner())
}

/// [`read`] for a mutex.
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    /// The current generation, if anything is loaded.
    pub(crate) fn loaded(&self) -> Option<Arc<Loaded>> {
        read(&self.state).clone()
    }

    /// [`Shared::loaded`], or `NotFound` when nothing is loaded yet.
    pub(crate) fn current(&self) -> Result<Arc<Loaded>, FfiError> {
        self.loaded().ok_or_else(FfiError::gone)
    }

    /// Swap `content` in as the next generation. Its name index is not
    /// built yet: the caller starts that ([`crate::search::start_build`])
    /// once the new generation is announced.
    pub(crate) fn install(&self, mut content: Content) -> Arc<Loaded> {
        // Shown with your category rules before anything reads it.
        crate::categories::overlay(self, &mut content);
        let projections = ProjectionCache::default();
        warm(self, &projections, &content);
        let mut state = write(&self.state);
        // Rules saved since were applied to the generation this replaces:
        // overlay again with them (rare), under the state lock, so a save
        // after this point finds the new generation.
        if content.overlay.epoch != self.rules.epoch() {
            crate::categories::overlay(self, &mut content);
            projections.clear();
            warm(self, &projections, &content);
        }
        // Read under the state lock, so ids handed out by the old generation
        // after this point are still below every id of the new one... except
        // those registered concurrently, which read as NotFound (never as
        // another level).
        let first = self.next_view.load(Ordering::Relaxed);
        let generation = self.generation.fetch_add(1, Ordering::Relaxed) + 1;
        let loaded = Arc::new(Loaded {
            generation,
            content: RwLock::new(content),
            search: RwLock::new(None),
            views: Mutex::new(ViewRegistry::new(first)),
            projections,
            caches: Caches::new(),
            prefetch: Mutex::new(PrefetchQueue::default()),
            reclaim_base: Mutex::new(None),
            reclaim: Mutex::new(None),
            smart: Mutex::new(None),
            dupes: Mutex::new(None),
        });
        *state = Some(Arc::clone(&loaded));
        loaded
    }

    /// The snapshot path for a whole-volume index, if it would be saved.
    pub(crate) fn snapshot_target(&self, container: &Container) -> Option<PathBuf> {
        if self.config.fixture() || classify::sudo_user().is_some() {
            return None;
        }
        self.snapshot_path(Some(container))
    }

    /// The action log: `<data dir>/history.jsonl`, else
    /// [`store::history_file`].
    pub(crate) fn history(&self) -> Result<History, FfiError> {
        let path = match &self.config.data_dir {
            Some(d) => d.join("history.jsonl"),
            None => store::history_file()?,
        };
        Ok(History::open(path))
    }

    /// The snapshot file, given the container (for the Data volume's uuid).
    /// `None` when there is none to use: fixture mode without a data dir, or
    /// no Data volume or home.
    pub(crate) fn snapshot_path(&self, container: Option<&Container>) -> Option<PathBuf> {
        let c = &self.config;
        if c.demo {
            return None;
        }
        if c.fixture() {
            return c
                .data_dir
                .as_ref()
                .map(|d| d.join("snapshots").join("fixture.bin"));
        }
        let container = container?;
        match &c.data_dir {
            Some(d) => store::snapshot_file_under(container, d).ok(),
            None => store::snapshot_file(container).ok(),
        }
    }

    /// The container in real mode: `diskutil` (with its timeout), else the
    /// file system's own numbers for the Data volume without any volumes.
    pub(crate) fn read_container(&self) -> Container {
        accounting::read_container().unwrap_or_else(|_| statfs_container())
    }

    /// The accounting for `index` against `container`, read now when
    /// `None` (in fixture mode: a synthetic container twice the scan with
    /// half of it free). Purgeable space and local snapshots only outside
    /// fixture mode.
    pub(crate) fn accounting(&self, index: &Index, container: Option<Container>) -> Accounting {
        if self.config.demo {
            return crate::demo::accounting(index);
        }
        let fixture = self.config.fixture();
        let c = match container {
            Some(c) => c,
            None if fixture => fixture_container(checked::root_bytes(index)),
            None => self.read_container(),
        };
        if fixture {
            return accounting::account(index, c, None, Vec::new());
        }
        let purgeable = accounting::purgeable_bytes(&scan::default_root());
        accounting::account(index, c, purgeable, accounting::local_snapshots())
    }

    /// The disk's name as Finder shows it.
    pub(crate) fn disk_name(&self, c: &Container) -> String {
        if self.config.fixture() {
            return DEFAULT_DISK_NAME.into();
        }
        let named = |v: &accounting::Volume| (!v.name.is_empty()).then(|| v.name.clone());
        c.booted_system_volume()
            .and_then(named)
            .or_else(|| {
                c.data_volume()
                    .and_then(named)
                    .map(|n| n.trim_end_matches(" - Data").to_string())
            })
            .unwrap_or_else(|| DEFAULT_DISK_NAME.into())
    }

    fn load_snapshot(self: &Arc<Self>) -> Result<Option<LoadInfo>, FfiError> {
        if self.config.demo {
            return Ok(Some(self.load_demo()));
        }
        let container = (!self.config.fixture()).then(|| self.read_container());
        let Some(path) = self.snapshot_path(container.as_ref()) else {
            return Ok(None);
        };
        let loaded = match store::load_classified(&path) {
            Ok(v) => v,
            Err(GrainError::NotFound(_)) => return Ok(None),
            Err(GrainError::Io { source, .. }) if source.kind() == ErrorKind::InvalidData => {
                // A valid file of another format version is kept for the
                // next save to replace; anything else unreadable is corrupt
                // and deleted (spec §4). Either way: rescan.
                if !is_other_version(&path) {
                    let _ = std::fs::remove_file(&path);
                }
                return Ok(None);
            }
            Err(e) => return Err(e.into()),
        };
        let acc = self.accounting(&loaded.index, container);
        let name = self.disk_name(&acc.container);
        let source = Source {
            fsevents_id: loaded.fsevents_id,
            excluded: Vec::new(),
            snapshot: self.snapshot_target(&acc.container),
        };
        let nodes = loaded.index.len() as u64;
        let content = Content::new(loaded.index, acc, source, name);
        let disk = content.info.clone();
        self.live.clear_rescan();
        // Saved while it needed a rescan: it still does (final review 2).
        if let Ok(reason) = std::fs::read_to_string(crate::trash::rescan_marker(&path)) {
            let reason = reason.trim();
            self.live.needs_rescan(if reason.is_empty() {
                "Changes were missed while Grain was running"
            } else {
                reason
            });
        }
        let installed = self.install(content);
        crate::search::start_build(self, &installed);
        crate::reclaim::prefetch(self, &installed);
        crate::dupes::start(self, &installed);
        let generation = installed.generation;
        Ok(Some(LoadInfo {
            generation,
            nodes,
            age_secs: loaded.age.map_or(0, |a| a.as_secs()),
            disk,
        }))
    }

    /// Demo mode's "snapshot": the made-up disk, built now. No duplicate
    /// check reads its paths.
    fn load_demo(self: &Arc<Self>) -> LoadInfo {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let index = crate::demo::index(now);
        let acc = crate::demo::accounting(&index);
        let source = Source {
            fsevents_id: 0,
            excluded: Vec::new(),
            snapshot: None,
        };
        let nodes = index.len() as u64;
        let content = Content::new(index, acc, source, DEFAULT_DISK_NAME.into());
        let disk = content.info.clone();
        self.live.clear_rescan();
        let installed = self.install(content);
        crate::search::start_build(self, &installed);
        crate::reclaim::prefetch(self, &installed);
        LoadInfo {
            generation: installed.generation,
            nodes,
            age_secs: crate::demo::DEMO_AGE_SECS,
            disk,
        }
    }

    fn disk(&self) -> Result<DiskInfo, FfiError> {
        if let Some(loaded) = self.loaded() {
            return Ok(read(&loaded.content).info.clone());
        }
        // Nothing scanned yet: the container's numbers over an empty index,
        // so everything used is unattributed. In fixture mode the synthetic
        // container needs the fixture's size: a quick walk.
        if self.config.demo {
            let empty = IndexBuilder::new(Path::new("/System/Volumes/Data")).finish();
            let acc = crate::demo::accounting(&empty);
            let disk = DiskTotals::from_accounting(&acc, &empty);
            let derived = Derived::build(&empty);
            return Ok(disk_info(
                &empty,
                &derived,
                &disk,
                &acc,
                DEFAULT_DISK_NAME.into(),
            ));
        }
        let (root, container) = match &self.config.fixture_root {
            Some(root) => {
                let walked = scan::scan(&ScanOptions::new(root), &NoProgress, &CancelToken::new())?;
                let size = checked::root_bytes(&walked.index);
                (root.clone(), fixture_container(size))
            }
            None => (scan::default_root(), self.read_container()),
        };
        let empty = IndexBuilder::new(&root).finish();
        let acc = self.accounting(&empty, Some(container));
        let disk = DiskTotals::from_accounting(&acc, &empty);
        let name = self.disk_name(&acc.container);
        Ok(disk_info(
            &empty,
            &Derived::build(&empty),
            &disk,
            &acc,
            name,
        ))
    }
}

/// Fixture mode's disk: twice the scan, half of it free.
pub(crate) fn fixture_container(scanned: u64) -> Container {
    Container {
        capacity: scanned.saturating_mul(2),
        free: scanned,
        ..Container::default()
    }
}

/// Whether the file at `path` is a Grain snapshot of another format version
/// (a valid header), as opposed to a corrupt one.
fn is_other_version(path: &Path) -> bool {
    let mut header = [0u8; 6];
    let read = std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut header));
    read.is_ok()
        && &header[..4] == b"GRNS"
        && !grain_core::index::snapshot::reads_version(u16::from_le_bytes([header[4], header[5]]))
}

/// A container from the file system of the Data volume alone, for when
/// `diskutil` fails: capacity and free space, no volumes.
fn statfs_container() -> Container {
    use nix::sys::statvfs::statvfs;
    let (capacity, free) = statvfs(&scan::default_root())
        .map(|s| {
            let unit = s.fragment_size();
            (
                (s.blocks() as u64).saturating_mul(unit),
                (s.blocks_available() as u64).saturating_mul(unit),
            )
        })
        .unwrap_or((0, 0));
    Container {
        capacity,
        free,
        ..Container::default()
    }
}

#[uniffi::export]
impl Engine {
    /// An engine with nothing loaded. `NotFound` when `fixture_root` is not
    /// a folder.
    #[uniffi::constructor]
    pub fn new(config: EngineConfig) -> Result<Arc<Engine>, FfiError> {
        guard_ffi(move || {
            let demo = config.demo;
            // Demo mode's rules find no tools: nothing runs `docker` on
            // this Mac for a made-up disk.
            let config_tool_path = if demo {
                Some("/nonexistent-grain-demo-tools".to_string())
            } else {
                config.tool_path
            };
            let fixture_root = config.fixture_root.map(PathBuf::from);
            if let Some(root) = &fixture_root {
                if !root.is_dir() {
                    return Err(FfiError::NotFound {
                        path: crate::shown(root),
                    });
                }
            }
            let config = Config {
                data_dir: config.data_dir.map(PathBuf::from),
                fixture_root,
                demo,
            };
            let reclaim = crate::reclaim::ReclaimShared::new(
                &config.support_dir(),
                config_tool_path.as_deref(),
            );
            let dupes = crate::dupes::DupesShared::new(
                &config
                    .support_dir()
                    .unwrap_or_else(|| PathBuf::from("/nonexistent-grain-support")),
            );
            let rules = crate::categories::RulesShared::new(&config.support_dir());
            let live = crate::live::LiveShared::new();
            let saver = Arc::new(crate::trash::Debounce::with_clock(live.dyn_clock()));
            let engine = Arc::new(Engine {
                shared: Arc::new(Shared {
                    config,
                    state: RwLock::new(None),
                    generation: AtomicU64::new(0),
                    next_view: AtomicU64::new(FIRST_VIEW),
                    home: if demo {
                        Some(crate::demo::DEMO_HOME.to_string())
                    } else {
                        classify::home_from_env()
                    },
                    scan: Mutex::new(None),
                    during_scan: Mutex::new(None),
                    saver,
                    #[cfg(feature = "test-hooks")]
                    hold_scan: AtomicBool::new(false),
                    #[cfg(feature = "test-hooks")]
                    hold_search: AtomicBool::new(false),
                    reclaim,
                    dupes,
                    rules,
                    live,
                    over_time: crate::over_time::OverTimeShared::new(),
                }),
            });
            let _ = engine
                .shared
                .reclaim
                .relevance
                .this
                .set(Arc::downgrade(&engine.shared));
            Ok(engine)
        })
    }

    /// Load the snapshot as the next generation. `Ok(None)` when there is
    /// none, or it is of another format version (kept) or corrupt (deleted):
    /// then the app scans.
    pub fn load_snapshot(&self) -> Result<Option<LoadInfo>, FfiError> {
        guard_ffi(AssertUnwindSafe(|| self.shared.load_snapshot()))
    }

    /// The disk as the current generation sees it; before anything is
    /// loaded, the container's own numbers.
    pub fn disk(&self) -> Result<DiskInfo, FfiError> {
        guard_ffi(AssertUnwindSafe(|| self.shared.disk()))
    }
}

impl Drop for Engine {
    /// The app is done with the engine (its window closed, or it quits): a
    /// running scan and duplicate check are cancelled. Background threads
    /// keep what they need alive and end on their own.
    fn drop(&mut self) {
        if let Some(cancel) = lock(&self.shared.scan).as_ref() {
            cancel.cancel();
        }
        crate::dupes::cancel(&self.shared);
    }
}

/// Start a thread named `name`. (`Builder::name` is called as a path, not
/// as a method: the FFI lint flags method calls named like the panicking
/// index accessors outside `checked.rs`.)
pub(crate) fn spawn_named<T: Send + 'static>(
    name: &str,
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<JoinHandle<T>, FfiError> {
    std::thread::Builder::name(std::thread::Builder::new(), name.to_string())
        .spawn(f)
        .map_err(|e| FfiError::other(format!("couldn't start a thread: {e}")))
}

/// Hooks for the Rust tests only.
#[cfg(feature = "test-hooks")]
#[uniffi::export]
impl Engine {
    /// While `hold` is true, a scan's progress blocks until it is cancelled.
    pub fn debug_hold_scan(&self, hold: bool) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            self.shared.hold_scan.store(hold, Ordering::Relaxed);
            Ok(())
        }))
    }

    /// While `hold` is true, name-index builds wait before they start.
    pub fn debug_hold_search(&self, hold: bool) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            self.shared.hold_search.store(hold, Ordering::Relaxed);
            Ok(())
        }))
    }

    /// Panics inside the guard.
    pub fn debug_panic(&self) -> Result<(), FfiError> {
        guard_ffi(|| -> Result<(), FfiError> { panic!("debug_panic was called") })
    }

    /// [`checked::resolve`] against the current generation (`Changed` with
    /// nothing loaded).
    pub fn debug_resolve(&self, node: crate::NodeRef) -> Result<u32, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            let loaded = self.shared.loaded().ok_or_else(FfiError::stale)?;
            let content = read(&loaded.content);
            checked::resolve(loaded.generation, &content.index, node).map(|id| id.0)
        }))
    }

    /// The current generation, 0 before the first load.
    pub fn debug_generation(&self) -> Result<u64, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            Ok(self.shared.loaded().map_or(0, |l| l.generation))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use grain_core::index::NodeId;
    use grain_core::lens::Scope;

    /// A level of `n` entries named like a big folder's files.
    fn level(n: usize) -> Arc<Children> {
        Arc::new(Children {
            entries: (0..n)
                .map(|i| Entry {
                    view: None,
                    node: Some(NodeId(i as u32)),
                    bytes: 1,
                    name: format!("file-{i:06}.dat"),
                    context: None,
                })
                .collect(),
            opens_files: true,
        })
    }

    fn folder(id: u32) -> View {
        View::Folder {
            node: NodeId(id),
            scope: Scope::all(),
        }
    }

    #[test]
    fn lru_evicts_the_oldest_past_its_budget_but_keeps_the_newest() {
        let mut lru = Lru::with_budget(24, 100);
        lru.put_weighted(1, 'a', 40);
        lru.put_weighted(2, 'b', 40);
        assert_eq!((lru.len(), lru.weight()), (2, 80));
        // 120 > 100: the oldest (1) goes.
        lru.put_weighted(3, 'c', 40);
        assert_eq!((lru.len(), lru.weight()), (2, 80));
        assert_eq!(lru.get(&1), None);
        // A get makes 2 the newest, so 3 goes next.
        assert_eq!(lru.get(&2), Some('b'));
        lru.put_weighted(4, 'd', 30);
        assert_eq!(lru.get(&3), None);
        assert_eq!(lru.weight(), 70);
        // Putting a key again replaces its weight.
        lru.put_weighted(4, 'e', 10);
        assert_eq!((lru.len(), lru.weight()), (2, 50));
        // One item over the whole budget stays alone.
        lru.put_weighted(5, 'f', 500);
        assert_eq!((lru.len(), lru.weight()), (1, 500));
        assert_eq!(lru.get(&5), Some('f'));
        lru.clear();
        assert_eq!((lru.len(), lru.weight()), (0, 0));
        // The count cap still holds without weights.
        let mut counted = Lru::new(3);
        for i in 0..10 {
            counted.put(i, i);
        }
        assert_eq!(counted.len(), 3);
    }

    #[test]
    fn entries_cache_is_bounded_and_counted_in_heap_bytes() {
        let one = children_bytes(&level(50_000));
        assert!(one > 50_000 * std::mem::size_of::<Entry>(), "{one}");
        let caches = Caches::with_lists_budget(3 * one);
        assert_eq!(caches.heap_bytes(), 0);
        caches.put_entries((1, folder(1)), level(50_000));
        assert_eq!(caches.heap_bytes(), one);
        // Ten huge levels: the cache keeps three, not all ten (or 24).
        for id in 2..=10 {
            caches.put_entries((1, folder(id)), level(50_000));
        }
        let lists = lock(&caches.lists);
        assert_eq!(lists.len(), 3);
        assert_eq!(lists.weight(), 3 * one);
        drop(lists);
        assert_eq!(caches.heap_bytes(), 3 * one);
        caches.clear();
        assert_eq!(caches.heap_bytes(), 0);
        // The real budget holds a few 200,000-entry levels, not 24.
        assert!(LISTS_BUDGET < 24 * children_bytes(&level(200_000)));
    }

    #[test]
    fn registry_ids_are_fixed_reused_and_never_recycled() {
        let next = AtomicU64::new(FIRST_VIEW);
        let mut a = ViewRegistry::new(next.load(Ordering::Relaxed));
        assert_eq!(a.id_of(&View::Root(Lens::Type), &next), 10);
        assert_eq!(a.id_of(&View::Root(Lens::App), &next), 11);
        assert_eq!(a.id_of(&View::Root(Lens::Age), &next), 12);
        let folder = View::Folder {
            node: NodeId(3),
            scope: Scope::all(),
        };
        let id = a.id_of(&folder, &next);
        assert_eq!(id, FIRST_VIEW);
        assert_eq!(a.id_of(&folder, &next), id);
        assert_eq!(a.view(id).unwrap(), folder);
        assert_eq!(a.view(12).unwrap(), View::Root(Lens::Age));
        assert_eq!(a.view(FREE_VIEW), Err(FfiError::gone()));
        assert_eq!(a.view(UNSCANNED_VIEW), Err(FfiError::gone()));
        // The next generation's registry: the old id is stale, not reused.
        let mut b = ViewRegistry::new(next.load(Ordering::Relaxed));
        assert_eq!(b.view(id), Err(FfiError::stale()));
        let other = b.id_of(&View::MacOs, &next);
        assert!(other > id);
        assert_eq!(b.view(other + 50), Err(FfiError::gone()));
    }
}
