//! Duplicates over the FFI (stage 3c, spec §A2–§A6): the background check,
//! the page, keepers and strategies, group Keep and Not now, the trash
//! plan, the personal-file reads, and duplicates in the combined totals.
//!
//! **The check.** Each new generation and each content version (a trash, a
//! Put back, a refresh) cancels the running check and starts
//! `grain_core::dupes::run` on a `grain-dupes` thread at background QoS
//! ([`start`]). The thread holds the content's read lock only to take the
//! index (an `Arc`, see `Content::index`) and the scan's exclusions: files
//! are read with no lock held. A writer stops the check first ([`stop`]),
//! so the index is rarely copied. Results carry their generation and run:
//! they are installed on `Loaded::dupes` only when their generation is
//! still the current one and no newer run replaced them, and a cancelled
//! run is never installed (Review Focus 5). The hash cache stays in memory
//! across runs and is saved (live keys only) after each complete one.
//!
//! **The page.** The installed groups are arranged again at page time
//! ([`view`]): copies gone since are left out, the minimum size applies,
//! and the keeper, the ticks and the hidden groups come from the user's
//! strategy and overrides, and whether a copy is personal from 3b's
//! feature store. The arrangement is cached per content version and
//! [`DupesStatus::stamp`](crate::DupesStatus).
//!
//! **Personal.** A copy's content is read by 3b's reader (Swift's
//! `ContentReader`) through `needs_content` / `put_content`: copies 3b
//! never collected get a stub record (empty usage and meta) so their
//! results have a place in the store. Copies are identical, so one read
//! serves a whole group (and one file per relative path serves a folder
//! group). A file the app's reader can't open is judged by its name and
//! type alone only when its type can't hold personal content
//! ([`judged_by_name`]: installers, disk images, audio, fonts, build
//! artefacts, anything inside an app bundle); any other unread type
//! (office and iWork files, mail, archives other than zip, unknown types)
//! is "couldn't tell", so its group starts unticked (spec §A3, anti-goal 5).
//!
//! Lock order (extends `reclaim`'s and `relevance`'s): the content's read
//! lock; then `Loaded::dupes` and a state's caches; then the feature
//! store; then `ReclaimShared::overrides`. [`DupesShared::run`] and
//! [`DupesShared::cache`] are taken alone (the cache only on the check's
//! thread).

#![deny(unsafe_code)]

use crate::checked;
use crate::engine::{lock, read, spawn_named, Content, Loaded, Shared};
use crate::reclaim::{totals_rec, Reclaim};
use crate::{
    guard_ffi, ContentRequest, DupeCopy, DupeGroupRow, DupeKindRec, DupePlan, DupeSkip,
    DupeStrategyRec, DupesPage, DupesStatus, Engine, FfiError, FileKeyRec, NodeRef, PersonalRec,
    SimilarProjectsRow,
};
use grain_core::dupes::cache::HashCache;
use grain_core::dupes::find::{FileGroup, FindProgress};
use grain_core::dupes::folders::FolderGroup;
use grain_core::dupes::keep::{
    self, CopyPersonal, Group, GroupKey, GroupKind, PersonalState, Strategy,
};
use grain_core::dupes::plan::{self, SkipReason};
use grain_core::dupes::projects::SimilarReason;
use grain_core::dupes::scope::DupeScope;
use grain_core::dupes::{self as core_dupes, projects::SimilarProjects};
use grain_core::index::{Index, NodeId};
use grain_core::overrides::{ItemKey, Overrides};
use grain_core::relevance::features::{FeatureStore, FileFeatures, FileKey, Meta, Usage};
use grain_core::relevance::kind::{kind_of, KindGroup};
use grain_core::relevance::sensitive::{judge, Sensitivity};
use grain_core::scan::CancelToken;
use grain_core::totals::{self, Totals};
use std::collections::{HashMap, HashSet};
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
#[cfg(feature = "test-hooks")]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

/// The minimum sizes Settings › Scanning offers (spec §A1): 1 MB, 10 MB,
/// 100 MB, decimal.
pub(crate) const MIN_SIZES: [u64; 3] = [1_000_000, 10_000_000, 100_000_000];
/// Until the user picks one.
const DEFAULT_MIN_SIZE: u64 = 1_000_000;
/// How long a writer waits for a stopped check to let go of the index.
const STOP_WAIT: Duration = Duration::from_millis(500);
/// A folder copy with more files the app's reader opens than this is not
/// read file by file: it counts as "couldn't tell" (personal).
const FOLDER_READ_MAX: usize = 200;
/// A folder copy with more files than this is not judged file by file.
const FOLDER_FILES_MAX: usize = 20_000;
/// The extensions Swift's `ContentReader` opens besides images and videos
/// (`ContentReader.extract`): PDFs, rich and plain text, zip listings.
const APP_READS: [&str; 10] = [
    "pdf", "rtf", "doc", "docx", "odt", "txt", "csv", "json", "md", "zip",
];

/// Types the reader doesn't open whose content can't be personal: judged by
/// name and type alone. Disk images and installers, compiled and build
/// artefacts, fonts. (Audio and installers by kind too.)
const NAME_ONLY: [&str; 24] = [
    "dmg",
    "pkg",
    "mpkg",
    "iso",
    "ipsw",
    "xip",
    "swiftmodule",
    "swiftdoc",
    "swiftinterface",
    "o",
    "a",
    "dylib",
    "so",
    "pcm",
    "pch",
    "class",
    "jar",
    "pyc",
    "wasm",
    "ttf",
    "otf",
    "ttc",
    "woff",
    "woff2",
];

/// Skip reasons as the screen shows them.
const KEEPER_CHANGED: &str = "The copy Grain was keeping changed — checked again";
const COPY_CHANGED: &str = "A copy changed since it was checked — checked again";
const KEEPER_TARGETED: &str = "The copy Grain keeps never goes to the Trash";
const WHOLE_GROUP: &str = "One copy always stays";
const NOT_A_COPY: &str = "No longer a duplicate";

