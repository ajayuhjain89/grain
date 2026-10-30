//! `grain bench`: the spec's performance targets, measured on a generated
//! tree of sparse files.
//!
//! The tree lives in a temp dir, or with `--keep` in
//! `~/Library/Caches/Grain/bench-tree`, where later runs reuse it. Nothing
//! else is written except a snapshot in a temp dir.
//!
//! Peak RSS is a lifetime high-water mark, so the memory target is measured
//! in a fresh child process (`grain __bench-load`) that only loads the
//! snapshot; the scan's own peak is reported separately.

use std::fs;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use grain_core::index::fsevents::current_fsevents_id;
use grain_core::index::snapshot;
use grain_core::index::{Index, Node};
use grain_core::layout::{layout, Item, LayoutOptions};
use grain_core::scan::{self, NoProgress, ScanOptions};
use grain_core::search::{parse_query, SearchIndex};
use grain_core::{classify, safety, testkit};
use serde::Serialize;

use super::{emit, fmt_count, Ctx, Failure};

/// Children per generated directory. A real Data volume averages fewer
/// (about 7 files per folder on this Mac), which makes its scan slower per
/// file; see `docs/m1-results.md`.
const FANOUT: usize = 32;
/// Files the scan target is set for; bigger trees get a proportional target.
const TARGET_FILES: u64 = 1_000_000;
const SCAN_TARGET_MS: f64 = 10_000.0;
const SNAPSHOT_LOAD_TARGET_MS: f64 = 3_000.0;
/// Peak RSS target for the loaded index: about 500 MB at 5M nodes (spec §5,
/// "Memory for a 5M-node index", revised 2026-10-31), checked against the
/// fresh-load peak. The search index (about 40 B/node) comes on top.
const RSS_BYTES_PER_NODE: u64 = 100;
const SEARCH_TARGET_MS: f64 = 16.0;
const LAYOUT_TARGET_MS: f64 = 4.0;
const LAYOUT_BLOCKS: usize = 2_000;
const LAYOUT_RUNS: usize = 21;
const SEARCH_RUNS: usize = 3;
const SEARCH_LIMIT: usize = 50;

/// What `--json` prints: exactly these six numbers.
#[derive(Debug, Serialize)]
struct Metrics {
    scan_ms: f64,
    snapshot_load_ms: f64,
    /// Peak RSS of a fresh process that only loads the snapshot: the memory
    /// target.
    peak_rss_bytes: u64,
    /// Peak RSS of this process after the scan, classification, safety and
    /// the snapshot save: what `grain scan` peaks at.
    scan_peak_rss_bytes: u64,
    search_p95_ms: f64,
    layout_ms: f64,
}

/// Everything the text output shows besides [`Metrics`].
struct Details {
    tree: PathBuf,
    reused: bool,
    files: u64,
    nodes: u64,
    cold: bool,
    snapshot_bytes: u64,
    snapshot_save: Duration,
    search_build: Duration,
    search_heap: u64,
    search_queries: usize,
    /// Peak RSS of the fresh load process after it also built the search
    /// index.
    peak_rss_with_search: u64,
    /// Peak RSS right after the scan, before classification and the snapshot.
    rss_after_scan: u64,
    /// The loaded index's own heap: nodes, names and name offsets.
    index_bytes: u64,
    layout_items: usize,
    layout_blocks: usize,
}

