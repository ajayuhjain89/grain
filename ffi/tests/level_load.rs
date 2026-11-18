//! A level's first layout (spec §5: re-layout 4 ms, zoom start 16 ms; hand
//! check bug 11): the `Engine.layout` of a level the engine hasn't listed
//! since the index changed, right after a load, with the name index building
//! on every core as it does in the app. Release timings, so `make perf` runs
//! them alone:
//!
//! `cargo test --release -p grain-ffi --features test-hooks --test level_load -- --ignored --nocapture --test-threads 1`
//!
//! The generated-tree check always runs there; the real one only with
//! `GRAIN_PERF_REAL=1`, on a copy of this Mac's snapshot (the real one is
//! only read).

use grain_ffi::{
    ChildrenRequest, Engine, EngineConfig, FilterSpec, LayoutRequest, Lens, MapBlock, MapBlockKind,
    SortBy,
};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// The budget: a level's first layout is part of a zoom (spec §5's 16 ms
/// zoom start) or the launch.
const BUDGET_MS: f64 = 16.0;
/// How many fresh loads (each a new generation, nothing cached).
const LOADS: usize = 5;
/// How many levels down the largest blocks each load walks.
const DEPTH: usize = 6;

fn request(view: u64, root: bool) -> LayoutRequest {
    LayoutRequest {
        view,
        w: 1040.0,
        h: 680.0,
        show_free: root,
        filter: FilterSpec::default(),
    }
}

/// Run the calling thread at the QoS the app's engine queue asks for
/// (`EngineClient`'s interactive queue: `.userInitiated`), above the name
/// index build's threads, as in the app.
fn as_the_app_asks() {
    assert!(
        grain_core::qos::Qos::user_initiated().apply(),
        "pthread_set_qos_class_self_np"
    );
}

fn timed<T>(f: impl FnOnce() -> T) -> (T, f64) {
    let t = Instant::now();
    let v = f();
    (v, t.elapsed().as_secs_f64() * 1e3)
}

fn p95(samples: &mut [f64]) -> f64 {
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let at = ((samples.len() as f64) * 0.95).ceil() as usize;
    samples[at.clamp(1, samples.len()) - 1]
}