/// What every generation shares for duplicates (`Shared::dupes`).
pub(crate) struct DupesShared {
    /// Where the hash cache is saved.
    dir: PathBuf,
    run: Mutex<RunState>,
    /// The hash cache, loaded by the first check and kept across runs.
    cache: Mutex<Option<HashCache>>,
    /// Bumped by new results, a check starting or ending, and the user's
    /// duplicate choices; [`stamp_now`] adds 3b's generations.
    stamp: AtomicU64,
    /// Checks started, installed, and finished but dropped (tests).
    started: AtomicU64,
    installed: AtomicU64,
    dropped: AtomicU64,
    /// Test hooks: a check waits before it starts, or before it hands its
    /// groups over; `parked` says it waits at the latter.
    #[cfg(feature = "test-hooks")]
    hold_start: AtomicBool,
    #[cfg(feature = "test-hooks")]
    hold_install: AtomicBool,
    #[cfg(feature = "test-hooks")]
    parked: AtomicBool,
}

#[derive(Default)]
struct RunState {
    /// The check that may install its results.
    current: Option<Running>,
    /// Check threads alive, the cancelled ones still finishing included.
    active: usize,
    /// The current check's progress.
    progress: FindProgress,
    /// Bumped to run again over the same content (a plan found a changed
    /// copy).
    again: u64,
}

struct Running {
    id: u64,
    generation: u64,
    version: u64,
    min_size: u64,
    again: u64,
    cancel: CancelToken,
}

impl DupesShared {
    pub(crate) fn new(dir: &Path) -> DupesShared {
        DupesShared {
            dir: dir.to_path_buf(),
            run: Mutex::default(),
            cache: Mutex::new(None),
            stamp: AtomicU64::new(0),
            started: AtomicU64::new(0),
            installed: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            #[cfg(feature = "test-hooks")]
            hold_start: AtomicBool::new(false),
            #[cfg(feature = "test-hooks")]
            hold_install: AtomicBool::new(false),
            #[cfg(feature = "test-hooks")]
            parked: AtomicBool::new(false),
        }
    }

    fn bump(&self) {
        self.stamp.fetch_add(1, Ordering::SeqCst);
    }
}

/// One complete check of one generation (`Loaded::dupes`).
pub(crate) struct DupesState {
    generation: u64,
    groups: Vec<Group>,
    similar: Vec<SimilarProjects>,
    unreadable: u32,
    /// The arrangement last served (see [`view`]).
    view: Mutex<Option<Arc<View>>>,
    /// The combined total last served, keyed by the suggestions build and
    /// the arrangement it joined.
    combined: Mutex<Option<(CombinedKey, Totals)>>,
}

type ViewKey = (u64, u64, u64);
type CombinedKey = ((u64, u64, u64, u64), ViewKey);

/// The groups as the page shows them now.
pub(crate) struct View {
    key: ViewKey,
    groups: Vec<Group>,
    total: Totals,
    /// Per group: what pass 2 should read for it (none once read).
    reads: Vec<Vec<FileFeatures>>,
}

// ------------------------------------------------------------- the check

/// The minimum size: the user's choice, else 1 MB.
fn min_size(shared: &Shared) -> u64 {
    lock(&shared.reclaim.overrides)
        .overrides
        .dupes_min_size()
        .filter(|b| MIN_SIZES.contains(b))
        .unwrap_or(DEFAULT_MIN_SIZE)
}

/// [`DupesStatus::stamp`](crate::DupesStatus): this module's own counter
/// plus 3b's (what is known about the files' content), so it moves when a
/// read lands too.
fn stamp_now(shared: &Shared) -> u64 {
    shared
        .dupes
        .stamp
        .load(Ordering::SeqCst)
        .wrapping_add(shared.reclaim.relevance.generations())
}

/// Start the check of `loaded` as it is now, cancelling any other; nothing
/// when that very check already runs.
pub(crate) fn start(shared: &Shared, loaded: &Arc<Loaded>) {
    let Some(this) = shared.reclaim.relevance.this.get().and_then(Weak::upgrade) else {
        return;
    };
    let version = read(&loaded.content).version;
    let min_size = min_size(shared);
    let d = &shared.dupes;
    let (id, cancel) = {
        let mut st = lock(&d.run);
        if let Some(r) = &st.current {
            if r.generation == loaded.generation
                && r.version == version
                && r.min_size == min_size
                && r.again == st.again
                && !r.cancel.is_cancelled()
            {
                return;
            }
            r.cancel.cancel();
        }
        let id = d.started.fetch_add(1, Ordering::SeqCst) + 1;
        let cancel = CancelToken::new();
        st.current = Some(Running {
            id,
            generation: loaded.generation,
            version,
            min_size,
            again: st.again,
            cancel: cancel.clone(),
        });
        st.progress = FindProgress::default();
        st.active += 1;
        (id, cancel)
    };
    d.bump();
    let worker = Arc::clone(&this);
    let loaded = Arc::clone(loaded);
    let started = spawn_named("grain-dupes", move || {
        grain_core::qos::Qos::background().apply();
        let _ = guard_ffi(AssertUnwindSafe(|| {
            check(&worker, &loaded, id, min_size, &cancel);
            Ok(())
        }));
        finish(&worker, id);
    });
    if started.is_err() {
        finish(&this, id);
    }
}

/// Run the check of `loaded` again over the same content (a copy changed
/// since it was hashed).
fn start_again(shared: &Shared, loaded: &Arc<Loaded>) {
    lock(&shared.dupes.run).again += 1;
    start(shared, loaded);
}

/// Cancel the running check without waiting (the engine is going away).
pub(crate) fn cancel(shared: &Shared) {
    if let Some(r) = &lock(&shared.dupes.run).current {
        r.cancel.cancel();
    }
}

/// Cancel the running check and wait (briefly) until no check thread holds
/// an index: called before the content is written, so the index is changed
/// in place instead of copied. Every pass of the check reads its cancel
/// token at least every few thousand nodes (and between file reads), so
/// this returns within milliseconds. Returns whether a check was running
/// (one the caller may want to start again).
pub(crate) fn stop(shared: &Shared) -> bool {
    let d = &shared.dupes;
    let running = {
        let st = lock(&d.run);
        match &st.current {
            Some(r) => {
                let was = !r.cancel.is_cancelled();
                r.cancel.cancel();
                was
            }
            None => false,
        }
    };
    let deadline = Instant::now() + STOP_WAIT;
    while lock(&d.run).active > 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
    }
    running
}

