//! Live updates over the bridge: `apply_changes`, the live state, the save
//! cadence and idle compaction. Run with the `test-hooks` feature:
//! `cargo test -p grain-ffi --features test-hooks --test live`.
//!
//! The perf check is ignored by default; `make perf` runs it optimized:
//! `cargo test --release -p grain-ffi --features test-hooks --test live -- --ignored --nocapture --test-threads 1`

use grain_core::testkit::Fixture;
use grain_ffi::{
    ChildrenRequest, Engine, EngineConfig, FfiError, FilterSpec, FsChangeRecord, LayoutRequest,
    Lens, LiveState, ScanListener, ScanProgressInfo, ScanRequest, ScanSummary, SortBy,
};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// `kFSEventStreamEventFlagMustScanSubDirs`.
const MUST_SCAN_SUB_DIRS: u32 = 0x1;
/// `kFSEventStreamEventFlagRootChanged`.
const ROOT_CHANGED: u32 = 0x20;

/// A fixture tree under the target's temp dir (the system temp dir has a
/// "Temporary files" folder rule).
fn fixture() -> Fixture {
    let mut f = Fixture::new_in(Path::new(env!("CARGO_TARGET_TMPDIR")));
    f.file("Media/clip.mov", 400_000)
        .file("Media/still.png", 120_000)
        .file("Media/more/a.mov", 10_000)
        .file("Media/more/b.mov", 10_000)
        .file("Docs/report.pdf", 90_000)
        .file("Docs/notes/plan.pdf", 30_000)
        .file("Music/song.m4a", 60_000)
        .file("Plain/readme.txt", 10_000);
    f
}

/// An engine in fixture mode over `f`, with its own data dir.
fn engine_for(f: &Fixture, data: &Path) -> Arc<Engine> {
    Engine::new(EngineConfig {
        data_dir: Some(data.to_string_lossy().into_owned()),
        fixture_root: Some(f.root().to_string_lossy().into_owned()),
        ..Default::default()
    })
    .expect("engine")
}

/// Where fixture mode keeps its snapshot.
fn fixture_snapshot(data: &Path) -> PathBuf {
    data.join("snapshots/fixture.bin")
}

/// Save a snapshot of `f`, stamped `id`, where fixture mode looks for one.
fn save_fixture_snapshot(f: &Fixture, data: &Path, id: u64) {
    let result = grain_core::scan::scan(
        &grain_core::scan::ScanOptions::new(f.root()),
        &grain_core::scan::NoProgress,
        &grain_core::scan::CancelToken::new(),
    )
    .unwrap();
    grain_core::index::snapshot::save(&result.index, id, &fixture_snapshot(data)).unwrap();
}

#[derive(Default)]
struct Recorder {
    done: Mutex<Option<Result<ScanSummary, FfiError>>>,
    cv: Condvar,
}

impl Recorder {
    fn wait(&self) -> ScanSummary {
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut done = self.done.lock().unwrap();
        while done.is_none() {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "the scan never ended");
            done = self.cv.wait_timeout(done, left).unwrap().0;
        }
        done.clone().unwrap().expect("scan finished")
    }
}

impl ScanListener for Recorder {
    fn on_progress(&self, _p: ScanProgressInfo) {}
    fn on_finished(&self, s: ScanSummary) {
        *self.done.lock().unwrap() = Some(Ok(s));
        self.cv.notify_all();
    }
    fn on_failed(&self, e: FfiError) {
        *self.done.lock().unwrap() = Some(Err(e));
        self.cv.notify_all();
    }
}

fn scan(engine: &Engine) -> ScanSummary {
    let rec = Arc::new(Recorder::default());
    engine
        .start_scan(ScanRequest::default(), rec.clone())
        .expect("start");
    rec.wait()
}

/// Wait (in real time, bounded) until `done` holds.
fn wait_until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < deadline, "never: {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn wait_for_search(engine: &Engine) {
    wait_until("search is ready", || {
        engine.search("x".into(), 1, None).unwrap().ready
    });
}

/// The view of the folder holding the file `name`.
fn folder_view_of(engine: &Engine, name: &str) -> u64 {
    let hits = engine.search(name.into(), 10, None).unwrap();
    let hit = hits
        .hits
        .iter()
        .find(|h| h.name == name)
        .unwrap_or_else(|| panic!("no hit {name} in {hits:?}"));
    *engine.path_to(hit.node.unwrap()).unwrap().last().unwrap()
}

fn node_named(engine: &Engine, name: &str) -> grain_ffi::NodeRef {
    let hits = engine.search(name.into(), 10, None).unwrap();
    hits.hits
        .iter()
        .find(|h| h.name == name)
        .unwrap_or_else(|| panic!("no hit {name} in {hits:?}"))
        .node
        .unwrap()
}

