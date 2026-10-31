//! Whole-tree scan tests against real temporary directories.
//!
//! Run with `cargo test -p grain-core --features testkit --test scan_integration`.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use grain_core::index::{flags, Index, NodeId};
use grain_core::scan::{
    scan, scan_with_hooks, CancelToken, NoProgress, ScanHooks, ScanOptions, ScanResult,
};
use grain_core::testkit::Fixture;
use grain_core::GrainError;

/// The fixture root as the scanner sees it (`/var` is a symlink on macOS).
fn canon(f: &Fixture) -> PathBuf {
    f.root().canonicalize().expect("canonicalize fixture root")
}

fn run(f: &Fixture) -> ScanResult {
    scan(
        &ScanOptions::new(f.root()),
        &NoProgress,
        &CancelToken::new(),
    )
    .expect("scan")
}

fn run_hooked(f: &Fixture, hooks: &ScanHooks) -> ScanResult {
    scan_with_hooks(
        &ScanOptions::new(f.root()),
        &NoProgress,
        &CancelToken::new(),
        hooks,
    )
    .expect("scan")
}

fn node(idx: &Index, path: &Path) -> NodeId {
    idx.find(path)
        .unwrap_or_else(|| panic!("{} not in index", path.display()))
}

#[test]
fn totals_match_fixture() {
    let mut f = Fixture::new();
    f.file("a/one.bin", 1_000_000)
        .file("a/b/two.bin", 1_000_000)
        .file("a/b/c/three.bin", 1_000_000);
    let r = run(&f);
    let root = r.index.node(r.index.root());
    assert_eq!(r.index.root_path(), canon(&f));
    assert_eq!(root.logical, 3_000_000);
    assert!(
        root.allocated.abs_diff(3_000_000) <= 4096 * 3,
        "allocated {}",
        root.allocated
    );
    // Root, a, a/b, a/b/c and three files.
    assert_eq!(r.index.len(), 7);
    assert!(r.skipped.is_empty(), "{:?}", r.skipped);
    assert_eq!(r.dataless_dirs, 0);
}

#[test]
fn hardlink_counted_once() {
    let mut f = Fixture::new();
    f.file("a/x.bin", 1_000_000).hardlink("a/x.bin", "b/y.bin");
    let r = run(&f);
    assert_eq!(r.index.node(r.index.root()).logical, 1_000_000);
    let dups = r
        .index
        .ids()
        .filter(|&i| r.index.node(i).has(flags::HARDLINK_DUP))
        .count();
    assert_eq!(dups, 1);
}

#[test]
fn hardlinked_flag_on_every_link() {
    let mut f = Fixture::new();
    f.file("a/x.bin", 1_000_000)
        .hardlink("a/x.bin", "b/y.bin")
        .file("c/plain.bin", 1_000);
    let r = run(&f);
    let idx = &r.index;
    let base = canon(&f);
    for rel in ["a/x.bin", "b/y.bin"] {
        assert!(
            idx.node(node(idx, &base.join(rel))).has(flags::HARDLINKED),
            "{rel}"
        );
    }
    assert!(!idx
        .node(node(idx, &base.join("c/plain.bin")))
        .has(flags::HARDLINKED));
    let dups = idx
        .ids()
        .filter(|&i| idx.node(i).has(flags::HARDLINK_DUP))
        .count();
    assert_eq!(dups, 1);
    let linked = idx
        .ids()
        .filter(|&i| idx.node(i).has(flags::HARDLINKED))
        .count();
    assert_eq!(linked, 2);
}

#[test]
fn scan_records_root_dev() {
    use std::os::unix::fs::MetadataExt;
    let mut f = Fixture::new();
    f.file("a.bin", 10);
    let r = run(&f);
    let dev = std::fs::metadata(f.root()).unwrap().dev() as i32;
    assert_eq!(r.index.root_dev(), dev);
}

#[test]
fn symlink_not_followed() {
    let mut f = Fixture::new();
    f.file("outside/big.bin", 1_000_000)
        .symlink("outside/big.bin", "inside/link");
    let inside = f.root().join("inside");
    let r = scan(&ScanOptions::new(&inside), &NoProgress, &CancelToken::new()).unwrap();
    let link = node(&r.index, &canon(&f).join("inside/link"));
    assert_eq!(
        r.index.node(link).obj_type(),
        grain_core::scan::attrs::ObjType::Symlink
    );
    let root = r.index.node(r.index.root());
    // Only the link itself (its target path) counts, never the target's data.
    assert_eq!(root.logical, r.index.node(link).logical);
    assert!(root.logical < 1_000, "logical {}", root.logical);
    assert!(root.allocated <= 4096, "allocated {}", root.allocated);
    assert_eq!(r.index.children(link).count(), 0);
}

