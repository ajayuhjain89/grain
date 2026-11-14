//! Rust-side tests of the exported engine API. Run with the `test-hooks`
//! feature: `cargo test -p grain-ffi --features test-hooks`.

use grain_core::testkit::Fixture;
use grain_ffi::{Engine, EngineConfig, FfiError, NodeRef};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A fixture tree under the target's temp dir: the system temp dir is under
/// `/private/var/folders`, which has a "Temporary files" folder rule.
fn fixture() -> Fixture {
    let mut f = Fixture::new_in(Path::new(env!("CARGO_TARGET_TMPDIR")));
    f.file("Media/clip.mov", 400_000)
        .file("Media/still.png", 120_000)
        .file("Docs/report.pdf", 90_000)
        .file("Docs/notes/plan.pdf", 30_000)
        .file("Music/song.m4a", 60_000)
        .file("Archives/old.zip", 50_000)
        .file("Code/app/Cargo.toml", 1_000)
        .file("Code/app/src/main.rs", 4_000)
        .file("Code/app/target/debug/app", 200_000)
        .file("Library.photoslibrary/originals/a.heic", 80_000)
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

/// Save a real snapshot of `f` where fixture mode looks for one.
fn save_fixture_snapshot(f: &Fixture, data: &Path) {
    let result = grain_core::scan::scan(
        &grain_core::scan::ScanOptions::new(f.root()),
        &grain_core::scan::NoProgress,
        &grain_core::scan::CancelToken::new(),
    )
    .unwrap();
    grain_core::index::snapshot::save(&result.index, 7, &fixture_snapshot(data)).unwrap();
}

#[test]
fn load_snapshot_is_none_without_a_snapshot() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    assert!(engine.load_snapshot().unwrap().is_none());
    // Nothing is loaded, so there is nothing to describe yet.
    assert!(engine.debug_generation().unwrap() == 0);
}

#[test]
fn a_saved_snapshot_loads_with_a_new_generation() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    save_fixture_snapshot(&f, data.path());
    let engine = engine_for(&f, data.path());
    let info = engine.load_snapshot().unwrap().expect("a snapshot");
    assert_eq!(info.generation, 1);
    assert!(info.nodes > 10);
    let disk = info.disk;
    // Fixture mode: a synthetic container twice the scan, half free.
    let scanned = disk.capacity / 2;
    assert!(scanned > 1_000_000, "scanned {scanned}");
    assert_eq!(disk.free, scanned);
    assert_eq!(disk.used, disk.capacity - disk.free);
    assert_eq!(disk.category_bytes.len(), 17);
    assert_eq!(disk.category_bytes.iter().sum::<u64>(), disk.used);
    assert_eq!(disk.files, 11);
    assert_eq!(engine.disk().unwrap(), disk);
    // A second load replaces the first.
    assert_eq!(engine.load_snapshot().unwrap().unwrap().generation, 2);
}

#[test]
fn version_1_snapshot_is_none_and_rescans() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let path = fixture_snapshot(data.path());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut old = b"GRNS".to_vec();
    old.extend_from_slice(&1u16.to_le_bytes());
    old.extend_from_slice(b"an old body");
    std::fs::write(&path, &old).unwrap();
    let engine = engine_for(&f, data.path());
    assert!(engine.load_snapshot().unwrap().is_none());
    // A valid file of another version is kept: the next save replaces it.
    assert_eq!(std::fs::read(&path).unwrap(), old);
}

#[test]
fn corrupt_snapshot_is_deleted() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    save_fixture_snapshot(&f, data.path());
    let path = fixture_snapshot(data.path());
    let mut bytes = std::fs::read(&path).unwrap();
    let mid = bytes.len() / 2;
    bytes.truncate(mid);
    std::fs::write(&path, &bytes).unwrap();
    let engine = engine_for(&f, data.path());
    assert!(engine.load_snapshot().unwrap().is_none());
    assert!(!path.exists(), "the corrupt snapshot is deleted (spec §4)");
}

#[test]
fn stale_generation_ref_is_refused() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    save_fixture_snapshot(&f, data.path());
    let engine = engine_for(&f, data.path());
    let g = engine.load_snapshot().unwrap().unwrap().generation;
    assert_eq!(
        engine
            .debug_resolve(NodeRef {
                generation: g,
                id: 1
            })
            .unwrap(),
        1
    );
    for generation in [g + 1, g - 1, 0] {
        let err = engine
            .debug_resolve(NodeRef { generation, id: 1 })
            .unwrap_err();
        assert!(
            matches!(err, FfiError::Changed { ref path } if path.is_empty()),
            "{err:?}"
        );
    }
}

#[test]
fn out_of_range_ref_is_refused_not_panicking() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    save_fixture_snapshot(&f, data.path());
    let engine = engine_for(&f, data.path());
    let g = engine.load_snapshot().unwrap().unwrap().generation;
    for id in [u32::MAX, u32::MAX - 1, 1_000_000] {
        let err = engine
            .debug_resolve(NodeRef { generation: g, id })
            .unwrap_err();
        assert!(matches!(err, FfiError::NotFound { .. }), "{err:?}");
    }
    // With nothing loaded, every ref is stale.
    let empty = engine_for(&f, tempfile::tempdir().unwrap().path());
    let err = empty
        .debug_resolve(NodeRef {
            generation: 1,
            id: 1,
        })
        .unwrap_err();
    assert!(matches!(err, FfiError::Changed { .. }), "{err:?}");
}

#[test]
fn panics_become_internal_errors() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    match engine.debug_panic() {
        Err(FfiError::Io { path, message }) => {
            assert_eq!(path, "");
            assert!(message.starts_with("internal error"), "{message}");
            assert!(message.contains("debug_panic"), "{message}");
        }
        other => panic!("expected Io, got {other:?}"),
    }
    // The engine still answers afterwards.
    assert!(engine.load_snapshot().unwrap().is_none());
}

#[test]
fn a_missing_fixture_root_is_not_found() {
    let data = tempfile::tempdir().unwrap();
    let err = Engine::new(EngineConfig {
        data_dir: Some(data.path().to_string_lossy().into_owned()),
        fixture_root: Some(data.path().join("nope").to_string_lossy().into_owned()),
        ..Default::default()
    })
    .err()
    .expect("an error");
    assert!(matches!(err, FfiError::NotFound { .. }), "{err:?}");
}

// ---- Task 19: scan, map, search -------------------------------------------

use grain_ffi::{
    ChildrenRequest, FilterSpec, HitGroup, LayoutRequest, Lens, MapBlockKind, ScanListener,
    ScanProgressInfo, ScanRequest, ScanSummary, SortBy,
};
use std::sync::{mpsc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
enum Event {
    Progress(ScanProgressInfo),
    Finished(ScanSummary),
    Failed(FfiError),
}

/// A listener that records every event and wakes waiters on the last one.
#[derive(Default)]
struct Recorder {
    events: Mutex<Vec<Event>>,
    done: Condvar,
    /// Also sent the terminal event here, for tests that drop the recorder.
    tx: Mutex<Option<mpsc::Sender<Event>>>,
}

impl Recorder {
    fn push(&self, e: Event) {
        let terminal = !matches!(e, Event::Progress(_));
        if terminal {
            if let Some(tx) = self.tx.lock().unwrap().as_ref() {
                let _ = tx.send(e.clone());
            }
        }
        self.events.lock().unwrap().push(e);
        if terminal {
            self.done.notify_all();
        }
    }

    /// Wait for the terminal event; the events so far.
    fn wait(&self, timeout: Duration) -> Vec<Event> {
        let deadline = Instant::now() + timeout;
        let mut events = self.events.lock().unwrap();
        while !events.iter().any(|e| !matches!(e, Event::Progress(_))) {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "no terminal event within {timeout:?}");
            events = self.done.wait_timeout(events, left).unwrap().0;
        }
        events.clone()
    }
}