fn finish(shared: &Shared, id: u64) {
    let d = &shared.dupes;
    {
        let mut st = lock(&d.run);
        st.active = st.active.saturating_sub(1);
        if st.current.as_ref().is_some_and(|r| r.id == id) {
            st.current = None;
        }
    }
    d.bump();
}

/// Whether check `id` is still the one that may install.
fn is_current_run(shared: &Shared, id: u64) -> bool {
    lock(&shared.dupes.run)
        .current
        .as_ref()
        .is_some_and(|r| r.id == id && !r.cancel.is_cancelled())
}

/// The check's thread: see the module docs.
fn check(shared: &Shared, loaded: &Arc<Loaded>, id: u64, min_size: u64, cancel: &CancelToken) {
    let d = &shared.dupes;
    #[cfg(feature = "test-hooks")]
    while d.hold_start.load(Ordering::SeqCst) && !cancel.is_cancelled() {
        std::thread::sleep(Duration::from_millis(2));
    }
    let current_generation = || shared.loaded().map(|l| l.generation) == Some(loaded.generation);
    if cancel.is_cancelled() || !current_generation() {
        return;
    }
    // The content's read lock only for this: the files are read without it.
    let (index, excluded) = {
        let content = read(&loaded.content);
        (Arc::clone(&content.index), content.source.excluded.clone())
    };
    let scope = DupeScope {
        home: shared.reclaim_home(),
        min_size,
        excluded,
        screenshot_dir: Some(shared.reclaim.relevance.screenshot_dir()),
    };
    let report = {
        let mut slot = lock(&d.cache);
        let cache = slot.get_or_insert_with(|| HashCache::load(&d.dir).0);
        let progress = |p: FindProgress| {
            let mut st = lock(&d.run);
            if st.current.as_ref().is_some_and(|r| r.id == id) {
                st.progress = p;
            }
        };
        // Keepers and ticks are arranged again at page time.
        let report = core_dupes::run(&index, &scope, cache, cancel, &progress, &|_| {
            CopyPersonal::No
        });
        if !report.cancelled {
            core_dupes::retain_live(cache, &index, cancel);
        }
        report
    };
    // The index is let go before the cache is written, so a writer waiting
    // in `stop` goes ahead now.
    drop(index);
    if !report.cancelled && !cancel.is_cancelled() {
        if let Some(cache) = lock(&d.cache).as_mut() {
            // A failed save only means the files are hashed again.
            let _ = cache.save();
        }
    }
    #[cfg(feature = "test-hooks")]
    {
        d.parked.store(true, Ordering::SeqCst);
        while d.hold_install.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(2));
        }
        d.parked.store(false, Ordering::SeqCst);
    }
    // Review Focus 5: groups of an index that isn't current any more (its
    // node ids mean other files now), or of a run cancelled or replaced,
    // are never handed over.
    if report.cancelled || !current_generation() || !is_current_run(shared, id) {
        d.dropped.fetch_add(1, Ordering::SeqCst);
        return;
    }
    // Remembered keepers of groups that no longer exist are forgotten.
    let keys: HashSet<&GroupKey> = report.groups.iter().map(|g| &g.key).collect();
    {
        let mut state = lock(&shared.reclaim.overrides);
        if state.overrides.retain_keepers(|k| keys.contains(k)) {
            let _ = state.overrides.save();
        }
    }
    let state = DupesState {
        generation: loaded.generation,
        groups: report.groups,
        similar: report.similar,
        unreadable: report.unreadable,
        view: Mutex::new(None),
        combined: Mutex::new(None),
    };
    *lock(&loaded.dupes) = Some(Arc::new(state));
    d.installed.fetch_add(1, Ordering::SeqCst);
    d.bump();
}

// ------------------------------------------------------------ personal

fn is_image(k: KindGroup) -> bool {
    matches!(
        k,
        KindGroup::Screenshots
            | KindGroup::AiImages
            | KindGroup::CameraPhotos
            | KindGroup::OtherImages
    )
}

/// Whether Swift's reader can open `f` (an image, a video, or one of
/// [`APP_READS`]).
fn app_reads(f: &FileFeatures, kind: KindGroup) -> bool {
    if is_image(kind) || matches!(kind, KindGroup::Videos | KindGroup::ScreenRecordings) {
        return true;
    }
    let ext = f
        .name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    APP_READS.contains(&ext.as_str())
}

/// Whether an unread copy `f` may be judged by its name and type alone: an
/// installer, audio, or a [`NAME_ONLY`] type, or a file inside an app
/// bundle (`bundled`). When unsure, no: the copy counts as "couldn't tell".
fn judged_by_name(f: &FileFeatures, kind: KindGroup, bundled: bool) -> bool {
    if bundled || matches!(kind, KindGroup::Installers | KindGroup::Audio) {
        return true;
    }
    let ext = f
        .name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    NAME_ONLY.contains(&ext.as_str())
}

/// A record with nothing but the file's identity, for a copy 3b never
/// collected: what pass 2 reads lands on it.
fn stub(index: &Index, id: NodeId) -> Option<FileFeatures> {
    let s = checked::file_stamp(index, id)?;
    Some(FileFeatures {
        key: FileKey {
            dev: index.root_dev() as u64,
            inode: s.inode,
            mtime: s.mtime,
            size: s.size,
        },
        path: checked::display(index, id),
        name: checked::name(index, id),
        usage: Usage::default(),
        meta: Meta::default(),
        content: None,
    })
}

/// Whether `f` is a record [`stub`] made (no usage and no metadata: pass 1
/// always gives a content type or the fallback's dates).
pub(crate) fn is_stub(f: &FileFeatures) -> bool {
    f.usage == Usage::default() && f.meta == Meta::default()
}

