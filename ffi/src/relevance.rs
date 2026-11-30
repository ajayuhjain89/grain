//! Smart suggestions over the FFI (stage 3b, spec §6–§7): what Swift's
//! relevance passes hand over, the cached smart layer, "Probably important
//! to you" and learning.
//!
//! **Ingest.** Pass 1 sends `put_usage` batches (validated against the index
//! and buffered) and ends with `end_usage_pass`, which swaps the buffer in
//! as the new feature store (files not seen are dropped), saves it once and
//! bumps the usage generation (ruling F28). Pass 2 asks `needs_content`,
//! reads those files, and sends `put_content`; results are buffered and
//! applied at the next `needs_content` (or a few seconds after the last
//! one), and the store is saved through a debounce (ruling F29). Text goes
//! through `text_hits` in memory and is dropped there.
//!
//! **The smart layer** ([`Smart`], on `Loaded` beside `reclaim_base`;
//! ruling F26) is keyed by ([`SmartKey`]) the content version, the usage
//! generation, the content generation and the "Not sensitive" epoch. It
//! holds what `smart::evaluate` found with every rule on, nothing kept and
//! learning neutral, the protection over the rule packs' findings, and the
//! scope and baselines it used (reused while only content or "Not
//! sensitive" changed). The `Reclaim` build only applies learning (hides,
//! reorders), the user's overrides and the totals, so Keep, Not now and app
//! launches never evaluate again.
//!
//! It is computed off the UI path: on the prefetch thread after a load,
//! synchronously in `end_usage_pass` and `needs_content` (the relevance
//! queue), and in the background ([`kick_refresh`], utility QoS) after a
//! trash or "Not sensitive". A build that finds it stale uses it anyway
//! (filtering out files changed since, and protecting rule items it hasn't
//! judged) and starts a refresh, so the old page stays served until the new
//! one is ready. Only a build with no smart layer at all for its generation
//! (a `suggestions()` before the prefetch got there) computes it inline.
//!
//! Lock order (extends `reclaim`'s): the content's read lock; then
//! `Loaded::reclaim`, `Loaded::reclaim_base`, [`RelevanceShared::compute`],
//! `Loaded::smart`, [`RelevanceShared::loading`], [`RelevanceShared::store`],
//! [`RelevanceShared::learning`], then `ReclaimShared::overrides` (ruling
//! F30). The other small mutexes here are leaves.

#![deny(unsafe_code)]

use crate::checked::{self, Stamp};
use crate::engine::{lock, now_secs, read, spawn_named, Content, Loaded, Shared};
use crate::reclaim::{self, Base};
use crate::trash::Debounce;
use crate::{
    guard_ffi, CategoryRec, ContentRec, ContentRequest, Engine, FfiError, FileKeyRec, FileUsageRec,
    FormatHitRec, ItemKeyRec, KindRec, MetaRec, NotSensitiveItem, ProtectedCategory, ProtectedItem,
    RelevanceScope, TextHitsRec, UsageRec,
};
use grain_core::index::{Index, NodeId};
use grain_core::junk::{Finding, FindingItem};
use grain_core::overrides::{ItemKey, Overrides, SystemClock};
use grain_core::relevance::baseline::{Baselines, GroupKey};
use grain_core::relevance::features::{
    Content as Read, FeatureStore, FileFeatures, FileKey, Meta, SensitiveCategory, TextHits, Usage,
    VisionResult,
};
use grain_core::relevance::kind::{kind_of, KindGroup, Scope};
use grain_core::relevance::learn::{Decision, Learning};
use grain_core::relevance::sensitive;
use grain_core::relevance::smart::{self, SmartInput, SmartOutput};
use std::collections::{HashMap, HashSet};
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

/// macOS's screenshot folder until Swift says otherwise
/// (`relevance_scope`): only used for "filed", and a wrong one makes fewer
/// files candidates, never more.
const DEFAULT_SCREENSHOT_DIR: &str = "~/Desktop";
const DEFAULT_DOWNLOADS: &str = "~/Downloads";
/// How long after the last `put_content` the results are applied and saved.
const CONTENT_SAVE_AFTER: Duration = Duration::from_secs(3);
/// "Probably important to you" pages at most this many files per category.
pub(crate) const PAGE_MAX: u32 = 50;

/// What every generation shares for smart suggestions (in
/// `ReclaimShared`, ruling F30).
pub(crate) struct RelevanceShared {
    dir: PathBuf,
    /// The feature store, `None` until loaded (on the prefetch thread, or
    /// the first ingest call). Readers clone the `Arc` and let go of the
    /// lock at once; writers swap or update it briefly (ruling F47).
    store: Mutex<Option<Arc<FeatureStore>>>,
    /// Held while the store loads from disk, so it loads once.
    loading: Mutex<()>,
    /// Pass-1 records since the last `end_usage_pass`.
    incoming: Mutex<Vec<FileFeatures>>,
    /// Pass-2 results not yet applied.
    pending: Mutex<Vec<(FileKey, Read)>>,
    pub(crate) learning: Mutex<Learning>,
    /// "What Grain learned about your files was damaged…", until
    /// `overrides_notice` hands it over (ruling F34).
    pub(crate) notice: Mutex<Option<String>>,
    /// The screenshot folder and the download folders (ruling F33).
    dirs: Mutex<(String, Vec<String>)>,
    usage_gen: AtomicU64,
    content_gen: AtomicU64,
    ns_epoch: AtomicU64,
    /// Held while a smart layer is computed, so two callers don't compute
    /// the same one.
    compute: Mutex<()>,
    refresh: Mutex<RefreshState>,
    saver: Arc<Debounce>,
    stamps: AtomicU64,
    /// Bumped whenever a refresh installs a new suggestions page that no
    /// `suggestions()` call asked for ([`refresh_now`]): Swift reloads when
    /// it moves while a background rebuild is pending.
    pub(crate) page_stamp: AtomicU64,
    /// Smart layers computed so far (the tests count them).
    pub(crate) computes: AtomicU64,
    /// The engine's own `Shared`, for background refreshes.
    pub(crate) this: OnceLock<Weak<Shared>>,
}

#[derive(Default)]
struct RefreshState {
    running: bool,
    again: bool,
    /// Tests only: background refreshes wait while this is set.
    #[cfg(feature = "test-hooks")]
    hold: bool,
}

impl RelevanceShared {
    pub(crate) fn new(dir: &Path) -> RelevanceShared {
        RelevanceShared {
            dir: dir.to_path_buf(),
            store: Mutex::new(None),
            loading: Mutex::new(()),
            incoming: Mutex::new(Vec::new()),
            pending: Mutex::new(Vec::new()),
            learning: Mutex::new(Learning::load(dir, Arc::new(SystemClock))),
            notice: Mutex::new(None),
            dirs: Mutex::new((
                DEFAULT_SCREENSHOT_DIR.to_string(),
                vec![DEFAULT_DOWNLOADS.to_string()],
            )),
            usage_gen: AtomicU64::new(0),
            content_gen: AtomicU64::new(0),
            ns_epoch: AtomicU64::new(0),
            compute: Mutex::new(()),
            refresh: Mutex::new(RefreshState::default()),
            saver: Arc::default(),
            stamps: AtomicU64::new(0),
            page_stamp: AtomicU64::new(0),
            computes: AtomicU64::new(0),
            this: OnceLock::new(),
        }
    }

