//! Scans: `start_scan` with a listener in Swift, the `ScanTask` that cancels
//! it, and the live layout of the scan animation.
//!
//! A scan runs on its own thread. Progress reaches the listener at most
//! every 100 ms, then once more with the final totals; then exactly one of
//! `on_finished` and `on_failed`, last. On success the new index is swapped
//! in as the next generation before `on_finished`; only after it is the
//! snapshot saved (on the same thread) and the name index built (on
//! another).

#![deny(unsafe_code)]

use crate::engine::{lock, read, spawn_named, Content, Shared, Source, UNSCANNED_VIEW};
use crate::map::{tone, CATEGORY_KEY};
use crate::{
    guard_ffi, Engine, FfiError, MapBlock, MapBlockKind, ScanProgressInfo, ScanRequest, ScanSummary,
};
use grain_core::classify::{self, Category};
use grain_core::index::fsevents::current_fsevents_id;
use grain_core::layout::{self as treemap, BlockKind, Item, LayoutOptions};
use grain_core::safety;
use grain_core::scan::{self, CancelToken, ProgressSink, ScanOptions, ScanProgress};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
#[cfg(feature = "test-hooks")]
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// The least time between two progress calls to the listener.
const PROGRESS_EVERY: Duration = Duration::from_millis(100);
/// The gap between blocks of the live layout, as the map's.
const GUTTER: f32 = 8.0;
/// The key of the live layout's merged small categories.
const LIVE_MORE_KEY: u64 = 3;

/// Receives a scan's events, from the scan's thread. Swift hops each to the
/// main thread.
#[uniffi::export(with_foreign)]
pub trait ScanListener: Send + Sync {
    fn on_progress(&self, p: ScanProgressInfo);
    fn on_finished(&self, s: ScanSummary);
    fn on_failed(&self, e: FfiError);
}

/// A running scan.
#[derive(uniffi::Object)]
pub struct ScanTask {
    cancel: CancelToken,
    /// The scan's thread, for `debug_finished`; otherwise it runs detached.
    #[cfg(feature = "test-hooks")]
    thread: Mutex<Option<JoinHandle<()>>>,
}

#[uniffi::export]
impl ScanTask {
    /// Stop the scan; it ends with `on_failed(Cancelled)` unless it had
    /// already finished.
    pub fn cancel(&self) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            self.cancel.cancel();
            Ok(())
        }))
    }
}

#[cfg(feature = "test-hooks")]
#[uniffi::export]
impl ScanTask {
    /// Whether the scan's thread has ended.
    pub fn debug_finished(&self) -> Result<bool, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            Ok(lock(&self.thread).as_ref().is_none_or(|t| t.is_finished()))
        }))
    }
}

/// Call the listener, ignoring a failure on its side (a foreign callback
/// that fails panics in the bindings): the scan still ends properly.
fn notify(f: impl FnOnce()) {
    let _ = catch_unwind(AssertUnwindSafe(f));
}

/// Forwards the core's progress to the listener, at most every
/// [`PROGRESS_EVERY`]; what it holds back goes out on [`Forwarder::flush`].
struct Forwarder<'a> {
    listener: &'a dyn ScanListener,
    started: Instant,
    /// Ends `hold` early.
    #[cfg(feature = "test-hooks")]
    cancel: &'a CancelToken,
    throttle: Mutex<Throttle>,
    #[cfg(feature = "test-hooks")]
    hold: &'a std::sync::atomic::AtomicBool,
}

#[derive(Default)]
struct Throttle {
    last: Option<Instant>,
    pending: Option<ScanProgressInfo>,
}

impl Forwarder<'_> {
    fn info(&self, p: &ScanProgress) -> ScanProgressInfo {
        ScanProgressInfo {
            files: p.files,
            bytes: p.bytes,
            current: p.current.clone(),
            category_bytes: p.category_bytes.to_vec(),
            top_level_done: p.top_level_done,
            top_level_total: p.top_level_total,
            elapsed_ms: self.started.elapsed().as_millis() as u64,
        }
    }

    /// Send what was held back, if anything.
    fn flush(&self) {
        let pending = lock(&self.throttle).pending.take();
        if let Some(p) = pending {
            notify(|| self.listener.on_progress(p));
        }
    }
}