#[test]
fn package_is_flagged_and_contents_marked_in_package() {
    let mut f = Fixture::new();
    f.file("Foo.app/Contents/MacOS/bin", 10_000)
        .file("Shared.BUNDLE/x", 10)
        .file("plain/y", 10);
    let r = run(&f);
    let base = canon(&f);
    let idx = &r.index;
    let app = idx.node(node(idx, &base.join("Foo.app")));
    assert!(app.has(flags::PACKAGE));
    assert!(!app.has(flags::IN_PACKAGE));
    for rel in [
        "Foo.app/Contents",
        "Foo.app/Contents/MacOS",
        "Foo.app/Contents/MacOS/bin",
    ] {
        let n = idx.node(node(idx, &base.join(rel)));
        assert!(n.has(flags::IN_PACKAGE), "{rel}");
        assert!(!n.has(flags::PACKAGE), "{rel}");
    }
    // Package contents are still walked for size.
    assert_eq!(app.logical, 10_000);
    // The extension match ignores case.
    assert!(idx
        .node(node(idx, &base.join("Shared.BUNDLE")))
        .has(flags::PACKAGE));
    let plain = idx.node(node(idx, &base.join("plain")));
    assert_eq!(plain.flags & (flags::PACKAGE | flags::IN_PACKAGE), 0);
}

#[test]
fn permission_denied_is_skipped_not_fatal() {
    let mut f = Fixture::new();
    f.file("open/a.bin", 1_000).unreadable_dir("locked");
    let r = run(&f);
    let locked = canon(&f).join("locked");
    assert!(r.skipped.contains(&locked), "{:?}", r.skipped);
    let n = node(&r.index, &locked);
    assert!(r.index.node(n).has(flags::SKIPPED));
    assert_eq!(r.index.children(n).count(), 0);
    assert_eq!(r.index.node(r.index.root()).logical, 1_000);
}

#[test]
fn vanished_entries_are_skipped() {
    let mut f = Fixture::new();
    f.file("gone/sub/a.bin", 1_000_000)
        .file("stays/b.bin", 1_000);
    let hooks = ScanHooks {
        remove_before_descend: Some(f.root().join("gone")),
        ..ScanHooks::default()
    };
    let r = run_hooked(&f, &hooks);
    assert!(r.skipped.is_empty(), "{:?}", r.skipped);
    let gone = node(&r.index, &canon(&f).join("gone"));
    assert_eq!(r.index.children(gone).count(), 0);
    assert!(!r.index.node(gone).has(flags::SKIPPED));
    assert_eq!(r.index.node(r.index.root()).logical, 1_000);
}

#[test]
fn does_not_cross_devices() {
    let mut f = Fixture::new();
    f.file("mnt/inner/a.bin", 1_000_000)
        .file("home/b.bin", 1_000);
    let hooks = ScanHooks {
        fake_dev: Some((f.root().join("mnt"), 0x7fff_0001)),
        ..ScanHooks::default()
    };
    let r = run_hooked(&f, &hooks);
    let mnt = node(&r.index, &canon(&f).join("mnt"));
    // The node is kept, but nothing below it is read or counted.
    assert_eq!(r.index.children(mnt).count(), 0);
    assert_eq!(r.index.node(mnt).allocated, 0);
    assert!(r.index.node(mnt).has(flags::SKIPPED));
    assert_eq!(r.index.node(r.index.root()).logical, 1_000);
    // Another volume is not an unreadable folder.
    assert!(r.skipped.is_empty(), "{:?}", r.skipped);

    // With one_device off, the same directory is descended.
    let mut opts = ScanOptions::new(f.root());
    opts.one_device = false;
    let r = scan_with_hooks(&opts, &NoProgress, &CancelToken::new(), &hooks).unwrap();
    assert_eq!(r.index.node(r.index.root()).logical, 1_001_000);
}

#[test]
fn skips_dataless_directories_without_opening() {
    let mut f = Fixture::new();
    f.file("cloud/inner/a.bin", 1_000_000)
        .file("cloud/b.bin", 1_000)
        .file("local/c.bin", 1_000);
    let hooks = ScanHooks {
        fake_dataless: vec![f.root().join("cloud")],
        ..ScanHooks::default()
    };
    let r = run_hooked(&f, &hooks);
    assert_eq!(hooks.read_dir_calls.load(Ordering::SeqCst), 0);
    assert_eq!(r.dataless_dirs, 1);
    let cloud = node(&r.index, &canon(&f).join("cloud"));
    let n = r.index.node(cloud);
    assert!(n.has(flags::DATALESS));
    assert_eq!((n.allocated, n.logical), (0, 0));
    assert_eq!(r.index.children(cloud).count(), 0);
    assert_eq!(r.index.node(r.index.root()).logical, 1_000);
    assert!(r.skipped.is_empty(), "{:?}", r.skipped);
}