    /// The store as it is now, `None` before it is loaded.
    fn store_now(&self) -> Option<Arc<FeatureStore>> {
        lock(&self.store).clone()
    }

    /// The screenshot folder Swift last said (may start with `~`).
    pub(crate) fn screenshot_dir(&self) -> String {
        lock(&self.dirs).0.clone()
    }

    /// The usage, content and "Not sensitive" generations added up: moves
    /// whenever what is known about the files' content may have changed.
    pub(crate) fn generations(&self) -> u64 {
        self.usage_gen
            .load(Ordering::SeqCst)
            .wrapping_add(self.content_gen.load(Ordering::SeqCst))
            .wrapping_add(self.ns_epoch.load(Ordering::SeqCst))
    }
}

/// Add stub records (duplicate copies 3b never collected, see
/// `crate::dupes`) that the store doesn't hold yet, so what pass 2 reads
/// from them is kept. Nothing is re-evaluated: a stub has nothing to judge
/// until its content lands.
pub(crate) fn put_stubs(shared: &Shared, stubs: Vec<FileFeatures>) {
    ensure_store(shared);
    let rel = &shared.reclaim.relevance;
    let mut slot = lock(&rel.store);
    let Some(store) = slot.as_mut() else {
        return;
    };
    let missing: Vec<FileFeatures> = stubs
        .into_iter()
        .filter(|f| {
            store
                .find_live(f.key.inode, f.key.mtime, f.key.size)
                .is_none()
        })
        .collect();
    if missing.is_empty() {
        return;
    }
    let store = Arc::make_mut(store);
    for f in missing {
        store.put(f);
    }
}

/// What a [`Smart`] layer was computed from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SmartKey {
    pub(crate) version: u64,
    usage: u64,
    content: u64,
    ns: u64,
}

/// A file in "Probably important to you".
#[derive(Debug, Clone)]
struct ProtectedEntry {
    node: NodeId,
    category: SensitiveCategory,
    reason: String,
    key: ItemKey,
    name: String,
    stamp: Stamp,
}

/// The cached smart layer of one content version: see the module docs.
pub(crate) struct Smart {
    pub(crate) key: SmartKey,
    /// Unique per layer computed: a `Reclaim` built over another is stale.
    pub(crate) stamp: u64,
    scope: Option<Arc<Scope>>,
    baselines: Option<Arc<Baselines>>,
    /// `smart::evaluate` with every rule on, nothing kept, learning neutral.
    pub(crate) out: SmartOutput,
    /// Each smart item's and protected file's version when judged.
    stamps: HashMap<NodeId, Stamp>,
    /// Each smart item's learning group, by its Keep / Not now key.
    keys: HashMap<ItemKey, GroupKey>,
    protected: Vec<ProtectedEntry>,
    /// Rule-pack items dropped because they look personal or are unknown.
    rule_drop: HashSet<NodeId>,
    /// Every rule-pack item judged (or left as it was) here.
    rule_seen: HashSet<NodeId>,
    /// Items each smart rule would find (Settings › Cleanup, ruling F38).
    pub(crate) would_find: HashMap<String, u32>,
    /// Scope, baselines, evaluate, rule protection, in ms (0 when reused):
    /// the perf budget reads them.
    #[cfg_attr(not(feature = "test-hooks"), allow(dead_code))]
    timings: [f64; 4],
}

impl Smart {
    fn empty(key: SmartKey, stamp: u64) -> Smart {
        Smart {
            key,
            stamp,
            scope: None,
            baselines: None,
            out: SmartOutput::default(),
            stamps: HashMap::new(),
            keys: HashMap::new(),
            protected: Vec::new(),
            rule_drop: HashSet::new(),
            rule_seen: HashSet::new(),
            would_find: HashMap::new(),
            timings: [0.0; 4],
        }
    }

    /// The learning group of the smart item `key`, if it is one.
    pub(crate) fn group_of_key(&self, key: &ItemKey) -> Option<GroupKey> {
        self.keys.get(key).cloned()
    }

    /// Whether the rule-pack item `id` stays in its finding. Over a newer
    /// version of the index (`stale`), an item this layer never saw that is
    /// one of the user's files in scope is dropped until a refresh judges it
    /// ("when unsure, protect").
    pub(crate) fn keeps_rule_item(&self, index: &Index, id: NodeId, stale: bool) -> bool {
        if self.rule_drop.contains(&id) {
            return false;
        }
        if !stale || self.rule_seen.contains(&id) {
            return true;
        }
        let Some(scope) = &self.scope else {
            return true;
        };
        !(checked::file_stamp(index, id).is_some() && scope.contains(&checked::display(index, id)))
    }

    /// Smart findings with learning applied: hidden groups left out, items
    /// ranked by score × the group's multiplier. Over a newer version of the
    /// index, items changed or gone since are left out.
    pub(crate) fn findings(&self, index: &Index, stale: bool, learning: &Learning) -> Vec<Finding> {
        let mut found = Vec::new();
        for f in &self.out.findings {
            let mut items: Vec<(f64, FindingItem)> = f
                .items
                .iter()
                .filter_map(|it| {
                    let g = self.out.groups.get(&it.node)?;
                    if learning.hidden(g) {
                        return None;
                    }
                    // Keep clicks stretch a floor (design 2026-11-29).
                    if let Some(f) = self.out.facts.get(&it.node) {
                        if smart::under_stretched_floor(f.floor, f.idle, learning.multiplier(g)) {
                            return None;
                        }
                    }
                    if stale
                        && checked::file_stamp(index, it.node) != self.stamps.get(&it.node).copied()
                    {
                        return None;
                    }
                    let s = self.out.scores.get(&it.node).copied().unwrap_or(0.0)
                        * learning.multiplier(g);
                    Some((s, it.clone()))
                })
                .collect();
            if items.is_empty() {
                continue;
            }
            items.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.node.cmp(&b.1.node)));
            found.push(Finding {
                rule_id: f.rule_id.clone(),
                items: items.into_iter().map(|(_, it)| it).collect(),
            });
        }
        found
    }

    /// The learning multiplier of every group with a smart item, for
    /// `smart::annotate` to quote stretched floors after the learning lock
    /// is released (lock order: learning before overrides).
    pub(crate) fn multipliers(&self, learning: &Learning) -> HashMap<GroupKey, f64> {
        self.out
            .groups
            .values()
            .map(|g| (g.clone(), learning.multiplier(g)))
            .collect()
    }

    /// "Probably important to you" as the user sees it now: files still as
    /// judged, not kept or put off, not marked "Not sensitive".
    fn visible<'a>(
        &'a self,
        index: &'a Index,
        overrides: &'a Overrides,
    ) -> impl Iterator<Item = &'a ProtectedEntry> + 'a {
        self.protected.iter().filter(move |p| {
            checked::file_stamp(index, p.node) == Some(p.stamp)
                && !overrides.is_hidden(&p.key)
                && !overrides.is_not_sensitive(&p.key, p.stamp.mtime, p.stamp.size)
        })
    }

    /// How many files [`Smart::visible`] lists.
    pub(crate) fn protected_count(&self, index: &Index, overrides: &Overrides) -> u32 {
        count(self.visible(index, overrides).count())
    }
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn key_now(shared: &Shared, version: u64) -> SmartKey {
    let rel = &shared.reclaim.relevance;
    SmartKey {
        version,
        usage: rel.usage_gen.load(Ordering::SeqCst),
        content: rel.content_gen.load(Ordering::SeqCst),
        ns: rel.ns_epoch.load(Ordering::SeqCst),
    }
}

