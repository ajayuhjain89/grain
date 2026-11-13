//! Timings on this Mac's real Data-volume snapshot (about 2.66M nodes).
//! Needs a snapshot from `grain scan`; works on a copy of it, so the real
//! one is never touched.
//!
//! `cargo test --release -p grain-ffi --features test-hooks --test real_disk -- --ignored --nocapture`

use grain_ffi::{
    ChildrenRequest, Engine, EngineConfig, FilterSpec, HitGroup, LayoutRequest, Lens, SortBy,
};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// The real snapshot folder.
fn snapshots() -> PathBuf {
    let home = std::env::var("HOME").expect("HOME");
    PathBuf::from(home).join("Library/Application Support/Grain/snapshots")
}

/// Best and median of `runs` runs of `f`, in ms.
fn time<T>(runs: usize, mut f: impl FnMut() -> T) -> (f64, f64) {
    let mut ms: Vec<f64> = (0..runs)
        .map(|_| {
            let t = Instant::now();
            std::hint::black_box(f());
            t.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    (ms[0], ms[ms.len() / 2])
}

fn once<T>(f: impl FnOnce() -> T) -> (T, f64) {
    let t = Instant::now();
    let v = f();
    (v, t.elapsed().as_secs_f64() * 1e3)
}

#[test]
#[ignore = "needs this Mac's snapshot; release timing"]
fn real_snapshot_timings() {
    let data = tempfile::tempdir().unwrap();
    let dir = data.path().join("snapshots");
    std::fs::create_dir_all(&dir).unwrap();
    let mut copied = 0;
    for e in std::fs::read_dir(snapshots()).expect("a snapshot folder") {
        let e = e.unwrap();
        if e.path().extension().is_some_and(|x| x == "bin") {
            std::fs::copy(e.path(), dir.join(e.file_name())).unwrap();
            copied += 1;
        }
    }
    assert!(copied > 0, "no snapshot to copy");
    let engine = Engine::new(EngineConfig {
        data_dir: Some(data.path().to_string_lossy().into_owned()),
        fixture_root: None,
        ..Default::default()
    })
    .unwrap();
    // The name index builds on all cores right after a load; hold it back
    // to time the first layout alone, then let it go.
    engine.debug_hold_search(true).unwrap();
    let (info, ms) = once(|| engine.load_snapshot().unwrap().expect("loaded"));
    eprintln!("load_snapshot: {} nodes in {ms:.0} ms", info.nodes);

    let root = engine.root_view(Lens::Type).unwrap();
    let req = |view, filter| LayoutRequest {
        view,
        w: 1200.0,
        h: 800.0,
        show_free: true,
        filter,
    };
    let (blocks, ms) = once(|| engine.layout(req(root, FilterSpec::default())).unwrap());
    eprintln!(
        "layout(Type root), first (search build held): {ms:.1} ms, {} blocks",
        blocks.len()
    );
    engine.debug_hold_search(false).unwrap();
    let (best, med) = time(9, || {
        engine.layout(req(root, FilterSpec::default())).unwrap()
    });
    eprintln!("layout(Type root), again: best {best:.1} ms, median {med:.1} ms");
    let safe = FilterSpec {
        safety_mask: 1 << 1,
        ..FilterSpec::default()
    };
    let (_, ms) = once(|| engine.layout(req(root, safe)).unwrap());
    eprintln!("layout(Type root, Safe filter), first: {ms:.1} ms");
    let (best, med) = time(9, || engine.layout(req(root, safe)).unwrap());
    eprintln!("layout(Type root, Safe filter), again: best {best:.1} ms, median {med:.1} ms");
    let review = FilterSpec {
        safety_mask: 1 << 2,
        hide_protected: true,
        ..FilterSpec::default()
    };
    let (best, med) = time(9, || engine.layout(req(root, review)).unwrap());
    eprintln!("layout(Type root, another safety filter): best {best:.1} ms, median {med:.1} ms");
    let app = engine.root_view(Lens::App).unwrap();
    let (_, ms) = once(|| engine.layout(req(app, safe)).unwrap());
    eprintln!("layout(App root, Safe filter), first: {ms:.1} ms");

    // Inspect: the root, the largest category, the home folder, ~/Library.
    std::thread::sleep(Duration::from_millis(300)); // let the root's prefetch finish
    let (best, med) = time(5, || engine.inspect(root).unwrap());
    eprintln!("inspect(Type root), cached: best {best:.2} ms, median {med:.2} ms");
    let biggest = blocks.iter().find(|b| b.view >= 100).unwrap();
    let (_, ms) = once(|| engine.inspect(biggest.view).unwrap());
    eprintln!("inspect({}), after prefetch: {ms:.2} ms", biggest.name);

    // Wait for search, then time keystrokes.
    let deadline = Instant::now() + Duration::from_secs(60);
    while !engine.search("x".into(), 1, None).unwrap().ready {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }
    for q in ["l", "li", "lib", "library", "cache", ">1gb", "ext:mov"] {
        let (best, med) = time(5, || engine.search(q.into(), 50, None).unwrap());
        eprintln!("search({q:?}): best {best:.2} ms, median {med:.2} ms");
    }
    let user = std::env::var("USER").unwrap();
    let home = engine
        .search(user.clone(), 20, None)
        .unwrap()
        .hits
        .into_iter()
        .find(|h| h.group == HitGroup::Folder && h.path == "~")
        .expect("the home folder");
    let library = engine
        .search("Library".into(), 50, None)
        .unwrap()
        .hits
        .into_iter()
        .find(|h| h.group == HitGroup::Folder && h.path == "~/Library")
        .expect("~/Library");
    for (what, hit) in [("~", &home), ("~/Library", &library)] {
        let (d, ms) = once(|| engine.inspect(hit.view).unwrap());
        eprintln!(
            "inspect({what}) as a level, first: {ms:.1} ms ({} items)",
            d.items
        );
        let (_, ms) = once(|| engine.inspect(hit.view).unwrap());
        eprintln!("inspect({what}) as a level, cached: {ms:.3} ms");
        let node = hit.node.unwrap();
        let (_, ms) = once(|| engine.inspect_node(node).unwrap());
        eprintln!("inspect_node({what}), first: {ms:.1} ms");
        let (_, ms) = once(|| engine.layout(req(hit.view, FilterSpec::default())).unwrap());
        eprintln!("layout({what}), first: {ms:.1} ms");
        let page = |offset| ChildrenRequest {
            view: hit.view,
            sort: SortBy::Size,
            descending: true,
            filter: FilterSpec::default(),
            offset,
            limit: 200,
        };
        let (p, ms) = once(|| engine.children(page(0)).unwrap());
        eprintln!("children({what}) first page: {ms:.1} ms of {}", p.total);
        let (best, _) = time(5, || engine.children(page(0)).unwrap());
        eprintln!("children({what}) next page: {best:.3} ms");
    }
    let m = engine.memory_report().unwrap();
    eprintln!(
        "memory: index {} MB, search {} MB, derived {} MB, projections and lists {} MB",
        m.index_bytes / 1_000_000,
        m.search_bytes / 1_000_000,
        m.derived_bytes / 1_000_000,
        m.projection_bytes / 1_000_000
    );
}