impl ScanListener for Recorder {
    fn on_progress(&self, p: ScanProgressInfo) {
        self.push(Event::Progress(p));
    }
    fn on_finished(&self, s: ScanSummary) {
        self.push(Event::Finished(s));
    }
    fn on_failed(&self, e: FfiError) {
        self.push(Event::Failed(e));
    }
}

/// Scan the fixture and wait for it.
fn scan(engine: &Engine) -> ScanSummary {
    let rec = Arc::new(Recorder::default());
    engine
        .start_scan(ScanRequest::default(), rec.clone())
        .expect("start");
    match rec.wait(Duration::from_secs(30)).pop() {
        Some(Event::Finished(s)) => s,
        other => panic!("scan ended with {other:?}"),
    }
}

fn layout_of(engine: &Engine, view: u64) -> Vec<grain_ffi::MapBlock> {
    engine
        .layout(LayoutRequest {
            view,
            w: 1200.0,
            h: 800.0,
            show_free: true,
            filter: FilterSpec::default(),
        })
        .expect("layout")
}

fn page(engine: &Engine, view: u64, offset: u32, limit: u32) -> grain_ffi::ChildPage {
    engine
        .children(ChildrenRequest {
            view,
            sort: SortBy::Size,
            descending: true,
            filter: FilterSpec::default(),
            offset,
            limit,
        })
        .expect("children")
}

/// The view of the fixture root's folder (the Type root has categories; the
/// App lens's "Everything else" and friends lead to folders). Found through
/// `path_to` of a file: its last level is the file's folder.
fn folder_view_of(engine: &Engine, g: u64, name: &str) -> u64 {
    let hits = engine.search(name.into(), 10, None).unwrap();
    let hit = hits
        .hits
        .iter()
        .find(|h| h.name == name)
        .unwrap_or_else(|| panic!("no hit {name} in {hits:?}"));
    let node = hit.node.unwrap();
    assert_eq!(node.generation, g);
    *engine.path_to(node).unwrap().last().unwrap()
}

/// Wait until search is ready.
fn wait_for_search(engine: &Engine) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !engine.search("x".into(), 1, None).unwrap().ready {
        assert!(Instant::now() < deadline, "search never became ready");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn scan_reports_progress_then_exactly_one_finished() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    let rec = Arc::new(Recorder::default());
    engine
        .start_scan(ScanRequest::default(), rec.clone())
        .unwrap();
    let events = rec.wait(Duration::from_secs(30));
    let terminal: Vec<&Event> = events
        .iter()
        .filter(|e| !matches!(e, Event::Progress(_)))
        .collect();
    assert_eq!(terminal.len(), 1, "{events:?}");
    let Some(Event::Finished(summary)) = events.last() else {
        panic!("last event is {:?}", events.last());
    };
    let progress: Vec<&ScanProgressInfo> = events
        .iter()
        .filter_map(|e| match e {
            Event::Progress(p) => Some(p),
            _ => None,
        })
        .collect();
    assert!(!progress.is_empty(), "the final totals arrive as progress");
    for p in &progress {
        assert_eq!(p.category_bytes.len(), 17);
    }
    let last = progress.last().unwrap();
    assert_eq!(last.files, 11);
    assert_eq!(last.category_bytes.iter().sum::<u64>(), last.bytes);
    assert_eq!(summary.generation, 1);
    assert_eq!(summary.files, 11);
    assert!(!summary.snapshot_saved, "fixture mode never saves");
    assert_eq!(summary.disk.category_bytes.len(), 17);
    // Nothing arrives after the end.
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(rec.events.lock().unwrap().len(), events.len());
}

#[test]
fn cancel_reports_failed_cancelled() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    engine.debug_hold_scan(true).unwrap();
    let rec = Arc::new(Recorder::default());
    let task = engine
        .start_scan(ScanRequest::default(), rec.clone())
        .unwrap();
    let again = engine.start_scan(ScanRequest::default(), Arc::new(Recorder::default()));
    match again {
        Err(FfiError::Io { message, .. }) => assert_eq!(message, "a scan is already running"),
        other => panic!("second scan: {:?}", other.map(|_| ())),
    }
    task.cancel().unwrap();
    let events = rec.wait(Duration::from_secs(5));
    let terminal: Vec<&Event> = events
        .iter()
        .filter(|e| !matches!(e, Event::Progress(_)))
        .collect();
    assert_eq!(terminal.len(), 1, "{events:?}");
    assert!(
        matches!(events.last(), Some(Event::Failed(FfiError::Cancelled))),
        "{events:?}"
    );
    // Nothing was installed, and a new scan may start.
    assert_eq!(engine.debug_generation().unwrap(), 0);
    engine.debug_hold_scan(false).unwrap();
    assert_eq!(scan(&engine).generation, 1);
}

#[test]
fn generation_bumps_and_old_refs_go_stale() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    let g1 = scan(&engine).generation;
    wait_for_search(&engine);
    let folder = folder_view_of(&engine, g1, "clip.mov");
    let file = engine.search("clip.mov".into(), 5, None).unwrap().hits[0]
        .node
        .unwrap();
    assert!(engine.inspect_node(file).is_ok());
    assert!(!layout_of(&engine, folder).is_empty());
    let g2 = scan(&engine).generation;
    assert_eq!(g2, g1 + 1);
    assert!(matches!(
        engine.inspect_node(file),
        Err(FfiError::Changed { .. })
    ));
    assert!(matches!(
        engine.layout(LayoutRequest {
            view: folder,
            w: 800.0,
            h: 600.0,
            show_free: false,
            filter: FilterSpec::default()
        }),
        Err(FfiError::Changed { .. })
    ));
    assert!(matches!(
        engine.path_to(file),
        Err(FfiError::Changed { .. })
    ));
    // The lens roots never go stale.
    assert!(!layout_of(&engine, engine.root_view(Lens::Type).unwrap()).is_empty());
}

#[test]
fn root_layout_has_the_free_block_last_and_keys_stable() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    scan(&engine);
    let root = engine.root_view(Lens::Type).unwrap();
    assert_eq!(root, 10);
    assert_eq!(engine.root_view(Lens::App).unwrap(), 11);
    assert_eq!(engine.root_view(Lens::Age).unwrap(), 12);
    let blocks = layout_of(&engine, root);
    let last = blocks.last().unwrap();
    assert_eq!(last.kind, MapBlockKind::Free);
    assert_eq!((last.key, last.view), (1, 1));
    let disk = engine.disk().unwrap();
    assert_eq!(last.bytes, disk.free);
    let keyed = |blocks: &[grain_ffi::MapBlock]| -> Vec<(u64, u8, u64)> {
        let mut v: Vec<(u64, u8, u64)> = blocks
            .iter()
            .filter(|b| b.kind == MapBlockKind::Item)
            .map(|b| (b.key, b.category, b.bytes))
            .collect();
        v.sort();
        v
    };
    let before = keyed(&blocks);
    assert!(!before.is_empty());
    for (key, category, _) in &before {
        assert_eq!(*key, 1000 + u64::from(*category), "{before:?}");
    }
    // Root blocks: tone 0, and no file at the root.
    for b in &blocks {
        assert!(
            b.kind != MapBlockKind::Item
                || b.tone == 0
                || b.category == 15
                || b.category == 16
                || b.category == 17
        );
        assert!(b.node.is_none());
    }
    scan(&engine);
    assert_eq!(keyed(&layout_of(&engine, root)), before);
    // Without show_free there is no Free block; off the root never.
    let no_free = engine
        .layout(LayoutRequest {
            view: root,
            w: 1200.0,
            h: 800.0,
            show_free: false,
            filter: FilterSpec::default(),
        })
        .unwrap();
    assert!(no_free.iter().all(|b| b.kind != MapBlockKind::Free));
}

