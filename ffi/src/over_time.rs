//! Storage over time: the history store (daily samples, write buckets and
//! the event log), Growth, Live activity, Storage Health, the forecast and
//! the notification requests. Rust decides what to notify; Swift delivers.
//!
//! The store is one file per container: `history-<container uuid>.v1.log`
//! in Grain's support folder (`<data dir>/history-fixture.v1.log` in
//! fixture mode; in memory only in fixture mode without a data dir). It is
//! opened (and pruned) on first use. Samples and log events are flushed
//! when they are appended; write buckets by [`Engine::flush_history`],
//! which the app calls every minute and on quit.
//!
//! Lock order: a generation's `content` lock (when one is needed) first,
//! then this module's mutexes, in field order of [`OverTimeShared`]
//! (settings, front, names, attrib, own, health, tracker, store, rises,
//! notice). Each is held alone, except `attrib` (held while `own` is
//! taken), `health` (held while Storage Health computes, which takes
//! `tracker` and `store` briefly to copy what it reads), `tracker` (held
//! while Storage Health copies from the store) and `store` (held while the
//! open sets `notice`). Code holding one
//! of them never takes a content lock: what needs the index is read
//! before, or after the store is let go.

#![deny(unsafe_code)]

use crate::engine::{lock, now_secs, read, Content, Loaded, Shared};
use crate::{
    checked, guard_ffi, Activity, ActivityBy, ActivityRange, ActivityRow, AlertInfo, Engine,
    EvidenceSourceRec, FfiError, FindingAction, FindingChart, FindingChartKind, FindingChartPoint,
    FindingEvidence, FindingInfo, FindingKindRec, ForecastInfo, Growth, GrowthBy, GrowthPoint,
    GrowthRange, GrowthRow, HealthInfo, LiveState, NodeRef, NotificationRequest, NotifyKind,
    NotifyKinds, OverTimeSettings, RingSlice, Route, SampleReason, Sensitivity, SinceLastOpen,
    TimelineColumn, TimelineStack,
};
use grain_core::activity::{attribution_folder, ActivityTracker, AlertSettings, HOME_NAME};
use grain_core::classify::Category;
use grain_core::health::forecast::{forecast, forecast_text, Forecast};
use grain_core::health::{
    self, ChartKind, Cleanup, EvidenceSource, Finding, FindingKind, HealthInput, HealthSettings,
    SuggestedAction,
};
use grain_core::history::sample::day_of;
use grain_core::history::{AlertRecord, Bucket, DailySample, HistoryStore, LogEvent};
use grain_core::index::NodeId;
use grain_core::store;
use grain_core::units::fmt_bytes_plain;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const MINUTE: i64 = 60;
const TEN_MINUTES: i64 = 600;
const HOUR: i64 = 3_600;
const DAY: i64 = 86_400;
const GB: u64 = 1_000_000_000;
/// A scan or catch-up that finds this much more reclaimable space notifies.
const NEW_RECLAIMABLE_BYTES: u64 = 20 * GB;
/// "Since you last opened Grain" needs this long away...
const SINCE_MIN_SECS: i64 = 12 * HOUR;
/// ...and this much change.
const SINCE_MIN_BYTES: u64 = 100_000_000;
/// Rows of "What grew" kept, growth and shrinks each.
const MAX_ROWS: usize = 50;
/// Owners stacked in a timeline column or a ring before "Everything else".
const TOP_PARTS: usize = 5;
const EVERYTHING_ELSE: &str = "Everything else";
/// "Recent alerts" reach back this far.
const ALERT_DAYS: i64 = 30;
/// Days of samples Storage Health reads (baselines, the 90-day free-space
/// slope, the 60-day forecast).
const HEALTH_DAYS: u32 = 120;
/// How long a trash or Put back waits for its Trash change to come in.
const OWN_KEEP_SECS: i64 = 120;
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
/// Tools with a data folder of their own (the attribution's owners that
/// aren't apps) and the bundle id prefix of their app.
const TOOL_APPS: [(&str, &str); 3] = [
    ("Docker", "com.docker."),
    ("Xcode", "com.apple.dt.Xcode"),
    ("Photos", "com.apple.Photos"),
];

/// The settings in effect.
#[derive(Debug, Clone, Copy, Default)]
struct Settings {
    health: HealthSettings,
    notify: NotifyKinds,
    tz: i32,
}

/// The apps in front, as the app last reported them.
#[derive(Debug, Default)]
struct Front {
    /// False until the app first reports: nothing counts as background.
    known: bool,
    frontmost: Option<String>,
    with_windows: Vec<String>,
}

/// The owner names of one generation: bundle id to (name, bundle node).
struct Names {
    generation: u64,
    apps: HashMap<String, (String, NodeId)>,
    /// The topmost build and dependency folders' paths, on first use.
    build_roots: Option<Arc<HashSet<String>>>,
    /// The home folder as activity rows name folders (its display path),
    /// shown as "Your home folder", never the account's name.
    home: Option<String>,
}

/// Where a folder's growth is counted, per generation and top-folder list.
struct Attrib {
    generation: u64,
    /// The taken_at of the sample the top folders are from.
    stamp: Option<i64>,
    top: HashSet<NodeId>,
    /// Synced folder to (attribution folder's path, owner key).
    memo: HashMap<NodeId, (String, Option<String>)>,
}

/// A change Grain made itself: what a trash put into the Trash folder
/// (`bytes` > 0) or a Put back took out of it.
struct OwnChange {
    folder: PathBuf,
    bytes: i64,
    at: i64,
}

/// The history store and whether it is written to disk.
struct Slot {
    store: HistoryStore,
    persist: bool,
    /// When it was last pruned (opened, or the daily prune).
    pruned_at: i64,
}

/// What the over-time half shares across calls (in [`Shared::over_time`]).
pub(crate) struct OverTimeShared {
    settings: Mutex<Settings>,
    front: Mutex<Front>,
    names: Mutex<Option<Arc<Names>>>,
    attrib: Mutex<Option<Attrib>>,
    own: Mutex<Vec<OwnChange>>,
    /// The last Storage Health computed, and what it was computed from.
    /// Held for a whole computation (one at a time), before `tracker` and
    /// `store`.
    health: Mutex<Option<(HealthKey, Arc<HealthState>)>>,
    tracker: Mutex<ActivityTracker>,
    store: Mutex<Option<Slot>>,
    /// Rises of the reclaimable total over 20 GB not yet notified:
    /// `(at, bytes)`.
    rises: Mutex<Vec<(i64, u64)>>,
    /// The history file couldn't be read when it was opened (the reset
    /// notice), until the app takes it.
    notice: Mutex<Option<String>>,
    /// Test hook: the reclaimable total samples store.
    #[cfg(feature = "test-hooks")]
    reclaim_override: Mutex<Option<u64>>,
    /// Test hook: Storage Health computations done (not reused).
    #[cfg(feature = "test-hooks")]
    health_runs: std::sync::atomic::AtomicU64,
}

impl OverTimeShared {
    pub(crate) fn new() -> OverTimeShared {
        OverTimeShared {
            settings: Mutex::new(Settings::default()),
            front: Mutex::new(Front::default()),
            names: Mutex::new(None),
            attrib: Mutex::new(None),
            own: Mutex::new(Vec::new()),
            health: Mutex::new(None),
            tracker: Mutex::new(ActivityTracker::new(AlertSettings::default())),
            store: Mutex::new(None),
            rises: Mutex::new(Vec::new()),
            notice: Mutex::new(None),
            #[cfg(feature = "test-hooks")]
            reclaim_override: Mutex::new(None),
            #[cfg(feature = "test-hooks")]
            health_runs: Default::default(),
        }
    }

    fn settings(&self) -> Settings {
        *lock(&self.settings)
    }
}

// ---------------------------------------------------------------------------
// Small helpers

/// `yyyy, month (1-12), day` of a day number (days since the Unix epoch).
fn civil(day: u32) -> (i64, u32, u32) {
    let z = i64::from(day) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// "26 Nov".
fn short_date(day: u32) -> String {
    let (_, m, d) = civil(day);
    format!("{d} {}", MONTHS[(m as usize).saturating_sub(1).min(11)])
}

fn weekday(day: u32) -> &'static str {
    WEEKDAYS[((u64::from(day) + 4) % 7) as usize]
}

/// "+3.2 GB", "−2.1 GB" (a real minus sign).
fn signed(bytes: i64) -> String {
    let size = fmt_bytes_plain(bytes.unsigned_abs());
    if bytes < 0 {
        format!("\u{2212}{size}")
    } else {
        format!("+{size}")
    }
}

fn diff(end: u64, start: u64) -> i64 {
    i64::try_from(end).unwrap_or(i64::MAX) - i64::try_from(start).unwrap_or(i64::MAX)
}