/// Run the bench on a tree of `files` files. Fails (exit 1) when any
/// measurement misses its target.
pub fn run(ctx: &Ctx, files: usize, keep: bool) -> Result<(), Failure> {
    let files = files.max(1);
    let tmp = tempfile::Builder::new()
        .prefix("grain-bench-")
        .tempdir()
        .map_err(|e| Failure::Other(format!("couldn't create a temp dir: {e}")))?;
    let (tree, reused) = if keep {
        let dir = kept_tree_dir()?;
        let reused = prepare_kept_tree(ctx, &dir, files)?;
        (dir, reused)
    } else {
        let dir = tmp.path().join("tree");
        generate(ctx, &dir, files)?;
        (dir, false)
    };
    ctx.check()?;

    // Scan.
    let cold = purge();
    let fsevents_id = current_fsevents_id();
    let mut result = scan::scan(&ScanOptions::new(&tree), &NoProgress, &ctx.cancel)?;
    ctx.check()?;
    let scan_ms = ms(result.elapsed);
    let rss_after_scan = peak_rss();
    let nodes = result.index.len() as u64;
    classify::apply(&mut result.index);
    safety::apply(&mut result.index);

    // Snapshot: save, drop the scanned index, load it back.
    let snap = tmp.path().join("snapshot.bin");
    let t = Instant::now();
    snapshot::save(&result.index, fsevents_id, &snap)?;
    let snapshot_save = t.elapsed();
    let scan_peak_rss_bytes = peak_rss();
    drop(result);
    let snapshot_bytes = fs::metadata(&snap).map_or(0, |m| m.len());
    let fresh = fresh_load_peaks(&snap)?;
    ctx.check()?;
    let t = Instant::now();
    let (index, _) = snapshot::load(&snap)?;
    let snapshot_load_ms = ms(t.elapsed());
    let index_bytes = index_heap_bytes(&index);
    ctx.check()?;

    // Search: every keystroke of a fixed query set.
    let t = Instant::now();
    let search = SearchIndex::build(&index);
    let search_build = t.elapsed();
    let queries = keystrokes();
    let mut times: Vec<f64> = Vec::with_capacity(queries.len() * SEARCH_RUNS);
    for text in &queries {
        let q = parse_query(text);
        for _ in 0..SEARCH_RUNS {
            let t = Instant::now();
            let hits = search.search(&index, &q, SEARCH_LIMIT);
            times.push(ms(t.elapsed()));
            std::hint::black_box(hits);
        }
    }
    let search_p95_ms = percentile(&mut times, 95);
    ctx.check()?;

    // Layout of the largest files, as the disk map lays out one level. The
    // generated files are sparse (no allocated bytes), so they are sized by
    // their logical length.
    let mut sized: Vec<(u64, u32)> = index
        .ids()
        .map(|id| (index.node(id), id))
        .filter(|(n, _)| n.is_file())
        .map(|(n, id)| (n.logical, id.0))
        .collect();
    let by_size = |a: &(u64, u32), b: &(u64, u32)| b.cmp(a);
    if sized.len() > LAYOUT_BLOCKS {
        sized.select_nth_unstable_by(LAYOUT_BLOCKS - 1, by_size);
        sized.truncate(LAYOUT_BLOCKS);
    }
    sized.sort_by(by_size);
    let items: Vec<Item> = sized
        .into_iter()
        .map(|(value, key)| Item { key, value })
        .collect();
    // A canvas big enough for every item to keep its own block (each needs
    // about 7,000 pt²), so 2,000 items give 2,000 blocks.
    let opts = LayoutOptions {
        w: 5000.0,
        h: 4400.0,
        free: None,
        total: 0,
        gutter: 8.0,
    };
    let layout_blocks = layout(&items, &opts).len();
    let mut layout_times: Vec<f64> = (0..LAYOUT_RUNS)
        .map(|_| {
            let t = Instant::now();
            let blocks = layout(&items, &opts);
            let dt = ms(t.elapsed());
            std::hint::black_box(blocks);
            dt
        })
        .collect();
    let layout_ms = percentile(&mut layout_times, 50);

    let metrics = Metrics {
        scan_ms,
        snapshot_load_ms,
        peak_rss_bytes: fresh.load,
        scan_peak_rss_bytes,
        search_p95_ms,
        layout_ms,
    };
    let details = Details {
        tree,
        reused,
        files: files as u64,
        nodes,
        cold,
        snapshot_bytes,
        snapshot_save,
        search_build,
        search_heap: search.heap_bytes() as u64,
        search_queries: queries.len(),
        peak_rss_with_search: fresh.with_search,
        rss_after_scan,
        index_bytes,
        layout_items: items.len(),
        layout_blocks,
    };
    let rows = rows(&metrics, &details);
    emit(ctx, &metrics, |m| render(m, &rows, &details))?;
    let failed = rows.iter().filter(|r| !r.pass).count();
    if failed > 0 {
        return Err(Failure::Other(format!(
            "{failed} of {} measurements missed their target",
            rows.len()
        )));
    }
    Ok(())
}