/// Whether `s` is the layer of `content` now. An empty layer stays current
/// while the store is empty, whatever the version: nothing to judge.
fn is_current(shared: &Shared, s: &Smart, version: u64) -> bool {
    if s.key == key_now(shared, version) {
        return true;
    }
    s.scope.is_none()
        && shared
            .reclaim
            .relevance
            .store_now()
            .is_none_or(|st| st.is_empty())
}

/// The feature store, loaded from disk the first time.
pub(crate) fn ensure_store(shared: &Shared) -> Arc<FeatureStore> {
    let rel = &shared.reclaim.relevance;
    if let Some(s) = rel.store_now() {
        return s;
    }
    let _loading = lock(&rel.loading);
    if let Some(s) = rel.store_now() {
        return s;
    }
    let (store, notice) = FeatureStore::load(&rel.dir);
    if notice.is_some() {
        *lock(&rel.notice) = notice;
    }
    let s = Arc::new(store);
    *lock(&rel.store) = Some(Arc::clone(&s));
    rel.usage_gen.fetch_add(1, Ordering::SeqCst);
    s
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e3
}

/// Compute the smart layer of `content` over `base`, reusing `prev`'s scope
/// and baselines when only content or "Not sensitive" changed.
fn compute(
    shared: &Shared,
    content: &Content,
    base: &Base,
    key: SmartKey,
    prev: Option<&Smart>,
) -> Smart {
    let r = &shared.reclaim;
    let rel = &r.relevance;
    rel.computes.fetch_add(1, Ordering::Relaxed);
    let stamp = rel.stamps.fetch_add(1, Ordering::SeqCst) + 1;
    let Some(store) = rel.store_now().filter(|s| !s.is_empty()) else {
        return Smart::empty(key, stamp);
    };
    let index = &content.index;
    let now = now_secs();
    let mut timings = [0.0; 4];
    let reuse = prev
        .filter(|p| p.key.version == key.version && p.key.usage == key.usage && p.scope.is_some());
    let (scope, baselines) =
        match reuse.and_then(|p| Some((p.scope.clone()?, p.baselines.clone()?))) {
            Some(sb) => sb,
            None => {
                let (shot, downloads) = lock(&rel.dirs).clone();
                let t = Instant::now();
                let scope = Arc::new(Scope::new(&base.home, &shot, &downloads, index));
                timings[0] = ms(t);
                let t = Instant::now();
                let files: Vec<&FileFeatures> = store.iter().collect();
                let b = Arc::new(Baselines::build(&files, &scope, now));
                timings[1] = ms(t);
                (scope, b)
            }
        };
    let ns = lock(&r.overrides).overrides.only_not_sensitive();
    let neutral = Learning::empty(&rel.dir, Arc::new(SystemClock));
    let t = Instant::now();
    let claimed = smart::claimed_by(&base.findings, &r.rules, &ns);
    let out = smart::evaluate(&SmartInput {
        store: &store,
        index,
        scope: &scope,
        baselines: &baselines,
        learning: &neutral,
        rules: &r.rules,
        overrides: &ns,
        now,
        claimed: &claimed,
    });
    timings[2] = ms(t);
    let t = Instant::now();
    let mut judged = base.findings.clone();
    let rule_protected =
        smart::protect_rule_findings_with(&mut judged, &store, &scope, index, Some(&ns));
    let kept: HashSet<NodeId> = judged
        .iter()
        .flat_map(|f| f.items.iter().map(|it| it.node))
        .collect();
    let rule_seen: HashSet<NodeId> = base
        .findings
        .iter()
        .flat_map(|f| f.items.iter().map(|it| it.node))
        .collect();
    let rule_drop = rule_seen.difference(&kept).copied().collect();
    timings[3] = ms(t);

    let entry = |p: &smart::Protected| -> Option<ProtectedEntry> {
        let stamp = checked::file_stamp(index, p.node)?;
        Some(ProtectedEntry {
            node: p.node,
            category: p.category,
            reason: p.reason.clone(),
            key: ItemKey {
                path: checked::display(index, p.node),
                inode: stamp.inode,
            },
            name: checked::name(index, p.node),
            stamp,
        })
    };
    let mut seen = HashSet::new();
    let protected: Vec<ProtectedEntry> = out
        .protected
        .iter()
        .chain(&rule_protected)
        .filter(|p| seen.insert(p.node))
        .filter_map(entry)
        .collect();
    let stamps: HashMap<NodeId, Stamp> = out
        .findings
        .iter()
        .flat_map(|f| f.items.iter().map(|it| it.node))
        .filter_map(|id| checked::file_stamp(index, id).map(|s| (id, s)))
        .collect();
    let keys = out
        .groups
        .iter()
        .filter_map(|(&id, g)| {
            let s = stamps.get(&id)?;
            Some((
                ItemKey {
                    path: checked::display(index, id),
                    inode: s.inode,
                },
                g.clone(),
            ))
        })
        .collect();
    let mut would_find = HashMap::new();
    for f in &out.findings {
        *would_find.entry(f.rule_id.clone()).or_insert(0u32) += count(f.items.len());
    }
    Smart {
        key,
        stamp,
        scope: Some(scope),
        baselines: Some(baselines),
        out,
        stamps,
        keys,
        protected,
        rule_drop,
        rule_seen,
        would_find,
        timings,
    }
}

/// The current smart layer of `content` (read-locked by the caller),
/// computed now when it is stale.
pub(crate) fn smart_in(shared: &Shared, loaded: &Loaded, content: &Content) -> Arc<Smart> {
    if let Some(s) = lock(&loaded.smart).clone() {
        if shared.reclaim.relevance.store_now().is_some() && is_current(shared, &s, content.version)
        {
            return s;
        }
    }
    ensure_store(shared);
    let base = reclaim::base_in(shared, loaded, content);
    let _computing = lock(&shared.reclaim.relevance.compute);
    // Read after the wait: what the layer is computed from is at least
    // this new (a later change computes again).
    let key = key_now(shared, content.version);
    let prev = lock(&loaded.smart).clone();
    if let Some(s) = &prev {
        if is_current(shared, s, content.version) {
            return Arc::clone(s);
        }
    }
    let s = Arc::new(compute(shared, content, &base, key, prev.as_deref()));
    *lock(&loaded.smart) = Some(Arc::clone(&s));
    s
}

/// The smart layer a `Reclaim` build uses: the current one; else a stale
/// one (and a refresh starts); else, with none yet for this generation, one
/// computed now.
pub(crate) fn smart_for_build(
    shared: &Shared,
    loaded: &Loaded,
    content: &Content,
    base: &Base,
) -> Arc<Smart> {
    if let Some(s) = lock(&loaded.smart).clone() {
        if !is_current(shared, &s, content.version) {
            kick_refresh(shared);
        }
        return s;
    }
    ensure_store(shared);
    let _computing = lock(&shared.reclaim.relevance.compute);
    let prev = lock(&loaded.smart).clone();
    if let Some(s) = prev {
        return s;
    }
    let key = key_now(shared, content.version);
    let s = Arc::new(compute(shared, content, base, key, None));
    *lock(&loaded.smart) = Some(Arc::clone(&s));
    s
}