/// The last component of a path ("/" for the root).
fn last_component(path: &str) -> String {
    path.trim_end_matches('/')
        .rsplit('/')
        .find(|c| !c.is_empty())
        .unwrap_or("/")
        .to_string()
}

/// Local midnight of `now`'s day, Unix seconds.
fn midnight(now: i64, tz: i32) -> i64 {
    i64::from(day_of(now, tz)) * DAY - i64::from(tz)
}

fn align(t: i64, step: i64) -> i64 {
    t.div_euclid(step) * step
}

impl Names {
    fn name_of(&self, key: &str) -> String {
        self.apps
            .get(key)
            .map_or_else(|| key.to_string(), |(n, _)| n.clone())
    }
}

/// The owner names of `loaded`'s generation, made once per generation (and
/// given to the activity tracker for its alert titles).
fn names_in(shared: &Shared, loaded: &Loaded, content: &Content) -> Arc<Names> {
    let ot = &shared.over_time;
    let mut slot = lock(&ot.names);
    if let Some(n) = slot.as_ref() {
        if n.generation == loaded.generation {
            return Arc::clone(n);
        }
    }
    let apps: HashMap<String, (String, NodeId)> = checked::bundle_names(&content.index)
        .into_iter()
        .map(|(id, name, node)| (id, (name, node)))
        .collect();
    let home = content
        .index
        .find(Path::new(&shared.reclaim_home()))
        .map(|id| checked::display(&content.index, id));
    let names = Arc::new(Names {
        generation: loaded.generation,
        apps,
        build_roots: None,
        home,
    });
    *slot = Some(Arc::clone(&names));
    drop(slot);
    let mut tracker = lock(&ot.tracker);
    for (key, (name, _)) in &names.apps {
        tracker.set_owner_name(key, name);
    }
    tracker.set_home(names.home.clone());
    names
}

/// [`names_in`] of the current generation; empty names when nothing is
/// loaded.
fn current_names(shared: &Shared) -> Arc<Names> {
    match shared.loaded() {
        Some(loaded) => {
            let content = read(&loaded.content);
            names_in(shared, &loaded, &content)
        }
        None => Arc::new(Names {
            generation: 0,
            apps: HashMap::new(),
            build_roots: None,
            home: None,
        }),
    }
}

/// The paths of the topmost build and dependency folders of the current
/// generation (computed once per generation).
fn build_roots(shared: &Shared) -> Arc<HashSet<String>> {
    let Some(loaded) = shared.loaded() else {
        return Arc::new(HashSet::new());
    };
    let content = read(&loaded.content);
    let names = names_in(shared, &loaded, &content);
    if let Some(b) = &names.build_roots {
        return Arc::clone(b);
    }
    let roots: HashSet<String> = checked::build_roots(&content.index)
        .into_iter()
        .map(|id| checked::display(&content.index, id))
        .collect();
    let roots = Arc::new(roots);
    let mut slot = lock(&shared.over_time.names);
    if let Some(n) = slot.as_mut() {
        if n.generation == names.generation {
            *n = Arc::new(Names {
                generation: n.generation,
                apps: n.apps.clone(),
                build_roots: Some(Arc::clone(&roots)),
                home: n.home.clone(),
            });
        }
    }
    roots
}

/// The node at `path` (a display path) in the current index, as a ref.
fn node_at(loaded: &Loaded, content: &Content, path: &str) -> Option<NodeRef> {
    if !path.starts_with('/') {
        return None;
    }
    content
        .index
        .find(Path::new(path))
        .filter(|&id| content.index.is_live(id))
        .map(|id| checked::node_ref(loaded.generation, id))
}

/// The ref of an owner's app bundle.
fn owner_node(loaded: &Loaded, content: &Content, names: &Names, key: &str) -> Option<NodeRef> {
    names
        .apps
        .get(key)
        .map(|(_, id)| *id)
        .filter(|&id| content.index.is_live(id))
        .map(|id| checked::node_ref(loaded.generation, id))
}

/// The bundle id of an owner key that is an app: the key itself for an
/// app, the tool's app for Docker, Xcode and Photos.
fn bundle_id_of(names: &Names, key: &str) -> Option<String> {
    if key.is_empty() || key.starts_with('/') || key.starts_with('~') {
        return None;
    }
    if names.apps.contains_key(key) {
        return Some(key.to_string());
    }
    let (_, prefix) = TOOL_APPS.iter().find(|(label, _)| *label == key)?;
    names
        .apps
        .keys()
        .filter(|k| k.starts_with(prefix))
        .min()
        .cloned()
        .or_else(|| (!prefix.ends_with('.')).then(|| prefix.to_string()))
}

/// Where `key` is on disk: a folder's own path, else its owner's app
/// bundle in the current index.
fn path_of(content: Option<&Content>, names: &Names, key: &str) -> Option<String> {
    if key.starts_with('/') {
        return Some(key.to_string());
    }
    let id = bundle_id_of(names, key)?;
    let (_, node) = names.apps.get(&id)?;
    let c = content?;
    c.index
        .is_live(*node)
        .then(|| checked::display(&c.index, *node))
}

// ---------------------------------------------------------------------------
// The store

/// Where the store lives, and whether it is written at all.
fn store_path(shared: &Shared) -> (PathBuf, bool) {
    let memory = (PathBuf::from("/nonexistent-grain-history.v1.log"), false);
    let config = &shared.config;
    if config.fixture() {
        return match &config.data_dir {
            Some(d) => (d.join("history-fixture.v1.log"), true),
            None => memory,
        };
    }
    let container = match shared.loaded() {
        Some(l) => read(&l.content).accounting.container.clone(),
        None => shared.read_container(),
    };
    match store::history_store_file(&container) {
        Ok(p) => match (&config.data_dir, p.file_name()) {
            (Some(d), Some(name)) => (d.join(name), true),
            _ => (p, true),
        },
        Err(_) => memory,
    }
}

/// Run `f` on the store, opening (and pruning) it on first use.
fn with_slot<T>(shared: &Shared, f: impl FnOnce(&mut Slot) -> T) -> T {
    let ot = &shared.over_time;
    let path = if lock(&ot.store).is_none() {
        Some(store_path(shared))
    } else {
        None
    };
    let mut slot = lock(&ot.store);
    let slot = slot.get_or_insert_with(|| {
        let (path, persist) = path.unwrap_or_else(store_path_fallback);
        let (mut store, notice) = HistoryStore::open(&path);
        // A file that couldn't be read nor moved aside stays as it is: the
        // store is kept in memory (final review 7).
        let persist = persist && store.is_on_disk();
        // Never pruned over a file that was just found unreadable.
        if persist && notice.is_none() && path.exists() {
            let _ = store.prune(now_secs());
        }
        if notice.is_some() {
            *lock(&ot.notice) = notice;
        }
        Slot {
            store,
            persist,
            pruned_at: now_secs(),
        }
    });
    f(slot)
}

/// Only reached when another thread emptied the slot meanwhile (never):
/// an in-memory store.
fn store_path_fallback() -> (PathBuf, bool) {
    (PathBuf::from("/nonexistent-grain-history.v1.log"), false)
}

fn with_store<T>(shared: &Shared, f: impl FnOnce(&mut HistoryStore) -> T) -> T {
    with_slot(shared, |s| f(&mut s.store))
}

/// Write what was appended (when the store is on disk).
fn flush(slot: &mut Slot) -> Result<(), FfiError> {
    if slot.persist {
        slot.store.flush()?;
    }
    Ok(())
}

/// Write the buckets (every minute), and prune the file once a day: Grain
/// can run for weeks between launches (final review 6).
fn flush_history(shared: &Shared) -> Result<(), FfiError> {
    with_slot(shared, |slot| {
        flush(slot)?;
        let now = now_secs();
        if slot.persist && (now - slot.pruned_at >= DAY || now < slot.pruned_at) {
            slot.pruned_at = now;
            slot.store.prune(now)?;
        }
        Ok(())
    })
}

/// The reset notice, once: "Grain couldn't read its history and started
/// recording again." when the file couldn't be read.
fn take_history_notice(shared: &Shared) -> Option<String> {
    // Opened first, so a notice from the open is there to take.
    with_slot(shared, |_| ());
    lock(&shared.over_time.notice).take()
}

// ---------------------------------------------------------------------------
// Samples

/// What Grain freed today (local): trashes not put back and command runs.
fn freed_today(shared: &Shared, now: i64, tz: i32) -> u64 {
    let from = midnight(now, tz);
    let entries = shared
        .history()
        .ok()
        .and_then(|h| h.entries().ok())
        .unwrap_or_default();
    entries
        .iter()
        .filter(|e| e.time >= from && e.time <= now && e.put_back_at.is_none())
        .fold(0u64, |sum, e| sum.saturating_add(e.reclaimable))
}