#[test]
fn live_layout_unscanned_shrinks_as_bytes_grow() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    let capacity = 1_000_000_000u64;
    let mut bytes = vec![0u64; 17];
    let mut areas = Vec::new();
    for step in 1..=4u64 {
        bytes[0] = 50_000_000 * step; // Videos
        bytes[10] = 30_000_000 * step; // Documents
        let blocks = engine
            .live_layout(bytes.clone(), capacity, 1000.0, 700.0)
            .unwrap();
        let unscanned = blocks.last().unwrap();
        assert_eq!(unscanned.kind, MapBlockKind::Unscanned);
        assert_eq!((unscanned.key, unscanned.view), (2, 2));
        assert_eq!(unscanned.bytes, capacity - bytes.iter().sum::<u64>());
        let keys: Vec<u64> = blocks[..blocks.len() - 1].iter().map(|b| b.key).collect();
        assert_eq!(keys, [1001, 1011]);
        areas.push(unscanned.w * unscanned.h);
    }
    assert!(areas.windows(2).all(|w| w[1] < w[0]), "{areas:?}");
    // Everything read: no strip at all.
    let full = engine
        .live_layout(vec![capacity / 17; 17], capacity / 17 * 17, 1000.0, 700.0)
        .unwrap();
    assert!(full.iter().all(|b| b.kind != MapBlockKind::Unscanned));
}

#[test]
fn children_pages_are_consistent() {
    let mut f = fixture();
    f.many_files("Big", 40, 1_000);
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    let g = scan(&engine).generation;
    wait_for_search(&engine);
    let view = folder_view_of(&engine, g, "f000007");
    let whole = page(&engine, view, 0, 1000);
    assert_eq!(whole.total, 40);
    assert_eq!(whole.rows.len(), 40);
    assert!(whole.opens_files);
    let mut paged = Vec::new();
    let mut offset = 0;
    while offset < whole.total {
        let p = page(&engine, view, offset, 7);
        assert_eq!(p.total, whole.total);
        paged.extend(p.rows);
        offset += 7;
    }
    assert_eq!(paged, whole.rows);
    assert!(page(&engine, view, 40, 7).rows.is_empty());
    assert!(page(&engine, view, u32::MAX, 7).rows.is_empty());
    for row in &whole.rows {
        assert_eq!(row.view, 0, "files don't open");
        assert!(!row.is_dir && !row.has_children);
        assert!(row.node.unwrap().generation == g);
        assert_eq!(row.items, 1);
    }
    // Size descending, ties by name.
    let keys: Vec<(u64, &str)> = whole
        .rows
        .iter()
        .map(|r| (r.bytes, r.name.as_str()))
        .collect();
    let mut sorted = keys.clone();
    sorted.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
    assert_eq!(keys, sorted);
    // The same rows sorted by name, ascending.
    let by_name = engine
        .children(ChildrenRequest {
            view,
            sort: SortBy::Name,
            descending: false,
            filter: FilterSpec::default(),
            offset: 0,
            limit: 3,
        })
        .unwrap();
    let names: Vec<&str> = by_name.rows.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["f000000", "f000001", "f000002"]);
}

#[test]
fn index_in_level_matches_the_sorted_filtered_list() {
    let mut f = fixture();
    f.many_files("Big", 40, 1_000).file("Big/huge.bin", 9_000);
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    let g = scan(&engine).generation;
    wait_for_search(&engine);
    let view = folder_view_of(&engine, g, "f000007");
    let at = |node: NodeRef, sort: SortBy, descending: bool, filter: FilterSpec| {
        engine
            .index_in_level(grain_ffi::RowIndexRequest {
                view,
                sort,
                descending,
                filter,
                node,
            })
            .unwrap()
    };
    // Every row's index is its position in the list the pages show.
    let whole = page(&engine, view, 0, 1000);
    assert_eq!(whole.total, 41);
    for (i, row) in whole.rows.iter().enumerate() {
        let node = row.node.unwrap();
        assert_eq!(
            at(node, SortBy::Size, true, FilterSpec::default()),
            Some(i as u32)
        );
    }
    // Size descending puts huge.bin first; by name ascending f000007 is 7th.
    let huge = node_named(&engine, "huge.bin");
    let seventh = node_named(&engine, "f000007");
    assert_eq!(at(huge, SortBy::Size, true, FilterSpec::default()), Some(0));
    assert_eq!(
        at(seventh, SortBy::Name, false, FilterSpec::default()),
        Some(7)
    );
    // A node of another level isn't in this one.
    let clip = node_named(&engine, "clip.mov");
    assert_eq!(at(clip, SortBy::Size, true, FilterSpec::default()), None);
    // Filtered out: only huge.bin is ≥ 5 kB.
    let big_only = FilterSpec {
        min_bytes: 5_000,
        ..FilterSpec::default()
    };
    assert_eq!(at(seventh, SortBy::Size, true, big_only), None);
    assert_eq!(at(huge, SortBy::Size, true, big_only), Some(0));
    // A ref of another generation is refused, not answered.
    let stale = NodeRef {
        generation: g + 100,
        ..seventh
    };
    assert!(engine
        .index_in_level(grain_ffi::RowIndexRequest {
            view,
            sort: SortBy::Size,
            descending: true,
            filter: FilterSpec::default(),
            node: stale,
        })
        .is_err());
}

#[test]
fn inspect_category_cannot_trash() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    let g = scan(&engine).generation;
    let root = layout_of(&engine, engine.root_view(Lens::Type).unwrap());
    let videos = root
        .iter()
        .find(|b| b.category == 1)
        .expect("a Videos block");
    let d = engine.inspect(videos.view).unwrap();
    assert_eq!(d.title, "Videos");
    assert_eq!(d.path, "Category");
    assert!(!d.can_trash);
    assert!(d.node.is_none());
    assert_eq!(d.age_histogram.len(), 5);
    assert_eq!(d.age_histogram.iter().sum::<u64>(), d.bytes);
    assert!(d.percent_of_disk > 0.0 && d.percent_of_disk < 100.0);
    // A plain file can be trashed and says why it is safe or not.
    wait_for_search(&engine);
    let readme = engine.search("readme.txt".into(), 5, None).unwrap().hits[0]
        .node
        .unwrap();
    assert_eq!(readme.generation, g);
    let file = engine.inspect_node(readme).unwrap();
    assert_eq!(file.title, "readme.txt");
    assert!(file.can_trash, "{file:?}");
    assert!(
        file.safety_line == "Look before removing" || file.safety_line.ends_with("safe to remove"),
        "{}",
        file.safety_line
    );
    // The photos library is protected.
    let lib = engine
        .search("Library.photoslibrary".into(), 5, None)
        .unwrap()
        .hits
        .into_iter()
        .find(|h| h.name == "Library.photoslibrary")
        .expect("the library");
    let lib = engine.inspect_node(lib.node.unwrap()).unwrap();
    assert!(!lib.can_trash);
    assert_eq!(lib.safety_line, "Grain never touches this");
    assert_eq!(lib.trash_block.as_deref(), Some("Protected"));
    assert!(!lib.show_age);
}