/// Bring the smart layer and the suggestions up to date now (the caller's
/// thread): the page stays served until the new one is installed.
pub(crate) fn refresh_now(shared: &Shared) {
    let Some(loaded) = shared.loaded() else {
        return;
    };
    // The listing never with the content locked.
    let commands = reclaim::commands(shared, loaded.generation);
    let content = read(&loaded.content);
    smart_in(shared, &loaded, &content);
    let before = lock(&loaded.reclaim).clone();
    let after = reclaim::reclaim_in(shared, &loaded, &content, commands);
    if !before.is_some_and(|b| Arc::ptr_eq(&b, &after)) {
        shared
            .reclaim
            .relevance
            .page_stamp
            .fetch_add(1, Ordering::SeqCst);
    }
}

/// Whether a page built over `smart` is out of date: a newer layer is due
/// for `version`, and a background refresh is (now) on its way to install
/// it and move `page_stamp`.
pub(crate) fn refreshing(shared: &Shared, smart: &Smart, version: u64) -> bool {
    if is_current(shared, smart, version) {
        return false;
    }
    kick_refresh(shared);
    true
}

/// [`refresh_now`] on a utility-QoS thread of its own; one at a time, and
/// once more if asked again meanwhile.
pub(crate) fn kick_refresh(shared: &Shared) {
    let rel = &shared.reclaim.relevance;
    {
        let mut st = lock(&rel.refresh);
        if st.running {
            st.again = true;
            return;
        }
        st.running = true;
    }
    let Some(this) = rel.this.get().and_then(Weak::upgrade) else {
        lock(&rel.refresh).running = false;
        return;
    };
    let worker = Arc::clone(&this);
    let started = spawn_named("grain-relevance", move || {
        grain_core::qos::Qos::utility().apply();
        #[cfg(feature = "test-hooks")]
        while lock(&worker.reclaim.relevance.refresh).hold {
            std::thread::sleep(Duration::from_millis(2));
        }
        loop {
            let _ = guard_ffi(AssertUnwindSafe(|| {
                refresh_now(&worker);
                Ok(())
            }));
            let mut st = lock(&worker.reclaim.relevance.refresh);
            if st.again {
                st.again = false;
                continue;
            }
            st.running = false;
            break;
        }
    });
    if started.is_err() {
        lock(&this.reclaim.relevance.refresh).running = false;
    }
}

/// Apply the pass-2 results not yet applied; true when any was.
fn apply_pending(shared: &Shared) -> bool {
    let rel = &shared.reclaim.relevance;
    let pending = std::mem::take(&mut *lock(&rel.pending));
    if pending.is_empty() {
        return false;
    }
    ensure_store(shared);
    let mut any = false;
    {
        let mut slot = lock(&rel.store);
        if let Some(store) = slot.as_mut() {
            let store = Arc::make_mut(store);
            for (key, c) in pending {
                any |= store.put_content(&key, c);
            }
        }
    }
    if any {
        rel.content_gen.fetch_add(1, Ordering::SeqCst);
    }
    any
}

/// Save the store as it is now (a failed save only means the next launch
/// reads those files again).
fn save_store(shared: &Shared) {
    if let Some(store) = shared.reclaim.relevance.store_now() {
        let _ = store.save();
    }
}

// ------------------------------------------------------------ conversions

fn file_key(k: FileKeyRec) -> FileKey {
    FileKey {
        dev: k.dev,
        inode: k.inode,
        mtime: k.mtime,
        size: k.size,
    }
}

fn file_key_rec(k: FileKey) -> FileKeyRec {
    FileKeyRec {
        dev: k.dev,
        inode: k.inode,
        mtime: k.mtime,
        size: k.size,
    }
}

fn usage(u: UsageRec) -> Usage {
    Usage {
        last_used: u.last_used,
        use_count: u.use_count,
        used_dates: u.used_dates,
        date_added: u.date_added,
        // Only the host and file name are kept: a signed URL's tokens are
        // not (final review M4).
        where_from: u
            .where_from
            .as_deref()
            .map(grain_core::relevance::kind::trimmed_source),
        fallback: u.fallback,
    }
}

fn meta(m: MetaRec) -> Meta {
    Meta {
        content_type: m.content_type,
        is_screen_capture: m.is_screen_capture,
        tags: m.tags,
        camera_make: m.camera_make,
        ai_source: m.ai_source,
        dataless: m.dataless,
        icloud: m.icloud,
    }
}

pub(crate) fn kind_rec(k: KindGroup) -> KindRec {
    match k {
        KindGroup::Screenshots => KindRec::Screenshots,
        KindGroup::ScreenRecordings => KindRec::ScreenRecordings,
        KindGroup::AiImages => KindRec::AiImages,
        KindGroup::CameraPhotos => KindRec::CameraPhotos,
        KindGroup::OtherImages => KindRec::OtherImages,
        KindGroup::Videos => KindRec::Videos,
        KindGroup::Documents => KindRec::Documents,
        KindGroup::Spreadsheets => KindRec::Spreadsheets,
        KindGroup::Presentations => KindRec::Presentations,
        KindGroup::Archives => KindRec::Archives,
        KindGroup::Installers => KindRec::Installers,
        KindGroup::Audio => KindRec::Audio,
        KindGroup::Other => KindRec::Other,
    }
}

#[cfg(feature = "test-hooks")]
fn kind_group(k: KindRec) -> KindGroup {
    match k {
        KindRec::Screenshots => KindGroup::Screenshots,
        KindRec::ScreenRecordings => KindGroup::ScreenRecordings,
        KindRec::AiImages => KindGroup::AiImages,
        KindRec::CameraPhotos => KindGroup::CameraPhotos,
        KindRec::OtherImages => KindGroup::OtherImages,
        KindRec::Videos => KindGroup::Videos,
        KindRec::Documents => KindGroup::Documents,
        KindRec::Spreadsheets => KindGroup::Spreadsheets,
        KindRec::Presentations => KindGroup::Presentations,
        KindRec::Archives => KindGroup::Archives,
        KindRec::Installers => KindGroup::Installers,
        KindRec::Audio => KindGroup::Audio,
        KindRec::Other => KindGroup::Other,
    }
}

fn category_rec(c: SensitiveCategory) -> CategoryRec {
    match c {
        SensitiveCategory::Identity => CategoryRec::Identity,
        SensitiveCategory::Financial => CategoryRec::Financial,
        SensitiveCategory::Medical => CategoryRec::Medical,
        SensitiveCategory::Legal => CategoryRec::Legal,
        SensitiveCategory::EducationWork => CategoryRec::EducationWork,
        SensitiveCategory::Credentials => CategoryRec::Credentials,
        SensitiveCategory::Communication => CategoryRec::Communication,
        SensitiveCategory::PersonalMedia => CategoryRec::PersonalMedia,
        SensitiveCategory::Other => CategoryRec::Other,
    }
}

fn category(c: CategoryRec) -> SensitiveCategory {
    match c {
        CategoryRec::Identity => SensitiveCategory::Identity,
        CategoryRec::Financial => SensitiveCategory::Financial,
        CategoryRec::Medical => SensitiveCategory::Medical,
        CategoryRec::Legal => SensitiveCategory::Legal,
        CategoryRec::EducationWork => SensitiveCategory::EducationWork,
        CategoryRec::Credentials => SensitiveCategory::Credentials,
        CategoryRec::Communication => SensitiveCategory::Communication,
        CategoryRec::PersonalMedia => SensitiveCategory::PersonalMedia,
        CategoryRec::Other => SensitiveCategory::Other,
    }
}