fn names_in(engine: &Engine, view: u64) -> Vec<String> {
    engine
        .children(ChildrenRequest {
            view,
            sort: SortBy::Name,
            descending: false,
            filter: FilterSpec::default(),
            offset: 0,
            limit: 1_000,
        })
        .expect("children")
        .rows
        .into_iter()
        .map(|r| r.name)
        .collect()
}

fn change(path: &Path, flags: u32, id: u64) -> FsChangeRecord {
    FsChangeRecord {
        path: path.to_string_lossy().into_owned(),
        flags,
        id,
    }
}

fn write_file(path: &Path, bytes: usize) {
    std::fs::write(path, vec![7u8; bytes]).unwrap();
}

/// `[saves, search builds]` started by live updates.
fn live_counts(engine: &Engine) -> (u64, u64) {
    let c = engine.debug_live_counts().unwrap();
    (c[0], c[1])
}

#[test]
fn a_created_file_shows_in_children_after_apply() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    scan(&engine);
    wait_for_search(&engine);
    let docs_view = folder_view_of(&engine, "report.pdf");
    assert!(!names_in(&engine, docs_view).contains(&"new.pdf".to_string()));
    let docs = f.root().join("Docs");
    write_file(&docs.join("new.pdf"), 50_000);
    let summary = engine
        .apply_changes(vec![change(&docs, 0, 42)], 42)
        .unwrap();
    assert!(summary.grew >= 50_000, "{summary:?}");
    assert_eq!(summary.applied_event_id, 42);
    assert!(matches!(summary.state, LiveState::Watching), "{summary:?}");
    assert!(names_in(&engine, docs_view).contains(&"new.pdf".to_string()));
}

#[test]
fn node_refs_stay_valid_across_apply() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    let g = scan(&engine).generation;
    wait_for_search(&engine);
    let readme = node_named(&engine, "readme.txt");
    let report = node_named(&engine, "report.pdf");
    let docs = f.root().join("Docs");
    write_file(&docs.join("new.pdf"), 1_000);
    std::fs::remove_file(f.root().join("Media/clip.mov")).unwrap();
    engine
        .apply_changes(
            vec![change(&docs, 0, 5), change(&f.root().join("Media"), 0, 6)],
            6,
        )
        .unwrap();
    assert_eq!(engine.debug_generation().unwrap(), g);
    // An untouched sibling and an untouched file in a synced folder.
    assert_eq!(engine.inspect_node(readme).unwrap().title, "readme.txt");
    assert_eq!(engine.inspect_node(report).unwrap().title, "report.pdf");
    assert!(engine.debug_resolve(readme).is_ok());
}

#[test]
fn applied_event_id_is_saved_with_the_snapshot_and_returned_by_live_start_id() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    save_fixture_snapshot(&f, data.path(), 7);
    let engine = engine_for(&f, data.path());
    assert_eq!(engine.live_start_id(), 0, "nothing loaded");
    engine.load_snapshot().unwrap().expect("a snapshot");
    assert_eq!(engine.live_start_id(), 7);
    engine.debug_save_here().unwrap();
    let docs = f.root().join("Docs");
    write_file(&docs.join("new.pdf"), 1_000);
    let s = engine
        .apply_changes(vec![change(&docs, 0, 90)], 99)
        .unwrap();
    assert_eq!(s.applied_event_id, 99);
    assert_eq!(engine.live_start_id(), 99);
    engine.save_now().unwrap();
    let (index, id) = grain_core::index::snapshot::load(&fixture_snapshot(data.path())).unwrap();
    assert_eq!(id, 99);
    assert!(index.find(&docs.join("new.pdf")).is_some());
    // An older id never moves it back.
    let s = engine
        .apply_changes(vec![change(&docs, 0, 50)], 50)
        .unwrap();
    assert_eq!(s.applied_event_id, 99);
}

#[test]
fn save_cadence_is_at_most_every_10_minutes() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    engine.debug_manual_clock().unwrap();
    scan(&engine);
    engine.debug_save_here().unwrap();
    let docs = f.root().join("Docs");
    let mut id = 1;
    let mut apply = |name: &str| {
        write_file(&docs.join(name), 1_000);
        id += 1;
        engine
            .apply_changes(vec![change(&docs, 0, id)], id)
            .unwrap();
    };
    apply("a.pdf");
    // Changes every minute for nine minutes: no save yet, and none pushed
    // back past the first change's ten minutes.
    for i in 0..9 {
        engine.debug_advance_clock(60_000).unwrap();
        apply(&format!("b{i}.pdf"));
    }
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(live_counts(&engine).0, 0, "saved before 10 minutes");
    engine.debug_advance_clock(60_000).unwrap();
    wait_until("the first save", || live_counts(&engine).0 == 1);
    // Quiet: no more saves.
    engine.debug_advance_clock(30 * 60_000).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(live_counts(&engine).0, 1, "saved with nothing changed");
    // Another change: ten minutes after it, not sooner.
    apply("c.pdf");
    engine.debug_advance_clock(9 * 60_000).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(live_counts(&engine).0, 1);
    engine.debug_advance_clock(60_000).unwrap();
    wait_until("the second save", || live_counts(&engine).0 == 2);
    let (_, saved) = grain_core::index::snapshot::load(&fixture_snapshot(data.path())).unwrap();
    assert_eq!(saved, id);
}