/// Suggestions and Junk files' reclaimable total ("You could free").
fn reclaimable_total(shared: &Shared) -> u64 {
    #[cfg(feature = "test-hooks")]
    if let Some(b) = *lock(&shared.over_time.reclaim_override) {
        return b;
    }
    crate::reclaim::with_reclaim(shared, |_, r| Ok(r.total_reclaimable())).unwrap_or(0)
}

/// A sample of `content` now. `container`: the container read again
/// (real mode, not at a scan's end, where the scan's is fresh).
fn sample_of(
    shared: &Shared,
    content: &Content,
    container: Option<grain_core::accounting::Container>,
    fresh_scan: bool,
    freed: u64,
    now: i64,
    tz: i32,
) -> DailySample {
    let acc = if fresh_scan {
        content.accounting.clone()
    } else if shared.config.fixture() {
        // The synthetic container follows the index's size.
        shared.accounting(&content.index, None)
    } else {
        match container {
            Some(c) => shared.accounting(&content.index, Some(c)),
            None => content.accounting.clone(),
        }
    };
    let home = shared.reclaim_home();
    grain_core::history::sample_from(
        &content.index,
        &content.derived,
        &acc,
        freed,
        now,
        tz,
        Some(&home),
    )
}

fn record_sample(shared: &Shared, reason: SampleReason) -> Result<(), FfiError> {
    let now = now_secs();
    let s = shared.over_time.settings();
    let loaded = shared.current()?;
    let today = day_of(now, s.tz);
    if reason == SampleReason::Launch
        && with_store(shared, |st| st.samples().iter().any(|x| x.day == today))
    {
        return Ok(());
    }
    let fresh_scan = reason == SampleReason::ScanEnd;
    // `diskutil` runs with no lock held.
    let container = (!shared.config.fixture() && !fresh_scan).then(|| shared.read_container());
    let freed = freed_today(shared, now, s.tz);
    let mut sample = {
        let content = read(&loaded.content);
        sample_of(shared, &content, container, fresh_scan, freed, now, s.tz)
    };
    let previous = with_store(shared, |st| st.samples().last().map(|x| x.reclaimable));
    // Scan ends and the launch catch-up count what could be freed; the
    // other samples carry the last count on.
    let counted = matches!(reason, SampleReason::ScanEnd | SampleReason::Launch);
    sample.reclaimable = match previous {
        Some(p) if !counted => p,
        _ => reclaimable_total(shared),
    };
    let reclaimable = sample.reclaimable;
    with_slot(shared, |slot| {
        slot.store.append_sample(sample)?;
        flush(slot)
    })?;
    if let Some(p) = previous {
        let rise = reclaimable.saturating_sub(p);
        if counted && s.notify.new_reclaimable && rise > NEW_RECLAIMABLE_BYTES {
            lock(&shared.over_time.rises).push((now, rise));
        }
    }
    Ok(())
}

/// After a scan installed its index: the day's sample.
pub(crate) fn after_scan(shared: &Shared) {
    let _ = guard_ffi(AssertUnwindSafe(|| {
        record_sample(shared, SampleReason::ScanEnd)
    }));
}

// ---------------------------------------------------------------------------
// Live growth

/// A trash moved `bytes` into `folder` (a Put back: out of it, negative):
/// Grain's own growth, taken out of Live activity when that folder's change
/// comes in.
pub(crate) fn note_own_change(shared: &Shared, folder: Option<&Path>, bytes: i64) {
    let Some(folder) = folder else { return };
    if bytes == 0 {
        return;
    }
    lock(&shared.over_time.own).push(OwnChange {
        folder: folder.to_path_buf(),
        bytes,
        at: now_secs(),
    });
}

/// The nearest folder of `path` in the index.
fn nearest(content: &Content, path: &Path) -> Option<NodeId> {
    let mut cur = Some(path);
    while let Some(p) = cur {
        if let Some(id) = content.index.find(p) {
            return Some(id);
        }
        cur = p.parent();
    }
    None
}

/// Whether `owner` is the app in front.
fn in_front(owner: &str, front: &Front, names: &Names) -> bool {
    let Some(f) = front.frontmost.as_deref() else {
        return false;
    };
    if owner == f {
        return true;
    }
    if TOOL_APPS
        .iter()
        .any(|(label, prefix)| owner == *label && f.starts_with(prefix))
    {
        return true;
    }
    // An app data folder named like the app in front.
    names
        .apps
        .get(f)
        .is_some_and(|(name, _)| name.eq_ignore_ascii_case(owner))
}

/// After a live apply: each synced or rescanned folder's growth in bytes,
/// the change of the scanned tree's used bytes and the time. Attributes
/// the growth (owner data folders, else the top folders), records it in
/// the tracker and the store's write buckets, and logs the alerts it
/// raises.
pub(crate) fn record_growth(shared: &Shared, now: i64, growth: &[(NodeId, i64)], used: i64) {
    let _ = guard_ffi(AssertUnwindSafe(|| {
        record_growth_inner(shared, now, growth, used);
        Ok(())
    }));
}

fn record_growth_inner(shared: &Shared, now: i64, growth: &[(NodeId, i64)], used: i64) {
    if growth.is_empty() && used == 0 {
        return;
    }
    let Some(loaded) = shared.loaded() else {
        return;
    };
    let ot = &shared.over_time;
    // The top folders of the latest sample, read only when they changed.
    let stamp = with_store(shared, |st| st.samples().last().map(|s| s.taken_at));
    let stale = lock(&ot.attrib)
        .as_ref()
        .is_none_or(|a| a.generation != loaded.generation || a.stamp != stamp);
    let top_paths: Option<Vec<Arc<str>>> = stale.then(|| {
        with_store(shared, |st| {
            st.samples()
                .last()
                .map(|s| s.folders.iter().map(|(p, _)| Arc::clone(p)).collect())
                .unwrap_or_default()
        })
    });
    let home = shared.reclaim_home();
    let home = Path::new(&home);
    let (names, sums, own) = {
        let content = read(&loaded.content);
        let names = names_in(shared, &loaded, &content);
        let mut attrib = lock(&ot.attrib);
        if let Some(paths) = top_paths {
            let top = paths
                .iter()
                .filter_map(|p| content.index.find(Path::new(&**p)))
                .collect();
            *attrib = Some(Attrib {
                generation: loaded.generation,
                stamp,
                top,
                memo: HashMap::new(),
            });
        }
        let Some(a) = attrib.as_mut() else {
            return;
        };
        let mut attribute = |id: NodeId| -> (String, Option<String>) {
            if let Some(hit) = a.memo.get(&id) {
                return hit.clone();
            }
            let (folder, owner) = attribution_folder(&content.index, id, Some(home), &a.top);
            let found = (checked::display(&content.index, folder), owner);
            if a.memo.len() < 50_000 {
                a.memo.insert(id, found.clone());
            }
            found
        };
        let mut sums: BTreeMap<(String, Option<String>), i64> = BTreeMap::new();
        for &(id, g) in growth {
            if content.index.try_node(id).is_none() {
                continue;
            }
            let slot = sums.entry(attribute(id)).or_insert(0);
            *slot = slot.saturating_add(g);
        }
        // Grain's own changes to the folders of this batch.
        let mut pending = lock(&ot.own);
        pending.retain(|c| now - c.at <= OWN_KEEP_SECS);
        let mut own: Vec<(String, i64)> = Vec::new();
        let folders: HashSet<String> = sums.keys().map(|(f, _)| f.clone()).collect();
        pending.retain(|c| {
            let Some(id) = nearest(&content, &c.folder) else {
                return false;
            };
            let (folder, _) = attribute(id);
            if folders.contains(&folder) {
                own.push((folder, c.bytes));
                false
            } else {
                true
            }
        });
        (names, sums, own)
    };
    let background: HashSet<String> = {
        let front = lock(&ot.front);
        sums.keys()
            .filter_map(|(_, o)| o.clone())
            .filter(|o| front.known && !in_front(o, &front, &names))
            .collect()
    };
    let batch: Vec<(String, Option<String>, i64)> =
        sums.into_iter().map(|((f, o), g)| (f, o, g)).collect();
    let (buckets, alerts) = {
        let mut tracker = lock(&ot.tracker);
        let buckets = tracker.record(now, &batch, used, &background, &own);
        (buckets, tracker.poll_alerts(now))
    };
    with_slot(shared, |slot| {
        let _ = slot.store.append_buckets(&buckets);
        let raised = !alerts.is_empty();
        for a in alerts {
            let _ = slot.store.append_event(LogEvent::Alert(a));
        }
        if raised {
            let _ = flush(slot);
        }
    });
}

fn set_frontmost(shared: &Shared, frontmost: Option<String>, with_windows: Vec<String>) {
    let mut f = lock(&shared.over_time.front);
    f.known = true;
    f.frontmost = frontmost.filter(|s| !s.is_empty());
    f.with_windows = with_windows;
}