/// Every category, in the order "Probably important to you" lists them.
const CATEGORIES: [SensitiveCategory; 9] = [
    SensitiveCategory::Identity,
    SensitiveCategory::Financial,
    SensitiveCategory::Medical,
    SensitiveCategory::Legal,
    SensitiveCategory::EducationWork,
    SensitiveCategory::Credentials,
    SensitiveCategory::Communication,
    SensitiveCategory::PersonalMedia,
    SensitiveCategory::Other,
];

/// The stable id of a category ([`ProtectedCategory::category`]).
fn category_id(c: SensitiveCategory) -> &'static str {
    match c {
        SensitiveCategory::Identity => "identity",
        SensitiveCategory::Financial => "financial",
        SensitiveCategory::Medical => "medical",
        SensitiveCategory::Legal => "legal",
        SensitiveCategory::EducationWork => "education_work",
        SensitiveCategory::Credentials => "credentials",
        SensitiveCategory::Communication => "communication",
        SensitiveCategory::PersonalMedia => "personal_media",
        SensitiveCategory::Other => "other",
    }
}

fn hits_rec(h: TextHits) -> TextHitsRec {
    TextHitsRec {
        validated: h.validated.into_iter().map(category_rec).collect(),
        format_only: h
            .format_only
            .into_iter()
            .map(|(c, near_term)| FormatHitRec {
                category: category_rec(c),
                near_term,
            })
            .collect(),
        strong_terms: h.strong_terms.into_iter().map(category_rec).collect(),
        weak_terms: h.weak_terms.into_iter().map(category_rec).collect(),
    }
}

fn hits(h: TextHitsRec) -> TextHits {
    TextHits {
        validated: h.validated.into_iter().map(category).collect(),
        format_only: h
            .format_only
            .into_iter()
            .map(|f| (category(f.category), f.near_term))
            .collect(),
        strong_terms: h.strong_terms.into_iter().map(category).collect(),
        weak_terms: h.weak_terms.into_iter().map(category).collect(),
    }
}

fn read_content(c: ContentRec) -> Read {
    Read {
        text_hits: c.text_hits.map(hits),
        vision: c.vision.map(|v| VisionResult {
            document: v.document,
            faces: v.faces,
            text_hits: hits(v.text_hits),
        }),
        // Only what the names say is kept, never the names (final review
        // I9).
        archive: c.archive_names.as_deref().map(sensitive::archive_summary),
        partial: c.partial,
        readable: c.readable,
        camera_make: c.camera_make,
        ai_source: c.ai_source,
    }
}

// ------------------------------------------------------------------ calls

fn relevance_scope(
    shared: &Shared,
    screenshot_dir: String,
    download_dirs: Vec<String>,
) -> Result<RelevanceScope, FfiError> {
    let rel = &shared.reclaim.relevance;
    let shot = if screenshot_dir.trim().is_empty() {
        DEFAULT_SCREENSHOT_DIR.to_string()
    } else {
        screenshot_dir
    };
    let mut downloads: Vec<String> = download_dirs
        .into_iter()
        .filter(|d| !d.trim().is_empty())
        .collect();
    downloads.sort();
    downloads.dedup();
    let changed = {
        let mut dirs = lock(&rel.dirs);
        let new = (shot.clone(), downloads.clone());
        let changed = *dirs != new;
        *dirs = new;
        changed
    };
    if changed {
        rel.usage_gen.fetch_add(1, Ordering::SeqCst);
    }
    let loaded = shared.current()?;
    let content = read(&loaded.content);
    let home = shared.reclaim_home();
    let scope = Scope::new(&home, &shot, &downloads, &content.index);
    Ok(RelevanceScope {
        paths: checked::home_folders(&content.index, &home),
        excluded: scope.excluded_roots(),
        home,
    })
}

/// Validate `batch` against the index (a record whose path isn't a live
/// file with its inode is dropped: ruling F25, Review Focus 4) and buffer
/// the rest for `end_usage_pass`.
fn put_usage(shared: &Shared, batch: Vec<FileUsageRec>) -> Result<(), FfiError> {
    let loaded = shared.current()?;
    let accepted = {
        let content = read(&loaded.content);
        let index = &content.index;
        let mut folders: HashMap<String, HashMap<Vec<u8>, NodeId>> = HashMap::new();
        let mut accepted = Vec::with_capacity(batch.len());
        for r in batch {
            let path = crate::shown(Path::new(&r.path));
            let Some((dir, name)) = path.rsplit_once('/') else {
                continue;
            };
            let children = folders.entry(dir.to_string()).or_insert_with(|| {
                index
                    .find(Path::new(if dir.is_empty() { "/" } else { dir }))
                    .map(|d| checked::children_by_name(index, d))
                    .unwrap_or_default()
            });
            let Some(&id) = children.get(name.as_bytes()) else {
                continue;
            };
            let Some(stamp) = checked::file_stamp(index, id) else {
                continue;
            };
            if stamp.inode != r.key.inode {
                continue;
            }
            accepted.push(FileFeatures {
                key: file_key(r.key),
                path: checked::display(index, id),
                name: checked::name(index, id),
                usage: usage(r.usage),
                meta: meta(r.meta),
                content: None,
            });
        }
        accepted
    };
    lock(&shared.reclaim.relevance.incoming).extend(accepted);
    Ok(())
}

/// Which of `stubs`' `(inode, mtime, size)` a live file of the current
/// index still has; `None` without an index (every stub is then kept).
fn live_stamps(
    shared: &Shared,
    stubs: &[&FileFeatures],
) -> Option<std::collections::HashSet<(u64, i64, u64)>> {
    let wanted: std::collections::HashSet<(u64, i64, u64)> = stubs
        .iter()
        .map(|f| (f.key.inode, f.key.mtime, f.key.size))
        .collect();
    let loaded = shared.loaded()?;
    let content = read(&loaded.content);
    let index = &content.index;
    Some(
        index
            .ids()
            .filter_map(|id| crate::checked::file_stamp(index, id))
            .map(|s| (s.inode, s.mtime, s.size))
            .filter(|k| wanted.contains(k))
            .collect(),
    )
}

/// Swap the pass's records in as the store (keeping what pass 2 read from
/// files that haven't changed), save it once, and bring the suggestions up
/// to date (ruling F28).
fn end_usage_pass(shared: &Shared) -> Result<(), FfiError> {
    let rel = &shared.reclaim.relevance;
    apply_pending(shared);
    let incoming = std::mem::take(&mut *lock(&rel.incoming));
    let old = ensure_store(shared);
    let mut next = FeatureStore::empty(&rel.dir);
    for mut f in incoming {
        if let Some(o) = old.get(&f.key) {
            f.content = o.content.clone();
            if f.meta.camera_make.is_none() {
                f.meta.camera_make = o.meta.camera_make.clone();
            }
            f.meta.ai_source |= o.meta.ai_source;
        }
        next.put(f);
    }
    // Duplicate copies' stub records (and what was read from them) stay
    // while pass 1 didn't collect the file and some live file of the index
    // is still that very file (inode, mtime, size): a stub of a trashed or
    // edited copy goes, with its path.
    let stubs: Vec<&FileFeatures> = old
        .iter()
        .filter(|f| crate::dupes::is_stub(f))
        .filter(|f| {
            next.find_live(f.key.inode, f.key.mtime, f.key.size)
                .is_none()
        })
        .collect();
    if !stubs.is_empty() {
        let live = live_stamps(shared, &stubs);
        for f in stubs {
            let key = (f.key.inode, f.key.mtime, f.key.size);
            if live.as_ref().is_none_or(|l| l.contains(&key)) {
                next.put(f.clone());
            }
        }
    }
    drop(old);
    let saved = next.save();
    *lock(&rel.store) = Some(Arc::new(next));
    rel.usage_gen.fetch_add(1, Ordering::SeqCst);
    refresh_now(shared);
    saved.map_err(FfiError::from)
}