/// The store's record of live file `id`, else a stub; `None` unless it is a
/// live regular file.
fn features(store: &FeatureStore, index: &Index, id: NodeId) -> Option<(FileFeatures, bool)> {
    let s = checked::file_stamp(index, id)?;
    match store.find_live(s.inode, s.mtime, s.size) {
        Some(f) => Some((f.clone(), true)),
        None => stub(index, id).map(|f| (f, false)),
    }
}

/// What 3b says about one copy, with `shared` (another copy's read: the
/// same bytes) when it wasn't read itself.
fn verdict(
    f: &FileFeatures,
    shared: Option<&grain_core::relevance::features::Content>,
    ov: &Overrides,
    bundled: bool,
) -> CopyPersonal {
    let kind = kind_of(f);
    let marked = || {
        ov.is_not_sensitive(
            &ItemKey {
                path: f.path.clone(),
                inode: f.key.inode,
            },
            f.key.mtime,
            f.key.size,
        )
    };
    if !app_reads(f, kind) {
        // Nothing the app can read: its name and type decide, but only for
        // a type that can't hold personal content; any other is "couldn't
        // tell" (unticked) unless the user said it isn't sensitive.
        let mut alone = f.clone();
        alone.content = None;
        let by_name = judged_by_name(f, kind, bundled);
        return match judge(&alone, kind).0 {
            _ if marked() => CopyPersonal::No,
            Sensitivity::Maybe(_) | Sensitivity::Sensitive(_) => CopyPersonal::Personal,
            _ if by_name => CopyPersonal::No,
            _ => CopyPersonal::Unreadable,
        };
    }
    let mut g = f.clone();
    if g.content.is_none() {
        g.content = shared.cloned();
    }
    match judge(&g, kind).0 {
        Sensitivity::No => CopyPersonal::No,
        Sensitivity::Maybe(_) | Sensitivity::Sensitive(_) if marked() => CopyPersonal::No,
        Sensitivity::Maybe(_) | Sensitivity::Sensitive(_) => CopyPersonal::Personal,
        Sensitivity::Unknown if g.content.is_none() => CopyPersonal::Unread,
        Sensitivity::Unknown => CopyPersonal::Unreadable,
    }
}

fn worse(a: CopyPersonal, b: CopyPersonal) -> CopyPersonal {
    let rank = |p: CopyPersonal| match p {
        CopyPersonal::No => 0,
        CopyPersonal::Unread => 1,
        CopyPersonal::Personal | CopyPersonal::Unreadable => 2,
    };
    if rank(b) > rank(a) {
        b
    } else {
        a
    }
}

/// What is known about each member of a group (`members`, `kind`), and
/// what pass 2 should read for it: one file per distinct content (a file
/// group is one content; a folder group one per relative path).
fn personal_of(
    index: &Index,
    store: &FeatureStore,
    ov: &Overrides,
    kind: GroupKind,
    members: &[NodeId],
    out: &mut HashMap<NodeId, CopyPersonal>,
) -> Vec<FileFeatures> {
    // Per content: the (member, file) pairs that hold it.
    let mut subjects: Vec<Vec<(NodeId, NodeId)>> = Vec::new();
    for &m in members {
        out.insert(m, CopyPersonal::No);
    }
    if kind == GroupKind::Folder {
        let mut by_rel: HashMap<Vec<u8>, usize> = HashMap::new();
        for &m in members {
            let Some(files) = checked::files_below(index, m, FOLDER_FILES_MAX) else {
                out.insert(m, CopyPersonal::Unreadable);
                continue;
            };
            let readable = files
                .iter()
                .filter(|(_, id)| {
                    features(store, index, *id).is_some_and(|(f, _)| app_reads(&f, kind_of(&f)))
                })
                .count();
            if readable > FOLDER_READ_MAX {
                out.insert(m, CopyPersonal::Unreadable);
                continue;
            }
            for (rel, id) in files {
                let at = *by_rel.entry(rel).or_insert_with(|| {
                    subjects.push(Vec::new());
                    subjects.len() - 1
                });
                subjects[at].push((m, id));
            }
        }
    } else {
        subjects.push(members.iter().map(|&m| (m, m)).collect());
    }
    let mut reads = Vec::new();
    for pairs in subjects {
        // Per copy: its member, its record, whether 3b collected it, and
        // whether the file lies inside an app bundle.
        let mut found: Vec<(NodeId, FileFeatures, bool)> = Vec::new();
        let mut bundled: Vec<bool> = Vec::new();
        for &(m, id) in &pairs {
            if let Some((f, known)) = features(store, index, id) {
                found.push((m, f, known));
                bundled.push(id != m && checked::in_package(index, id));
            }
        }
        let shared = found.iter().find_map(|(_, f, _)| f.content.clone());
        let mut unread = false;
        for ((m, f, _), &bundled) in found.iter().zip(&bundled) {
            let v = verdict(f, shared.as_ref(), ov, bundled);
            unread |= v == CopyPersonal::Unread;
            let slot = out.entry(*m).or_insert(CopyPersonal::No);
            *slot = worse(*slot, v);
        }
        if unread {
            // One read serves every copy: a collected record first.
            let pick = found
                .iter()
                .filter(|(_, f, _)| app_reads(f, kind_of(f)))
                .min_by_key(|(_, _, known)| !known);
            if let Some((_, f, _)) = pick {
                reads.push(f.clone());
            }
        }
    }
    reads
}

// ---------------------------------------------------------------- views

/// The scope the keepers are ranked in.
fn scope_now(shared: &Shared, content: &Content, min_size: u64) -> DupeScope {
    DupeScope {
        home: shared.reclaim_home(),
        min_size,
        excluded: content.source.excluded.clone(),
        screenshot_dir: Some(shared.reclaim.relevance.screenshot_dir()),
    }
}

fn strategy_of(s: DupeStrategyRec) -> Strategy {
    match s {
        DupeStrategyRec::Recommended => Strategy::Recommended,
        DupeStrategyRec::Newest => Strategy::Newest,
        DupeStrategyRec::Oldest => Strategy::Oldest,
        DupeStrategyRec::ShortestPath => Strategy::ShortestPath,
    }
}