/// The first layout of each lens root and of `DEPTH` levels down the
/// largest blocks that open, after each of `LOADS` loads, as the app asks
/// for them (a zoom waits for nothing else); with `apps_level`, also the
/// Apps category's level (one block per app). Returns every sample, in ms.
fn first_loads(engine: &Engine, what: &str, apps_level: bool) -> Vec<f64> {
    as_the_app_asks();
    let mut samples = Vec::new();
    for load in 0..LOADS {
        let (info, ms) = timed(|| engine.load_snapshot().unwrap().expect("a snapshot"));
        eprintln!("{what}: load {load}: {} nodes in {ms:.0} ms", info.nodes);
        let root = engine.root_view(Lens::Type).unwrap();
        let (mut blocks, ms) = timed(|| engine.layout(request(root, true)).unwrap());
        eprintln!(
            "{what}:   Type root first layout {ms:.1} ms ({} blocks)",
            blocks.len()
        );
        samples.push(ms);
        // The Apps category's level (one block per app): its first layout.
        let apps = blocks
            .iter()
            .find(|b| apps_level && b.name == "Apps" && b.view >= 100);
        if let Some(apps) = apps {
            let (b, ms) = timed(|| engine.layout(request(apps.view, false)).unwrap());
            eprintln!(
                "{what}:   Apps first layout {ms:.1} ms ({} blocks)",
                b.len()
            );
            samples.push(ms);
            if load == 0 {
                print_blocks(what, "Apps", &b);
            }
            // The list view's pages of it (final review 2, I1): the first
            // sorts and caches the list; a later page is what the app
            // fetches on the main thread, each row's Items included; an
            // Items sort counts every app.
            let page = |offset: u32, sort: SortBy| ChildrenRequest {
                view: apps.view,
                sort,
                descending: true,
                filter: FilterSpec::default(),
                offset,
                limit: 500,
            };
            let (first, ms) = timed(|| engine.children(page(0, SortBy::Size)).unwrap());
            eprintln!(
                "{what}:   Apps list first page {ms:.1} ms ({} of {} rows)",
                first.rows.len(),
                first.total
            );
            let (_, ms) = timed(|| engine.children(page(500, SortBy::Size)).unwrap());
            eprintln!("{what}:   Apps list second page {ms:.1} ms");
            samples.push(ms);
            let (_, ms) = timed(|| engine.children(page(0, SortBy::Items)).unwrap());
            // Off the main thread (a new sort): shown, not judged.
            eprintln!("{what}:   Apps list by Items {ms:.1} ms");
        }
        let mut path = Vec::new();
        for _ in 0..DEPTH {
            let Some(next) = largest_opening(&blocks) else {
                break;
            };
            let (b, ms) = timed(|| engine.layout(request(next.view, false)).unwrap());
            eprintln!(
                "{what}:   {} first layout {ms:.1} ms ({} blocks)",
                next.name,
                b.len()
            );
            samples.push(ms);
            path.push(next.name.clone());
            blocks = b;
        }
        for lens in [Lens::App, Lens::Age] {
            let view = engine.root_view(lens).unwrap();
            let (b, ms) = timed(|| engine.layout(request(view, true)).unwrap());
            eprintln!("{what}:   {lens:?} root first layout {ms:.1} ms");
            samples.push(ms);
            if load == 0 && lens == Lens::App {
                print_blocks(what, "App root", &b);
            }
        }
    }
    samples
}

/// A level's blocks, largest first: name, size and kind.
fn print_blocks(what: &str, level: &str, blocks: &[MapBlock]) {
    let mut sorted: Vec<&MapBlock> = blocks.iter().collect();
    sorted.sort_by_key(|b| std::cmp::Reverse(b.bytes));
    for b in sorted {
        let more = match b.kind {
            MapBlockKind::More { count } => format!(" ({count} more)"),
            _ => String::new(),
        };
        eprintln!(
            "{what}:     {level} | {:>8} | {}{more}",
            grain_core::units::fmt_bytes(b.bytes),
            b.name
        );
    }
}

fn largest_opening(blocks: &[MapBlock]) -> Option<MapBlock> {
    blocks
        .iter()
        .filter(|b| {
            b.view >= 100 && matches!(b.kind, MapBlockKind::Item | MapBlockKind::More { .. })
        })
        .max_by_key(|b| b.bytes)
        .cloned()
}

fn judge(what: &str, mut samples: Vec<f64>) {
    let n = samples.len();
    let p = p95(&mut samples);
    eprintln!(
        "perf level load ({what}) p95: {p:.1} ms, max {:.1} ms over {n} first layouts",
        samples[n - 1]
    );
    assert!(
        p < BUDGET_MS,
        "{what}: level load p95 {p:.1} ms ≥ {BUDGET_MS} ms"
    );
}

#[test]
#[ignore = "release timing: make perf"]
fn first_level_load_generated() {
    let data = tempfile::tempdir().unwrap();
    let index = grain_core::testkit::generated_index(2_660_000);
    let file = data.path().join("snapshots/fixture.bin");
    grain_core::index::snapshot::save(&index, 0, &file).unwrap();
    drop(index);
    let fixture = data.path().join("fixture");
    std::fs::create_dir_all(&fixture).unwrap();
    let engine = Engine::new(EngineConfig {
        data_dir: Some(data.path().to_string_lossy().into_owned()),
        fixture_root: Some(fixture.to_string_lossy().into_owned()),
        ..Default::default()
    })
    .unwrap();
    // Not the Apps level: the generated tree puts Apps nodes in every folder,
    // about 137K apps of one unit each, which no disk has (this Mac: about
    // 1.1K, 2.8K units).
    let samples = first_loads(&engine, "generated", false);
    judge("generated 2.66M nodes", samples);
}