#[test]
fn category_chip_keeps_plain_folders_holding_the_category() {
    // `Docs/notes` is a plain folder (no rule: category Other) holding a
    // PDF. A Documents chip must keep it, and the map must not dim it.
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    scan(&engine);
    wait_for_search(&engine);
    let docs = engine.search("Docs".into(), 10, None).unwrap();
    let docs = docs.hits.iter().find(|h| h.name == "Docs").unwrap().view;
    let chip = |category: u8| FilterSpec {
        category_mask: 1 << (category - 1),
        ..FilterSpec::default()
    };
    let (documents, videos) = (chip(11), chip(1));
    let req = |filter| LayoutRequest {
        view: docs,
        w: 900.0,
        h: 600.0,
        show_free: false,
        filter,
    };
    let blocks = engine.layout(req(documents)).unwrap();
    let notes = blocks.iter().find(|b| b.name == "notes").expect("notes");
    assert_ne!(notes.category, 11, "the folder itself isn't Documents");
    assert!(notes.matches, "{notes:?}");
    let blocks = engine.layout(req(videos)).unwrap();
    assert!(blocks.iter().all(|b| !b.matches), "{blocks:?}");
    let rows = |filter| -> Vec<String> {
        engine
            .children(ChildrenRequest {
                view: docs,
                sort: SortBy::Name,
                descending: false,
                filter,
                offset: 0,
                limit: 50,
            })
            .unwrap()
            .rows
            .into_iter()
            .map(|r| r.name)
            .collect()
    };
    assert_eq!(rows(documents), ["notes", "report.pdf"]);
    assert!(rows(videos).is_empty());
}

#[test]
fn search_is_not_ready_then_ready() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    engine.debug_hold_search(true).unwrap();
    scan(&engine);
    let early = engine.search("vid".into(), 10, None).unwrap();
    assert!(!early.ready);
    // Categories are always searchable.
    assert_eq!(early.hits.len(), 1, "{early:?}");
    assert_eq!(early.hits[0].group, HitGroup::Category);
    assert_eq!(early.hits[0].name, "Videos");
    assert_eq!(early.hits[0].category, 1);
    engine.debug_hold_search(false).unwrap();
    wait_for_search(&engine);
    let hits = engine.search("clip".into(), 10, None).unwrap();
    assert!(hits.ready);
    let clip = hits.hits.iter().find(|h| h.name == "clip.mov").unwrap();
    assert_eq!(clip.group, HitGroup::File);
    assert!(clip.path.ends_with("/Media/clip.mov"), "{}", clip.path);
    assert_eq!(clip.view, 0);
    let media = engine.search("media".into(), 10, None).unwrap();
    let folder = media.hits.iter().find(|h| h.name == "Media").unwrap();
    assert_eq!(folder.group, HitGroup::Folder);
    assert_ne!(folder.view, 0);
    // Within a folder: only what is below it.
    let within = engine.search(".pdf".into(), 10, None).unwrap();
    assert_eq!(within.hits.len(), 2, "{within:?}");
    let docs = engine.search("Docs".into(), 10, None).unwrap();
    let docs = docs.hits.iter().find(|h| h.name == "Docs").unwrap();
    let notes = engine.search("notes".into(), 10, None).unwrap();
    let notes = notes.hits.iter().find(|h| h.name == "notes").unwrap();
    let in_notes = engine.search(".pdf".into(), 10, Some(notes.view)).unwrap();
    let names: Vec<&str> = in_notes.hits.iter().map(|h| h.name.as_str()).collect();
    assert_eq!(names, ["plan.pdf"]);
    let in_docs = engine.search(".pdf".into(), 10, Some(docs.view)).unwrap();
    assert_eq!(in_docs.hits.len(), 2);
}