fn strategy_rec(s: Strategy) -> DupeStrategyRec {
    match s {
        Strategy::Recommended => DupeStrategyRec::Recommended,
        Strategy::Newest => DupeStrategyRec::Newest,
        Strategy::Oldest => DupeStrategyRec::Oldest,
        Strategy::ShortestPath => DupeStrategyRec::ShortestPath,
    }
}

/// The installed check of `loaded`, if any (only ever its own
/// generation's).
fn state_of(loaded: &Loaded) -> Option<Arc<DupesState>> {
    lock(&loaded.dupes)
        .clone()
        .filter(|s| s.generation == loaded.generation)
}

/// The groups of `state` as the page shows them over `content` (read-locked
/// by the caller): cached per content version and stamp.
fn view(shared: &Shared, content: &Content, state: &DupesState) -> Arc<View> {
    let min = min_size(shared);
    let key = (content.version, stamp_now(shared), min);
    let mut slot = lock(&state.view);
    if let Some(v) = slot.as_ref() {
        if v.key == key {
            return Arc::clone(v);
        }
    }
    let index = &content.index;
    let scope = scope_now(shared, content, min);
    // Copies gone since the check are left out, and so are groups under the
    // minimum size (a larger one chosen since).
    let mut files = Vec::new();
    let mut folders = Vec::new();
    for g in &state.groups {
        let live: Vec<NodeId> = g
            .members
            .iter()
            .copied()
            .filter(|&m| index.is_live(m))
            .collect();
        let Some(first) = live.first().and_then(|&m| checked::copy_facts(index, m)) else {
            continue;
        };
        let keeper_only: Vec<NodeId> = live
            .iter()
            .copied()
            .filter(|m| g.keeper_only.contains(m))
            .collect();
        let copies: Vec<NodeId> = live
            .iter()
            .copied()
            .filter(|m| !g.keeper_only.contains(m))
            .collect();
        match g.kind {
            GroupKind::Folder if first.allocated >= min => folders.push(FolderGroup {
                fingerprint: [0; 32],
                bytes: first.logical,
                copies,
                keeper_only,
            }),
            GroupKind::File | GroupKind::Clone if first.logical >= min => files.push(FileGroup {
                digest: [0; 32],
                size: first.logical,
                copies,
                keeper_only,
                clone_like: g.kind == GroupKind::Clone,
            }),
            _ => {}
        }
    }
    let store = crate::relevance::ensure_store(shared);
    let o = lock(&shared.reclaim.overrides);
    let ov = &o.overrides;
    let mut personal: HashMap<NodeId, CopyPersonal> = HashMap::new();
    let mut reads_of: HashMap<GroupKey, Vec<FileFeatures>> = HashMap::new();
    let kinds = files
        .iter()
        .map(|g| {
            let kind = if g.clone_like {
                GroupKind::Clone
            } else {
                GroupKind::File
            };
            (kind, [g.copies.clone(), g.keeper_only.clone()].concat())
        })
        .chain(folders.iter().map(|g| {
            (
                GroupKind::Folder,
                [g.copies.clone(), g.keeper_only.clone()].concat(),
            )
        }))
        .collect::<Vec<_>>();
    for (kind, members) in &kinds {
        let mut sorted = members.clone();
        sorted.sort();
        sorted.dedup();
        let reads = personal_of(index, &store, ov, *kind, &sorted, &mut personal);
        reads_of.insert(keep::group_key(index, &sorted), reads);
    }
    let groups = keep::arrange(
        index,
        &scope,
        files,
        folders,
        ov.dupe_strategy(),
        ov,
        &|id| personal.get(&id).copied().unwrap_or(CopyPersonal::Unread),
    );
    drop(o);
    let reads = groups
        .iter()
        .map(|g| {
            if g.personal == PersonalState::Checking {
                reads_of.remove(&g.key).unwrap_or_default()
            } else {
                Vec::new()
            }
        })
        .collect();
    let total = plan::duplicates_total(index, &groups);
    let v = Arc::new(View {
        key,
        groups,
        total,
        reads,
    });
    *slot = Some(Arc::clone(&v));
    v
}

/// The current generation, its content read-locked, and its check's view.
fn with_view<T>(
    shared: &Shared,
    f: impl FnOnce(&Loaded, &Content, Option<(&DupesState, Arc<View>)>) -> Result<T, FfiError>,
) -> Result<T, FfiError> {
    let loaded = shared.current()?;
    let content = read(&loaded.content);
    match state_of(&loaded) {
        Some(state) => {
            let v = view(shared, &content, &state);
            f(&loaded, &content, Some((&state, v)))
        }
        None => f(&loaded, &content, None),
    }
}

// ----------------------------------------------------------------- page

fn status(shared: &Shared) -> DupesStatus {
    let loaded = shared.loaded();
    let unread_done = loaded
        .as_deref()
        .and_then(state_of)
        .map_or(0, |s| s.unreadable);
    let st = lock(&shared.dupes.run);
    let checking = loaded.as_ref().is_some_and(|l| {
        st.current
            .as_ref()
            .is_some_and(|r| r.generation == l.generation)
    });
    let p = st.progress;
    drop(st);
    let (percent, unreadable) = if checking {
        let pct = (p.done_bytes as u128 * 100)
            .checked_div(p.total_bytes as u128)
            .unwrap_or(0)
            .min(99);
        (pct as u8, p.unreadable)
    } else {
        (100, unread_done)
    };
    DupesStatus {
        checking,
        percent,
        unreadable,
        stamp: stamp_now(shared),
    }
}

fn kind_rec(k: GroupKind) -> DupeKindRec {
    match k {
        GroupKind::File => DupeKindRec::File,
        GroupKind::Folder => DupeKindRec::Folder,
        GroupKind::Clone => DupeKindRec::Clone,
    }
}

fn personal_rec(p: PersonalState) -> PersonalRec {
    match p {
        PersonalState::Clear => PersonalRec::Clear,
        PersonalState::Checking => PersonalRec::Checking,
        PersonalState::Personal => PersonalRec::Personal,
    }
}