/// Peak RSS of a fresh `grain __bench-load` process.
struct FreshPeaks {
    /// After loading the snapshot.
    load: u64,
    /// After also building the search index.
    with_search: u64,
}

/// The hidden subcommand that measures a fresh load.
pub const LOAD_CHILD_COMMAND: &str = "__bench-load";

/// Run `grain __bench-load <snapshot>` and read the peaks it prints.
fn fresh_load_peaks(snap: &Path) -> Result<FreshPeaks, Failure> {
    let exe = std::env::current_exe()
        .map_err(|e| Failure::Other(format!("couldn't find the grain binary: {e}")))?;
    let out = Command::new(&exe)
        .arg(LOAD_CHILD_COMMAND)
        .arg(snap)
        .stdin(Stdio::null())
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| Failure::Other(format!("couldn't run {}: {e}", exe.display())))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let field = |key: &str| -> Option<u64> {
        text.split_whitespace()
            .find_map(|w| w.strip_prefix(key)?.strip_prefix('=')?.parse().ok())
    };
    match (out.status.success(), field("load"), field("search")) {
        (true, Some(load), Some(with_search)) => Ok(FreshPeaks { load, with_search }),
        _ => Err(Failure::Other(format!(
            "the snapshot load process failed ({}): {}",
            out.status,
            text.trim()
        ))),
    }
}

/// `grain __bench-load <snapshot>`: load the snapshot, print the peak RSS,
/// build the search index, print the peak RSS again, as
/// `load=<bytes> search=<bytes>`.
pub fn load_child(snap: &Path) -> Result<(), Failure> {
    let (index, _) = snapshot::load(snap)?;
    let load = peak_rss();
    let search = SearchIndex::build(&index);
    let with_search = peak_rss();
    std::hint::black_box((&index, &search));
    println!("load={load} search={with_search}");
    Ok(())
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// The `p`th percentile (nearest rank) of `values`; 0 when empty.
fn percentile(values: &mut [f64], p: usize) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(f64::total_cmp);
    let rank = (values.len() * p).div_ceil(100).max(1);
    values[rank - 1]
}

/// Heap bytes of `index` without allocator slack: the node array, the name
/// bytes and one `u32` offset per name.
fn index_heap_bytes(index: &Index) -> u64 {
    let nodes = index.len() as u64;
    let names: u64 = index.ids().map(|id| index.name(id).len() as u64).sum();
    nodes * std::mem::size_of::<Node>() as u64 + names + (nodes + 1) * 4
}

/// Peak resident set size of this process, in bytes.
fn peak_rss() -> u64 {
    use nix::sys::resource::{getrusage, UsageWho};
    let max_rss = getrusage(UsageWho::RUSAGE_SELF).map_or(0, |u| u.max_rss());
    let max_rss = u64::try_from(max_rss).unwrap_or(0);
    // `ru_maxrss` is in bytes on macOS and in kilobytes elsewhere.
    if cfg!(target_os = "macos") {
        max_rss
    } else {
        max_rss * 1024
    }
}