#[test]
fn cancel_stops_with_cancelled() {
    let mut f = Fixture::new();
    f.file("a/b.bin", 1_000);
    let cancel = CancelToken::new();
    cancel.cancel();
    assert!(cancel.is_cancelled());
    let err = scan(&ScanOptions::new(f.root()), &NoProgress, &cancel).unwrap_err();
    assert!(matches!(err, GrainError::Cancelled), "{err:?}");
}

#[test]
fn excluded_paths_are_not_scanned() {
    let mut f = Fixture::new();
    f.file("keep/a.bin", 1_000_000)
        .file("skip/b.bin", 1_000_000)
        .file("keep/skip.bin", 1_000);
    let hooks = ScanHooks::default();
    let mut opts = ScanOptions::new(f.root());
    // Given non-canonical, as a user would type it.
    opts.excluded = vec![f.root().join("skip"), f.root().join("keep/skip.bin")];
    let r = scan_with_hooks(&opts, &NoProgress, &CancelToken::new(), &hooks).unwrap();
    let base = canon(&f);
    // Excluded paths get no node at all.
    assert_eq!(r.index.find(&base.join("skip")), None);
    assert_eq!(r.index.find(&base.join("keep/skip.bin")), None);
    assert!(r.index.find(&base.join("keep/a.bin")).is_some());
    assert_eq!(r.index.node(r.index.root()).logical, 1_000_000);
    assert!(r.skipped.is_empty(), "{:?}", r.skipped);
}

#[test]
fn missing_root_is_not_found() {
    let f = Fixture::new();
    let missing = f.root().join("nope");
    let err = scan(
        &ScanOptions::new(&missing),
        &NoProgress,
        &CancelToken::new(),
    )
    .unwrap_err();
    assert!(matches!(err, GrainError::NotFound(_)), "{err:?}");
}

#[test]
fn unreadable_root_is_permission_denied() {
    let mut f = Fixture::new();
    f.unreadable_dir("locked");
    let opts = ScanOptions::new(f.root().join("locked"));
    let err = scan(&opts, &NoProgress, &CancelToken::new()).unwrap_err();
    assert!(matches!(err, GrainError::PermissionDenied(_)), "{err:?}");
}

#[test]
fn hardlink_bytes_land_on_the_smallest_path_every_run() {
    let mut f = Fixture::new();
    f.file("b/x.bin", 1_000_000)
        .hardlink("b/x.bin", "a/y.bin")
        .hardlink("b/x.bin", "c/z.bin");
    // Plenty of sibling work so the walk order varies between runs.
    for i in 0..50 {
        f.file(&format!("pad{i:02}/f.bin"), 10);
    }
    let base = canon(&f);
    for _ in 0..10 {
        let r = run(&f);
        let idx = &r.index;
        let size = |rel: &str| idx.node(node(idx, &base.join(rel))).logical;
        assert_eq!(size("a"), 1_000_000);
        assert_eq!(size("b"), 0);
        assert_eq!(size("c"), 0);
        assert!(!idx
            .node(node(idx, &base.join("a/y.bin")))
            .has(flags::HARDLINK_DUP));
        assert!(idx
            .node(node(idx, &base.join("b/x.bin")))
            .has(flags::HARDLINK_DUP));
        assert!(idx
            .node(node(idx, &base.join("c/z.bin")))
            .has(flags::HARDLINK_DUP));
        assert_eq!(idx.node(idx.root()).logical, 1_000_000 + 50 * 10);
    }
}

/// Real mount points report their parent's dev, so only the mount status
/// stops the walk. `/System/Volumes/Data` is one; this must not walk it.
#[cfg(target_os = "macos")]
#[test]
fn mount_points_are_not_descended() {
    let r = scan(
        &ScanOptions::new("/System/Volumes"),
        &NoProgress,
        &CancelToken::new(),
    )
    .unwrap();
    let idx = &r.index;
    let data = node(idx, Path::new("/System/Volumes/Data"));
    assert_eq!(idx.children(data).count(), 0);
    assert!(idx.node(data).has(flags::SKIPPED));
    assert_eq!(idx.node(data).allocated, 0);
    // Another volume is not an unreadable folder.
    assert!(!r.skipped.contains(&PathBuf::from("/System/Volumes/Data")));
    assert!(r.elapsed.as_secs() < 5, "{:?}", r.elapsed);
}