fn copy(index: &Index, generation: u64, id: NodeId, g: Option<&Group>) -> DupeCopy {
    let facts = checked::copy_facts(index, id);
    let (keeps, ticked, can_remove) = match g {
        Some(g) => (
            g.keeper == id,
            g.ticked.contains(&id),
            g.keeper != id && !g.keeper_only.contains(&id),
        ),
        None => (false, false, facts.is_some_and(|f| !f.protected)),
    };
    DupeCopy {
        node: checked::node_ref(generation, id),
        path: checked::display(index, id),
        keeps,
        ticked,
        can_remove,
        modified: facts.map_or(0, |f| f.mtime),
    }
}

fn row(index: &Index, generation: u64, g: &Group) -> DupeGroupRow {
    let keeper = checked::copy_facts(index, g.keeper);
    let mut others: Vec<NodeId> = g
        .members
        .iter()
        .copied()
        .filter(|&m| m != g.keeper)
        .collect();
    others.sort_by_cached_key(|&m| checked::display(index, m));
    let copies = std::iter::once(g.keeper)
        .chain(others)
        .map(|m| copy(index, generation, m, Some(g)))
        .collect();
    let removable: Vec<NodeId> = g.removable().collect();
    DupeGroupRow {
        key: g.key.0.clone(),
        kind: kind_rec(g.kind),
        name: checked::name(index, g.keeper),
        bytes_each: keeper.map_or(0, |f| f.logical),
        copies,
        frees: totals::of(index, &removable).reclaimable,
        personal: personal_rec(g.personal),
        category: keeper.map_or(0, |f| f.category),
    }
}

fn similar_row(index: &Index, generation: u64, s: &SimilarProjects) -> Option<SimilarProjectsRow> {
    if !s.folders.iter().all(|&f| index.is_live(f)) {
        return None;
    }
    let reason = match s.reason {
        SimilarReason::RootCommit => "Same first commit".to_string(),
        SimilarReason::Remote => "Same remote".to_string(),
        SimilarReason::SourceOverlap(p) => format!("{p} % of source files identical"),
    };
    Some(SimilarProjectsRow {
        key: keep::group_key(index, &s.folders).0,
        folders: s
            .folders
            .iter()
            .map(|&f| copy(index, generation, f, None))
            .collect(),
        newest_path: checked::display(index, s.newest),
        reason,
    })
}

fn duplicates(shared: &Shared) -> Result<DupesPage, FfiError> {
    let strategy = strategy_rec(lock(&shared.reclaim.overrides).overrides.dupe_strategy());
    let page = with_view(shared, |loaded, content, found| {
        let index = &content.index;
        let Some((state, v)) = found else {
            return Ok((Vec::new(), Vec::new(), Totals::default()));
        };
        let mut groups: Vec<DupeGroupRow> = v
            .groups
            .iter()
            .map(|g| row(index, loaded.generation, g))
            .collect();
        groups.sort_by(|a, b| b.frees.cmp(&a.frees).then_with(|| a.key.cmp(&b.key)));
        let similar = state
            .similar
            .iter()
            .filter_map(|s| similar_row(index, loaded.generation, s))
            .collect();
        Ok((groups, similar, v.total))
    });
    let (groups, similar, total) = match page {
        Err(FfiError::NotFound { .. }) if shared.loaded().is_none() => {
            (Vec::new(), Vec::new(), Totals::default())
        }
        other => other?,
    };
    Ok(DupesPage {
        groups,
        similar,
        totals: totals_rec(total),
        status: status(shared),
        strategy,
    })
}

/// The Duplicates total and the combined Free up space total for a
/// Suggestions page built as `r`, over `content` (read-locked by the
/// caller).
pub(crate) fn suggestions_totals(
    shared: &Shared,
    loaded: &Loaded,
    content: &Content,
    r: &Reclaim,
    own: Totals,
) -> (Totals, Totals) {
    let Some(state) = state_of(loaded) else {
        return (Totals::default(), own);
    };
    let v = view(shared, content, &state);
    let dupes = plan::removable(&v.groups);
    if dupes.is_empty() {
        return (v.total, own);
    }
    let key = (r.stamp_key(), v.key);
    let mut slot = lock(&state.combined);
    if let Some((k, t)) = slot.as_ref() {
        if *k == key {
            return (v.total, *t);
        }
    }
    let (mut nodes, extra) = r.total_parts();
    nodes.extend(dupes);
    let t = totals::of(&content.index, &nodes);
    let combined = Totals {
        on_disk: t.on_disk.saturating_add(extra),
        reclaimable: t.reclaimable.saturating_add(extra),
        shared: t.shared,
    };
    *slot = Some((key, combined));
    (v.total, combined)
}

/// Up to `limit` duplicate copies pass 2 should read (one per content of
/// each group still "checking"), leaving out `asked`; copies 3b never
/// collected get a stub record first, so their results are kept.
pub(crate) fn content_requests(
    shared: &Shared,
    loaded: &Loaded,
    limit: usize,
    asked: &HashSet<FileKey>,
) -> Vec<ContentRequest> {
    if limit == 0 {
        return Vec::new();
    }
    let Some(state) = state_of(loaded) else {
        return Vec::new();
    };
    let v = {
        let content = read(&loaded.content);
        view(shared, &content, &state)
    };
    let mut picked: Vec<FileFeatures> = Vec::new();
    let mut seen: HashSet<FileKey> = asked.clone();
    for f in v.reads.iter().flatten() {
        if picked.len() == limit {
            break;
        }
        if seen.insert(f.key) {
            picked.push(f.clone());
        }
    }
    let stubs: Vec<&FileFeatures> = picked.iter().filter(|f| is_stub(f)).collect();
    if !stubs.is_empty() {
        crate::relevance::put_stubs(shared, stubs.into_iter().cloned().collect());
    }
    picked
        .into_iter()
        .map(|f| ContentRequest {
            key: FileKeyRec {
                dev: f.key.dev,
                inode: f.key.inode,
                mtime: f.key.mtime,
                size: f.key.size,
            },
            kind: crate::relevance::kind_rec(kind_of(&f)),
            path: f.path,
        })
        .collect()
}