/// Drop the file cache with `purge`, so the scan is cold. True when it
/// worked; it needs root, so as a normal user the scan is warm.
fn purge() -> bool {
    Command::new("/usr/sbin/purge")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Every prefix of each query, as typed one key at a time, plus filters.
/// Generated names look like `d03/d17/d05/f0123456.bin`.
fn keystrokes() -> Vec<String> {
    let typed = ["f0123456.bin", "d03/d17/f01", "0042", "bin ext:bin"];
    let whole = [
        ">1mb",
        ">3mb ext:bin",
        "ext:bin",
        "kind:other",
        "kind:caches",
        "older:1y",
        "f00 >2mb",
        "zzz",
        "f9999999",
        "/d01/",
        "d31/",
    ];
    let mut out: Vec<String> = typed
        .iter()
        .flat_map(|q| {
            q.char_indices()
                .map(|(i, c)| q[..i + c.len_utf8()].to_owned())
                .collect::<Vec<_>>()
        })
        .collect();
    out.extend(whole.iter().map(|q| (*q).to_owned()));
    out
}

/// `~/Library/Caches/Grain/bench-tree`.
fn kept_tree_dir() -> Result<PathBuf, Failure> {
    match std::env::home_dir() {
        Some(home) if home.is_absolute() => Ok(home.join("Library/Caches/Grain/bench-tree")),
        _ => Err(Failure::Other(
            "no home directory for --keep; run without it".into(),
        )),
    }
}

/// The marker next to the kept tree that says what it holds.
fn marker(dir: &Path) -> PathBuf {
    dir.with_file_name("bench-tree.files")
}

fn marker_text(files: usize) -> String {
    format!("files={files} fanout={FANOUT}\n")
}

/// Make sure `dir` holds the tree for `files`: reuse it when the marker
/// matches, else (re)generate it. True when it was reused.
fn prepare_kept_tree(ctx: &Ctx, dir: &Path, files: usize) -> Result<bool, Failure> {
    let mark = marker(dir);
    let want = marker_text(files);
    if dir.is_dir() && fs::read_to_string(&mark).is_ok_and(|s| s == want) {
        ctx.note(&format!("Reusing the bench tree in {}", dir.display()));
        return Ok(true);
    }
    let io = |what: &str, p: &Path, e: std::io::Error| {
        Failure::Other(format!("couldn't {what} {}: {e}", p.display()))
    };
    // Only Grain's own bench tree is ever removed.
    let _ = fs::remove_file(&mark);
    if dir.exists() {
        fs::remove_dir_all(dir).map_err(|e| io("remove the old bench tree", dir, e))?;
    }
    generate(ctx, dir, files)?;
    fs::write(&mark, want).map_err(|e| io("write", &mark, e))?;
    Ok(false)
}

/// Generate the sparse tree for `files` in `dir`.
fn generate(ctx: &Ctx, dir: &Path, files: usize) -> Result<(), Failure> {
    ctx.note(&format!(
        "Generating {} sparse files in {}",
        fmt_count(files as u64),
        dir.display()
    ));
    let t = Instant::now();
    fs::create_dir_all(dir)
        .map_err(|e| Failure::Other(format!("couldn't create {}: {e}", dir.display())))?;
    // The test kit panics on I/O errors; report one as a failure instead.
    catch_unwind(AssertUnwindSafe(|| {
        testkit::generate_tree(dir, files, FANOUT)
    }))
    .map_err(|_| Failure::Other("couldn't generate the bench tree".into()))?;
    ctx.note(&format!("Generated in {:.1} s", t.elapsed().as_secs_f64()));
    Ok(())
}

/// One line of the result table.
struct Row {
    measure: String,
    value: String,
    target: String,
    pass: bool,
}

fn fmt_ms(v: f64) -> String {
    if v >= 1000.0 {
        format!("{:.2} s", v / 1000.0)
    } else if v >= 10.0 {
        format!("{v:.0} ms")
    } else {
        format!("{v:.2} ms")
    }
}

fn fmt_mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1e6)
}