#[test]
fn a_burst_gives_one_stamp_per_window() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    engine.debug_manual_clock().unwrap();
    scan(&engine);
    wait_for_search(&engine);
    engine.debug_save_here().unwrap();
    let docs = f.root().join("Docs");
    let mut last = None;
    for i in 0..20u64 {
        write_file(&docs.join(format!("burst{i}.pdf")), 1_000);
        let s = engine
            .apply_changes(vec![change(&docs, 0, 100 + i)], 100 + i)
            .unwrap();
        if let Some(prev) = last {
            assert_eq!(s.content_version, prev + 1, "one stamp per apply");
        }
        last = Some(s.content_version);
        engine.debug_advance_clock(1_000).unwrap();
    }
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(
        live_counts(&engine),
        (0, 0),
        "nothing before the windows end"
    );
    engine.debug_advance_clock(10 * 60_000).unwrap();
    wait_until("one save", || live_counts(&engine).0 == 1);
    std::thread::sleep(Duration::from_millis(100));
    // The name index waits for a search, even with the window open.
    assert_eq!(live_counts(&engine), (1, 0));
    // A search starts one rebuild, which has the new files.
    wait_until("search finds the burst", || {
        engine
            .search("burst19".into(), 5, None)
            .unwrap()
            .hits
            .iter()
            .any(|h| h.name == "burst19.pdf")
    });
    assert_eq!(live_counts(&engine), (1, 1));
}

#[test]
fn dupes_restart_waits_120_s_of_quiet() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    engine.debug_manual_clock().unwrap();
    scan(&engine);
    let started = || engine.debug_dupes_runs().unwrap()[0];
    // The scan's own check starts after `on_finished`.
    wait_until("the scan's check starts", || started() == 1);
    assert!(engine.debug_wait_dupes().unwrap());
    let before = started();
    let docs = f.root().join("Docs");
    for i in 0..3u64 {
        write_file(&docs.join(format!("d{i}.pdf")), 1_000);
        engine
            .apply_changes(vec![change(&docs, 0, i + 1)], i + 1)
            .unwrap();
        // 100 s between changes: never 120 s of quiet.
        engine.debug_advance_clock(100_000).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(started(), before, "restarted after a change {i}");
    }
    engine.debug_advance_clock(20_000).unwrap();
    wait_until("the check restarts", || started() == before + 1);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(started(), before + 1, "restarted once");
}

#[test]
fn needs_rescan_on_root_changed() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    scan(&engine);
    wait_for_search(&engine);
    let docs = f.root().join("Docs");
    let docs_view = folder_view_of(&engine, "report.pdf");
    write_file(&docs.join("new.pdf"), 1_000);
    let before = engine.apply_changes(Vec::new(), 1).unwrap();
    assert!(matches!(before.state, LiveState::Watching));
    // The batch is skipped whole, the folder change with it.
    let s = engine
        .apply_changes(
            vec![change(&docs, 0, 2), change(f.root(), ROOT_CHANGED, 3)],
            3,
        )
        .unwrap();
    assert!(matches!(s.state, LiveState::NeedsRescan { .. }), "{s:?}");
    assert_eq!(s.content_version, before.content_version);
    assert!(matches!(engine.live_state(), LiveState::NeedsRescan { .. }));
    assert!(!names_in(&engine, docs_view).contains(&"new.pdf".to_string()));
    // The app's own states don't hide it.
    engine.set_live_state(LiveState::Watching);
    assert!(matches!(engine.live_state(), LiveState::NeedsRescan { .. }));
    // A scan clears it.
    scan(&engine);
    assert!(matches!(engine.live_state(), LiveState::Watching));
    // A whole-root rescan request is one too.
    let s = engine
        .apply_changes(vec![change(f.root(), MUST_SCAN_SUB_DIRS, 4)], 4)
        .unwrap();
    assert!(matches!(s.state, LiveState::NeedsRescan { .. }), "{s:?}");
    // The app reports its own states.
    scan(&engine);
    engine.set_live_state(LiveState::Paused);
    assert!(matches!(engine.live_state(), LiveState::Paused));
    engine.set_live_state(LiveState::CatchingUp);
    assert!(matches!(engine.live_state(), LiveState::CatchingUp));
}