// --------------------------------------------------------------- acting

/// The skip as the screen shows it.
fn skip_text(r: SkipReason) -> &'static str {
    match r {
        SkipReason::KeeperChanged | SkipReason::KeeperGone => KEEPER_CHANGED,
        SkipReason::TargetChanged => COPY_CHANGED,
        SkipReason::KeeperTargeted => KEEPER_TARGETED,
        SkipReason::WholeGroup => WHOLE_GROUP,
        SkipReason::NotAMember => NOT_A_COPY,
    }
}

/// `(inode, size, mtime)` of live `id` on disk now (lstat), `None` when it
/// is gone.
fn lstat(index: &Index, id: NodeId) -> Option<(u64, u64, i64)> {
    use std::os::unix::fs::MetadataExt;
    let path = checked::real_path(index, id)?;
    let m = std::fs::symlink_metadata(path).ok()?;
    Some((m.ino(), m.len(), m.mtime()))
}

/// Whether live folder copy `id`'s whole tree on disk is still what the
/// index lists (`folders::tree_unchanged`: walked with `lstat`, no symlink
/// followed, at most `folders::TREE_MAX` entries).
fn tree_ok(index: &Index, id: NodeId) -> bool {
    index.is_live(id)
        && checked::real_path(index, id).is_some_and(|path| {
            grain_core::dupes::folders::tree_unchanged(index, id, &path, &CancelToken::new())
        })
}

/// Whether `r` means a copy changed on disk (the check runs again).
fn is_change(r: SkipReason) -> bool {
    matches!(
        r,
        SkipReason::KeeperChanged | SkipReason::KeeperGone | SkipReason::TargetChanged
    )
}

/// The check right before one ticked copy `node` moves (after the confirm
/// sheet, item by item): its group's keeper is re-checked on disk (still
/// there, unchanged; a folder keeper all the way down), and so is the copy
/// itself, then `verify_target`. A failure is `Invalid` with the reason the
/// screen shows ("The copy Grain was keeping changed — checked again"), and
/// a change runs the check again.
fn verify_duplicate(shared: &Shared, node: NodeRef) -> Result<crate::VerifiedTarget, FfiError> {
    let loaded = shared.current()?;
    let failed = with_view(shared, |loaded, content, found| {
        let index = &content.index;
        let id = checked::resolve(loaded.generation, index, node)?;
        let Some(g) = found
            .as_ref()
            .and_then(|(_, v)| v.groups.iter().find(|g| g.members.contains(&id)))
        else {
            return Ok(Some(SkipReason::NotAMember));
        };
        let check = plan::check_plan(
            index,
            std::slice::from_ref(g),
            &[id],
            &|i| lstat(index, i),
            &|i| tree_ok(index, i),
        );
        Ok(check.skipped.first().map(|(_, r)| *r))
    })?;
    if let Some(r) = failed {
        if is_change(r) {
            start_again(shared, &loaded);
        }
        return Err(FfiError::invalid(skip_text(r)));
    }
    crate::trash::verify_target(shared, node)
}

fn plan_duplicates(shared: &Shared, targets: Vec<NodeRef>) -> Result<DupePlan, FfiError> {
    let loaded = shared.current()?;
    let (allowed, skipped, changed) = with_view(shared, |loaded, content, found| {
        let index = &content.index;
        let groups: &[Group] = match &found {
            Some((_, v)) => &v.groups,
            None => &[],
        };
        // Refs that don't resolve go to the trash plan, which refuses them
        // with their reason.
        let mut ids = Vec::new();
        let mut unresolved = Vec::new();
        for r in &targets {
            match checked::resolve(loaded.generation, index, *r) {
                Ok(id) => ids.push(id),
                Err(_) => unresolved.push(*r),
            }
        }
        let check = plan::check_plan(index, groups, &ids, &|id| lstat(index, id), &|id| {
            tree_ok(index, id)
        });
        let changed = check.skipped.iter().any(|(_, r)| is_change(*r));
        let mut allowed: Vec<NodeRef> = check
            .allowed
            .iter()
            .map(|&id| checked::node_ref(loaded.generation, id))
            .collect();
        allowed.extend(unresolved);
        let skipped = check
            .skipped
            .into_iter()
            .map(|(k, r)| DupeSkip {
                group: k.0,
                reason: skip_text(r).to_string(),
            })
            .collect::<Vec<_>>();
        Ok((allowed, skipped, changed))
    })?;
    if changed {
        // "…checked again": the changed files are hashed again.
        start_again(shared, &loaded);
    }
    let trash = crate::trash::plan_trash(shared, allowed)?;
    Ok(DupePlan { trash, skipped })
}

/// Change the overrides' duplicates section (saved) and move the stamp.
/// Suggestions are not rebuilt: nothing there reads it.
fn change(shared: &Shared, f: impl FnOnce(&mut Overrides)) -> Result<(), FfiError> {
    let saved = {
        let mut state = lock(&shared.reclaim.overrides);
        f(&mut state.overrides);
        state.overrides.save()
    };
    shared.dupes.bump();
    saved.map_err(FfiError::from)
}

/// The shown group `key`, `NotFound` when there is none.
fn find_group<T>(
    shared: &Shared,
    key: &str,
    f: impl FnOnce(&Loaded, &Index, &Group) -> Result<T, FfiError>,
) -> Result<T, FfiError> {
    with_view(shared, |loaded, content, found| {
        let g = found
            .as_ref()
            .and_then(|(_, v)| v.groups.iter().find(|g| g.key.0 == key))
            .ok_or_else(FfiError::gone)?;
        f(loaded, &content.index, g)
    })
}