/// The real snapshot folder.
fn snapshots() -> PathBuf {
    let home = std::env::var("HOME").expect("HOME");
    PathBuf::from(home).join("Library/Application Support/Grain/snapshots")
}

fn copy_snapshots(to: &Path) -> usize {
    let dir = to.join("snapshots");
    std::fs::create_dir_all(&dir).unwrap();
    let mut copied = 0;
    for e in std::fs::read_dir(snapshots()).expect("a snapshot folder") {
        let e = e.unwrap();
        if e.path().extension().is_some_and(|x| x == "bin") {
            std::fs::copy(e.path(), dir.join(e.file_name())).unwrap();
            copied += 1;
        }
    }
    copied
}

#[test]
#[ignore = "release timing on this Mac's snapshot: GRAIN_PERF_REAL=1 make perf"]
fn first_level_load_real() {
    if std::env::var("GRAIN_PERF_REAL").as_deref() != Ok("1") {
        eprintln!("skipped: needs this Mac's real snapshot (GRAIN_PERF_REAL=1)");
        return;
    }
    let data = tempfile::tempdir().unwrap();
    assert!(copy_snapshots(data.path()) > 0, "no snapshot to copy");
    let engine = Engine::new(EngineConfig {
        data_dir: Some(data.path().to_string_lossy().into_owned()),
        fixture_root: None,
        ..Default::default()
    })
    .unwrap();
    let samples = first_loads(&engine, "real", true);
    judge("real snapshot", samples);
}

/// Whether the real-snapshot checks run (`GRAIN_REAL_DISK=1`, or the older
/// `GRAIN_PERF_REAL=1`).
fn real_disk() -> bool {
    ["GRAIN_REAL_DISK", "GRAIN_PERF_REAL"]
        .iter()
        .any(|v| std::env::var(v).as_deref() == Ok("1"))
}