#[test]
fn cancel_mid_scan_stops_with_cancelled() {
    let mut f = Fixture::new();
    for i in 0..100 {
        f.file(&format!("d{i:03}/sub/f.bin"), 10);
    }
    let hooks = ScanHooks {
        cancel_before_descend: Some(f.root().join("d050")),
        ..ScanHooks::default()
    };
    let cancel = CancelToken::new();
    let err =
        scan_with_hooks(&ScanOptions::new(f.root()), &NoProgress, &cancel, &hooks).unwrap_err();
    assert!(matches!(err, GrainError::Cancelled), "{err:?}");
    assert!(cancel.is_cancelled());
}

#[test]
fn per_entry_errors_reach_skipped() {
    let mut f = Fixture::new();
    f.file("d/locked.bin", 1_000)
        .file("d/vanished.bin", 1_000)
        .file("d/ok.bin", 10)
        .file("top.bin", 10);
    let hooks = ScanHooks {
        fake_errored: vec![
            (f.root().join("d/locked.bin"), libc::EACCES),
            (f.root().join("d/vanished.bin"), libc::ENOENT),
            (f.root().join("top.bin"), libc::EACCES),
        ],
        ..ScanHooks::default()
    };
    let r = run_hooked(&f, &hooks);
    let base = canon(&f);
    assert_eq!(
        r.skipped,
        vec![base.join("d/locked.bin"), base.join("top.bin")]
    );
    // Errored entries have no attributes, hence no node.
    for rel in ["d/locked.bin", "d/vanished.bin", "top.bin"] {
        assert_eq!(r.index.find(&base.join(rel)), None, "{rel}");
    }
    assert_eq!(r.index.node(r.index.root()).logical, 10);
}

/// Keeps every progress call.
#[derive(Default)]
struct Recorder(std::sync::Mutex<Vec<grain_core::scan::ScanProgress>>);

impl grain_core::scan::ProgressSink for Recorder {
    fn progress(&self, p: &grain_core::scan::ScanProgress) {
        self.0.lock().unwrap().push(p.clone());
    }
}

impl Recorder {
    fn last(&self) -> Option<grain_core::scan::ScanProgress> {
        self.0.lock().unwrap().last().cloned()
    }
}

/// A fixture outside the system temp dir: below `/private/var/folders` every
/// file falls under the "Temporary files" folder rule.
fn fixture_outside_tmp() -> Fixture {
    Fixture::new_in(Path::new(env!("CARGO_TARGET_TMPDIR")))
}

fn scan_recorded(f: &Fixture) -> (ScanResult, Recorder) {
    let rec = Recorder::default();
    let r = scan(&ScanOptions::new(f.root()), &rec, &CancelToken::new()).expect("scan");
    (r, rec)
}

#[test]
fn final_progress_has_category_bytes() {
    use grain_core::classify::Category;
    let mut f = fixture_outside_tmp();
    f.file("a.mov", 1_000_000).file("docs/b.pdf", 2_000_000);
    let (r, rec) = scan_recorded(&f);
    let last = rec.last().expect("a final progress call");
    let videos = last.category_bytes[Category::Videos.index()];
    let documents = last.category_bytes[Category::Documents.index()];
    assert!(videos.abs_diff(1_000_000) <= 8_192, "Videos {videos}");
    assert!(
        documents.abs_diff(2_000_000) <= 8_192,
        "Documents {documents}"
    );
    // Every counted byte has a category.
    assert_eq!(last.category_bytes.iter().sum::<u64>(), last.bytes);
    assert_eq!(last.bytes, r.index.node(r.index.root()).allocated);
}

#[test]
fn final_progress_files_equal_the_result() {
    let mut f = fixture_outside_tmp();
    f.file("top.bin", 10_000)
        .file("a/one.mov", 50_000)
        .file("a/b/two.pdf", 70_000)
        .file("a/b/c/three.zip", 5_000)
        .file("d/four.txt", 1);
    for i in 0..40 {
        f.file(&format!("many/f{i:02}.bin"), 4_096);
    }
    f.symlink("top.bin", "link")
        .hardlink("top.bin", "d/top-again.bin");
    let (r, rec) = scan_recorded(&f);
    let last = rec.last().expect("a final progress call");
    let files = r
        .index
        .ids()
        .filter(|&id| !r.index.node(id).is_dir())
        .count() as u64;
    assert_eq!(last.files, files);
    assert_eq!(last.bytes, r.index.node(r.index.root()).allocated);
    assert_eq!(last.category_bytes.iter().sum::<u64>(), last.bytes);
    assert_eq!(last.top_level_done, last.top_level_total);
    assert_eq!(last.top_level_total, 3);
    assert!(!last.current.is_empty());
}