#[test]
fn calls_during_index_swap_never_panic() {
    let mut f = fixture();
    f.many_files("Big", 300, 2_000);
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    let g = scan(&engine).generation;
    wait_for_search(&engine);
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let errors = Arc::new(Mutex::new(Vec::<FfiError>::new()));
    let calls = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let first_folder = folder_view_of(&engine, g, "f000007");
    let first_file = engine.search("clip.mov".into(), 1, None).unwrap().hits[0]
        .node
        .unwrap();
    // The newest folder view and file ref thread 3 found, for the others.
    let latest = Arc::new(Mutex::new((first_folder, first_file)));
    let ok = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let mut threads = Vec::new();
    for t in 0..4 {
        let (engine, stop, errors, calls, latest, ok) = (
            engine.clone(),
            stop.clone(),
            errors.clone(),
            calls.clone(),
            latest.clone(),
            ok.clone(),
        );
        threads.push(std::thread::spawn(move || {
            let note = |r: Result<(), FfiError>| match r {
                Ok(()) => {
                    ok.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                Err(e) => errors.lock().unwrap().push(e),
            };
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let (mut folder, mut file) = *latest.lock().unwrap();
                let root = engine.root_view(Lens::Type).unwrap();
                match t {
                    0 => {
                        note(
                            engine
                                .layout(LayoutRequest {
                                    view: root,
                                    w: 900.0,
                                    h: 600.0,
                                    show_free: true,
                                    filter: FilterSpec {
                                        safety_mask: 1 << 2,
                                        ..FilterSpec::default()
                                    },
                                })
                                .map(drop),
                        );
                        note(
                            engine
                                .layout(LayoutRequest {
                                    view: folder,
                                    w: 900.0,
                                    h: 600.0,
                                    show_free: false,
                                    filter: FilterSpec::default(),
                                })
                                .map(drop),
                        );
                    }
                    1 => note(
                        engine
                            .children(ChildrenRequest {
                                view: folder,
                                sort: SortBy::Name,
                                descending: false,
                                filter: FilterSpec::default(),
                                offset: 3,
                                limit: 50,
                            })
                            .map(drop),
                    ),
                    2 => {
                        note(engine.inspect(folder).map(drop));
                        note(engine.inspect_node(file).map(drop));
                        note(engine.path_to(file).map(drop));
                    }
                    _ => {
                        if let Ok(r) = engine.search("Big".into(), 5, None) {
                            if let Some(h) = r.hits.iter().find(|h| h.name == "Big") {
                                folder = h.view;
                            }
                        }
                        if let Ok(r) = engine.search("f0001".into(), 20, Some(folder)) {
                            if let Some(h) = r.hits.first() {
                                file = h.node.unwrap();
                            }
                        }
                        *latest.lock().unwrap() = (folder, file);
                    }
                }
                calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }));
    }
    for _ in 0..5 {
        scan(&engine);
        // Let the callers catch up with the new generation before the next.
        wait_for_search(&engine);
        std::thread::sleep(Duration::from_millis(20));
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    for t in threads {
        t.join().expect("no thread panicked");
    }
    assert!(calls.load(std::sync::atomic::Ordering::Relaxed) > 20);
    eprintln!(
        "{} calls: {} answers, {} errors over 5 rescans",
        calls.load(std::sync::atomic::Ordering::Relaxed),
        ok.load(std::sync::atomic::Ordering::Relaxed),
        errors.lock().unwrap().len()
    );
    assert!(ok.load(std::sync::atomic::Ordering::Relaxed) > 20);
    for e in errors.lock().unwrap().iter() {
        assert!(
            matches!(e, FfiError::Changed { .. } | FfiError::NotFound { .. }),
            "unexpected error {e:?}"
        );
    }
}

#[test]
fn dropped_listener_owner_does_not_crash() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    engine.debug_hold_scan(true).unwrap();
    let (tx, rx) = mpsc::channel();
    let rec = Arc::new(Recorder::default());
    *rec.tx.lock().unwrap() = Some(tx);
    let task = engine
        .start_scan(ScanRequest::default(), rec.clone())
        .unwrap();
    drop(rec);
    drop(engine);
    let cancelled_at = Instant::now();
    task.cancel().unwrap();
    while !task.debug_finished().unwrap() {
        assert!(
            cancelled_at.elapsed() < Duration::from_secs(1),
            "the scan thread is still running 1 s after cancel"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    match rx.recv_timeout(Duration::from_secs(1)) {
        Ok(Event::Failed(FfiError::Cancelled)) => {}
        other => panic!("expected Failed(Cancelled), got {other:?}"),
    }
}

// ---- Task 20: trash, history, Put back ------------------------------------

use grain_ffi::{RefusalCode, TrashedItem};

/// The ref of the node named `name` (searched, so search must be ready).
fn node_named(engine: &Engine, name: &str) -> NodeRef {
    let hits = engine.search(name.into(), 20, None).unwrap();
    hits.hits
        .iter()
        .find(|h| h.name == name)
        .unwrap_or_else(|| panic!("no hit {name} in {hits:?}"))
        .node
        .unwrap()
}

/// A stand-in for the Swift trash: plan, verify, rename into `trash`, record.
fn trash_one(engine: &Engine, node: NodeRef, trash: &Path) -> grain_ffi::HistoryEntry {
    let plan = engine.plan_trash(vec![node]).unwrap();
    assert!(plan.refused.is_empty(), "{plan:?}");
    assert_eq!(plan.items.len(), 1);
    let item = &plan.items[0];
    let verified = engine.verify_target(node).unwrap();
    assert_eq!(verified.path, item.path);
    let to = trash.join(&item.name);
    std::fs::rename(&verified.path, &to).unwrap();
    let recorded = engine
        .record_trashed(vec![TrashedItem {
            node,
            original_path: verified.path.clone(),
            trash_path: to.to_string_lossy().into_owned(),
            bytes: item.bytes,
            reclaimable: item.reclaimable,
            dev: verified.dev,
            inode: verified.inode,
            source: "Map".into(),
        }])
        .unwrap();
    assert_eq!(recorded.len(), 1);
    recorded.into_iter().next().unwrap()
}

/// A trash folder on the fixture's volume (a rename can't cross volumes).
fn trash_dir() -> tempfile::TempDir {
    tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap()
}

/// Names in the layout of `view`.
fn block_names(engine: &Engine, view: u64) -> Vec<String> {
    layout_of(engine, view)
        .into_iter()
        .map(|b| b.name)
        .collect()
}

#[test]
fn plan_trash_refuses_protected_stale_and_removed() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    scan(&engine);
    wait_for_search(&engine);
    let trash = trash_dir();
    let gone = node_named(&engine, "old.zip");
    trash_one(&engine, gone, trash.path());
    let library = node_named(&engine, "Library.photoslibrary");
    let readme = node_named(&engine, "readme.txt");
    let report = node_named(&engine, "report.pdf");
    let stale = NodeRef {
        generation: readme.generation + 1,
        id: readme.id,
    };
    let plan = engine
        .plan_trash(vec![library, readme, stale, gone, report, readme])
        .unwrap();
    let names: Vec<&str> = plan.items.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(names, ["readme.txt", "report.pdf"]);
    assert_eq!(plan.bytes, plan.items.iter().map(|i| i.bytes).sum::<u64>());
    assert_eq!(
        plan.reclaimable,
        plan.items.iter().map(|i| i.reclaimable).sum::<u64>()
    );
    let readme_item = &plan.items[0];
    assert!(readme_item.path.ends_with("/Plain/readme.txt"));
    assert!(readme_item.display_path.ends_with("/Plain/readme.txt"));
    assert!(readme_item.bytes > 0);
    let codes: Vec<(String, RefusalCode)> = plan
        .refused
        .iter()
        .map(|r| (r.name.clone(), r.code))
        .collect();
    assert_eq!(
        codes,
        [
            ("Library.photoslibrary".to_string(), RefusalCode::Protected),
            (String::new(), RefusalCode::Changed),
            ("old.zip".to_string(), RefusalCode::NotFound),
        ]
    );
    for r in &plan.refused {
        assert!(!r.message.is_empty());
    }
    assert_eq!(plan.refused[1].message, "Changed since the scan");
}

#[test]
fn verify_target_reports_changed_after_an_edit() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    scan(&engine);
    wait_for_search(&engine);
    let readme = node_named(&engine, "readme.txt");
    let v = engine.verify_target(readme).unwrap();
    let meta = std::fs::symlink_metadata(&v.path).unwrap();
    use std::os::unix::fs::MetadataExt;
    assert_eq!((v.dev, v.inode), (meta.dev() as i64, meta.ino()));
    std::fs::write(&v.path, b"edited since the scan").unwrap();
    assert!(matches!(
        engine.verify_target(readme),
        Err(FfiError::Changed { .. })
    ));
    std::fs::remove_file(&v.path).unwrap();
    assert!(matches!(
        engine.verify_target(readme),
        Err(FfiError::NotFound { .. })
    ));
}

#[test]
fn record_trashed_detaches_and_appends_history() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    let g = scan(&engine).generation;
    wait_for_search(&engine);
    let media = folder_view_of(&engine, g, "clip.mov");
    assert!(block_names(&engine, media).contains(&"clip.mov".to_string()));
    let videos_before = engine.disk().unwrap().category_bytes[0];
    assert!(videos_before > 0);
    let trash = trash_dir();
    let clip = node_named(&engine, "clip.mov");
    let entry = trash_one(&engine, clip, trash.path());
    assert!(!block_names(&engine, media).contains(&"clip.mov".to_string()));
    assert!(matches!(
        engine.inspect_node(clip),
        Err(FfiError::NotFound { .. })
    ));
    assert_eq!(engine.disk().unwrap().category_bytes[0], 0);
    let history = engine.history().unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0], entry);
    assert!(history[0].original_path.ends_with("/Media/clip.mov"));
    assert_eq!(history[0].source, "Map");
    assert_eq!(history[0].put_back_at, None);
    assert!(data.path().join("history.jsonl").exists());
    assert_eq!(engine.freed_since().unwrap(), entry.reclaimable);
    // The search never offers it again.
    let hits = engine.search("clip".into(), 10, None).unwrap();
    assert!(hits.hits.iter().all(|h| h.name != "clip.mov"), "{hits:?}");
}

#[test]
fn put_back_then_refresh_folder_restores_the_node() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    scan(&engine);
    wait_for_search(&engine);
    let before = engine.disk().unwrap();
    let trash = trash_dir();
    let clip = node_named(&engine, "clip.mov");
    let entry = trash_one(&engine, clip, trash.path());
    assert_eq!(engine.disk().unwrap().files, before.files - 1);
    // Put back: the Swift side moves it home, then tells the engine.
    std::fs::rename(&entry.trash_path, &entry.original_path).unwrap();
    engine.record_put_back(vec![entry.id.clone()]).unwrap();
    let parent = Path::new(&entry.original_path).parent().unwrap();
    engine
        .refresh_folder(entry.original_path.clone())
        .expect("refresh from the item's own path");
    let after = engine.disk().unwrap();
    assert_eq!(after.files, before.files);
    assert_eq!(after.category_bytes, before.category_bytes);
    let history = engine.history().unwrap();
    assert!(history[0].put_back_at.is_some());
    assert_eq!(engine.freed_since().unwrap(), 0);
    // The name index is rebuilt in the background: the file is found again.
    let deadline = Instant::now() + Duration::from_secs(10);
    let found = loop {
        let hits = engine.search("clip.mov".into(), 5, None).unwrap();
        if let Some(h) = hits.hits.iter().find(|h| h.name == "clip.mov") {
            break h.node.unwrap();
        }
        assert!(Instant::now() < deadline, "clip.mov never came back");
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_ne!(found, clip, "a refresh appends new nodes");
    assert!(engine.path_to(found).is_ok());
    assert!(engine.inspect_node(found).is_ok());
    // A folder that isn't in the index refreshes its nearest live ancestor.
    engine
        .refresh_folder(parent.join("not/there").to_string_lossy().into_owned())
        .unwrap();
    assert!(matches!(
        engine.refresh_folder("/nowhere/at/all".into()),
        Err(FfiError::NotFound { .. })
    ));
}