/// Wait (bounded) until `done` holds.
fn wait_for(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + std::time::Duration::from_secs(120);
    while !done() {
        assert!(Instant::now() < deadline, "never: {what}");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// The suggestions budget (spec §7): the first `suggestions()` after a
/// load, once the scan's derived data is ready (the name index built, the
/// tools listed and Spotlight asked, on threads of their own; the junk pass
/// is part of the timed call: the load's warm-up is turned off here), within
/// 300 ms on this Mac's snapshot. Then, warm-up on as in the app: how long
/// after the load the prefetch has the page ready (`suggestions_warm_ms`),
/// and the first `suggestions()` after it, a lookup. Read-only: the copy's
/// own data dir has no overrides, and the tools only list.
#[test]
#[ignore = "release timing on this Mac's snapshot: GRAIN_REAL_DISK=1 make perf"]
fn suggestions_budget() {
    const SUGGESTIONS_BUDGET_MS: f64 = 300.0;
    if !real_disk() {
        eprintln!("skipped: needs this Mac's real snapshot (GRAIN_REAL_DISK=1)");
        return;
    }
    as_the_app_asks();
    let data = tempfile::tempdir().unwrap();
    assert!(copy_snapshots(data.path()) > 0, "no snapshot to copy");
    let engine = Engine::new(EngineConfig {
        data_dir: Some(data.path().to_string_lossy().into_owned()),
        fixture_root: None,
        ..Default::default()
    })
    .unwrap();
    engine.debug_set_warm(false).unwrap();
    let mut samples = Vec::new();
    for load in 0..3 {
        let info = engine.load_snapshot().unwrap().expect("a snapshot");
        wait_for("the name index", || {
            engine.search("a".into(), 1, None).unwrap().ready
        });
        wait_for("the tools' listing and usage", || {
            engine.debug_prefetched().unwrap()
        });
        // The duplicate check too, so the timed call joins its groups into
        // the combined total (stage 3c).
        let checked = Instant::now();
        wait_for("the duplicate check", || engine.debug_wait_dupes().unwrap());
        let status = engine.dupes_status().unwrap();
        eprintln!(
            "duplicates checked {:.1} s after the other derived data (load {load}, {} unreadable)",
            checked.elapsed().as_secs_f64(),
            status.unreadable
        );
        let (page, ms) = timed(|| engine.suggestions().unwrap());
        eprintln!(
            "suggestions_ms {ms:.0} (load {load}, {} nodes, {} rows, you could free {}, \
             duplicates {}, combined {})",
            info.nodes,
            page.rows.len(),
            grain_core::units::fmt_bytes(page.totals.reclaimable),
            grain_core::units::fmt_bytes(page.duplicates.reclaimable),
            grain_core::units::fmt_bytes(page.combined.reclaimable)
        );
        if load == 0 {
            for r in page.rows.iter().take(12) {
                eprintln!(
                    "  {:>9} {:?} {:?} {}",
                    grain_core::units::fmt_bytes(r.reclaimable),
                    r.safety,
                    r.confidence,
                    r.title
                );
            }
        }
        samples.push(ms);
        eprintln!(
            "suggestions_page_digest {:016x}",
            page_digest(&engine, &page)
        );
        // Cached: the second call is a lookup.
        let (_, again) = timed(|| engine.suggestions().unwrap());
        eprintln!("suggestions_ms cached {again:.1}");
    }
    let worst = samples.iter().cloned().fold(0.0, f64::max);
    eprintln!(
        "suggestions_ms worst {worst:.0} over {} loads",
        samples.len()
    );
    // Warm-up on, as the app runs: the page is ready shortly after the
    // load, and the first call is a lookup.
    engine.debug_set_warm(true).unwrap();
    for load in 0..3 {
        let loaded = Instant::now();
        let (_, load_ms) = timed(|| engine.load_snapshot().unwrap().expect("a snapshot"));
        wait_for("the warm-up", || engine.debug_prefetched().unwrap());
        let warm_ms = loaded.elapsed().as_secs_f64() * 1e3;
        let passes = engine.debug_reclaim_passes().unwrap();
        let (_, first) = timed(|| engine.suggestions().unwrap());
        eprintln!(
            "suggestions_warm_ms {warm_ms:.0} after the load started (load {load_ms:.0} ms), \
             first suggestions() then {first:.1} ms"
        );
        assert_eq!(
            engine.debug_reclaim_passes().unwrap(),
            passes,
            "a junk pass after the warm-up (load {load})"
        );
    }
    assert!(
        worst <= SUGGESTIONS_BUDGET_MS,
        "suggestions() took {worst:.0} ms > {SUGGESTIONS_BUDGET_MS} ms"
    );
}

/// A digest of everything the Suggestions page and Junk files show: the
/// page, every row's detail (items, evidence) and the Junk files groups,
/// without the load's generation (it counts loads) and the purgeable
/// space (macOS's live number, read at each load). A speed-up must leave
/// it unchanged: compare before and after on the same snapshot
/// (`GRAIN_DIGEST_DUMP=<dir>` also writes the pages there to diff).
fn page_digest(engine: &Engine, page: &grain_ffi::SuggestionsPage) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut text = format!("{page:#?}\n");
    for row in &page.rows {
        text += &format!("{:#?}\n", engine.suggestion_detail(row.id.clone()).unwrap());
    }
    text += &format!("{:#?}\n", engine.junk_findings().unwrap());
    let text: String = text
        .lines()
        .filter(|l| {
            let l = l.trim_start();
            !l.starts_with("generation:") && !l.starts_with("purgeable:")
        })
        .flat_map(|l| [l, "\n"])
        .collect();
    if let Ok(dir) = std::env::var("GRAIN_DIGEST_DUMP") {
        let n = std::fs::read_dir(&dir).map_or(0, |d| d.count());
        std::fs::write(format!("{dir}/page-{n}.txt"), &text).unwrap();
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

fn median(samples: &[f64]) -> f64 {
    let mut v = samples.to_vec();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

/// The smart budget (spec 3b §9, ruling F27): with features cached for
/// every user file in scope of this Mac's snapshot (synthesised by a test
/// hook at the real scale: deterministic usage, content read and clean),
/// the cold `suggestions()` (junk pass and build, as `suggestions_budget`
/// times it) takes at most 100 ms more than without features. The smart
/// layer itself (scope, baselines, evaluation, protection over the rule
/// packs) is computed beforehand, as the prefetch thread does, and its
/// timings are printed. Then, warm-up on: the page with smart rows is ready
/// after the load and the first call is a lookup. Read-only: the features
/// live in memory, and the copy's own data dir has no overrides.
#[test]
#[ignore = "release timing on this Mac's snapshot: GRAIN_REAL_DISK=1 make perf"]
fn smart_budget() {
    const SMART_BUDGET_MS: f64 = 100.0;
    if !real_disk() {
        eprintln!("skipped: needs this Mac's real snapshot (GRAIN_REAL_DISK=1)");
        return;
    }
    as_the_app_asks();
    let data = tempfile::tempdir().unwrap();
    assert!(copy_snapshots(data.path()) > 0, "no snapshot to copy");
    let engine = Engine::new(EngineConfig {
        data_dir: Some(data.path().to_string_lossy().into_owned()),
        fixture_root: None,
        ..Default::default()
    })
    .unwrap();
    engine.debug_set_warm(false).unwrap();
    let ready = |engine: &Engine| {
        wait_for("the name index", || {
            engine.search("a".into(), 1, None).unwrap().ready
        });
        wait_for("the tools' listing and usage", || {
            engine.debug_prefetched().unwrap()
        });
    };
    let mut without = Vec::new();
    for load in 0..3 {
        engine.load_snapshot().unwrap().expect("a snapshot");
        ready(&engine);
        let (page, ms) = timed(|| engine.suggestions().unwrap());
        eprintln!(
            "smart_budget: without features {ms:.0} ms (load {load}, {} rows)",
            page.rows.len()
        );
        without.push(ms);
    }
    let files = engine.debug_synth_features().unwrap();
    eprintln!("smart_budget: {files} user files in scope with synthetic features");
    let mut with = Vec::new();
    let mut layer = Vec::new();
    for load in 0..3 {
        engine.load_snapshot().unwrap().expect("a snapshot");
        ready(&engine);
        let t = engine.debug_prepare_smart().unwrap();
        eprintln!(
            "smart_budget: smart layer (load {load}): scope {:.0} ms, baselines {:.0} ms, \
             evaluate {:.0} ms, rule protection {:.0} ms; {:.0} ms with the junk pass",
            t[0], t[1], t[2], t[3], t[4]
        );
        layer.push(t[0] + t[1] + t[2] + t[3]);
        let (page, ms) = timed(|| engine.suggestions().unwrap());
        let smart: Vec<_> = page
            .rows
            .iter()
            .filter(|r| r.id.starts_with("smart."))
            .collect();
        eprintln!(
            "smart_budget: with features {ms:.0} ms (load {load}, {} rows, {} smart: {}; \
             {} protected, {} images to read)",
            page.rows.len(),
            smart.len(),
            smart
                .iter()
                .map(|r| format!("{} {}", r.item_count, r.title))
                .collect::<Vec<_>>()
                .join(", "),
            page.protected_count,
            page.pending_images
        );
        with.push(ms);
    }
    let worst = |v: &[f64]| v.iter().cloned().fold(0.0, f64::max);
    let delta_worst = worst(&with) - worst(&without);
    let delta_median = median(&with) - median(&without);
    eprintln!(
        "suggestions_ms without features: median {:.0}, worst {:.0}",
        median(&without),
        worst(&without)
    );
    eprintln!(
        "suggestions_ms with features: median {:.0}, worst {:.0}",
        median(&with),
        worst(&with)
    );
    eprintln!("smart_ms (delta) median {delta_median:.0}, worst-to-worst {delta_worst:.0}");
    eprintln!(
        "smart layer (scope + baselines + evaluate + protection) worst {:.0} ms, off the \
         suggestions() path",
        worst(&layer)
    );
    // Warm-up on, as the app runs: the page with smart rows is ready after
    // the load, and the first call is a lookup.
    engine.debug_set_warm(true).unwrap();
    let loaded = Instant::now();
    let (_, load_ms) = timed(|| engine.load_snapshot().unwrap().expect("a snapshot"));
    wait_for("the warm-up", || engine.debug_prefetched().unwrap());
    let warm_ms = loaded.elapsed().as_secs_f64() * 1e3;
    let passes = engine.debug_reclaim_passes().unwrap();
    let (page, first) = timed(|| engine.suggestions().unwrap());
    eprintln!(
        "smart_budget: warm page ready {warm_ms:.0} ms after the load started (load \
         {load_ms:.0} ms), first suggestions() then {first:.1} ms, {} smart rows",
        page.rows
            .iter()
            .filter(|r| r.id.starts_with("smart."))
            .count()
    );
    assert_eq!(engine.debug_reclaim_passes().unwrap(), passes);
    assert!(
        delta_median <= SMART_BUDGET_MS,
        "smart scoring added {delta_median:.0} ms > {SMART_BUDGET_MS} ms"
    );
}

/// The reclassify budget (spec §B4, §B5): on this Mac's snapshot, applying
/// a three-rule set (a folder, an extension and a name rule) takes at most
/// 1,000 ms, and a rule's live preview at most 200 ms. Prints both, the
/// Other report's time and Other's share before and after the rules.
/// Read-only: the snapshot is copied and loaded in this process; nothing
/// is saved.
///
/// Not ignored: without `GRAIN_REAL_DISK=1` it returns at once, and with it
/// `cargo test --release -p grain-ffi --features test-hooks --test level_load
/// reclassify_budget -- --nocapture` runs it alone.
#[test]
fn reclassify_budget() {
    use grain_core::classify::user_rules::{
        apply_overlay, other_report, preview, RuleMatch, UserRule, UserRules,
    };
    use grain_core::classify::Category;
    const APPLY_BUDGET_MS: f64 = 1_000.0;
    const PREVIEW_BUDGET_MS: f64 = 200.0;
    if !real_disk() {
        eprintln!("skipped: needs this Mac's real snapshot (GRAIN_REAL_DISK=1)");
        return;
    }
    let data = tempfile::tempdir().unwrap();
    assert!(copy_snapshots(data.path()) > 0, "no snapshot to copy");
    let file = std::fs::read_dir(data.path().join("snapshots"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|x| x == "bin"))
        .unwrap();
    let mut index = grain_core::store::load_classified(&file).unwrap().index;
    let home = std::env::var("HOME").expect("HOME");
    let home = Some(home.as_str());
    let rule = |id: &str, matcher: RuleMatch, target: Category, sub: Option<&str>| UserRule {
        id: id.into(),
        matcher,
        target,
        subgroup: sub.map(Into::into),
    };
    let rules = UserRules {
        rules: vec![
            rule(
                "downloads",
                RuleMatch::FolderIs("~/Downloads".into()),
                Category::Documents,
                Some("From Downloads"),
            ),
            rule(
                "video",
                RuleMatch::ExtensionIs(vec!["mov".into(), "MP4".into(), ".mkv".into()]),
                Category::Videos,
                None,
            ),
            rule(
                "course",
                RuleMatch::NameContains("course".into()),
                Category::Documents,
                Some("Courses"),
            ),
        ],
        ..UserRules::default()
    };
    let (before, report_ms) = timed(|| other_report(&index, 20, home));
    let share = |r: &grain_core::classify::user_rules::OtherReport| {
        100.0 * r.other_bytes as f64 / r.used_bytes.max(1) as f64
    };
    eprintln!(
        "other_report_ms {report_ms:.0} ({} nodes): Other {:.1} % · {} of {}",
        index.len(),
        share(&before),
        grain_core::units::fmt_bytes(before.other_bytes),
        grain_core::units::fmt_bytes(before.used_bytes)
    );
    let mut apply = Vec::new();
    for run in 0..5 {
        let (stats, ms) = timed(|| apply_overlay(&mut index, &rules, home));
        eprintln!(
            "reclassify_ms {ms:.0} (run {run}; moves {:?})",
            stats
                .moves
                .iter()
                .map(|&b| grain_core::units::fmt_bytes(b))
                .collect::<Vec<_>>()
        );
        apply.push(ms);
    }
    let after = other_report(&index, 20, home);
    eprintln!(
        "Other after the rules: {:.1} % · {}",
        share(&after),
        grain_core::units::fmt_bytes(after.other_bytes)
    );
    let candidate = rule(
        "documents",
        RuleMatch::FolderIs("~/Documents".into()),
        Category::Archives,
        None,
    );
    let edit = rule(
        "video",
        RuleMatch::ExtensionIs(vec!["mov".into(), "mp4".into(), "m4v".into(), "zip".into()]),
        Category::Videos,
        None,
    );
    let mut previews = Vec::new();
    for (what, cand) in [
        ("new folder rule", &candidate),
        ("edited extension rule", &edit),
    ] {
        for run in 0..3 {
            let (p, ms) = timed(|| preview(&index, &rules, cand, home));
            eprintln!(
                "preview_ms {ms:.0} ({what}, run {run}): moves {} · {} files, from {:?}",
                grain_core::units::fmt_bytes(p.bytes),
                p.files,
                p.from
                    .iter()
                    .take(3)
                    .map(|&(c, b)| format!("{} {}", grain_core::units::fmt_bytes(b), c.label()))
                    .collect::<Vec<_>>()
            );
            previews.push(ms);
        }
    }
    let worst_apply = apply.iter().cloned().fold(0.0, f64::max);
    let worst_preview = previews.iter().cloned().fold(0.0, f64::max);
    eprintln!("reclassify_ms worst {worst_apply:.0}; preview_ms worst {worst_preview:.0}");
    assert!(
        worst_apply <= APPLY_BUDGET_MS,
        "reclassify {worst_apply:.0} ms > {APPLY_BUDGET_MS} ms"
    );
    assert!(
        worst_preview <= PREVIEW_BUDGET_MS,
        "preview {worst_preview:.0} ms > {PREVIEW_BUDGET_MS} ms"
    );
}

/// `Engine.set_category_rules` on this Mac's snapshot (stage 3c Task 14):
/// saving a three-rule set (a folder, an extension and a name rule) through
/// the FFI, file write and reload of the map's data included, takes at most
/// 1,000 ms; so does clearing them again. Prints each save's time and the
/// bytes each rule moves. The engine's support folder is a scratch copy:
/// the snapshot is copied there and the rules file is written there, never
/// in Grain's own Application Support folder.
///
/// Not ignored: without `GRAIN_REAL_DISK=1` it returns at once, and with it
/// `cargo test --release -p grain-ffi --features test-hooks --test level_load
/// set_category_rules_budget -- --nocapture` runs it alone.
#[test]
fn set_category_rules_budget() {
    use grain_core::classify::Category;
    use grain_ffi::{CategoryRuleRec, RuleKindRec};
    const SAVE_BUDGET_MS: f64 = 1_000.0;
    if !real_disk() {
        eprintln!("skipped: needs this Mac's real snapshot (GRAIN_REAL_DISK=1)");
        return;
    }
    as_the_app_asks();
    let data = tempfile::tempdir().unwrap();
    assert!(copy_snapshots(data.path()) > 0, "no snapshot to copy");
    let rules_file = data.path().join(grain_core::classify::user_rules::FILE);
    assert!(!rules_file.exists());
    let engine = Engine::new(EngineConfig {
        data_dir: Some(data.path().to_string_lossy().into_owned()),
        fixture_root: None,
        ..Default::default()
    })
    .unwrap();
    engine.debug_set_warm(false).unwrap();
    let info = engine.load_snapshot().unwrap().expect("a snapshot");
    assert!(engine.category_rules().unwrap().rules.is_empty());
    let rule =
        |kind: RuleKindRec, value: &str, target: Category, sub: Option<&str>| CategoryRuleRec {
            id: String::new(),
            kind,
            value: value.into(),
            target: target as u8,
            subgroup: sub.map(Into::into),
            moves: 0,
        };
    let three = vec![
        rule(
            RuleKindRec::FolderIs,
            "~/Downloads",
            Category::Documents,
            Some("From Downloads"),
        ),
        rule(
            RuleKindRec::ExtensionIs,
            "mov, MP4, .mkv",
            Category::Videos,
            None,
        ),
        rule(
            RuleKindRec::NameContains,
            "course",
            Category::Documents,
            Some("Courses"),
        ),
    ];
    let other = |engine: &Engine| engine.disk().unwrap().category_bytes[Category::Other.index()];
    let before = other(engine.as_ref());
    let mut saves = Vec::new();
    for run in 0..3 {
        let (page, ms) = timed(|| engine.set_category_rules(three.clone()).unwrap());
        eprintln!(
            "set_category_rules_ms {ms:.0} (save 3 rules, run {run}, {} nodes; moves {:?})",
            info.nodes,
            page.rules
                .iter()
                .map(|r| grain_core::units::fmt_bytes(r.moves))
                .collect::<Vec<_>>()
        );
        assert_eq!(page.rules.len(), 3);
        saves.push(ms);
        let after = other(engine.as_ref());
        let (_, ms) = timed(|| engine.set_category_rules(Vec::new()).unwrap());
        eprintln!(
            "set_category_rules_ms {ms:.0} (clear, run {run}); Other {} with the rules, {} without",
            grain_core::units::fmt_bytes(after),
            grain_core::units::fmt_bytes(before)
        );
        saves.push(ms);
    }
    // The same saves once the duplicate check has finished (the saves above
    // ran while it did: a running check is stopped within milliseconds and
    // started again; an idle one is left alone).
    for run in 0..2 {
        wait_for("the duplicate check", || engine.debug_wait_dupes().unwrap());
        let (_, ms) = timed(|| engine.set_category_rules(three.clone()).unwrap());
        eprintln!("set_category_rules_ms {ms:.0} (save 3 rules, duplicate check idle, run {run})");
        saves.push(ms);
        wait_for("the duplicate check", || engine.debug_wait_dupes().unwrap());
        let (_, ms) = timed(|| engine.set_category_rules(Vec::new()).unwrap());
        eprintln!("set_category_rules_ms {ms:.0} (clear, duplicate check idle, run {run})");
        saves.push(ms);
    }
    // The rules were written to the scratch folder only.
    assert!(
        rules_file.exists(),
        "the rules file is in the scratch folder"
    );
    let worst = saves.iter().cloned().fold(0.0, f64::max);
    eprintln!("set_category_rules_ms worst {worst:.0}");
    assert!(
        worst <= SAVE_BUDGET_MS,
        "set_category_rules {worst:.0} ms > {SAVE_BUDGET_MS} ms"
    );
}