#[test]
fn compact_if_idle_bumps_generation_and_drops_removed() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    let g = scan(&engine).generation;
    wait_for_search(&engine);
    assert!(!engine.compact_if_idle().unwrap(), "nothing removed");
    assert_eq!(engine.debug_generation().unwrap(), g);
    let readme = node_named(&engine, "readme.txt");
    let (len, removed) = {
        let a = engine.debug_arena().unwrap();
        (a[0], a[1])
    };
    assert_eq!(removed, 0);
    std::fs::remove_dir_all(f.root().join("Media")).unwrap();
    engine
        .apply_changes(vec![change(f.root(), 0, 9)], 9)
        .unwrap();
    let a = engine.debug_arena().unwrap();
    assert_eq!(a[0], len);
    assert!(a[1] >= 5, "{a:?}");
    assert!(engine.compact_if_idle().unwrap());
    assert_eq!(engine.debug_generation().unwrap(), g + 1);
    let a = engine.debug_arena().unwrap();
    assert_eq!(a, vec![len - removed - 6, 0], "Media and its five below");
    // Old refs are stale by design; the new generation reads as before.
    assert!(matches!(
        engine.debug_resolve(readme),
        Err(FfiError::Changed { .. })
    ));
    assert_eq!(engine.live_start_id(), 9);
    wait_for_search(&engine);
    let fresh = node_named(&engine, "readme.txt");
    assert_eq!(fresh.generation, g + 1);
    assert!(engine
        .search("clip".into(), 5, None)
        .unwrap()
        .hits
        .is_empty());
    assert!(!engine.compact_if_idle().unwrap(), "nothing removed again");
}

#[test]
fn events_during_a_scan_apply_to_the_new_index() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    scan(&engine);
    engine.debug_hold_scan(true).unwrap();
    let rec = Arc::new(Recorder::default());
    engine
        .start_scan(ScanRequest::default(), rec.clone())
        .unwrap();
    // The walk is over (a fixture this small reports once, at its end) and
    // waits: the new file is one it never saw.
    std::thread::sleep(Duration::from_millis(200));
    let docs = f.root().join("Docs");
    write_file(&docs.join("during.pdf"), 1_000);
    engine
        .apply_changes(vec![change(&docs, 0, 11)], 11)
        .unwrap();
    engine.debug_hold_scan(false).unwrap();
    let g = rec.wait().generation;
    assert_eq!(engine.debug_generation().unwrap(), g);
    wait_for_search(&engine);
    let hit = node_named(&engine, "during.pdf");
    assert_eq!(hit.generation, g);
    assert_eq!(engine.live_start_id(), 11);
}

#[test]
#[ignore = "perf: run optimized with `make perf`"]
fn apply_1000_folders_under_200_ms() {
    let mut f = Fixture::new_in(Path::new(env!("CARGO_TARGET_TMPDIR")));
    for i in 0..1_000 {
        f.file(&format!("tree/d{:02}/f{i:04}/old.bin", i % 50), 4_096);
    }
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    scan(&engine);
    let mut events = Vec::new();
    for i in 0..1_000u64 {
        let dir = f.root().join(format!("tree/d{:02}/f{i:04}", i % 50));
        write_file(&dir.join("new.bin"), 4_096);
        events.push(change(&dir, 0, i + 1));
    }
    let started = Instant::now();
    let s = engine.apply_changes(events, 1_000).unwrap();
    let ms = started.elapsed().as_secs_f64() * 1_000.0;
    println!("apply_changes over 1,000 folders: {ms:.1} ms");
    assert!(s.grew >= 1_000 * 4_096, "{s:?}");
    assert!(ms < 200.0, "{ms:.1} ms");
}

#[test]
fn a_no_op_apply_keeps_the_version() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    engine.debug_manual_clock().unwrap();
    scan(&engine);
    let started = || engine.debug_dupes_runs().unwrap()[0];
    wait_until("the scan's check starts", || started() == 1);
    assert!(engine.debug_wait_dupes().unwrap());
    engine.debug_save_here().unwrap();
    let before = engine.apply_changes(Vec::new(), 1).unwrap().content_version;
    let docs = f.root().join("Docs");
    // A folder that lists exactly as the index has it, over and over.
    for i in 0..5u64 {
        let s = engine
            .apply_changes(vec![change(&docs, 0, 10 + i)], 10 + i)
            .unwrap();
        assert_eq!(s.content_version, before, "a no-op bumped the version");
        assert_eq!(s.grew, 0);
        assert_eq!(s.applied_event_id, 10 + i, "the id still moves");
    }
    // No save, no search build, no duplicate restart: nothing was due.
    engine.debug_advance_clock(15 * 60_000).unwrap();
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(live_counts(&engine), (0, 0));
    assert_eq!(started(), 1);
}