/// Candidates Grain can't judge until pass 2 reads them, newest first, after
/// applying what pass 2 sent since the last call (so the suggestions are up
/// to date when this returns).
fn needs_content(shared: &Shared, limit: u32) -> Result<Vec<ContentRequest>, FfiError> {
    if apply_pending(shared) {
        poke_save(shared);
    }
    refresh_now(shared);
    let loaded = shared.current()?;
    let smart = {
        let content = read(&loaded.content);
        smart_in(shared, &loaded, &content)
    };
    let store = ensure_store(shared);
    let mut asked: Vec<(&FileFeatures, KindGroup)> = smart
        .out
        .needs_content
        .iter()
        .filter_map(|k| store.get(k))
        .map(|f| (f, kind_of(f)))
        .collect();
    asked.sort_by(|(a, _), (b, _)| {
        b.usage
            .date_added
            .cmp(&a.usage.date_added)
            .then(b.key.mtime.cmp(&a.key.mtime))
            .then(a.path.cmp(&b.path))
    });
    let mut out: Vec<ContentRequest> = asked
        .into_iter()
        .take(limit as usize)
        .map(|(f, k)| ContentRequest {
            key: file_key_rec(f.key),
            path: f.path.clone(),
            kind: kind_rec(k),
        })
        .collect();
    // Then duplicate copies not read yet (spec §A3), after smart's own.
    let mine: HashSet<FileKey> = out.iter().map(|r| file_key(r.key)).collect();
    let room = (limit as usize).saturating_sub(out.len());
    drop(store);
    out.extend(crate::dupes::content_requests(shared, &loaded, room, &mine));
    Ok(out)
}

/// Save (and apply) pass-2 results a few seconds after the last one.
fn poke_save(shared: &Shared) {
    let Some(this) = shared.reclaim.relevance.this.get().and_then(Weak::upgrade) else {
        return;
    };
    let worker = Arc::downgrade(&this);
    this.reclaim
        .relevance
        .saver
        .poke("grain-relevance-save", CONTENT_SAVE_AFTER, move || {
            let Some(shared) = worker.upgrade() else {
                return;
            };
            if apply_pending(&shared) {
                kick_refresh(&shared);
            }
            save_store(&shared);
        });
}

fn put_content(shared: &Shared, key: FileKeyRec, content: ContentRec) {
    let c = read_content(content);
    lock(&shared.reclaim.relevance.pending).push((file_key(key), c));
    poke_save(shared);
}

/// The visible protected files of the current smart layer, with the index
/// and overrides they were filtered by.
fn with_protected<T>(
    shared: &Shared,
    f: impl FnOnce(Vec<&ProtectedEntry>) -> T,
) -> Result<T, FfiError> {
    let loaded = shared.current()?;
    let content = read(&loaded.content);
    let smart = lock(&loaded.smart).clone();
    let state = lock(&shared.reclaim.overrides);
    let list = match &smart {
        Some(s) => s.visible(&content.index, &state.overrides).collect(),
        None => Vec::new(),
    };
    Ok(f(list))
}

fn protected_files(shared: &Shared) -> Result<Vec<ProtectedCategory>, FfiError> {
    with_protected(shared, |list| {
        CATEGORIES
            .iter()
            .filter_map(|&c| {
                let n = list.iter().filter(|p| p.category == c).count();
                (n > 0).then(|| ProtectedCategory {
                    category: category_id(c).to_string(),
                    count: count(n),
                })
            })
            .collect()
    })
}

fn protected_page(
    shared: &Shared,
    category: &str,
    offset: u32,
    limit: u32,
) -> Result<Vec<ProtectedItem>, FfiError> {
    let Some(c) = CATEGORIES
        .iter()
        .copied()
        .find(|&c| category_id(c) == category)
    else {
        return Err(FfiError::gone());
    };
    let limit = if limit == 0 {
        PAGE_MAX
    } else {
        limit.min(PAGE_MAX)
    };
    with_protected(shared, |list| {
        let mut of: Vec<&ProtectedEntry> = list.into_iter().filter(|p| p.category == c).collect();
        of.sort_by(|a, b| a.key.path.cmp(&b.key.path).then(a.node.cmp(&b.node)));
        of.into_iter()
            .skip(offset as usize)
            .take(limit as usize)
            .map(|p| ProtectedItem {
                key: ItemKeyRec {
                    path: p.key.path.clone(),
                    inode: p.key.inode,
                },
                name: p.name.clone(),
                path: p.key.path.clone(),
                reason: p.reason.clone(),
            })
            .collect()
    })
}

/// "Not sensitive" on one file: this version of it only (ruling F22).
fn mark_not_sensitive(shared: &Shared, key: ItemKeyRec) -> Result<(), FfiError> {
    let loaded = shared.current()?;
    let stamp = {
        let content = read(&loaded.content);
        let index = &content.index;
        checked::find_live(index, Path::new(&key.path), key.inode)
            .and_then(|id| checked::file_stamp(index, id))
            .ok_or_else(|| FfiError::NotFound {
                path: key.path.clone(),
            })?
    };
    let k = ItemKey {
        path: key.path,
        inode: key.inode,
    };
    let saved = reclaim::change_overrides(shared, |o| {
        o.mark_not_sensitive(&k, stamp.mtime, stamp.size)
    });
    shared
        .reclaim
        .relevance
        .ns_epoch
        .fetch_add(1, Ordering::SeqCst);
    kick_refresh(shared);
    saved
}

/// "Protect again" on a file marked "Not sensitive" (final review I5): the
/// mark is removed, whatever the file's version, and the suggestions are
/// rebuilt in the background so it is protected again. A key with no mark
/// changes nothing.
fn unmark_not_sensitive(shared: &Shared, key: ItemKeyRec) -> Result<(), FfiError> {
    let k = ItemKey {
        path: key.path,
        inode: key.inode,
    };
    let saved = reclaim::change_overrides(shared, |o| o.unmark_not_sensitive(&k));
    shared
        .reclaim
        .relevance
        .ns_epoch
        .fetch_add(1, Ordering::SeqCst);
    kick_refresh(shared);
    saved
}