// ---------------------------------------------------------------------------
// Growth

fn range_days(r: GrowthRange) -> u32 {
    match r {
        GrowthRange::Week => 7,
        GrowthRange::Month => 30,
        GrowthRange::ThreeMonths => 91,
        GrowthRange::Year => 365,
    }
}

/// The ranges there is history for: Week always; a range once more than
/// the next shorter one is recorded.
fn available_ranges(span: u32) -> Vec<GrowthRange> {
    let mut out = vec![GrowthRange::Week];
    for (r, need) in [
        (GrowthRange::Month, 7),
        (GrowthRange::ThreeMonths, 30),
        (GrowthRange::Year, 91),
    ] {
        if span > need {
            out.push(r);
        }
    }
    out
}

/// `(key, start, end)` of every key `by` compares, changed or not.
fn compare(start: &DailySample, end: &DailySample, by: GrowthBy) -> Vec<(String, u64, u64)> {
    fn union(a: &[(String, u64)], b: &[(String, u64)]) -> Vec<(String, u64, u64)> {
        let mut m: BTreeMap<&str, (u64, u64)> = BTreeMap::new();
        for (k, v) in a {
            m.entry(k.as_str()).or_default().0 = *v;
        }
        for (k, v) in b {
            m.entry(k.as_str()).or_default().1 = *v;
        }
        m.into_iter()
            .map(|(k, (s, e))| (k.to_string(), s, e))
            .collect()
    }
    match by {
        GrowthBy::App => union(&start.owners, &end.owners),
        GrowthBy::Category => {
            let as_keys = |c: &[(u8, u64)]| -> Vec<(String, u64)> {
                c.iter().map(|(k, v)| (k.to_string(), *v)).collect()
            };
            union(&as_keys(&start.categories), &as_keys(&end.categories))
        }
        GrowthBy::Folder => {
            // Only folders in both: one that left the top 5,000 didn't
            // shrink to nothing.
            let before: HashMap<&str, u64> =
                start.folders.iter().map(|(p, b)| (&**p, *b)).collect();
            end.folders
                .iter()
                .filter_map(|(p, e)| before.get(&**p).map(|s| (p.to_string(), *s, *e)))
                .collect()
        }
    }
}

/// Growth largest first, then shrinks largest first, unchanged left out,
/// [`MAX_ROWS`] of each.
fn ordered(rows: Vec<(String, u64, u64)>) -> Vec<(String, u64, u64, i64)> {
    let with: Vec<(String, u64, u64, i64)> = rows
        .into_iter()
        .map(|(k, s, e)| {
            let d = diff(e, s);
            (k, s, e, d)
        })
        .filter(|r| r.3 != 0)
        .collect();
    let (mut up, mut down): (Vec<_>, Vec<_>) = with.into_iter().partition(|r| r.3 > 0);
    up.sort_by(|a, b| b.3.cmp(&a.3).then_with(|| a.0.cmp(&b.0)));
    down.sort_by(|a, b| a.3.cmp(&b.3).then_with(|| a.0.cmp(&b.0)));
    up.truncate(MAX_ROWS);
    down.truncate(MAX_ROWS);
    up.extend(down);
    up
}

fn category_name(key: &str) -> String {
    key.parse::<u8>()
        .ok()
        .and_then(Category::from_u8)
        .map_or_else(|| key.to_string(), |c| c.label().to_string())
}

/// Growth by category from `start` to `end`, largest first.
fn category_ring(start: &DailySample, end: &DailySample) -> Vec<RingSlice> {
    ordered(compare(start, end, GrowthBy::Category))
        .into_iter()
        .filter(|r| r.3 > 0)
        .map(|(k, _, _, d)| RingSlice {
            name: category_name(&k),
            bytes: d as u64,
            colour_key: format!("category:{k}"),
        })
        .collect()
}

fn growth(shared: &Shared, range: GrowthRange, by: GrowthBy) -> Result<Growth, FfiError> {
    let now = now_secs();
    let s = shared.over_time.settings();
    let today = day_of(now, s.tz);
    let from = today.saturating_sub(range_days(range));
    let (count, first) = with_store(shared, |st| {
        (st.samples().len(), st.samples().first().cloned())
    });
    let loaded = shared.loaded();
    // With fewer than 2 samples: day 0 against the index now.
    let now_sample = match (&loaded, count < 2) {
        (Some(l), true) => {
            let content = read(&l.content);
            Some(sample_of(shared, &content, None, false, 0, now, s.tz))
        }
        _ => None,
    };
    let names = current_names(shared);
    let (points, compared, change, ring) = with_store(shared, |st| {
        let in_range: Vec<&DailySample> = st
            .samples()
            .iter()
            .filter(|x| x.day > from && x.day <= today)
            .collect();
        let points: Vec<GrowthPoint> = in_range
            .iter()
            .map(|x| GrowthPoint {
                day: x.day,
                used: x.used,
                free: x.free,
                freed_by_grain: x.freed_by_grain,
            })
            .collect();
        let pair: Option<(&DailySample, &DailySample)> = match (&now_sample, first.as_ref()) {
            (Some(n), Some(f)) => Some((f, n)),
            (Some(_), None) | (None, None) => None,
            (None, Some(_)) => match (in_range.first(), in_range.last()) {
                (Some(a), Some(b)) if in_range.len() >= 2 => Some((*a, *b)),
                _ => None,
            },
        };
        match pair {
            Some((a, b)) => (
                points,
                ordered(compare(a, b, by)),
                diff(b.used, a.used),
                category_ring(a, b),
            ),
            None => (points, Vec::new(), 0, Vec::new()),
        }
    });
    let mut rows: Vec<GrowthRow> = compared
        .into_iter()
        .map(|(key, start, end, delta)| GrowthRow {
            name: match by {
                GrowthBy::App => names.name_of(&key),
                GrowthBy::Folder => last_component(&key),
                GrowthBy::Category => category_name(&key),
            },
            bundle_id: match by {
                GrowthBy::App => bundle_id_of(&names, &key),
                _ => None,
            },
            path: match by {
                GrowthBy::Folder => Some(key.clone()),
                _ => None,
            },
            key,
            node: None,
            start,
            end,
            delta,
        })
        .collect();
    if let Some(l) = &loaded {
        let content = read(&l.content);
        for r in &mut rows {
            r.node = match by {
                GrowthBy::App => owner_node(l, &content, &names, &r.key),
                GrowthBy::Folder => node_at(l, &content, &r.key),
                GrowthBy::Category => None,
            };
            if by == GrowthBy::App {
                r.path = path_of(Some(&content), &names, &r.key);
            }
        }
    }
    let span = first.as_ref().map_or(0, |f| today.saturating_sub(f.day));
    Ok(Growth {
        points,
        change,
        rows,
        recording_since: first.as_ref().map(|f| short_date(f.day)),
        available_ranges: available_ranges(span),
        by_category_ring: ring,
        daily_samples: u32::try_from(count).unwrap_or(u32::MAX),
    })
}

/// The owner that changed most in `delta`'s direction, with its change.
fn top_owner(start: &DailySample, end: &DailySample, delta: i64) -> Option<(String, i64)> {
    compare(start, end, GrowthBy::App)
        .into_iter()
        .map(|(k, s, e)| (k, diff(e, s)))
        .filter(|(_, d)| (*d > 0 && delta > 0) || (*d < 0 && delta < 0))
        .max_by(|a, b| {
            a.1.unsigned_abs()
                .cmp(&b.1.unsigned_abs())
                .then_with(|| b.0.cmp(&a.0))
        })
}

fn since_last_open(shared: &Shared, last_open: i64) -> Option<SinceLastOpen> {
    let now = now_secs();
    if now - last_open < SINCE_MIN_SECS {
        return None;
    }
    let s = shared.over_time.settings();
    let names = current_names(shared);
    let (delta, top) = with_store(shared, |st| {
        let samples = st.samples();
        let start = samples.iter().rev().find(|x| x.taken_at <= last_open)?;
        let end = samples.last().filter(|x| x.taken_at > last_open)?;
        let delta = diff(end.used, start.used);
        Some((delta, top_owner(start, end, delta)))
    })?;
    if delta.unsigned_abs() < SINCE_MIN_BYTES {
        return None;
    }
    let (then, today) = (day_of(last_open, s.tz), day_of(now, s.tz));
    let when = if then == today {
        "earlier today".to_string()
    } else if today - then < 7 {
        weekday(then).to_string()
    } else {
        short_date(then)
    };
    let line = match top {
        Some((key, d)) => format!(
            "Since {when}: {}, mostly {} ({})",
            signed(delta),
            names.name_of(&key),
            signed(d)
        ),
        None => format!("Since {when}: {}", signed(delta)),
    };
    Some(SinceLastOpen { line, delta })
}