#[test]
fn compaction_aborts_when_content_changed_meanwhile() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    let g = scan(&engine).generation;
    std::fs::remove_dir_all(f.root().join("Media")).unwrap();
    engine
        .apply_changes(vec![change(f.root(), 0, 9)], 9)
        .unwrap();
    // The compaction builds, then waits before it installs.
    engine.debug_hold_compaction(true).unwrap();
    let worker = Arc::clone(&engine);
    let compaction = std::thread::spawn(move || worker.compact_if_idle());
    wait_until("the compaction waits", || {
        engine.debug_compaction_parked().unwrap()
    });
    // A refresh lands meanwhile (not an apply: those wait for it).
    let docs = f.root().join("Docs");
    write_file(&docs.join("meanwhile.pdf"), 1_000);
    engine
        .refresh_folder(docs.to_string_lossy().into_owned())
        .unwrap();
    engine.debug_hold_compaction(false).unwrap();
    assert!(
        !compaction.join().unwrap().unwrap(),
        "installed a stale copy"
    );
    assert_eq!(engine.debug_generation().unwrap(), g);
    // Asked again, it compacts, and the refresh is in the new generation.
    assert!(engine.compact_if_idle().unwrap());
    assert_eq!(engine.debug_generation().unwrap(), g + 1);
    wait_for_search(&engine);
    assert_eq!(node_named(&engine, "meanwhile.pdf").generation, g + 1);
}

/// `kFSEventStreamEventFlagHistoryDone`.
const HISTORY_DONE: u32 = 0x10;

/// The `.rescan` marker next to the fixture snapshot.
fn marker_of(data: &Path) -> PathBuf {
    let mut p = fixture_snapshot(data).into_os_string();
    p.push(".rescan");
    PathBuf::from(p)
}

#[test]
fn a_marker_that_cant_be_written_keeps_the_snapshot_from_advancing() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    save_fixture_snapshot(&f, data.path(), 7);
    let before = std::fs::read(fixture_snapshot(data.path())).unwrap();
    let engine = engine_for(&f, data.path());
    engine.load_snapshot().unwrap().expect("a snapshot");
    engine.debug_save_here().unwrap();
    let s = engine
        .apply_changes(vec![change(f.root(), MUST_SCAN_SUB_DIRS, 10)], 10)
        .unwrap();
    assert!(matches!(s.state, LiveState::NeedsRescan { .. }), "{s:?}");
    // A directory where the marker goes: it can't be written.
    std::fs::create_dir(marker_of(data.path())).unwrap();
    assert!(engine.save_now().is_err());
    assert_eq!(
        std::fs::read(fixture_snapshot(data.path())).unwrap(),
        before,
        "the snapshot advanced without its marker"
    );
    // With the marker writable, it is there (0600) when the snapshot is.
    std::fs::remove_dir(marker_of(data.path())).unwrap();
    engine.save_now().unwrap();
    let marker = marker_of(data.path());
    assert!(marker.exists());
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&marker).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn a_save_of_unchanged_content_is_skipped() {
    // Quitting rewrote the whole snapshot even when nothing had changed.
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    save_fixture_snapshot(&f, data.path(), 7);
    let engine = engine_for(&f, data.path());
    engine.load_snapshot().unwrap().expect("a snapshot");
    engine.debug_save_here().unwrap();
    let saves = |e: &Engine| e.debug_live_counts().unwrap()[0];
    engine.save_now().unwrap();
    let after_first = saves(&engine);
    engine.save_now().unwrap();
    assert_eq!(
        saves(&engine),
        after_first,
        "nothing changed, nothing written"
    );
    let docs = f.root().join("Docs");
    write_file(&docs.join("new.pdf"), 1_000);
    engine
        .apply_changes(vec![change(&docs, 0, 90)], 90)
        .unwrap();
    engine.save_now().unwrap();
    assert_eq!(saves(&engine), after_first + 1, "a change is saved");
}

#[test]
fn needs_rescan_survives_a_save_and_relaunch() {
    // Final review 2: later batches move the saved id past the skipped one.
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    save_fixture_snapshot(&f, data.path(), 7);
    let engine = engine_for(&f, data.path());
    engine.load_snapshot().unwrap().expect("a snapshot");
    engine.debug_save_here().unwrap();
    let docs = f.root().join("Docs");
    let s = engine
        .apply_changes(vec![change(f.root(), MUST_SCAN_SUB_DIRS, 10)], 10)
        .unwrap();
    assert!(matches!(s.state, LiveState::NeedsRescan { .. }), "{s:?}");
    write_file(&docs.join("later.pdf"), 1_000);
    let s = engine
        .apply_changes(vec![change(&docs, 0, 20)], 20)
        .unwrap();
    assert_eq!(s.applied_event_id, 20);
    engine.save_now().unwrap();
    drop(engine);

    let relaunched = engine_for(&f, data.path());
    relaunched.load_snapshot().unwrap().expect("a snapshot");
    assert!(
        matches!(relaunched.live_state(), LiveState::NeedsRescan { .. }),
        "{:?}",
        relaunched.live_state()
    );
    // A scan and a save clear it for the next launch too.
    let marker = marker_of(data.path());
    assert!(marker.exists());
    scan(&relaunched);
    relaunched.debug_save_here().unwrap();
    // The save a scan makes itself removes the marker (no save_now).
    relaunched.debug_save_after_scan().unwrap();
    assert!(!marker.exists(), "a stale marker outlived the scan's save");
    drop(relaunched);
    let again = engine_for(&f, data.path());
    again.load_snapshot().unwrap().expect("a snapshot");
    assert!(
        matches!(again.live_state(), LiveState::Watching),
        "{:?}",
        again.live_state()
    );
}