/// The files marked "Not sensitive" for Settings › Cleanup, each with
/// whether the mark still applies (the file is at its path with the
/// marked version).
pub(crate) fn not_sensitive_items(
    shared: &Shared,
    marked: Vec<(ItemKey, i64, u64)>,
) -> Vec<NotSensitiveItem> {
    let loaded = shared.loaded();
    let content = loaded.as_ref().map(|l| read(&l.content));
    marked
        .into_iter()
        .map(|(k, mtime, size)| {
            let current = content.as_ref().is_some_and(|c| {
                checked::find_live(&c.index, Path::new(&k.path), k.inode)
                    .and_then(|id| checked::file_stamp(&c.index, id))
                    .is_some_and(|st| st.mtime == mtime && st.size == size)
            });
            NotSensitiveItem {
                name: k.path.rsplit('/').next().unwrap_or(&k.path).to_string(),
                key: ItemKeyRec {
                    path: k.path,
                    inode: k.inode,
                },
                current,
            }
        })
        .collect()
}

/// Learning changed: the suggestions are built again (no evaluation).
pub(crate) fn learned(shared: &Shared) {
    lock(&shared.reclaim.overrides).epoch += 1;
    if let Some(loaded) = shared.loaded() {
        *lock(&loaded.reclaim) = None;
    }
}

/// Learn `decision` on the smart item `key`, if it is one. A failed save
/// only loses this one lesson.
pub(crate) fn learn_from(shared: &Shared, key: &ItemKey, decision: Decision) {
    let Some(loaded) = shared.loaded() else {
        return;
    };
    let group = lock(&loaded.smart)
        .as_ref()
        .and_then(|s| s.group_of_key(key));
    let Some(g) = group else {
        return;
    };
    {
        let mut l = lock(&shared.reclaim.relevance.learning);
        l.record(&g, decision);
        let _ = l.save();
    }
    learned(shared);
}

/// The learning groups of trashed nodes of `generation`, before the trash
/// takes them out of the index.
pub(crate) fn groups_of_nodes(
    shared: &Shared,
    generation: u64,
    ids: &[u32],
) -> Vec<Option<GroupKey>> {
    let smart = shared
        .loaded()
        .filter(|l| l.generation == generation)
        .and_then(|l| lock(&l.smart).clone());
    ids.iter()
        .map(|&id| {
            smart
                .as_ref()
                .and_then(|s| s.out.groups.get(&NodeId(id)).cloned())
        })
        .collect()
}

/// Learn from one trash action (history id, group per file): Trash once per
/// group.
pub(crate) fn learn_trashed(shared: &Shared, trashed: &[(String, GroupKey)]) {
    if trashed.is_empty() {
        return;
    }
    {
        let mut l = lock(&shared.reclaim.relevance.learning);
        // One trash action is one decision per group (final review I7).
        l.record_once(trashed.iter().map(|(_, g)| g), Decision::Trash);
        for (id, g) in trashed {
            l.note_trashed(id, g);
        }
        let _ = l.save();
    }
    learned(shared);
}

/// Learn from one Put back (or Undo) of the trashes `ids` (ruling F31):
/// Put back once per group.
pub(crate) fn learn_put_back(shared: &Shared, ids: &[String]) {
    let any = {
        let mut l = lock(&shared.reclaim.relevance.learning);
        let groups: Vec<GroupKey> = ids
            .iter()
            .filter_map(|id| l.trashed_group(id).cloned())
            .collect();
        // One Put back (or Undo) is one decision per group (final review
        // I7).
        l.record_once(&groups, Decision::PutBack);
        if !groups.is_empty() {
            let _ = l.save();
        }
        !groups.is_empty()
    };
    if any {
        learned(shared);
    }
}

fn change_learning(shared: &Shared, change: impl FnOnce(&mut Learning)) -> Result<(), FfiError> {
    let saved = {
        let mut l = lock(&shared.reclaim.relevance.learning);
        change(&mut l);
        l.save()
    };
    learned(shared);
    saved.map_err(FfiError::from)
}

#[uniffi::export]
impl Engine {
    /// What pass 1 queries (`paths`, minus anything at or below `excluded`),
    /// for the screenshot folder and download folders Swift read (`~`
    /// allowed). Rust keeps the folders for judging "filed" and the
    /// download groups; a change makes the next pass's suggestions use them.
    /// `NotFound` before anything is loaded. Relevance queue.
    pub fn relevance_scope(
        &self,
        screenshot_dir: String,
        download_dirs: Vec<String>,
    ) -> Result<RelevanceScope, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            relevance_scope(&self.shared, screenshot_dir, download_dirs)
        }))
    }

    /// A batch of pass-1 records (any size; 2,000 is good). A record whose
    /// path isn't a live file with its inode in the index is dropped (stale
    /// Spotlight results). Kept until `end_usage_pass`. Relevance queue.
    pub fn put_usage(&self, batch: Vec<FileUsageRec>) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| put_usage(&self.shared, batch)))
    }

    /// The end of pass 1, after its last `put_usage`: the batches become the
    /// feature store (files not in them are forgotten; what pass 2 read from
    /// unchanged files is kept), saved once, and the suggestions are brought
    /// up to date before this returns (reload them after). Call it only for
    /// a pass that ran: with no records it empties the store. Relevance
    /// queue.
    pub fn end_usage_pass(&self) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| end_usage_pass(&self.shared)))
    }

    /// Up to `limit` files pass 2 should read (candidates Grain can't judge
    /// yet), newest first. First applies what `put_content` sent since the
    /// last call and brings the suggestions up to date, so: ask, reload the
    /// suggestions, read, `put_content` each, ask again until empty.
    /// Relevance queue.
    pub fn needs_content(&self, limit: u32) -> Result<Vec<ContentRequest>, FfiError> {
        guard_ffi(AssertUnwindSafe(|| needs_content(&self.shared, limit)))
    }

    /// The categories `text` hits (validated numbers, format-only numbers,
    /// terms in every shipped language), in memory: the text is dropped on
    /// return and only categories come back. Pass NFC text. Relevance queue.
    pub fn text_hits(&self, text: String) -> Result<TextHitsRec, FfiError> {
        guard_ffi(AssertUnwindSafe(move || {
            let h = sensitive::text_hits(&text);
            drop(text);
            Ok(hits_rec(h))
        }))
    }

    /// What pass 2 read from the file at `key` (ignored if the file changed
    /// since it was asked for). Applied at the next `needs_content`, or a
    /// few seconds after the last call, and saved then. Relevance queue.
    pub fn put_content(&self, key: FileKeyRec, content: ContentRec) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            put_content(&self.shared, key, content);
            Ok(())
        }))
    }

    /// "Probably important to you": its categories with counts, in a fixed
    /// order, empty ones left out. Reclaim queue.
    pub fn protected_files(&self) -> Result<Vec<ProtectedCategory>, FfiError> {
        guard_ffi(AssertUnwindSafe(|| protected_files(&self.shared)))
    }

    /// One page of a category (`ProtectedCategory::category`), by path:
    /// `limit` files (at most 50; 0 is 50) from `offset`. `NotFound` for an
    /// unknown category. Reclaim queue.
    pub fn protected_page(
        &self,
        category: String,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<ProtectedItem>, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            protected_page(&self.shared, &category, offset, limit)
        }))
    }

    /// "Not sensitive" on one protected file (saved with the overrides): it
    /// leaves the list at once and can be suggested once the suggestions
    /// are rebuilt in the background. Only this version of the file: an
    /// edit judges it again. `NotFound` when the file is gone. Interactive
    /// queue.
    pub fn mark_not_sensitive(&self, key: ItemKeyRec) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| mark_not_sensitive(&self.shared, key)))
    }

    /// "Protect again": take the "Not sensitive" mark off a file (saved
    /// with the overrides), so it is protected again once the suggestions
    /// are rebuilt in the background (watch `suggestions_stamp`). Also the
    /// Undo of "Not sensitive". Settings › Cleanup lists the marked files
    /// (`RulesPage::not_sensitive`). A key with no mark changes nothing.
    /// Interactive queue.
    pub fn unmark_not_sensitive(&self, key: ItemKeyRec) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| unmark_not_sensitive(&self.shared, key)))
    }

    /// "Learn from my choices" (saved). Off, every group counts the same and
    /// nothing is learned; what was learned is kept. Interactive queue.
    pub fn set_learning(&self, on: bool) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            change_learning(&self.shared, |l| l.set_enabled(on))
        }))
    }

    /// Moves whenever a refresh installs a new suggestions page that no
    /// `suggestions()` call asked for: the background rebuild after "Not
    /// sensitive", pass 2's debounced results, the end of a usage pass.
    /// While such a rebuild is pending, reload Suggestions when it moves.
    /// Interactive queue.
    pub fn suggestions_stamp(&self) -> Result<u64, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            Ok(self
                .shared
                .reclaim
                .relevance
                .page_stamp
                .load(Ordering::SeqCst))
        }))
    }

    /// Whether "Learn from my choices" is on. Interactive queue.
    pub fn learning_enabled(&self) -> Result<bool, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            Ok(lock(&self.shared.reclaim.relevance.learning).enabled())
        }))
    }

    /// "Reset what Grain learned" (saved). Interactive queue.
    pub fn reset_learning(&self) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            change_learning(&self.shared, Learning::reset)
        }))
    }
}