/// The bytes of the Type root's Free and Unattributed blocks.
fn free_and_unattributed_blocks(engine: &Engine) -> (u64, u64) {
    let blocks = layout_of(engine, engine.root_view(Lens::Type).unwrap());
    let free = blocks
        .iter()
        .find(|b| b.kind == MapBlockKind::Free)
        .unwrap();
    let un = blocks
        .iter()
        .find(|b| b.name == "Unattributed")
        .map_or(0, |b| b.bytes);
    (free.bytes, un)
}

#[test]
fn a_trash_counts_as_free_until_it_is_put_back() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    scan(&engine);
    wait_for_search(&engine);
    let before = engine.disk().unwrap();
    let (free_block, un_block) = free_and_unattributed_blocks(&engine);
    assert_eq!(free_block, before.free);
    let trash = trash_dir();
    let clip = node_named(&engine, "clip.mov");
    let entry = trash_one(&engine, clip, trash.path());
    let n = entry.reclaimable;
    assert!(n > 0);
    // Free grows by what was trashed; Unattributed (where bytes that left
    // the index land) doesn't: it is Free now. Used shrinks.
    let trashed = engine.disk().unwrap();
    assert_eq!(trashed.free, before.free + n);
    assert_eq!(trashed.used, before.used - n);
    assert_eq!(trashed.unattributed, before.unattributed);
    assert_eq!(trashed.category_bytes[16], before.category_bytes[16]);
    // The map's Free block says the same as the disk.
    let (free_after, un_after) = free_and_unattributed_blocks(&engine);
    assert_eq!(free_after, free_block + n);
    assert_eq!(un_after, un_block);
    // Put back: Free shrinks back at once, then the refresh brings the
    // bytes back into the index; every number is as before.
    std::fs::rename(&entry.trash_path, &entry.original_path).unwrap();
    engine.record_put_back(vec![entry.id.clone()]).unwrap();
    let put_back = engine.disk().unwrap();
    assert_eq!(put_back.free, before.free);
    assert_eq!(put_back.unattributed, before.unattributed + entry.bytes);
    engine.refresh_folder(entry.original_path.clone()).unwrap();
    let after = engine.disk().unwrap();
    assert_eq!(
        (after.free, after.used, after.unattributed),
        (before.free, before.used, before.unattributed)
    );
    assert_eq!(
        free_and_unattributed_blocks(&engine),
        (free_block, un_block)
    );
    // Putting the same id back again changes nothing.
    engine.record_put_back(vec![entry.id.clone()]).unwrap();
    assert_eq!(engine.disk().unwrap().free, before.free);
    // A new index reads the container again and counts nothing: a Put back
    // of a trash from before it leaves Free alone.
    let again = trash_one(&engine, node_named_after_refresh(&engine), trash.path());
    scan(&engine);
    let rescanned = engine.disk().unwrap();
    engine.record_put_back(vec![again.id]).unwrap();
    assert_eq!(engine.disk().unwrap().free, rescanned.free);
}

/// clip.mov's ref once the search has picked up the refreshed folder.
fn node_named_after_refresh(engine: &Engine) -> NodeRef {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let hits = engine.search("clip.mov".into(), 5, None).unwrap();
        if let Some(h) = hits.hits.iter().find(|h| h.name == "clip.mov") {
            return h.node.unwrap();
        }
        assert!(Instant::now() < deadline, "clip.mov never came back");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn refs_to_untouched_nodes_survive_trash_and_refresh() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    let g = scan(&engine).generation;
    wait_for_search(&engine);
    let readme = node_named(&engine, "readme.txt");
    let docs_view = folder_view_of(&engine, g, "report.pdf");
    let still = node_named(&engine, "still.png");
    let trash = trash_dir();
    let entry = trash_one(&engine, node_named(&engine, "clip.mov"), trash.path());
    std::fs::rename(&entry.trash_path, &entry.original_path).unwrap();
    engine.record_put_back(vec![entry.id]).unwrap();
    let media = Path::new(&entry.original_path).parent().unwrap();
    engine
        .refresh_folder(media.to_string_lossy().into_owned())
        .unwrap();
    // Same generation: refs outside the refreshed folder still work.
    assert_eq!(engine.debug_generation().unwrap(), g);
    assert_eq!(engine.inspect_node(readme).unwrap().title, "readme.txt");
    assert!(engine.path_to(readme).is_ok());
    assert!(engine.verify_target(readme).is_ok());
    assert!(block_names(&engine, docs_view).contains(&"report.pdf".to_string()));
    // Inside it, the old nodes were replaced: their refs read as gone.
    assert!(matches!(
        engine.inspect_node(still),
        Err(FfiError::NotFound { .. })
    ));
}

#[test]
fn a_trash_recorded_across_a_rescan_still_leaves_the_index() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    let g1 = scan(&engine).generation;
    wait_for_search(&engine);
    let notes_view = folder_view_of(&engine, g1, "plan.pdf");
    let notes = node_named(&engine, "notes");
    let v = engine.verify_target(notes).unwrap();
    // A rescan finishes between the check and the record.
    let g2 = scan(&engine).generation;
    assert_eq!(g2, g1 + 1);
    let trash = trash_dir();
    let to = trash.path().join("notes");
    std::fs::rename(&v.path, &to).unwrap();
    engine
        .record_trashed(vec![TrashedItem {
            node: notes,
            original_path: v.path.clone(),
            trash_path: to.to_string_lossy().into_owned(),
            bytes: 30_000,
            reclaimable: 30_000,
            dev: v.dev,
            inode: v.inode,
            source: "List".into(),
        }])
        .unwrap();
    // Found in the new generation by its path and inode, and detached.
    wait_for_search(&engine);
    let hits = engine.search("plan.pdf".into(), 5, None).unwrap();
    assert!(hits.hits.is_empty(), "{hits:?}");
    // The old generation's view is stale; the new one of the gone folder is
    // NotFound, never an empty level.
    assert!(matches!(
        engine.layout(LayoutRequest {
            view: notes_view,
            w: 400.0,
            h: 300.0,
            show_free: false,
            filter: FilterSpec::default(),
        }),
        Err(FfiError::Changed { .. })
    ));
    let docs = engine.search("Docs".into(), 5, None).unwrap();
    let docs = docs.hits.iter().find(|h| h.name == "Docs").unwrap();
    assert_eq!(block_names(&engine, docs.view), ["report.pdf"]);
}

#[test]
fn trashed_folder_views_read_as_gone() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    let g = scan(&engine).generation;
    wait_for_search(&engine);
    let code = engine.search("Code".into(), 5, None).unwrap();
    let code = code.hits.iter().find(|h| h.name == "Code").unwrap().clone();
    let src_view = folder_view_of(&engine, g, "main.rs");
    assert!(engine.inspect(src_view).is_ok());
    let trash = trash_dir();
    trash_one(&engine, code.node.unwrap(), trash.path());
    for result in [
        engine
            .layout(LayoutRequest {
                view: code.view,
                w: 400.0,
                h: 300.0,
                show_free: false,
                filter: FilterSpec::default(),
            })
            .map(drop),
        engine.inspect(src_view).map(drop),
        engine
            .children(ChildrenRequest {
                view: src_view,
                sort: SortBy::Size,
                descending: true,
                filter: FilterSpec::default(),
                offset: 0,
                limit: 10,
            })
            .map(drop),
    ] {
        assert!(
            matches!(result, Err(FfiError::NotFound { .. })),
            "{result:?}"
        );
    }
}