#[test]
fn history_done_in_a_rescan_batch_still_ends_the_catch_up() {
    // Final review 3: after the rescan the state is Watching.
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    save_fixture_snapshot(&f, data.path(), 7);
    let engine = engine_for(&f, data.path());
    engine.load_snapshot().unwrap().expect("a snapshot");
    engine.set_live_state(LiveState::CatchingUp);
    let s = engine
        .apply_changes(
            vec![
                change(f.root(), ROOT_CHANGED, 8),
                change(Path::new(""), HISTORY_DONE, 9),
            ],
            9,
        )
        .unwrap();
    assert!(matches!(s.state, LiveState::NeedsRescan { .. }), "{s:?}");
    scan(&engine);
    assert!(
        matches!(engine.live_state(), LiveState::Watching),
        "{:?}",
        engine.live_state()
    );
}

/// This process's CPU time so far (user + system), in ms: every thread,
/// the background name-index builds and lens warms included.
fn cpu_ms() -> f64 {
    use nix::sys::resource::{getrusage, UsageWho};
    let u = getrusage(UsageWho::RUSAGE_SELF).unwrap();
    let ms = |t: nix::sys::time::TimeVal| t.tv_sec() as f64 * 1e3 + t.tv_usec() as f64 / 1e3;
    ms(u.user_time()) + ms(u.system_time())
}

/// Spec §5.1 "idle CPU not measurable" (on-screen finding F5): small live
/// batches every 1.5 s on a 2.66M-node index with no window open cost
/// little: no name-index rebuild, no lens warm. Prints the process CPU
/// for `BATCHES` batches (a minute of them) and the 10 minutes after.
#[test]
#[ignore = "perf: run optimized with `make perf`"]
fn idle_batches_cost_little_cpu() {
    const BATCHES: u64 = 40;
    // Not the system temp dir: its "Temporary files" rule.
    // Nor inside the data dir: Grain's own folder, whose changes it skips.
    let data = tempfile::tempdir().unwrap();
    let tree = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = tree.path().join("fixture");
    std::fs::create_dir_all(root.join("live")).unwrap();
    let index = grain_core::testkit::generated_index_at(&root, 2_660_000);
    grain_core::index::snapshot::save(&index, 1, &fixture_snapshot(data.path())).unwrap();
    drop(index);
    let engine = Engine::new(EngineConfig {
        data_dir: Some(data.path().to_string_lossy().into_owned()),
        fixture_root: Some(root.to_string_lossy().into_owned()),
        ..Default::default()
    })
    .unwrap();
    engine.debug_manual_clock().unwrap();
    engine.load_snapshot().unwrap().expect("a snapshot");
    wait_for_search(&engine);
    // The window closed: Grain sits in the menu bar.
    engine.set_viewing(false);
    // The load's own duplicate check, done before the clock starts.
    let _ = engine.debug_wait_dupes();
    std::thread::sleep(Duration::from_millis(500));
    let live = root.join("live");
    let cpu0 = cpu_ms();
    let started = Instant::now();
    let mut apply_ms = 0.0;
    for i in 0..BATCHES {
        write_file(&live.join(format!("f{i}.log")), 4_096);
        let t = Instant::now();
        let s = engine
            .apply_changes(vec![change(&live, 0, 10 + i)], 10 + i)
            .unwrap();
        apply_ms += t.elapsed().as_secs_f64() * 1e3;
        assert!(s.grew > 0, "{s:?}");
        engine.debug_advance_clock(1_500).unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_secs(2));
    let batches_cpu = cpu_ms() - cpu0;
    // Ten more minutes with nothing applied: whatever the batches left
    // scheduled runs now (the duplicate restart too, before and after).
    engine.debug_advance_clock(10 * 60_000).unwrap();
    std::thread::sleep(Duration::from_secs(5));
    let cpu = cpu_ms() - cpu0;
    let c = engine.debug_live_counts().unwrap();
    let (builds, warms) = (c[1], c[2]);
    println!(
        "perf idle live: {BATCHES} batches on 2.66M nodes: apply calls {apply_ms:.0} ms \
         ({:.1} ms each), process CPU {batches_cpu:.0} ms for the batches, {cpu:.0} ms with the \
         10 minutes after ({:.1} s wall), {builds} name-index builds, {warms} lens warms",
        apply_ms / BATCHES as f64,
        started.elapsed().as_secs_f64()
    );
    assert_eq!((builds, warms), (0, 0), "idle batches rebuilt or warmed");
    // Budget: under 5 % of the minute the batches stand for (before the
    // fix: about 17 s of CPU for it).
    assert!(
        batches_cpu < 3_000.0,
        "idle CPU {batches_cpu:.0} ms for a minute of batches"
    );
}