impl ProgressSink for Forwarder<'_> {
    fn progress(&self, p: &ScanProgress) {
        #[cfg(feature = "test-hooks")]
        while self.hold.load(std::sync::atomic::Ordering::Relaxed) && !self.cancel.is_cancelled() {
            std::thread::sleep(Duration::from_millis(2));
        }
        let info = self.info(p);
        let send = {
            let mut t = lock(&self.throttle);
            if t.last.is_none_or(|at| at.elapsed() >= PROGRESS_EVERY) {
                t.last = Some(Instant::now());
                t.pending = None;
                Some(info)
            } else {
                t.pending = Some(info);
                None
            }
        };
        if let Some(info) = send {
            notify(|| self.listener.on_progress(info));
        }
    }
}

/// What one scan walks.
struct Walk {
    opts: ScanOptions,
    /// The Data volume itself, outside fixture mode: saved as the snapshot.
    whole_volume: bool,
}

/// Whether `a` and `b` are the same folder.
fn same_folder(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn start_scan(
    shared: &Arc<Shared>,
    req: ScanRequest,
    listener: Arc<dyn ScanListener>,
) -> Result<Arc<ScanTask>, FfiError> {
    if shared.config.demo {
        return Err(FfiError::other("demo mode doesn't scan"));
    }
    let mut running = lock(&shared.scan);
    if running.is_some() {
        return Err(FfiError::other("a scan is already running"));
    }
    let root = req
        .root
        .map(PathBuf::from)
        .or_else(|| shared.config.fixture_root.clone())
        .unwrap_or_else(scan::default_root);
    let whole_volume = !shared.config.fixture() && same_folder(&root, &scan::default_root());
    let mut opts = ScanOptions::new(&root);
    opts.excluded = req.excluded.into_iter().map(PathBuf::from).collect();
    let walk = Walk { opts, whole_volume };
    let cancel = CancelToken::new();
    let (worker, token) = (Arc::clone(shared), cancel.clone());
    // Trashes from now on are applied to this scan's index too.
    *lock(&shared.during_scan) = Some(Vec::new());
    let thread = match spawn_named("grain-scan", move || run(&worker, walk, &*listener, &token)) {
        Ok(t) => t,
        Err(e) => {
            *lock(&shared.during_scan) = None;
            return Err(e);
        }
    };
    *running = Some(cancel.clone());
    #[cfg(not(feature = "test-hooks"))]
    drop(thread);
    Ok(Arc::new(ScanTask {
        cancel,
        #[cfg(feature = "test-hooks")]
        thread: Mutex::new(Some(thread)),
    }))
}

/// The scan's thread.
fn run(shared: &Arc<Shared>, walk: Walk, listener: &dyn ScanListener, cancel: &CancelToken) {
    // `start_scan` sets the running token after the spawn: wait for it, so
    // clearing it below can't race with setting it.
    drop(lock(&shared.scan));
    let started = Instant::now();
    // Taken before the walk, so replaying events from it misses nothing.
    let fsevents_id = if walk.whole_volume {
        current_fsevents_id()
    } else {
        0
    };
    // `diskutil` runs while the walk does.
    let container = (!shared.config.fixture())
        .then(|| {
            let s = Arc::clone(shared);
            spawn_named("grain-accounting", move || s.read_container()).ok()
        })
        .flatten();
    let sink = Forwarder {
        listener,
        started,
        #[cfg(feature = "test-hooks")]
        cancel,
        throttle: Mutex::new(Throttle::default()),
        #[cfg(feature = "test-hooks")]
        hold: &shared.hold_scan,
    };
    let outcome = guard_ffi(AssertUnwindSafe(|| {
        let walked = scan::scan(&walk.opts, &sink, cancel);
        sink.flush();
        let mut walked = walked?;
        if cancel.is_cancelled() {
            return Err(FfiError::Cancelled);
        }
        classify::apply(&mut walked.index);
        safety::apply(&mut walked.index);
        let container = container.and_then(|t| t.join().ok());
        let acc = shared.accounting(&walked.index, container);
        let name = shared.disk_name(&acc.container);
        let source = Source {
            fsevents_id,
            excluded: walk.opts.excluded.clone(),
            snapshot: walk
                .whole_volume
                .then(|| shared.snapshot_target(&acc.container))
                .flatten(),
        };
        let skipped = u32::try_from(walked.skipped.len()).unwrap_or(u32::MAX);
        let content = Content::new(walked.index, acc, source, name);
        if cancel.is_cancelled() {
            return Err(FfiError::Cancelled);
        }
        let loaded = crate::trash::install_scanned(shared, content);
        let summary = {
            let c = read(&loaded.content);
            ScanSummary {
                generation: loaded.generation,
                files: c.info.files,
                skipped,
                elapsed_ms: started.elapsed().as_millis() as u64,
                snapshot_saved: c.source.snapshot.is_some(),
                disk: c.info.clone(),
            }
        };
        Ok((loaded, summary))
    }));
    // Over: a new scan may start, even from inside the callback below.
    // (Installed, the queue is already gone; failed, nothing needs it.)
    *lock(&shared.during_scan) = None;
    *lock(&shared.scan) = None;
    match outcome {
        Ok((loaded, summary)) => {
            // Decided before the app hears of the end (a snapshot set later
            // is not this scan's to save).
            let saves = summary.snapshot_saved;
            notify(|| listener.on_finished(summary));
            // Only now: the name index on a thread of its own, and the
            // snapshot on this one.
            crate::search::start_build(shared, &loaded);
            crate::reclaim::prefetch(shared, &loaded);
            crate::dupes::start(shared, &loaded);
            if saves {
                save_after_scan(shared);
            }
            // The day's sample, from the new index (last of the day wins).
            crate::over_time::after_scan(shared);
        }
        Err(e) => notify(|| listener.on_failed(e)),
    }
}

/// The snapshot after a scan, through the one save path (it clears a stale
/// `.rescan` marker too). A failed save only means the next launch scans
/// again.
pub(crate) fn save_after_scan(shared: &Shared) {
    let _ = crate::trash::save_current(shared);
}

/// The scan animation's map: one block per category with bytes and the
/// Unscanned strip (`capacity` minus what was read) on the right.
fn live_layout(category_bytes: &[u64], capacity: u64, w: f32, h: f32) -> Vec<MapBlock> {
    let items: Vec<Item> = category_bytes
        .iter()
        .take(Category::ALL.len())
        .enumerate()
        .filter(|(_, b)| **b > 0)
        .map(|(i, b)| Item {
            key: i as u32,
            value: *b,
        })
        .collect();
    let read: u64 = items.iter().fold(0u64, |s, i| s.saturating_add(i.value));
    let unscanned = capacity.saturating_sub(read);
    let opts = LayoutOptions {
        w,
        h,
        free: (unscanned > 0).then_some(unscanned),
        total: capacity.max(read),
        gutter: GUTTER,
    };
    treemap::layout(&items, &opts)
        .into_iter()
        .map(|b| {
            let (key, view, kind, name, category) = match &b.kind {
                BlockKind::Item(k) => {
                    let c = Category::ALL[*k as usize];
                    let category = c as u8;
                    (
                        CATEGORY_KEY + u64::from(category),
                        0,
                        MapBlockKind::Item,
                        c.label().to_string(),
                        category,
                    )
                }
                BlockKind::More { keys, .. } => (
                    LIVE_MORE_KEY,
                    0,
                    MapBlockKind::More {
                        count: keys.len() as u32,
                    },
                    format!("{} more", keys.len()),
                    keys.first().map_or(0, |k| Category::ALL[*k as usize] as u8),
                ),
                BlockKind::Free => (
                    UNSCANNED_VIEW,
                    UNSCANNED_VIEW,
                    MapBlockKind::Unscanned,
                    "Unscanned".to_string(),
                    0,
                ),
            };
            let more = matches!(kind, MapBlockKind::More { .. });
            MapBlock {
                key,
                view,
                node: None,
                kind,
                x: b.rect.x,
                y: b.rect.y,
                w: b.rect.w,
                h: b.rect.h,
                bytes: b.real_value,
                name,
                context: None,
                category,
                tone: tone(true, 0, category, more),
                age_bucket: 0,
                safety: 0,
                matches: true,
                locked: false,
                opens_files: false,
                has_children: !matches!(kind, MapBlockKind::Unscanned),
                fixed_path: None,
            }
        })
        .collect()
}

#[uniffi::export]
impl Engine {
    /// Start a scan; `Io("a scan is already running")` while one runs.
    pub fn start_scan(
        &self,
        req: ScanRequest,
        listener: Arc<dyn ScanListener>,
    ) -> Result<Arc<ScanTask>, FfiError> {
        guard_ffi(AssertUnwindSafe(|| start_scan(&self.shared, req, listener)))
    }

    /// The scan animation's map for the bytes read so far (17 entries by
    /// category, see `ScanProgressInfo`) on a disk of `capacity`: category
    /// blocks keyed as the Type root's, and the Unscanned strip (key 2).
    pub fn live_layout(
        &self,
        category_bytes: Vec<u64>,
        capacity: u64,
        w: f32,
        h: f32,
    ) -> Result<Vec<MapBlock>, FfiError> {
        guard_ffi(|| Ok(live_layout(&category_bytes, capacity, w, h)))
    }
}