#[test]
fn node_path_is_the_real_path_and_generation_checked() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    let g = scan(&engine).generation;
    wait_for_search(&engine);
    let readme = node_named(&engine, "readme.txt");
    let path = engine.node_path(readme).unwrap();
    assert_eq!(Path::new(&path), f.root().join("Plain/readme.txt"));
    assert!(Path::new(&path).is_file());
    // Read-only, and it reads the index: an edit since the scan doesn't
    // change it (verify_target is what refuses that).
    std::fs::write(&path, b"edited since the scan").unwrap();
    assert_eq!(engine.node_path(readme).unwrap(), path);
    // A ref of another generation is stale, not misread.
    for generation in [g + 1, g - 1, 0] {
        let err = engine
            .node_path(NodeRef {
                generation,
                id: readme.id,
            })
            .unwrap_err();
        assert!(
            matches!(err, FfiError::Changed { ref path } if path.is_empty()),
            "{err:?}"
        );
    }
    let err = engine
        .node_path(NodeRef {
            generation: g,
            id: u32::MAX,
        })
        .unwrap_err();
    assert!(matches!(err, FfiError::NotFound { .. }), "{err:?}");
    // Gone from the index after a trash.
    let clip = node_named(&engine, "clip.mov");
    let trash = trash_dir();
    trash_one(&engine, clip, trash.path());
    assert!(matches!(
        engine.node_path(clip),
        Err(FfiError::NotFound { .. })
    ));
}

#[test]
fn lock_reasons_cover_protected_items_inside_a_photos_library() {
    // The library row is locked (its parent isn't protected); the file in
    // it isn't locked (the lock shows on the library only) but still says
    // why Grain won't remove it, for the gallery. A plain file has none.
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    let g = scan(&engine).generation;
    wait_for_search(&engine);
    let photos =
        "This is a Photos library. Manage it in Photos; Grain never removes items inside it.";
    let originals = folder_view_of(&engine, g, "a.heic");
    let rows = page(&engine, originals, 0, 10).rows;
    let heic = rows.iter().find(|r| r.name == "a.heic").expect("a.heic");
    assert!(!heic.locked, "{heic:?}");
    assert_eq!(heic.lock_reason.as_deref(), Some(photos));
    let root = folder_view_of(&engine, g, "readme.txt");
    let plain = page(&engine, root, 0, 10).rows;
    let readme = plain
        .iter()
        .find(|r| r.name == "readme.txt")
        .expect("readme");
    assert_eq!(readme.lock_reason, None);
}

/// Whether a search finds a node named `name` (search must be ready).
fn found(engine: &Engine, name: &str) -> usize {
    let hits = engine.search(name.into(), 20, None).unwrap();
    hits.hits.iter().filter(|h| h.name == name).count()
}

/// Start a scan held before it ends (`debug_hold_scan`): it can't install
/// its index until [`finish_held_scan`].
fn start_held_scan(engine: &Engine) -> Arc<Recorder> {
    engine.debug_hold_scan(true).unwrap();
    let rec = Arc::new(Recorder::default());
    engine
        .start_scan(ScanRequest::default(), rec.clone())
        .unwrap();
    rec
}

fn finish_held_scan(engine: &Engine, rec: &Recorder) -> ScanSummary {
    engine.debug_hold_scan(false).unwrap();
    match rec.wait(Duration::from_secs(30)).pop() {
        Some(Event::Finished(s)) => s,
        other => panic!("scan ended with {other:?}"),
    }
}

/// `node`'s trash, as Swift records it, without moving anything on disk:
/// the item stays where it was, so a scan running now certainly reads it
/// there (as when the walker passed its folder before the move).
fn record_without_moving(
    engine: &Engine,
    node: NodeRef,
    trash_path: &Path,
) -> grain_ffi::HistoryEntry {
    let plan = engine.plan_trash(vec![node]).unwrap();
    let item = &plan.items[0];
    let v = engine.verify_target(node).unwrap();
    engine
        .record_trashed(vec![TrashedItem {
            node,
            original_path: v.path.clone(),
            trash_path: trash_path.to_string_lossy().into_owned(),
            bytes: item.bytes,
            reclaimable: item.reclaimable,
            dev: v.dev,
            inode: v.inode,
            source: "Map".into(),
        }])
        .unwrap()
        .remove(0)
}

#[test]
fn put_back_reads_only_the_item_again_and_keeps_its_siblings() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    let g = scan(&engine).generation;
    wait_for_search(&engine);
    let before = engine.disk().unwrap();
    let still = node_named(&engine, "still.png");
    let media = folder_view_of(&engine, g, "clip.mov");
    let trash = trash_dir();
    let entry = trash_one(&engine, node_named(&engine, "clip.mov"), trash.path());
    let index_bytes = engine.memory_report().unwrap().index_bytes;
    std::fs::rename(&entry.trash_path, &entry.original_path).unwrap();
    engine.record_put_back(vec![entry.id.clone()]).unwrap();
    engine.refresh_folder(entry.original_path.clone()).unwrap();
    // Back in the index, with every number as before.
    let after = engine.disk().unwrap();
    assert_eq!(
        (after.files, after.category_bytes.clone(), after.free),
        (before.files, before.category_bytes, before.free)
    );
    assert!(block_names(&engine, media).contains(&"clip.mov".to_string()));
    // Its folder wasn't read again: the sibling is the same node, and the
    // index grew by the one item (a node and a name), not by a copy of the
    // folder.
    assert_eq!(engine.debug_generation().unwrap(), g);
    assert_eq!(engine.inspect_node(still).unwrap().title, "still.png");
    assert!(engine.verify_target(still).is_ok());
    let grown = engine.memory_report().unwrap().index_bytes - index_bytes;
    assert!(grown < 1_000, "the index grew by {grown} bytes");
}

#[test]
fn a_trash_during_a_rescan_stays_out_of_the_new_index() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    scan(&engine);
    wait_for_search(&engine);
    let clean = engine.disk().unwrap();
    let clip = node_named(&engine, "clip.mov");
    let rec = start_held_scan(&engine);
    // Trashed from the previous index while the rescan runs.
    let trash = trash_dir();
    let entry = record_without_moving(&engine, clip, &trash.path().join("clip.mov"));
    let summary = finish_held_scan(&engine, &rec);
    assert_eq!(summary.generation, 2);
    // Not resurrected by the rescan's index, and still counted as free.
    wait_for_search(&engine);
    assert_eq!(found(&engine, "clip.mov"), 0);
    let disk = engine.disk().unwrap();
    assert_eq!(disk.files, clean.files - 1);
    assert_eq!(disk.free, clean.free + entry.reclaimable);
    assert_eq!(summary.disk.free, disk.free, "the summary says the same");
    assert_eq!(summary.disk.files, disk.files);
    // A Put back of it in the new index frees nothing twice.
    engine.record_put_back(vec![entry.id]).unwrap();
    assert_eq!(engine.disk().unwrap().free, clean.free);
}

#[test]
fn a_put_back_during_a_rescan_is_in_the_new_index_once() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    scan(&engine);
    wait_for_search(&engine);
    let clean = engine.disk().unwrap();
    let trash = trash_dir();
    let entry = trash_one(&engine, node_named(&engine, "clip.mov"), trash.path());
    let rec = start_held_scan(&engine);
    // Put back while the rescan runs (it may have read Media before).
    std::fs::rename(&entry.trash_path, &entry.original_path).unwrap();
    engine.record_put_back(vec![entry.id.clone()]).unwrap();
    engine.refresh_folder(entry.original_path.clone()).unwrap();
    finish_held_scan(&engine, &rec);
    wait_for_search(&engine);
    assert_eq!(found(&engine, "clip.mov"), 1);
    // (Free isn't compared: fixture mode's container is made from what the
    // walk read, which depends on whether it passed Media before the move.)
    assert_eq!(engine.disk().unwrap().files, clean.files);
}