// ---------------------------------------------------------------------------
// Live activity

/// What to call a folder's growth: its owner's name, else the folder's
/// ("Your home folder" for the home).
fn label(names: &Names, folder: &str, owner: Option<&str>) -> String {
    match owner {
        Some(o) => names.name_of(o),
        None if names.home.as_deref() == Some(folder) => HOME_NAME.to_string(),
        None => last_component(folder),
    }
}

/// The top [`TOP_PARTS`] labels by positive growth, the rest as
/// "Everything else".
fn top_labels(totals: &HashMap<String, i64>) -> HashSet<String> {
    let mut v: Vec<(&String, i64)> = totals
        .iter()
        .filter(|(_, g)| **g > 0)
        .map(|(k, g)| (k, *g))
        .collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    v.into_iter()
        .take(TOP_PARTS)
        .map(|(k, _)| k.clone())
        .collect()
}

fn timeline(
    names: &Names,
    buckets: &[Bucket],
    first: i64,
    step: i64,
    n: usize,
) -> Vec<TimelineColumn> {
    let mut totals: HashMap<String, i64> = HashMap::new();
    let mut cells: Vec<(usize, String, i64)> = Vec::new();
    for b in buckets {
        if b.start < first {
            continue;
        }
        let at = ((b.start - first) / step) as usize;
        if at >= n {
            continue;
        }
        let l = label(names, &b.folder, b.owner.as_deref());
        *totals.entry(l.clone()).or_insert(0) += b.grew;
        cells.push((at, l, b.grew));
    }
    let top = top_labels(&totals);
    let mut cols: Vec<BTreeMap<String, i64>> = vec![BTreeMap::new(); n];
    for (at, l, g) in cells {
        let key = if top.contains(&l) {
            l
        } else {
            EVERYTHING_ELSE.to_string()
        };
        *cols[at].entry(key).or_insert(0) += g;
    }
    let mut order: Vec<&String> = top.iter().collect();
    order.sort_by(|a, b| totals[*b].cmp(&totals[*a]).then_with(|| a.cmp(b)));
    cols.into_iter()
        .enumerate()
        .map(|(i, mut col)| {
            let mut stacks: Vec<TimelineStack> = Vec::new();
            for name in &order {
                if let Some(g) = col.remove(*name).filter(|g| *g != 0) {
                    stacks.push(TimelineStack {
                        name: (*name).clone(),
                        bytes: g,
                    });
                }
            }
            if let Some(g) = col.remove(EVERYTHING_ELSE).filter(|g| *g != 0) {
                stacks.push(TimelineStack {
                    name: EVERYTHING_ELSE.to_string(),
                    bytes: g,
                });
            }
            TimelineColumn {
                start: first + i as i64 * step,
                stacks,
            }
        })
        .collect()
}

/// Positive growth by label, the top [`TOP_PARTS`] and "Everything else".
fn ring_of(by: &HashMap<String, (i64, String)>) -> Vec<RingSlice> {
    let totals: HashMap<String, i64> = by.iter().map(|(k, (g, _))| (k.clone(), *g)).collect();
    let top = top_labels(&totals);
    let mut out: Vec<RingSlice> = Vec::new();
    let mut rest = 0i64;
    for (name, (g, key)) in by {
        if *g <= 0 {
            continue;
        }
        if top.contains(name) {
            out.push(RingSlice {
                name: name.clone(),
                bytes: *g as u64,
                colour_key: key.clone(),
            });
        } else {
            rest += g;
        }
    }
    out.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));
    if rest > 0 {
        out.push(RingSlice {
            name: EVERYTHING_ELSE.to_string(),
            bytes: rest as u64,
            colour_key: "other".to_string(),
        });
    }
    out
}

fn live_activity(
    shared: &Shared,
    by: ActivityBy,
    range: ActivityRange,
) -> Result<Activity, FfiError> {
    let now = now_secs();
    let s = shared.over_time.settings();
    let names = current_names(shared);
    let rates = lock(&shared.over_time.tracker).rates(now);
    let (first, step, n) = match range {
        ActivityRange::Hour => (align(now, MINUTE) - 59 * MINUTE, MINUTE, 60),
        ActivityRange::Day => (
            align(now, TEN_MINUTES) - 143 * TEN_MINUTES,
            TEN_MINUTES,
            144,
        ),
        ActivityRange::Week => (align(now, HOUR) - 167 * HOUR, HOUR, 168),
    };
    let today_from = midnight(now, s.tz);
    let (series, today) = with_store(shared, |st| {
        let b = st.buckets();
        let series = match range {
            ActivityRange::Hour => b.minute_series(first),
            _ => b.ten_minute_series(first),
        };
        (series, b.minute_series(today_from))
    });
    let timeline = timeline(&names, &series, first, step, n);
    let mut today_total = 0i64;
    let mut today_by: HashMap<String, (i64, String)> = HashMap::new();
    for b in today
        .iter()
        .filter(|b| b.start >= today_from && b.start <= now)
    {
        today_total = today_total.saturating_add(b.grew);
        let key = match &b.owner {
            Some(o) => format!("owner:{o}"),
            None => format!("folder:{}", b.folder),
        };
        let e = today_by
            .entry(label(&names, &b.folder, b.owner.as_deref()))
            .or_insert((0, key));
        e.0 = e.0.saturating_add(b.grew);
    }

    // Rows: what grew or shrank in the last hour.
    struct Acc {
        name: String,
        path: Option<String>,
        folder: String,
        owner: Option<String>,
        last_10_min: i64,
        sparkline: Vec<i64>,
        growing_fast: bool,
        background: bool,
    }
    let mut acc: BTreeMap<String, Acc> = BTreeMap::new();
    for r in rates
        .iter()
        .filter(|r| r.last_hour != 0 || r.last_10_min != 0)
    {
        let key = match (by, &r.owner) {
            (ActivityBy::App, Some(o)) => o.clone(),
            _ => r.folder.clone(),
        };
        let a = acc.entry(key).or_insert_with(|| Acc {
            name: label(&names, &r.folder, r.owner.as_deref()),
            path: match (by, &r.owner) {
                (ActivityBy::App, Some(_)) => None,
                _ => Some(r.folder.clone()),
            },
            folder: r.folder.clone(),
            owner: r.owner.clone(),
            last_10_min: 0,
            sparkline: vec![0; r.sparkline.len()],
            growing_fast: false,
            background: false,
        });
        a.last_10_min = a.last_10_min.saturating_add(r.last_10_min);
        for (x, y) in a.sparkline.iter_mut().zip(&r.sparkline) {
            *x = x.saturating_add(*y);
        }
        a.growing_fast |= r.growing_fast;
        a.background |= r.background;
    }
    let loaded = shared.loaded();
    let content = loaded.as_ref().map(|l| read(&l.content));
    let mut rows: Vec<ActivityRow> = acc
        .into_iter()
        .map(|(key, a)| {
            let node = match (&loaded, &content) {
                (Some(l), Some(c)) => match &a.path {
                    Some(p) => node_at(l, c, p),
                    None => a.owner.as_deref().and_then(|o| owner_node(l, c, &names, o)),
                },
                _ => None,
            };
            ActivityRow {
                bundle_id: a.owner.as_deref().and_then(|o| bundle_id_of(&names, o)),
                path: Some(a.path.unwrap_or(a.folder)),
                key,
                name: a.name,
                node,
                last_10_min: a.last_10_min,
                rate_per_min: a.last_10_min / 10,
                sparkline: a.sparkline,
                growing_fast: a.growing_fast,
                background: a.background,
            }
        })
        .collect();
    drop(content);
    rows.sort_by(|a, b| {
        b.last_10_min
            .cmp(&a.last_10_min)
            .then_with(|| a.key.cmp(&b.key))
    });
    Ok(Activity {
        rows,
        timeline,
        today_total,
        today_ring: ring_of(&today_by),
        live_off: matches!(shared.live.state(), LiveState::Paused),
    })
}

fn recent_alerts(shared: &Shared) -> Vec<AlertInfo> {
    let now = now_secs();
    let names = current_names(shared);
    let alerts: Vec<AlertRecord> = with_store(shared, |st| {
        let mut latest: HashMap<&str, &AlertRecord> = HashMap::new();
        for e in st.events() {
            if let LogEvent::Alert(a) = e {
                if now - a.at <= ALERT_DAYS * DAY {
                    latest.insert(a.id.as_str(), a);
                }
            }
        }
        latest.into_values().cloned().collect()
    });
    let loaded = shared.loaded();
    let content = loaded.as_ref().map(|l| read(&l.content));
    let mut out: Vec<AlertInfo> = alerts
        .into_iter()
        .map(|a| AlertInfo {
            name: label(&names, &a.folder, a.owner.as_deref()),
            node: match (&loaded, &content) {
                (Some(l), Some(c)) => node_at(l, c, &a.folder),
                _ => None,
            },
            id: a.id,
            at: a.at,
            folder: a.folder,
            owner: a.owner,
            bytes: a.bytes,
            window_secs: a.window_secs,
            title: a.title,
        })
        .collect();
    out.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.id.cmp(&b.id)));
    out
}