fn set_keeper(shared: &Shared, key: String, node: NodeRef) -> Result<(), FfiError> {
    let (path, inode) = find_group(shared, &key, |loaded, index, g| {
        let id = checked::resolve(loaded.generation, index, node)?;
        if !g.members.contains(&id) {
            return Err(FfiError::invalid("that copy isn't in this group"));
        }
        if !g.keeper_only.is_empty() && !g.keeper_only.contains(&id) {
            return Err(FfiError::invalid(
                "this group keeps its protected copy; another can't be kept instead",
            ));
        }
        let facts = checked::copy_facts(index, id).ok_or_else(FfiError::gone)?;
        Ok((checked::display(index, id), facts.inode))
    })?;
    change(shared, |o| o.set_keeper(&GroupKey(key), &path, inode))
}

fn hide_group(shared: &Shared, key: String, keep: bool) -> Result<(), FfiError> {
    find_group(shared, &key, |_, _, _| Ok(()))?;
    let k = GroupKey(key);
    change(shared, |o| {
        if keep {
            o.keep_group(&k);
        } else {
            o.not_now_group(&k);
        }
    })
}

fn set_dupes_min_size(shared: &Shared, bytes: u64) -> Result<(), FfiError> {
    if !MIN_SIZES.contains(&bytes) {
        return Err(FfiError::invalid(
            "the minimum size is 1,000,000, 10,000,000 or 100,000,000 bytes",
        ));
    }
    let before = min_size(shared);
    change(shared, |o| o.set_dupes_min_size(bytes))?;
    if before != bytes {
        if let Some(loaded) = shared.loaded() {
            start(shared, &loaded);
        }
    }
    Ok(())
}

#[uniffi::export]
impl Engine {
    /// The duplicate check: whether it runs, how far, files it couldn't
    /// read, and a stamp that moves whenever `duplicates()` may differ.
    /// Interactive queue.
    pub fn dupes_status(&self) -> Result<DupesStatus, FfiError> {
        guard_ffi(AssertUnwindSafe(|| Ok(status(&self.shared))))
    }

    /// The Duplicates screen: groups by what they free (largest first),
    /// similar projects, the Duplicates total and the check's status. Empty
    /// (with `status.checking`) until the first check of the index is done.
    /// Reclaim queue.
    pub fn duplicates(&self) -> Result<DupesPage, FfiError> {
        guard_ffi(AssertUnwindSafe(|| duplicates(&self.shared)))
    }

    /// Pick the keeper of every group by `strategy` (saved); copies picked
    /// by hand are forgotten.
    pub fn set_dupe_strategy(&self, strategy: DupeStrategyRec) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            change(&self.shared, |o| {
                o.set_dupe_strategy(strategy_of(strategy));
                o.clear_keepers();
            })
        }))
    }

    /// Keep `node` in group `group` (saved, while the group's members stay
    /// the same). `NotFound` for a group not shown; `Invalid` for a copy
    /// not in it, or another than its protected copy.
    pub fn set_keeper(&self, group: String, node: NodeRef) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| set_keeper(&self.shared, group, node)))
    }

    /// Never show group `group` again (saved). Its files still show in
    /// Suggestions and Junk files. `NotFound` for a group not shown.
    pub fn keep_group(&self, group: String) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| hide_group(&self.shared, group, true)))
    }

    /// Hide group `group` for 30 days (saved). `NotFound` for a group not
    /// shown.
    pub fn not_now_group(&self, group: String) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| hide_group(&self.shared, group, false)))
    }

    /// "Check duplicates for files over": 1,000,000, 10,000,000 or
    /// 100,000,000 bytes, else `Invalid` (saved; the check runs again).
    pub fn set_dupes_min_size(&self, bytes: u64) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| set_dupes_min_size(&self.shared, bytes)))
    }

    /// The plan for moving the ticked copies `targets` to the Trash: each
    /// group is checked first (the keeper not targeted, still there and
    /// unchanged, each target unchanged, not every copy targeted); a group
    /// that fails is skipped with its reason and checked again. Then
    /// `plan_trash` over what passed.
    pub fn plan_duplicates(&self, targets: Vec<NodeRef>) -> Result<DupePlan, FfiError> {
        guard_ffi(AssertUnwindSafe(|| plan_duplicates(&self.shared, targets)))
    }

    /// `verify_target` for a duplicate copy, right before it moves: its
    /// group's kept copy is checked on disk again first (a folder copy all
    /// the way down), and the copy itself. A kept copy that changed or
    /// vanished since the plan fails with `Invalid` carrying "The copy Grain
    /// was keeping changed — checked again" (the check runs again).
    pub fn verify_duplicate(&self, node: NodeRef) -> Result<crate::VerifiedTarget, FfiError> {
        guard_ffi(AssertUnwindSafe(|| verify_duplicate(&self.shared, node)))
    }
}

/// Hooks for the Rust tests only.
#[cfg(feature = "test-hooks")]
#[uniffi::export]
impl Engine {
    /// While `start` is true, a check waits before it starts; while
    /// `install` is true, before it hands its groups over.
    pub fn debug_hold_dupes(&self, start: bool, install: bool) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            let d = &self.shared.dupes;
            d.hold_start.store(start, Ordering::SeqCst);
            d.hold_install.store(install, Ordering::SeqCst);
            Ok(())
        }))
    }

    /// Whether a check waits just before handing its groups over.
    pub fn debug_dupes_parked(&self) -> Result<bool, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            Ok(self.shared.dupes.parked.load(Ordering::SeqCst))
        }))
    }

    /// Wait (up to 30 s) until no check runs. True when none does.
    pub fn debug_wait_dupes(&self) -> Result<bool, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            let deadline = Instant::now() + Duration::from_secs(30);
            loop {
                let idle = {
                    let st = lock(&self.shared.dupes.run);
                    st.current.is_none() && st.active == 0
                };
                if idle {
                    return Ok(true);
                }
                if Instant::now() > deadline {
                    return Ok(false);
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }))
    }

    /// Checks [started, installed, finished but dropped].
    pub fn debug_dupes_runs(&self) -> Result<Vec<u64>, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            let d = &self.shared.dupes;
            Ok(vec![
                d.started.load(Ordering::SeqCst),
                d.installed.load(Ordering::SeqCst),
                d.dropped.load(Ordering::SeqCst),
            ])
        }))
    }
}