/// Hand check bug 3: the list's Items column counts the files of a virtual
/// level (a category at the Type root) as the inspector does, and sorting by
/// Items orders those rows by that count.
#[test]
fn virtual_rows_count_their_files_like_the_inspector() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    scan(&engine);
    let root = engine.root_view(grain_ffi::Lens::Type).unwrap();
    let rows = page(&engine, root, 0, 100).rows;
    assert!(!rows.is_empty());
    let mut counted = 0;
    for row in rows.iter().filter(|r| r.node.is_none() && r.view != 0) {
        let detail = engine.inspect(row.view).unwrap();
        assert_eq!(row.items, detail.items, "{}", row.name);
        counted += usize::from(row.items > 0);
    }
    assert!(counted > 0, "some category holds files: {rows:?}");
    let by_items = engine
        .children(ChildrenRequest {
            view: root,
            sort: SortBy::Items,
            descending: true,
            filter: FilterSpec::default(),
            offset: 0,
            limit: 100,
        })
        .unwrap()
        .rows;
    let items: Vec<u64> = by_items.iter().map(|r| r.items).collect();
    let mut sorted = items.clone();
    sorted.sort_by(|a, b| b.cmp(a));
    assert_eq!(items, sorted);
}

/// Hand check bug 8: a file folded into a level's "N more" block is found
/// there (fly-to zooms through the block to end on it); a file with its own
/// block is not in it.
#[test]
fn more_contains_node_finds_a_folded_file() {
    let mut f = fixture();
    f.many_files("Crowd", 300, 10)
        .file("Crowd/huge.bin", 50_000_000);
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    let g = scan(&engine).generation;
    wait_for_search(&engine);
    let view = folder_view_of(&engine, g, "huge.bin");
    let blocks = layout_of(&engine, view);
    let more = blocks
        .iter()
        .find(|b| matches!(b.kind, grain_ffi::MapBlockKind::More { .. }))
        .unwrap_or_else(|| panic!("no more block in {blocks:?}"));
    let rows = page(&engine, view, 0, 1000).rows;
    let huge = rows.iter().find(|r| r.name == "huge.bin").unwrap();
    let tiny = rows.last().unwrap();
    assert!(
        !blocks.iter().any(|b| b.node == tiny.node),
        "the tiny file is folded"
    );
    assert!(engine
        .more_contains_node(more.view, tiny.node.unwrap())
        .unwrap());
    assert!(!engine
        .more_contains_node(more.view, huge.node.unwrap())
        .unwrap());
    // A view that isn't an "N more" holds nothing.
    assert!(!engine.more_contains_node(view, tiny.node.unwrap()).unwrap());
}

// ---- GUI pass 3: leaves don't open --------------------------------------

/// Fixture mode's disk has nothing unattributed: a trash put back but not
/// read again gives the Type root an Unattributed block (bytes on disk the
/// index doesn't hold). Keeps the trash dir alive while it is needed.
fn with_unattributed(engine: &Engine) -> tempfile::TempDir {
    wait_for_search(engine);
    let trash = trash_dir();
    let entry = trash_one(engine, node_named(engine, "clip.mov"), trash.path());
    std::fs::rename(&entry.trash_path, &entry.original_path).unwrap();
    engine.record_put_back(vec![entry.id.clone()]).unwrap();
    assert!(engine.disk().unwrap().unattributed > 0);
    trash
}

/// Unattributed has a view to inspect but nothing inside: its block says
/// so (`has_children` false, so the app selects it instead of opening an
/// empty level), and its detail says what it is, with no safety level.
#[test]
fn unattributed_is_inspectable_but_not_drillable() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    scan(&engine);
    let _trash = with_unattributed(&engine);
    let root = layout_of(&engine, engine.root_view(Lens::Type).unwrap());
    let un = root
        .iter()
        .find(|b| b.name == "Unattributed")
        .expect("an Unattributed block");
    assert_ne!(un.view, 0);
    assert!(!un.has_children);
    assert!(layout_of(&engine, un.view).is_empty());
    // No safety level anywhere: not "macOS manages" (UI polish 5a), and
    // its subtitle is known before the detail.
    assert_eq!(un.safety, 0);
    assert_eq!(un.fixed_path.as_deref(), Some("Not attributed"));
    let d = engine.inspect(un.view).unwrap();
    assert_eq!(d.path, "Not attributed");
    assert_eq!(d.safety, 0);
    assert!(
        d.safety_line
            .starts_with("Space in use that the scan couldn't attribute to files"),
        "{}",
        d.safety_line
    );
    assert!(!d.show_age);
    assert!(!d.can_trash);
    // Free doesn't open either.
    let free = root.iter().find(|b| b.kind == MapBlockKind::Free).unwrap();
    assert!(!free.has_children);
    assert_eq!(free.fixed_path, None);
}

/// A block's `fixed_path` is what its detail's path reads whenever it is
/// set (an app, "N more", Unattributed), on every lens root and one level
/// down: the inspector's subtitle never changes when the detail arrives.
#[test]
fn fixed_path_matches_the_detail_path() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    scan(&engine);
    let _trash = with_unattributed(&engine);
    let mut fixed = 0;
    for lens in [Lens::Type, Lens::App, Lens::Age] {
        let root = layout_of(&engine, engine.root_view(lens).unwrap());
        let below: Vec<grain_ffi::MapBlock> = root
            .iter()
            .filter(|b| b.view != 0 && b.has_children)
            .flat_map(|b| layout_of(&engine, b.view))
            .collect();
        for b in root.iter().chain(&below).filter(|b| b.view != 0) {
            if b.kind == MapBlockKind::Free {
                continue;
            }
            let d = engine.inspect(b.view).unwrap();
            if let Some(path) = &b.fixed_path {
                assert_eq!(path, &d.path, "{}", b.name);
                fixed += 1;
            } else {
                assert_ne!(d.path, "Not attributed", "{}", b.name);
                assert_ne!(d.path, "App", "{}", b.name);
            }
        }
    }
    assert!(fixed > 0);
}

/// At every lens root, and one level down, a block that says it has
/// children lays out some, and one that says it has none lays out none;
/// the list's rows agree with the map's blocks.
#[test]
fn has_children_matches_what_a_level_lays_out() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    scan(&engine);
    let _trash = with_unattributed(&engine);
    let mut leaves = 0;
    for lens in [Lens::Type, Lens::App, Lens::Age] {
        let root = engine.root_view(lens).unwrap();
        let mut levels = vec![root];
        for b in layout_of(&engine, root) {
            if b.kind == MapBlockKind::Item && b.view != 0 {
                levels.push(b.view);
            }
        }
        for level in levels {
            let rows = page(&engine, level, 0, 500).rows;
            for b in layout_of(&engine, level) {
                if b.kind != MapBlockKind::Item || b.view == 0 {
                    continue;
                }
                let inside = layout_of(&engine, b.view);
                assert_eq!(b.has_children, !inside.is_empty(), "{lens:?} {}", b.name);
                if !b.has_children {
                    leaves += 1;
                }
                if let Some(row) = rows.iter().find(|r| r.view == b.view) {
                    assert_eq!(row.has_children, b.has_children, "{lens:?} row {}", b.name);
                }
            }
        }
    }
    // Unattributed at the Type root and under the App lens's macOS owner.
    assert!(leaves >= 2, "{leaves}");
}