/// What the map screen reads after the app shows a live change: the Type
/// root's layout and the inspector's level detail, then (`prefetch`) the
/// details of the largest blocks.
fn screen_reads(engine: &Engine, prefetch: usize) {
    let view = engine.root_view(Lens::Type).unwrap();
    let blocks = engine
        .layout(LayoutRequest {
            view,
            w: 1040.0,
            h: 680.0,
            show_free: true,
            filter: FilterSpec::default(),
        })
        .unwrap();
    engine.inspect(view).unwrap();
    let mut levels: Vec<_> = blocks.iter().filter(|b| b.view != 0).collect();
    levels.sort_by_key(|b| std::cmp::Reverse(b.bytes));
    for b in levels.into_iter().take(prefetch) {
        let _ = engine.inspect(b.view);
    }
}

/// The window-open follow-up to F5: on this Mac the window open with
/// nobody looking (or the map in front, nobody searching) cost about 60 %
/// of a core, because every 1.5 s batch warmed every lens, rebuilt the name
/// index at most every 30 s, and the app re-read the map and 13 inspector
/// details. Now a batch warms nothing, the name index waits for a search,
/// and the app shows live changes at most every 5 s (the level's detail
/// only). A minute of batches on 2.66M nodes, viewing, with the map's reads
/// every 4th batch; `GRAIN_PERF_OLD_APP=1` reads as the app did before
/// (every batch, 12 prefetched details), for the before number.
#[test]
#[ignore = "perf: run optimized with `make perf`"]
fn viewing_batches_cost_little_cpu() {
    const BATCHES: u64 = 40;
    let old_app = std::env::var_os("GRAIN_PERF_OLD_APP").is_some();
    let (read_every, prefetch) = if old_app { (1, 12) } else { (4, 0) };
    let data = tempfile::tempdir().unwrap();
    let tree = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = tree.path().join("fixture");
    std::fs::create_dir_all(root.join("live")).unwrap();
    let index = grain_core::testkit::generated_index_at(&root, 2_660_000);
    grain_core::index::snapshot::save(&index, 1, &fixture_snapshot(data.path())).unwrap();
    drop(index);
    let engine = Engine::new(EngineConfig {
        data_dir: Some(data.path().to_string_lossy().into_owned()),
        fixture_root: Some(root.to_string_lossy().into_owned()),
        ..Default::default()
    })
    .unwrap();
    engine.debug_manual_clock().unwrap();
    engine.load_snapshot().unwrap().expect("a snapshot");
    wait_for_search(&engine);
    // The window is open and seen (the default).
    let _ = engine.debug_wait_dupes();
    screen_reads(&engine, prefetch);
    std::thread::sleep(Duration::from_millis(500));
    let live = root.join("live");
    let cpu0 = cpu_ms();
    let started = Instant::now();
    let mut apply_ms = 0.0;
    let mut read_ms = 0.0;
    for i in 0..BATCHES {
        write_file(&live.join(format!("f{i}.log")), 4_096);
        let t = Instant::now();
        let s = engine
            .apply_changes(vec![change(&live, 0, 10 + i)], 10 + i)
            .unwrap();
        apply_ms += t.elapsed().as_secs_f64() * 1e3;
        assert!(s.grew > 0, "{s:?}");
        if i % read_every == 0 {
            let t = Instant::now();
            screen_reads(&engine, prefetch);
            read_ms += t.elapsed().as_secs_f64() * 1e3;
        }
        engine.debug_advance_clock(1_500).unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    // Whatever the batches scheduled (a name-index rebuild 30 s on, before)
    // runs within the minute they stand for.
    engine.debug_advance_clock(60_000).unwrap();
    std::thread::sleep(Duration::from_secs(3));
    let cpu = cpu_ms() - cpu0;
    let c = engine.debug_live_counts().unwrap();
    let (builds, warms) = (c[1], c[2]);
    println!(
        "perf viewing live ({}): {BATCHES} batches on 2.66M nodes (a minute of them): apply \
         calls {apply_ms:.0} ms ({:.1} ms each), screen reads {read_ms:.0} ms, process CPU \
         {cpu:.0} ms per minute ({:.1} % of a core; {:.1} s wall), {builds} name-index builds, \
         {warms} lens warms",
        if old_app {
            "app reads as before"
        } else {
            "app reads every 6 s"
        },
        apply_ms / BATCHES as f64,
        cpu / 600.0,
        started.elapsed().as_secs_f64()
    );
    assert_eq!((builds, warms), (0, 0), "batches rebuilt or warmed");
    if !old_app {
        // Budget: under 10 % of a core for the minute.
        assert!(
            cpu < 6_000.0,
            "viewing CPU {cpu:.0} ms for a minute of batches"
        );
    }
}

#[test]
fn idle_applies_skip_search_and_warm_until_a_window_opens() {
    // On-screen finding F5: with no window open, live changes neither
    // rebuild the name index nor warm the lens cache.
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    engine.debug_manual_clock().unwrap();
    scan(&engine);
    wait_for_search(&engine);
    let counts = || engine.debug_live_counts().unwrap();
    engine.set_viewing(false);
    let docs = f.root().join("Docs");
    for i in 0..10u64 {
        write_file(&docs.join(format!("idle{i}.pdf")), 1_000);
        let s = engine
            .apply_changes(vec![change(&docs, 0, 10 + i)], 10 + i)
            .unwrap();
        assert!(s.grew > 0);
        engine.debug_advance_clock(1_500).unwrap();
    }
    engine.debug_advance_clock(30 * 60_000).unwrap();
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(counts()[1..], [0, 0], "searched or warmed with no window");
    // A search asks: the stale name index is built then.
    wait_until("search finds the idle file", || {
        engine
            .search("idle9".into(), 5, None)
            .unwrap()
            .hits
            .iter()
            .any(|h| h.name == "idle9.pdf")
    });
    assert_eq!(counts()[1], 1, "the search's build");
    // Another change, then someone sees the window: the cache is warmed at
    // once; the name index (there, only behind) waits for a search.
    write_file(&docs.join("later.pdf"), 1_000);
    engine
        .apply_changes(vec![change(&docs, 0, 30)], 30)
        .unwrap();
    assert_eq!(counts()[2], 0);
    engine.set_viewing(true);
    assert_eq!(counts()[2], 1, "the window's warm");
    engine.debug_advance_clock(60_000).unwrap();
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(counts()[1], 1, "rebuilt with nobody searching");
    // While it is seen, changes neither warm nor rebuild either: the map's
    // own reads build what it shows.
    write_file(&docs.join("open.pdf"), 1_000);
    engine
        .apply_changes(vec![change(&docs, 0, 31)], 31)
        .unwrap();
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(counts()[1..], [1, 1]);
    // The search field opens: the rebuild starts then.
    engine.prepare_search();
    assert_eq!(counts()[1], 2);
    wait_until("search finds the seen file", || {
        engine
            .search("open".into(), 5, None)
            .unwrap()
            .hits
            .iter()
            .any(|h| h.name == "open.pdf")
    });
}

/// The window-open follow-up to F5: with someone looking, live batches
/// still don't rebuild the name index. A search after them starts one
/// rebuild (the old index answers meanwhile) and finds the new file;
/// searches typed within 10 s of it wait for one more rebuild then.
#[test]
fn a_search_after_stale_batches_finds_a_new_file() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    engine.debug_manual_clock().unwrap();
    scan(&engine);
    wait_for_search(&engine);
    let counts = || engine.debug_live_counts().unwrap();
    let docs = f.root().join("Docs");
    let finds = |name: &str| {
        engine
            .search(name.split('.').next().unwrap().into(), 5, None)
            .unwrap()
            .hits
            .iter()
            .any(|h| h.name == name)
    };
    for i in 0..10u64 {
        write_file(&docs.join(format!("seen{i}.pdf")), 1_000);
        engine
            .apply_changes(vec![change(&docs, 0, 10 + i)], 10 + i)
            .unwrap();
        engine.debug_advance_clock(1_500).unwrap();
    }
    engine.debug_advance_clock(5 * 60_000).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(counts()[1..], [0, 0], "rebuilt or warmed per batch");
    wait_until("a search finds the new file", || finds("seen9.pdf"));
    assert_eq!(counts()[1], 1);
    // Typing on: another change, searched within 10 s of that build. The
    // index in place still answers (seen9 is there); the new file waits.
    write_file(&docs.join("typed.pdf"), 1_000);
    engine
        .apply_changes(vec![change(&docs, 0, 30)], 30)
        .unwrap();
    assert!(finds("seen9.pdf"));
    assert!(!finds("typed.pdf"));
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(counts()[1], 1, "rebuilt within 10 s of the last");
    // 10 s on, the waiting rebuild runs and the search finds it.
    engine.debug_advance_clock(10_000).unwrap();
    wait_until("the delayed rebuild", || counts()[1] == 2);
    wait_until("a search finds the typed file", || finds("typed.pdf"));
    assert_eq!(counts()[1], 2);
}