// ---------------------------------------------------------------------------
// Storage Health

/// What the findings and the forecast were computed from, and the view.
struct HealthState {
    found: Vec<Finding>,
    view: health::HealthView,
    forecast: Forecast,
    ring: Vec<RingSlice>,
    recording_since: Option<String>,
    weekly: Option<String>,
    weekly_growth: Option<i64>,
    checks: Vec<health::HealthCheck>,
}

/// The cleanups of the action log, in the samples' folder form: the item
/// itself when the samples hold it as a folder, else its folder.
fn cleanups(shared: &Shared, latest: Option<&DailySample>) -> Vec<Cleanup> {
    let entries = shared
        .history()
        .ok()
        .and_then(|h| h.entries().ok())
        .unwrap_or_default();
    let folders: HashSet<&str> = latest
        .map(|s| s.folders.iter().map(|(p, _)| &**p).collect())
        .unwrap_or_default();
    entries
        .into_iter()
        .filter(|e| e.can_put_back() && e.put_back_at.is_none())
        .filter_map(|e| {
            let item = crate::shown(&e.original);
            let folder = if folders.contains(item.as_str()) {
                item
            } else {
                crate::shown(e.original.parent()?)
            };
            Some(Cleanup {
                folder,
                bytes: e.reclaimable,
                at: e.time,
            })
        })
        .collect()
}

/// "This week: +4 GB, mostly Photos. Full in about 5 months."
fn weekly_line(samples: &[DailySample], names: &Names, f: &Forecast) -> Option<String> {
    let latest = samples.last()?;
    let first = samples.first()?;
    if latest.day.saturating_sub(first.day) < 7 {
        return None;
    }
    let base = samples.iter().rev().find(|s| s.day + 7 <= latest.day)?;
    let delta = diff(latest.used, base.used);
    let mut line = match top_owner(base, latest, delta) {
        Some((key, _)) => format!(
            "This week: {}, mostly {}.",
            signed(delta),
            names.name_of(&key)
        ),
        None => format!("This week: {}.", signed(delta)),
    };
    if !matches!(f, Forecast::NeedsHistory { .. }) {
        line.push(' ');
        line.push_str(&forecast_text(f));
        line.push('.');
    }
    Some(line)
}

/// What a Storage Health computation read: the same key gives the same
/// result, so it is reused (final review 5). Time counts in 10-minute
/// steps (the background-writer check reads the last hour of buckets).
#[derive(Debug, Clone, PartialEq)]
struct HealthKey {
    step: i64,
    today: u32,
    tz: i32,
    health: HealthSettings,
    generation: u64,
    roots: usize,
    samples: usize,
    last_taken: Option<i64>,
    events: usize,
    buckets_newest: Option<i64>,
    cleanups: (usize, u64, i64),
    /// Only read when there are no samples.
    disk: Option<(u64, u64)>,
}

/// Compute the findings at `now`, log the ones raised and resolved, and
/// fold the log into what to show. Reused while nothing it reads changed;
/// computed from copies, with the tracker and the store held only to copy.
fn health_state(shared: &Shared, now: i64) -> Result<Arc<HealthState>, FfiError> {
    let ot = &shared.over_time;
    let s = ot.settings();
    let names = current_names(shared);
    let roots = build_roots(shared);
    let today = day_of(now, s.tz);
    let latest = with_store(shared, |st| st.samples().last().cloned());
    let cleanups = cleanups(shared, latest.as_ref());
    let disk = shared.loaded().map(|l| {
        let c = read(&l.content);
        (c.info.capacity, c.info.free)
    });
    let cleaned = (
        cleanups.len(),
        cleanups.iter().fold(0u64, |a, c| a.saturating_add(c.bytes)),
        cleanups.iter().map(|c| c.at).max().unwrap_or(0),
    );
    let mut cache = lock(&ot.health);
    let key_now = |st: &HistoryStore| HealthKey {
        step: now.div_euclid(TEN_MINUTES),
        today,
        tz: s.tz,
        health: s.health,
        generation: names.generation,
        roots: roots.len(),
        samples: st.samples().len(),
        last_taken: st.samples().last().map(|x| x.taken_at),
        events: st.events().len(),
        buckets_newest: st.buckets().newest(),
        cleanups: cleaned,
        disk: if st.samples().is_empty() { disk } else { None },
    };
    let key = with_store(shared, |st| key_now(st));
    if let Some((k, h)) = cache.as_ref() {
        if *k == key {
            return Ok(Arc::clone(h));
        }
    }
    #[cfg(feature = "test-hooks")]
    ot.health_runs
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    // Copies, so record_growth isn't held up behind the computation.
    let (samples, background) = {
        let tracker = lock(&ot.tracker);
        with_store(shared, |st| {
            let from = today.saturating_sub(HEALTH_DAYS);
            let samples: Vec<DailySample> = st
                .samples()
                .iter()
                .filter(|x| x.day >= from)
                .cloned()
                .collect();
            (samples, tracker.background_flags(now, st.buckets()))
        })
    };
    let (capacity, free) = match (samples.last(), disk) {
        (Some(l), _) => (l.used.saturating_add(l.free), l.free),
        (None, Some(d)) => d,
        (None, None) => (0, 0),
    };
    let build_series: Vec<(u32, u64)> = if roots.is_empty() {
        Vec::new()
    } else {
        samples
            .iter()
            .map(|x| {
                let b = x
                    .folders
                    .iter()
                    .filter(|(p, _)| roots.contains(&**p))
                    .fold(0u64, |a, (_, b)| a.saturating_add(*b));
                (x.day, b)
            })
            .collect()
    };
    let input = HealthInput {
        background,
        samples,
        cleanups,
        capacity,
        free,
        build_series,
        tz_offset_secs: s.tz,
        owner_names: names
            .apps
            .iter()
            .map(|(k, (n, _))| (k.clone(), n.clone()))
            .collect(),
        ..HealthInput::default()
    };
    let found = health::findings(&input, &s.health, now);
    let f = forecast(&input.samples, capacity, today);
    let ring = match input.samples.last() {
        Some(last) => input
            .samples
            .iter()
            .find(|x| x.day + 30 >= last.day)
            .map(|start| category_ring(start, last))
            .unwrap_or_default(),
        None => Vec::new(),
    };
    let weekly = weekly_line(&input.samples, &names, &f);
    let weekly_growth = health::weekly_growth(&input.samples);
    let checks = health::checks(&found, &input, &s.health);
    // The log is read again under the store's lock, so two computations
    // never log the same finding twice.
    let (view, recording_since, key) = with_slot(shared, |slot| {
        let events = health::pending_events(&found, slot.store.events(), now);
        if !events.is_empty() {
            for e in events {
                slot.store.append_event(e)?;
            }
            flush(slot)?;
        }
        let st = &slot.store;
        Ok::<_, FfiError>((
            health::status(&found, st.events(), now),
            st.recording_since().map(short_date),
            key_now(st),
        ))
    })?;
    let h = Arc::new(HealthState {
        weekly,
        weekly_growth,
        checks,
        found,
        view,
        forecast: f,
        ring,
        recording_since,
    });
    *cache = Some((key, Arc::clone(&h)));
    Ok(h)
}

fn kind_rec(k: FindingKind) -> FindingKindRec {
    match k {
        FindingKind::Jump => FindingKindRec::Jump,
        FindingKind::CacheComesBack => FindingKindRec::CacheComesBack,
        FindingKind::BuildArtifacts => FindingKindRec::BuildArtifacts,
        FindingKind::FreeSpaceFalling => FindingKindRec::FreeSpaceFalling,
        FindingKind::LowSpace => FindingKindRec::LowSpace,
        FindingKind::BackgroundWriter => FindingKindRec::BackgroundWriter,
    }
}

fn source_rec(s: EvidenceSource) -> EvidenceSourceRec {
    match s {
        EvidenceSource::DailySizes => EvidenceSourceRec::DailySizes,
        EvidenceSource::LiveGrowth => EvidenceSourceRec::LiveGrowth,
        EvidenceSource::CleanupHistory => EvidenceSourceRec::CleanupHistory,
        EvidenceSource::FreeSpace => EvidenceSourceRec::FreeSpace,
    }
}