/// A deterministic stand-in for Spotlight's answers about every user file
/// in scope of the index: for the perf budget, at the real scale.
#[cfg(feature = "test-hooks")]
fn synth_features(shared: &Shared) -> Result<u64, FfiError> {
    let loaded = shared.current()?;
    let content = read(&loaded.content);
    let index = &content.index;
    let home = shared.reclaim_home();
    let (shot, downloads) = lock(&shared.reclaim.relevance.dirs).clone();
    let scope = Scope::new(&home, &shot, &downloads, index);
    let now = now_secs();
    let day = 86_400i64;
    let mut store = FeatureStore::empty(&shared.reclaim.relevance.dir);
    for (id, path) in checked::user_files(index, &home) {
        if !scope.contains(&path) {
            continue;
        }
        let Some(stamp) = checked::file_stamp(index, id) else {
            continue;
        };
        let name = checked::name(index, id);
        let h = stamp.inode.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32;
        let added = now - (20 + (h % 900) as i64) * day;
        let opened = h % 5 < 3;
        let used: Vec<i64> = if opened {
            let first = (added + ((h >> 8) % 40) as i64 * day).min(now);
            if (h >> 16) % 4 == 0 {
                vec![first, (first + 3 * day).min(now)]
            } else {
                vec![first]
            }
        } else {
            Vec::new()
        };
        let ext = name
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .unwrap_or_default();
        let content_type = match ext.as_str() {
            "png" => "public.png",
            "jpg" | "jpeg" => "public.jpeg",
            "heic" => "public.heic",
            "pdf" => "com.adobe.pdf",
            "mov" => "com.apple.quicktime-movie",
            "mp4" => "public.mpeg-4",
            "dmg" => "com.apple.disk-image-udif",
            "zip" => "public.zip-archive",
            "txt" | "md" => "public.plain-text",
            _ => "public.data",
        };
        let shot = name.starts_with("Screenshot ") || name.starts_with("Screen Shot ");
        store.put(FileFeatures {
            key: FileKey {
                dev: 1,
                inode: stamp.inode,
                mtime: stamp.mtime,
                size: stamp.size,
            },
            path,
            name,
            usage: Usage {
                last_used: used.last().copied(),
                use_count: opened.then_some(count(used.len())),
                used_dates: used,
                date_added: Some(added),
                where_from: None,
                fallback: false,
            },
            meta: Meta {
                content_type: content_type.to_string(),
                is_screen_capture: shot,
                ..Meta::default()
            },
            content: Some(Read {
                text_hits: Some(TextHits::default()),
                vision: Some(VisionResult::default()),
                readable: true,
                ..Read::default()
            }),
        });
    }
    let n = store.len() as u64;
    drop(content);
    *lock(&shared.reclaim.relevance.store) = Some(Arc::new(store));
    shared
        .reclaim
        .relevance
        .usage_gen
        .fetch_add(1, Ordering::SeqCst);
    Ok(n)
}

/// Hooks for the Rust tests only.
#[cfg(feature = "test-hooks")]
#[uniffi::export]
impl Engine {
    /// How many files the feature store holds (loading it if needed).
    pub fn debug_relevance_files(&self) -> Result<u64, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            Ok(ensure_store(&self.shared).len() as u64)
        }))
    }

    /// Apply pass-2 results and save the store now (not after the
    /// debounce), then bring the suggestions up to date.
    pub fn debug_flush_relevance(&self) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            apply_pending(&self.shared);
            save_store(&self.shared);
            refresh_now(&self.shared);
            Ok(())
        }))
    }

    /// While `hold` is true, background refreshes wait before they start.
    pub fn debug_hold_refresh(&self, hold: bool) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            lock(&self.shared.reclaim.relevance.refresh).hold = hold;
            Ok(())
        }))
    }

    /// Wait (up to 30 s) until no background refresh runs. True when idle.
    pub fn debug_wait_relevance(&self) -> Result<bool, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            let deadline = Instant::now() + Duration::from_secs(30);
            while lock(&self.shared.reclaim.relevance.refresh).running {
                if Instant::now() > deadline {
                    return Ok(false);
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            Ok(true)
        }))
    }

    /// The learned multiplier of the group (`kind`, `folder`).
    pub fn debug_multiplier(&self, kind: KindRec, folder: String) -> Result<f64, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            let g = GroupKey {
                kind: kind_group(kind),
                folder,
            };
            Ok(lock(&self.shared.reclaim.relevance.learning).multiplier(&g))
        }))
    }

    /// How many smart layers were computed.
    pub fn debug_smart_computes(&self) -> Result<u64, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            Ok(self
                .shared
                .reclaim
                .relevance
                .computes
                .load(Ordering::Relaxed))
        }))
    }

    /// Features for every user file in scope of the current index,
    /// synthesised deterministically (in memory, never saved): the perf
    /// budget's stand-in for pass 1 at the real scale. Returns how many.
    pub fn debug_synth_features(&self) -> Result<u64, FfiError> {
        guard_ffi(AssertUnwindSafe(|| synth_features(&self.shared)))
    }

    /// Compute the smart layer of the current content from scratch (as the
    /// prefetch thread does), then drop the junk pass's cache so the next
    /// `suggestions()` runs the pass again (the cold budget's shape).
    /// Returns [scope, baselines, evaluate, rule protection, total] in ms.
    pub fn debug_prepare_smart(&self) -> Result<Vec<f64>, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            let shared = &self.shared;
            let loaded = shared.current()?;
            *lock(&loaded.smart) = None;
            let t = Instant::now();
            let s = {
                let content = read(&loaded.content);
                smart_in(shared, &loaded, &content)
            };
            let total = ms(t);
            *lock(&loaded.reclaim_base) = None;
            *lock(&loaded.reclaim) = None;
            let mut v = s.timings.to_vec();
            v.push(total);
            Ok(v)
        }))
    }
}