fn rows(m: &Metrics, d: &Details) -> Vec<Row> {
    let scale = d.files.max(TARGET_FILES) as f64 / TARGET_FILES as f64;
    let scan_target = SCAN_TARGET_MS * scale;
    let rss_target = RSS_BYTES_PER_NODE * d.nodes.max(TARGET_FILES);
    let timed = |measure: String, value: f64, target: f64| Row {
        measure,
        value: fmt_ms(value),
        target: format!("< {}", fmt_ms(target)),
        pass: value < target,
    };
    vec![
        timed(
            format!("Scan ({})", if d.cold { "cold" } else { "warm" }),
            m.scan_ms,
            scan_target,
        ),
        timed(
            "Snapshot load".into(),
            m.snapshot_load_ms,
            SNAPSHOT_LOAD_TARGET_MS,
        ),
        Row {
            measure: "Peak RSS, fresh load".into(),
            value: fmt_mb(m.peak_rss_bytes),
            target: format!("< {}", fmt_mb(rss_target)),
            pass: m.peak_rss_bytes < rss_target,
        },
        timed("Search p95".into(), m.search_p95_ms, SEARCH_TARGET_MS),
        timed(
            format!("Layout, {} blocks", fmt_count(d.layout_blocks as u64)),
            m.layout_ms,
            LAYOUT_TARGET_MS,
        ),
    ]
}

fn render(m: &Metrics, rows: &[Row], d: &Details) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Bench tree  {} ({} files, {} nodes, {})",
        d.tree.display(),
        fmt_count(d.files),
        fmt_count(d.nodes),
        if d.reused { "reused" } else { "generated" }
    );
    let _ = writeln!(out);
    let w = rows
        .iter()
        .map(|r| r.measure.chars().count())
        .chain(["Measure".len()])
        .max()
        .unwrap_or(0);
    let _ = writeln!(
        out,
        "{:<w$}  {:>9}  {:>10}  Result",
        "Measure", "Value", "Target"
    );
    for r in rows {
        let _ = writeln!(
            out,
            "{:<w$}  {:>9}  {:>10}  {}",
            r.measure,
            r.value,
            r.target,
            if r.pass { "PASS" } else { "FAIL" }
        );
    }
    let _ = writeln!(out);
    // Fixed costs dominate a small tree, so only a large one is scaled up.
    let per_node = |bytes: u64| {
        let b = bytes as f64 / d.nodes.max(1) as f64;
        if d.nodes >= TARGET_FILES {
            format!(
                "{b:.0} B per node, about {} at 5M nodes",
                fmt_mb((b * 5e6) as u64)
            )
        } else {
            format!("{b:.0} B per node")
        }
    };
    let _ = writeln!(
        out,
        "Index in memory: {}, {}.",
        fmt_mb(d.index_bytes),
        per_node(d.index_bytes)
    );
    let _ = writeln!(
        out,
        "Scan peak RSS: {}, {} (scan only: {}).",
        fmt_mb(m.scan_peak_rss_bytes),
        per_node(m.scan_peak_rss_bytes),
        fmt_mb(d.rss_after_scan)
    );
    let _ = writeln!(
        out,
        "Load peak RSS (fresh process, snapshot load only): {}, {}.",
        fmt_mb(m.peak_rss_bytes),
        per_node(m.peak_rss_bytes)
    );
    let _ = writeln!(
        out,
        "Fresh load with the search index ({}, built in {}): {}, {}.",
        fmt_mb(d.search_heap),
        fmt_ms(ms(d.search_build)),
        fmt_mb(d.peak_rss_with_search),
        per_node(d.peak_rss_with_search)
    );
    let _ = writeln!(
        out,
        "Snapshot {} saved in {}. Search: {} queries x {SEARCH_RUNS} runs. Layout: the {} largest files by logical size, median of {LAYOUT_RUNS} runs.",
        fmt_mb(d.snapshot_bytes),
        fmt_ms(ms(d.snapshot_save)),
        d.search_queries,
        fmt_count(d.layout_items as u64)
    );
    if !d.cold {
        let _ = writeln!(
            out,
            "The scan is warm: `purge` needs root to drop the file cache."
        );
    }
    out
}