/// The suggestion whose items are in (or hold) `folder`.
fn suggestion_for(suggestions: &[(String, Vec<String>)], folder: &str) -> Option<String> {
    let inside = |a: &str, b: &str| a == b || (a.starts_with(b) && a[b.len()..].starts_with('/'));
    suggestions
        .iter()
        .find(|(_, paths)| {
            paths
                .iter()
                .any(|p| !p.is_empty() && (inside(p, folder) || inside(folder, p)))
        })
        .map(|(id, _)| id.clone())
}

fn chart_rec(c: &health::FindingChart) -> FindingChart {
    FindingChart {
        kind: match c.kind {
            ChartKind::WeeklyBars => FindingChartKind::WeeklyBars,
            ChartKind::DailyLine => FindingChartKind::DailyLine,
        },
        points: c
            .points
            .iter()
            .map(|p| FindingChartPoint {
                bytes: p.bytes,
                highlight: p.highlight,
                marker: p.marker.clone(),
            })
            .collect(),
        baseline: c.baseline,
        baseline_label: c.baseline_label.clone(),
        start_label: c.start_label.clone(),
        end_label: c.end_label.clone(),
    }
}

/// Where a finding is on disk and its app, by its key: a folder, or an
/// owner (none for free space and build output).
fn finding_place(
    content: Option<&Content>,
    names: &Names,
    f: &Finding,
) -> (Option<String>, Option<String>) {
    match f.kind {
        FindingKind::Jump | FindingKind::CacheComesBack | FindingKind::BackgroundWriter => {
            (path_of(content, names, &f.key), bundle_id_of(names, &f.key))
        }
        _ => (None, None),
    }
}

fn finding_infos(shared: &Shared, list: &[Finding], now: i64) -> Vec<FindingInfo> {
    let names = current_names(shared);
    let tz = shared.over_time.settings().tz;
    // A jump in a folder opens the suggestion that cleans it, when there is
    // one.
    let wants = list
        .iter()
        .any(|f| f.kind == FindingKind::Jump && matches!(f.action, SuggestedAction::ShowInMap(_)));
    let suggestions: Vec<(String, Vec<String>)> = if wants && shared.loaded().is_some() {
        crate::reclaim::with_reclaim(shared, |_, r| {
            Ok(r.suggestions
                .iter()
                .map(|s| {
                    (
                        s.id.clone(),
                        s.items.iter().map(|i| i.path.clone()).collect(),
                    )
                })
                .collect())
        })
        .unwrap_or_default()
    } else {
        Vec::new()
    };
    let loaded = shared.loaded();
    let content = loaded.as_ref().map(|l| read(&l.content));
    let node = |path: &str| match (&loaded, &content) {
        (Some(l), Some(c)) => node_at(l, c, path),
        _ => None,
    };
    list.iter()
        .map(|f| {
            let action = match &f.action {
                SuggestedAction::OpenSuggestion(id) => {
                    FindingAction::OpenSuggestion { id: id.clone() }
                }
                SuggestedAction::OpenJunkRule(r) => {
                    FindingAction::OpenJunkRule { rule_id: r.clone() }
                }
                SuggestedAction::ShowInMap(p) => match suggestion_for(&suggestions, p) {
                    Some(id) if f.kind == FindingKind::Jump => FindingAction::OpenSuggestion { id },
                    _ => FindingAction::ShowInMap {
                        path: p.clone(),
                        node: node(p),
                    },
                },
                SuggestedAction::OpenSuggestions => FindingAction::OpenSuggestions,
                SuggestedAction::None => match (&loaded, &content) {
                    // An app's finding shows the app.
                    (Some(l), Some(c)) => match owner_node(l, c, &names, &f.key) {
                        Some(n) => FindingAction::ShowInMap {
                            path: names
                                .apps
                                .get(&f.key)
                                .map(|(_, id)| checked::display(&c.index, *id))
                                .unwrap_or_default(),
                            node: Some(n),
                        },
                        None => FindingAction::Nothing,
                    },
                    _ => FindingAction::Nothing,
                },
            };
            let (path, bundle_id) = finding_place(content.as_deref(), &names, f);
            FindingInfo {
                chart: f.chart.as_ref().map(chart_rec),
                dismissed_at: f.dismissed_at,
                dismissed_text: f.dismissed_at.map(|at| health::dismissed_text(at, now, tz)),
                path,
                bundle_id,
                id: f.id.clone(),
                kind: kind_rec(f.kind),
                title: f.title.clone(),
                explanation: f.explanation.clone(),
                evidence: f
                    .evidence
                    .iter()
                    .map(|e| FindingEvidence {
                        label: e.label.clone(),
                        value: e.value.clone(),
                        source: source_rec(e.source),
                        window: e.window.clone(),
                    })
                    .collect(),
                action,
                has_baseline: f.has_baseline,
            }
        })
        .collect()
}

fn health_info(shared: &Shared) -> Result<HealthInfo, FfiError> {
    let now = now_secs();
    let h = health_state(shared, now)?;
    let days = match &h.forecast {
        Forecast::FullIn { days, .. } => Some(*days),
        _ => None,
    };
    Ok(HealthInfo {
        status_line: h.view.status_line.clone(),
        unusual: finding_infos(shared, &h.view.unusual, now),
        other: finding_infos(shared, &h.view.other, now),
        dismissed: finding_infos(shared, &h.view.dismissed, now),
        resolved: finding_infos(shared, &h.view.resolved, now),
        forecast: ForecastInfo {
            text: forecast_text(&h.forecast),
            days,
        },
        growth_ring_30d: h.ring.clone(),
        recording_since: h.recording_since.clone(),
        weekly_growth: h.weekly_growth,
        checks: h
            .checks
            .iter()
            .map(|c| crate::HealthCheck {
                kind: kind_rec(c.kind),
                title: c.title.clone(),
                detail: c.detail.clone(),
                result: c.result.clone(),
                flagged: c.flagged,
            })
            .collect(),
    })
}

fn dismiss_finding(shared: &Shared, id: &str) -> Result<(), FfiError> {
    let now = now_secs();
    let h = health_state(shared, now)?;
    let level = match h.found.iter().find(|f| f.id == id) {
        Some(f) => f.level,
        None => with_store(shared, |st| {
            st.events()
                .iter()
                .rev()
                .find_map(|e| match e {
                    LogEvent::Finding(r) if r.id == id => Some(r.level),
                    _ => None,
                })
                .unwrap_or(0)
        }),
    };
    with_slot(shared, |slot| {
        slot.store.append_event(LogEvent::Dismissed {
            id: id.to_string(),
            at: now,
            level,
        })?;
        flush(slot)
    })
}

fn restore_finding(shared: &Shared, id: &str) -> Result<(), FfiError> {
    with_slot(shared, |slot| {
        slot.store.append_event(LogEvent::Restored {
            id: id.to_string(),
            at: now_secs(),
        })?;
        flush(slot)
    })
}

// ---------------------------------------------------------------------------
// Settings and notifications

fn core_sensitivity(s: Sensitivity) -> health::Sensitivity {
    match s {
        Sensitivity::Low => health::Sensitivity::Low,
        Sensitivity::Normal => health::Sensitivity::Normal,
        Sensitivity::High => health::Sensitivity::High,
    }
}

fn set_settings(shared: &Shared, s: OverTimeSettings) {
    let alert = AlertSettings {
        bytes: s.alert_bytes.max(1),
        window_secs: s.alert_window_secs.max(MINUTE),
    };
    *lock(&shared.over_time.settings) = Settings {
        health: HealthSettings {
            sensitivity: core_sensitivity(s.sensitivity),
            build_bytes: s.build_bytes,
            low_space_ratio: s.low_space_ratio.clamp(0.0, 1.0),
        },
        notify: s.notify,
        tz: s.tz_offset_secs,
    };
    lock(&shared.over_time.tracker).set_settings(alert);
}

fn kind_code(k: NotifyKind) -> u8 {
    match k {
        NotifyKind::FastGrowth => 1,
        NotifyKind::LowSpace => 2,
        NotifyKind::Health => 3,
        NotifyKind::Weekly => 4,
        NotifyKind::NewReclaimable => 5,
    }
}

/// Health notifications: findings 1, 2, 4 and 6 only.
fn notifies(k: FindingKind) -> bool {
    matches!(
        k,
        FindingKind::Jump
            | FindingKind::CacheComesBack
            | FindingKind::FreeSpaceFalling
            | FindingKind::BackgroundWriter
    )
}

fn pending_notifications(
    shared: &Shared,
    now: i64,
    scanning: bool,
) -> Result<Vec<NotificationRequest>, FfiError> {
    // None while a full scan runs; held back, not dropped.
    if scanning || lock(&shared.scan).is_some() {
        return Ok(Vec::new());
    }
    let s = shared.over_time.settings();
    let on = s.notify;
    if !(on.fast_growth || on.low_space || on.health || on.weekly || on.new_reclaimable) {
        return Ok(Vec::new());
    }
    let h = health_state(shared, now)?;
    let today = day_of(now, s.tz);
    let rises: Vec<(i64, u64)> = lock(&shared.over_time.rises).clone();
    let out = with_store(shared, |st| {
        let mut last: HashMap<u8, i64> = HashMap::new();
        let mut sent: HashSet<&str> = HashSet::new();
        for e in st.events() {
            if let LogEvent::Notified { id, kind, at } = e {
                let l = last.entry(*kind).or_insert(*at);
                *l = (*l).max(*at);
                sent.insert(id.as_str());
            }
        }
        // Whether `kind` may notify again: at most once per `every`.
        let free = |kind: NotifyKind, every: i64| {
            last.get(&kind_code(kind))
                .is_none_or(|at| now - at >= every || now < *at - every)
        };
        let mut out: Vec<NotificationRequest> = Vec::new();
        if on.fast_growth && free(NotifyKind::FastGrowth, HOUR) {
            let mut latest: HashMap<&str, &AlertRecord> = HashMap::new();
            for e in st.events() {
                if let LogEvent::Alert(a) = e {
                    if a.at <= now && now - a.at < HOUR && !sent.contains(a.id.as_str()) {
                        latest.insert(a.id.as_str(), a);
                    }
                }
            }
            let biggest = latest
                .into_values()
                .max_by(|a, b| a.bytes.cmp(&b.bytes).then_with(|| b.id.cmp(&a.id)));
            if let Some(a) = biggest {
                out.push(NotificationRequest {
                    id: a.id.clone(),
                    kind: NotifyKind::FastGrowth,
                    title: "Something is growing fast".into(),
                    body: a.title.clone(),
                    route: Route::LiveActivity,
                });
            }
        }
        if on.low_space && free(NotifyKind::LowSpace, DAY) {
            if let Some(f) = h
                .view
                .unusual
                .iter()
                .find(|f| f.kind == FindingKind::LowSpace)
            {
                out.push(NotificationRequest {
                    id: format!("low-space@{today}"),
                    kind: NotifyKind::LowSpace,
                    title: f.title.clone(),
                    body: f.explanation.clone(),
                    route: Route::Suggestions,
                });
            }
        }
        if on.health && free(NotifyKind::Health, DAY) {
            let next = h
                .view
                .unusual
                .iter()
                .find(|f| notifies(f.kind) && !sent.contains(f.id.as_str()));
            if let Some(f) = next {
                out.push(NotificationRequest {
                    id: f.id.clone(),
                    kind: NotifyKind::Health,
                    title: f.title.clone(),
                    body: f.explanation.clone(),
                    route: Route::Health,
                });
            }
        }
        if on.weekly && free(NotifyKind::Weekly, 7 * DAY) {
            if let Some(line) = &h.weekly {
                out.push(NotificationRequest {
                    id: format!("weekly@{today}"),
                    kind: NotifyKind::Weekly,
                    title: "Your week in storage".into(),
                    body: line.clone(),
                    route: Route::Growth,
                });
            }
        }
        if on.new_reclaimable && free(NotifyKind::NewReclaimable, DAY) {
            if let Some((at, bytes)) = rises.iter().rfind(|(at, _)| *at <= now) {
                out.push(NotificationRequest {
                    id: format!("reclaimable@{at}"),
                    kind: NotifyKind::NewReclaimable,
                    title: "New space to free".into(),
                    body: format!(
                        "A scan found {} more you could free.",
                        fmt_bytes_plain(*bytes)
                    ),
                    route: Route::Suggestions,
                });
            }
        }
        out
    });
    if out.iter().any(|n| n.kind == NotifyKind::NewReclaimable) {
        lock(&shared.over_time.rises).retain(|(at, _)| *at > now);
    }
    if !out.is_empty() {
        with_slot(shared, |slot| {
            for n in &out {
                slot.store.append_event(LogEvent::Notified {
                    id: n.id.clone(),
                    kind: kind_code(n.kind),
                    at: now,
                })?;
            }
            flush(slot)
        })?;
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// The exports

#[uniffi::export]
impl Engine {
    /// Take today's sample (the last of the day wins). `Launch` only when
    /// today has none; the first one ever is day 0, from the loaded
    /// snapshot. Re-reads the container for used, free and purgeable space
    /// (not at a scan's end, which just read it). Scan ends and the launch
    /// catch-up also count Suggestions and Junk files' reclaimable total.
    /// `NotFound` when nothing is loaded.
    pub fn record_sample(&self, reason: SampleReason) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| record_sample(&self.shared, reason)))
    }

    /// Write the history's pending records (every minute, and on quit),
    /// and prune the file once a day.
    pub fn flush_history(&self) {
        let _ = guard_ffi(AssertUnwindSafe(|| flush_history(&self.shared)));
    }

    /// "Grain couldn't read its history and started recording again." when
    /// the history file couldn't be read (it was set aside), once: later
    /// calls return `None`. The app shows it in Growth.
    pub fn history_notice(&self) -> Option<String> {
        guard_ffi(AssertUnwindSafe(|| Ok(take_history_notice(&self.shared)))).unwrap_or(None)
    }

    /// The Growth screen for `range`, its list by `by`.
    pub fn growth(&self, range: GrowthRange, by: GrowthBy) -> Result<Growth, FfiError> {
        guard_ffi(AssertUnwindSafe(|| growth(&self.shared, range, by)))
    }

    /// The "Since you last opened Grain" card for an app last open at
    /// `last_open` (Unix seconds), against the latest sample (take the
    /// launch sample first). `None` under 12 hours or 100 MB.
    pub fn since_last_open(&self, last_open: i64) -> Option<SinceLastOpen> {
        guard_ffi(AssertUnwindSafe(|| {
            Ok(since_last_open(&self.shared, last_open))
        }))
        .ok()
        .flatten()
    }

    /// The app in front and the apps with windows (bundle ids), once a
    /// minute: an owner growing while its app isn't in front writes in the
    /// background. Until the first call nothing counts as background.
    pub fn set_frontmost(&self, frontmost: Option<String>, with_windows: Vec<String>) {
        let _ = guard_ffi(AssertUnwindSafe(|| {
            set_frontmost(&self.shared, frontmost, with_windows);
            Ok(())
        }));
    }

    /// The Live activity screen.
    pub fn live_activity(
        &self,
        by: ActivityBy,
        range: ActivityRange,
    ) -> Result<Activity, FfiError> {
        guard_ffi(AssertUnwindSafe(|| live_activity(&self.shared, by, range)))
    }

    /// The fast-growth alerts of the last 30 days, newest first.
    pub fn recent_alerts(&self) -> Vec<AlertInfo> {
        guard_ffi(AssertUnwindSafe(|| Ok(recent_alerts(&self.shared)))).unwrap_or_default()
    }

    /// The Storage Health screen. Findings raised or resolved since the
    /// last call are logged.
    pub fn health(&self) -> Result<HealthInfo, FfiError> {
        guard_ffi(AssertUnwindSafe(|| health_info(&self.shared)))
    }

    /// Dismiss finding `id` until its numbers get 50 % worse.
    pub fn dismiss_finding(&self, id: String) {
        let _ = guard_ffi(AssertUnwindSafe(|| dismiss_finding(&self.shared, &id)));
    }

    /// Show a dismissed finding again.
    pub fn restore_finding(&self, id: String) {
        let _ = guard_ffi(AssertUnwindSafe(|| restore_finding(&self.shared, &id)));
    }

    /// Alerts, Storage Health thresholds, notification kinds and the time
    /// zone.
    pub fn set_over_time_settings(&self, s: OverTimeSettings) {
        let _ = guard_ffi(AssertUnwindSafe(|| {
            set_settings(&self.shared, s);
            Ok(())
        }));
    }

    /// The notifications to deliver now: at most one per kind per hour
    /// (fast growth) or day (low space, health, new reclaimable space), the
    /// weekly summary once a week; none while a full scan runs
    /// (`scanning`, or one this engine runs). The ones returned are logged
    /// as sent.
    pub fn pending_notifications(&self, now: i64, scanning: bool) -> Vec<NotificationRequest> {
        guard_ffi(AssertUnwindSafe(|| {
            pending_notifications(&self.shared, now, scanning)
        }))
        .unwrap_or_default()
    }
}

/// Hooks for the Rust tests only.
#[cfg(feature = "test-hooks")]
#[uniffi::export]
impl Engine {
    /// The reclaimable total samples store from now on (`None`: counted).
    pub fn debug_override_reclaimable(&self, bytes: Option<u64>) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            *lock(&self.shared.over_time.reclaim_override) = bytes;
            Ok(())
        }))
    }

    /// How many times Storage Health was computed (not reused).
    pub fn debug_health_runs(&self) -> u64 {
        self.shared
            .over_time
            .health_runs
            .load(std::sync::atomic::Ordering::SeqCst)
    }
}
