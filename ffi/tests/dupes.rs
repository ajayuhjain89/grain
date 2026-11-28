//! Duplicates over the FFI (stage 3c Task 9): the background check per
//! generation, the page, keepers, strategies, Keep and Not now, the trash
//! plan, the personal-file reads through `needs_content`, and duplicates in
//! the combined totals, against fixture homes. Run with the `test-hooks`
//! feature: `cargo test -p grain-ffi --features test-hooks --test dupes`.
//!
//! Nothing here reads outside the fixtures.

use grain_core::testkit::Fixture;
use grain_ffi::{
    CategoryRec, ContentRec, DupeGroupRow, DupeKindRec, DupeStrategyRec, DupesPage, Engine,
    EngineConfig, FfiError, KindRec, PersonalRec, TextHitsRec,
};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

const MB: u64 = 1_000_000;
const DAY: u64 = 86_400;
const CHANGED: &str = "The copy Grain was keeping changed — checked again";

/// A fixture home (the engine's home is its root) with its snapshot
/// loaded and the first check done.
struct World {
    f: Fixture,
    _data: tempfile::TempDir,
    engine: Arc<Engine>,
}

/// `bytes` bytes of a pattern that starts with `seed`, so files of one
/// seed are copies and files of two seeds never are.
fn write(root: &Path, rel: &str, bytes: u64, seed: u8, days_old: u64) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    let body: Vec<u8> = (0..bytes)
        .map(|i| seed.wrapping_add((i % 251) as u8))
        .collect();
    std::fs::write(&p, body).unwrap();
    let when = SystemTime::now() - Duration::from_secs(days_old * DAY);
    std::fs::File::options()
        .write(true)
        .open(&p)
        .unwrap()
        .set_modified(when)
        .unwrap();
}

impl World {
    /// `files`: (relative path, bytes, seed, days old).
    fn new(files: &[(&str, u64, u8, u64)]) -> World {
        World::with(files, None, |_| {})
    }

    /// [`World::new`], with a rule pack in the data dir and `before` called
    /// on the engine before its first load.
    fn with(
        files: &[(&str, u64, u8, u64)],
        rules: Option<&str>,
        before: impl FnOnce(&Engine),
    ) -> World {
        let f = Fixture::new_in(Path::new(env!("CARGO_TARGET_TMPDIR")));
        for (rel, bytes, seed, days) in files {
            write(f.root(), rel, *bytes, *seed, *days);
        }
        let data = tempfile::tempdir().unwrap();
        save_snapshot(&f, data.path());
        if let Some(r) = rules {
            std::fs::create_dir_all(data.path().join("rules")).unwrap();
            std::fs::write(data.path().join("rules/test.toml"), r).unwrap();
        }
        let tools = data.path().join("no-tools");
        std::fs::create_dir_all(&tools).unwrap();
        let engine = Engine::new(EngineConfig {
            data_dir: Some(data.path().to_string_lossy().into_owned()),
            fixture_root: Some(f.root().to_string_lossy().into_owned()),
            tool_path: Some(tools.to_string_lossy().into_owned()),
            demo: false,
        })
        .unwrap();
        engine
            .debug_set_home(Some(f.root().to_string_lossy().into_owned()))
            .unwrap();
        engine.debug_assume_writable().unwrap();
        before(&engine);
        engine.load_snapshot().unwrap().expect("a snapshot");
        World {
            f,
            _data: data,
            engine,
        }
    }

    fn path(&self, rel: &str) -> String {
        format!("{}/{rel}", self.f.root().to_string_lossy())
    }

    fn wait(&self) {
        assert!(
            self.engine.debug_wait_dupes().unwrap(),
            "the check never ended"
        );
    }

    /// The page once the check is done.
    fn page(&self) -> DupesPage {
        self.wait();
        self.engine.duplicates().unwrap()
    }

    fn generation(&self) -> u64 {
        self.engine.debug_generation().unwrap()
    }
}

fn save_snapshot(f: &Fixture, data: &Path) {
    let result = grain_core::scan::scan(
        &grain_core::scan::ScanOptions::new(f.root()),
        &grain_core::scan::NoProgress,
        &grain_core::scan::CancelToken::new(),
    )
    .unwrap();
    grain_core::index::snapshot::save(&result.index, 7, &data.join("snapshots/fixture.bin"))
        .unwrap();
}

fn wait_until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < deadline, "never: {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// The group whose copies include one ending in `suffix`.
fn group<'a>(page: &'a DupesPage, suffix: &str) -> &'a DupeGroupRow {
    page.groups
        .iter()
        .find(|g| g.copies.iter().any(|c| c.path.ends_with(suffix)))
        .unwrap_or_else(|| panic!("no group with {suffix}: {page:#?}"))
}

fn keeper_path(g: &DupeGroupRow) -> &str {
    &g.copies.iter().find(|c| c.keeps).unwrap().path
}

fn clean_text() -> ContentRec {
    ContentRec {
        text_hits: Some(TextHitsRec::default()),
        readable: true,
        ..ContentRec::default()
    }
}

fn statement_text() -> ContentRec {
    ContentRec {
        text_hits: Some(TextHitsRec {
            strong_terms: vec![CategoryRec::Financial],
            ..TextHitsRec::default()
        }),
        readable: true,
        ..ContentRec::default()
    }
}

/// A rule pack that suggests every `.dmg` directly in Downloads.
const DOWNLOADS_RULE: &str = r#"
pack = "Test"

[[rule]]
id = "test.downloads_bins"
title = "Downloaded bins"
safety = "review"
explanation = "Test files."
consequence = "They are gone."
comes_back = "no"
evidence = ["rule"]
stays = "Everything else"
action = "trash"
match = { path_glob = "~/Downloads/*.dmg" }
"#;

#[test]
fn duplicates_page_has_one_keeper_per_group() {
    let w = World::new(&[
        ("Documents/a.dmg", 2 * MB, 1, 10),
        ("Downloads/a.dmg", 2 * MB, 1, 5),
        ("Desktop/a copy.dmg", 2 * MB, 1, 5),
        ("Movies/b.dmg", 3 * MB / 2, 2, 10),
        ("Downloads/b.dmg", 3 * MB / 2, 2, 10),
        // Same size as b, other content: never a copy.
        ("Music/c.dmg", 3 * MB / 2, 3, 10),
    ]);
    let page = w.page();
    assert!(!page.status.checking);
    assert_eq!(page.status.percent, 100);
    assert_eq!(page.groups.len(), 2, "{page:#?}");
    let gen = w.generation();
    for g in &page.groups {
        assert_eq!(g.kind, DupeKindRec::File);
        assert_eq!(g.personal, PersonalRec::Clear);
        assert_eq!(g.copies.iter().filter(|c| c.keeps).count(), 1);
        for c in &g.copies {
            assert_eq!(c.node.generation, gen);
            assert_eq!(c.can_remove, !c.keeps);
            // Read and not personal: every removable copy starts ticked;
            // the keeper never is.
            assert_eq!(c.ticked, !c.keeps, "{c:?}");
        }
        assert!(g.frees >= g.bytes_each * (g.copies.len() as u64 - 1) / 2);
    }
    // Largest first.
    assert!(page.groups[0].frees >= page.groups[1].frees);
    let a = group(&page, "Documents/a.dmg");
    assert_eq!(a.copies.len(), 3);
    assert_eq!(a.bytes_each, 2 * MB);
    assert_eq!(a.name, "a.dmg");
    assert_eq!(keeper_path(a), w.path("Documents/a.dmg"));
    assert_eq!(
        keeper_path(group(&page, "Movies/b.dmg")),
        w.path("Movies/b.dmg")
    );
    assert!(!page
        .groups
        .iter()
        .any(|g| g.copies.iter().any(|c| c.path.ends_with("c.dmg"))));
    let frees: u64 = page.groups.iter().map(|g| g.frees).sum();
    assert_eq!(page.totals.reclaimable, frees);
    assert!(page.similar.is_empty());
}

#[test]
fn status_reports_progress_then_done() {
    let w = World::with(
        &[
            ("Documents/a.dmg", 2 * MB, 1, 10),
            ("Downloads/a.dmg", 2 * MB, 1, 5),
        ],
        None,
        |e| e.debug_hold_dupes(true, false).unwrap(),
    );
    let held = w.engine.dupes_status().unwrap();
    assert!(held.checking);
    assert!(held.percent < 100);
    // While the first check runs: no groups yet, said so.
    let page = w.engine.duplicates().unwrap();
    assert!(page.groups.is_empty());
    assert!(page.status.checking);
    w.engine.debug_hold_dupes(false, false).unwrap();
    w.wait();
    let done = w.engine.dupes_status().unwrap();
    assert!(!done.checking);
    assert_eq!(done.percent, 100);
    assert_eq!(done.unreadable, 0);
    assert!(done.stamp > held.stamp, "{held:?} → {done:?}");
    assert_eq!(w.engine.duplicates().unwrap().groups.len(), 1);
}

#[test]
fn unread_copies_are_requested_by_needs_content_and_untick_until_read() {
    let w = World::new(&[
        ("Documents/notes.pdf", 2 * MB, 4, 10),
        ("Downloads/notes.pdf", 2 * MB, 4, 5),
    ]);
    let page = w.page();
    let g = group(&page, "Documents/notes.pdf");
    assert_eq!(g.personal, PersonalRec::Checking);
    assert!(g.copies.iter().all(|c| !c.ticked), "{g:#?}");
    let before = page.status.stamp;

    // Pass 2 is asked to read one copy (they are the same bytes), as a
    // document, after smart's own requests (none here).
    let asked = w.engine.needs_content(100).unwrap();
    let ours: Vec<_> = asked
        .iter()
        .filter(|r| r.path.ends_with("notes.pdf"))
        .collect();
    assert_eq!(ours.len(), 1, "{asked:#?}");
    assert_eq!(ours[0].kind, KindRec::Documents);
    let m = std::fs::metadata(&ours[0].path).unwrap();
    assert_eq!((ours[0].key.inode, ours[0].key.size), (m.ino(), m.len()));

    w.engine.put_content(ours[0].key, clean_text()).unwrap();
    // The next ask applies it.
    let again = w.engine.needs_content(100).unwrap();
    assert!(
        !again.iter().any(|r| r.path.ends_with("notes.pdf")),
        "{again:#?}"
    );
    let page = w.engine.duplicates().unwrap();
    let g = group(&page, "Documents/notes.pdf");
    assert_eq!(g.personal, PersonalRec::Clear);
    assert!(g.copies.iter().all(|c| c.ticked != c.keeps), "{g:#?}");
    assert!(page.status.stamp > before);
    // A usage pass that didn't collect the copy keeps its record (and what
    // was read) while the file is still in the index.
    w.engine.end_usage_pass().unwrap();
    let page = w.engine.duplicates().unwrap();
    assert_eq!(
        group(&page, "Documents/notes.pdf").personal,
        PersonalRec::Clear
    );
}

#[test]
fn personal_copy_keeps_the_group_unticked() {
    let w = World::new(&[
        ("Documents/scan.pdf", 2 * MB, 5, 10),
        ("Downloads/scan.pdf", 2 * MB, 5, 5),
        ("Desktop/scan.pdf", 2 * MB, 5, 5),
    ]);
    w.wait();
    let asked = w.engine.needs_content(100).unwrap();
    let ours: Vec<_> = asked
        .iter()
        .filter(|r| r.path.ends_with("scan.pdf"))
        .collect();
    assert_eq!(ours.len(), 1, "{asked:#?}");
    w.engine.put_content(ours[0].key, statement_text()).unwrap();
    w.engine.needs_content(100).unwrap();
    let page = w.engine.duplicates().unwrap();
    let g = group(&page, "Documents/scan.pdf");
    assert_eq!(g.personal, PersonalRec::Personal);
    assert!(g.copies.iter().all(|c| !c.ticked), "{g:#?}");
    // Still removable by hand, never the keeper.
    assert_eq!(g.copies.iter().filter(|c| c.can_remove).count(), 2);
}

#[test]
fn an_unreadable_document_type_unticks_its_group() {
    let w = World::new(&[
        // Office and iWork files the reader can't open: couldn't tell.
        ("Documents/Q3 report.numbers", 2 * MB, 1, 10),
        ("Downloads/Q3 report.numbers", 2 * MB, 1, 5),
        ("Documents/deck.pptx", 3 * MB, 2, 10),
        ("Downloads/deck.pptx", 3 * MB, 2, 5),
        ("Documents/unknown.bin", 4 * MB, 3, 10),
        ("Downloads/unknown.bin", 4 * MB, 3, 5),
        // An installer can't hold personal content: judged by name.
        ("Documents/Setup.dmg", 5 * MB, 4, 10),
        ("Downloads/Setup.dmg", 5 * MB, 4, 5),
        // Keeps Documents and Downloads themselves from matching.
        ("Downloads/other.txt", 10, 9, 10),
    ]);
    let page = w.page();
    for name in [
        "Documents/Q3 report.numbers",
        "Documents/deck.pptx",
        "Documents/unknown.bin",
    ] {
        let g = group(&page, name);
        assert_eq!(g.personal, PersonalRec::Personal, "{name}: {g:#?}");
        assert!(g.copies.iter().all(|c| !c.ticked), "{name}: {g:#?}");
        assert_eq!(g.copies.iter().filter(|c| c.can_remove).count(), 1);
    }
    let g = group(&page, "Documents/Setup.dmg");
    assert_eq!(g.personal, PersonalRec::Clear);
    assert_eq!(g.copies.iter().filter(|c| c.ticked).count(), 1);
}

#[test]
fn strategy_and_keeper_change_the_page_and_stamp() {
    let w = World::new(&[
        ("Documents/a.dmg", 2 * MB, 1, 100),
        ("Downloads/a.dmg", 2 * MB, 1, 1),
        ("Desktop/a.dmg", 2 * MB, 1, 50),
    ]);
    let page = w.page();
    assert_eq!(page.strategy, DupeStrategyRec::Recommended);
    let g = group(&page, "Documents/a.dmg").clone();
    assert_eq!(keeper_path(&g), w.path("Documents/a.dmg"));

    w.engine.set_dupe_strategy(DupeStrategyRec::Newest).unwrap();
    let newest = w.engine.duplicates().unwrap();
    assert_eq!(newest.strategy, DupeStrategyRec::Newest);
    let g2 = group(&newest, "Documents/a.dmg");
    assert_eq!(g2.key, g.key, "same members, same group");
    assert_eq!(keeper_path(g2), w.path("Downloads/a.dmg"));
    assert!(newest.status.stamp > page.status.stamp);

    // Clicking a copy makes it the keeper of its group.
    let desktop = g2
        .copies
        .iter()
        .find(|c| c.path.ends_with("Desktop/a.dmg"))
        .unwrap()
        .node;
    w.engine.set_keeper(g.key.clone(), desktop).unwrap();
    let picked = w.engine.duplicates().unwrap();
    let g3 = group(&picked, "Documents/a.dmg");
    assert_eq!(keeper_path(g3), w.path("Desktop/a.dmg"));
    assert!(g3.copies.iter().all(|c| c.ticked != c.keeps));
    assert!(picked.status.stamp > newest.status.stamp);

    // An unknown group, or a copy that isn't in it, is refused.
    assert!(matches!(
        w.engine.set_keeper("nope".into(), desktop),
        Err(FfiError::NotFound { .. })
    ));
    let other = w.engine.debug_resolve(desktop).unwrap();
    let not_member = grain_ffi::NodeRef {
        generation: desktop.generation,
        id: if other == 0 { 1 } else { 0 },
    };
    assert!(w.engine.set_keeper(g.key.clone(), not_member).is_err());
}

#[test]
fn keep_group_hides_it_but_not_from_suggestions() {
    let w = World::with(
        &[
            ("Documents/a.dmg", 2 * MB, 1, 10),
            ("Downloads/a.dmg", 2 * MB, 1, 10),
            ("Documents/b.dmg", 3 * MB / 2, 2, 10),
            ("Desktop/b.dmg", 3 * MB / 2, 2, 10),
        ],
        Some(DOWNLOADS_RULE),
        |_| {},
    );
    let page = w.page();
    assert_eq!(page.groups.len(), 2);
    let a = group(&page, "Downloads/a.dmg").key.clone();
    let b = group(&page, "Desktop/b.dmg").key.clone();
    let suggested = |w: &World| {
        w.engine
            .suggestions()
            .unwrap()
            .rows
            .iter()
            .any(|r| r.id.starts_with("test.downloads_bins:"))
    };
    assert!(suggested(&w), "the rule finds Downloads/a.dmg");

    w.engine.keep_group(a.clone()).unwrap();
    w.engine.not_now_group(b.clone()).unwrap();
    let after = w.engine.duplicates().unwrap();
    assert!(after.groups.is_empty(), "{after:#?}");
    assert_eq!(after.totals.reclaimable, 0);
    assert!(after.status.stamp > page.status.stamp);
    // The group's files are not kept as items: still suggested.
    assert!(suggested(&w));
    assert!(w.engine.rules().unwrap().kept.is_empty());
    assert!(w.engine.rules().unwrap().not_now.is_empty());
    assert_eq!(w.engine.suggestions().unwrap().duplicates.reclaimable, 0);
    assert!(matches!(
        w.engine.keep_group("nope".into()),
        Err(FfiError::NotFound { .. })
    ));
}

#[test]
fn plan_duplicates_skips_a_changed_keeper() {
    let w = World::new(&[
        ("Documents/a.dmg", 2 * MB, 1, 10),
        ("Downloads/a.dmg", 2 * MB, 1, 10),
        ("Movies/b.dmg", 3 * MB / 2, 2, 10),
        ("Downloads/b.dmg", 3 * MB / 2, 2, 10),
    ]);
    let page = w.page();
    let a = group(&page, "Documents/a.dmg").clone();
    let b = group(&page, "Movies/b.dmg").clone();
    let ticked: Vec<_> = page
        .groups
        .iter()
        .flat_map(|g| g.copies.iter().filter(|c| c.ticked).map(|c| c.node))
        .collect();
    assert_eq!(ticked.len(), 2);

    // Unchanged: both extras are planned.
    let plan = w.engine.plan_duplicates(ticked.clone()).unwrap();
    assert!(plan.skipped.is_empty(), "{plan:#?}");
    assert_eq!(plan.trash.items.len(), 2);

    // The keeper of a is touched since the check: a is skipped with the
    // reason, b goes ahead.
    let keeper = w.path("Documents/a.dmg");
    std::fs::File::options()
        .write(true)
        .open(&keeper)
        .unwrap()
        .set_modified(SystemTime::now())
        .unwrap();
    let plan = w.engine.plan_duplicates(ticked).unwrap();
    assert_eq!(plan.skipped.len(), 1, "{plan:#?}");
    assert_eq!(plan.skipped[0].group, a.key);
    assert_eq!(plan.skipped[0].reason, CHANGED);
    let planned: Vec<&str> = plan.trash.items.iter().map(|i| i.path.as_str()).collect();
    assert_eq!(planned.len(), 1);
    assert!(planned[0].ends_with("Downloads/b.dmg"), "{planned:?}");
    assert!(b.copies.iter().any(|c| c.path.ends_with("Downloads/b.dmg")));

    // The keeper itself, or every copy, is never planned.
    let keeper_ref = a.copies.iter().find(|c| c.keeps).unwrap().node;
    let plan = w.engine.plan_duplicates(vec![keeper_ref]).unwrap();
    assert!(plan.trash.items.is_empty());
    assert_eq!(plan.skipped.len(), 1);
}

#[test]
fn verify_duplicate_rechecks_the_keeper_right_before_the_move() {
    let w = World::new(&[
        ("Documents/a.dmg", 2 * MB, 1, 10),
        ("Downloads/a.dmg", 2 * MB, 1, 10),
        ("Movies/b.dmg", 3 * MB / 2, 2, 10),
        ("Downloads/b.dmg", 3 * MB / 2, 2, 10),
    ]);
    let page = w.page();
    let extra = |g: &DupeGroupRow| g.copies.iter().find(|c| c.ticked).unwrap().node;
    let a = extra(group(&page, "Documents/a.dmg"));
    let b = extra(group(&page, "Movies/b.dmg"));
    let plan = w.engine.plan_duplicates(vec![a, b]).unwrap();
    assert_eq!(plan.trash.items.len(), 2);
    // Unchanged: each copy verifies.
    assert!(w.engine.verify_duplicate(a).is_ok());
    // While the confirm sheet is open, a's kept copy is deleted: a's copy
    // never moves, b's still does.
    std::fs::remove_file(w.path("Documents/a.dmg")).unwrap();
    match w.engine.verify_duplicate(a) {
        Err(FfiError::Invalid { message }) => assert_eq!(message, CHANGED),
        other => panic!("{other:?}"),
    }
    let v = w.engine.verify_duplicate(b).unwrap();
    assert!(v.path.ends_with("Downloads/b.dmg"));
}

#[test]
fn folder_copies_are_walked_on_disk_before_a_trash() {
    let w = World::new(&[
        ("Documents/proj/src/deep/main.rs", 2 * MB, 1, 10),
        ("Documents/proj/notes.txt", 10, 2, 10),
        ("Downloads/proj/src/deep/main.rs", 2 * MB, 1, 10),
        ("Downloads/proj/notes.txt", 10, 2, 10),
        // Keeps Documents and Downloads themselves from matching.
        ("Downloads/other.txt", 10, 9, 10),
    ]);
    let page = w.page();
    let g = page
        .groups
        .iter()
        .find(|g| g.kind == DupeKindRec::Folder)
        .unwrap_or_else(|| panic!("{page:#?}"))
        .clone();
    let keeper = g.copies.iter().find(|c| c.keeps).unwrap().path.clone();
    let target = g.copies.iter().find(|c| !c.keeps).unwrap().clone();
    assert!(keeper.ends_with("Documents/proj"), "{keeper}");
    assert!(target.path.ends_with("Downloads/proj"), "{}", target.path);
    let (keeper, at) = (w.path("Documents/proj"), w.path("Downloads/proj"));
    let plan = w.engine.plan_duplicates(vec![target.node]).unwrap();
    assert!(plan.skipped.is_empty(), "{plan:#?}");
    // New work deep inside the copy to be trashed, after the scan: skipped.
    let new = Path::new(&at).join("src/deep/new.rs");
    std::fs::write(&new, b"the only copy").unwrap();
    let plan = w.engine.plan_duplicates(vec![target.node]).unwrap();
    assert!(plan.trash.items.is_empty(), "{plan:#?}");
    assert_eq!(plan.skipped.len(), 1);
    assert!(w.engine.verify_duplicate(target.node).is_err());
    std::fs::remove_file(&new).unwrap();
    // The kept copy loses a deep file after the plan: the move is refused.
    std::fs::remove_file(Path::new(&keeper).join("src/deep/main.rs")).unwrap();
    match w.engine.verify_duplicate(target.node) {
        Err(FfiError::Invalid { message }) => assert_eq!(message, CHANGED),
        other => panic!("{other:?}"),
    }
}

#[test]
fn duplicates_join_combined_totals_once() {
    let w = World::with(
        &[
            ("Documents/a.dmg", 2 * MB, 1, 10),
            // Suggested by the rule and an extra copy of a.
            ("Downloads/a.dmg", 2 * MB, 1, 10),
            // Suggested only.
            ("Downloads/solo.dmg", MB, 9, 10),
            // An extra copy only.
            ("Movies/b.dmg", 3 * MB / 2, 2, 10),
            ("Desktop/b.dmg", 3 * MB / 2, 2, 10),
        ],
        Some(DOWNLOADS_RULE),
        |_| {},
    );
    w.wait();
    assert!(w.engine.rules().unwrap().load_errors.is_empty());
    let s = w.engine.suggestions().unwrap();
    let dupes = w.engine.duplicates().unwrap();
    assert_eq!(s.duplicates, dupes.totals);
    let one = |rel: &str| std::fs::metadata(w.path(rel)).unwrap().blocks() * 512;
    let (a, solo, b) = (
        one("Downloads/a.dmg"),
        one("Downloads/solo.dmg"),
        one("Desktop/b.dmg"),
    );
    assert_eq!(s.totals.reclaimable, a + solo, "suggestions alone");
    assert_eq!(s.duplicates.reclaimable, a + b, "duplicates alone");
    // Downloads/a.bin is in both: once.
    assert_eq!(s.combined.reclaimable, a + solo + b);
}

#[test]
fn a_new_generation_cancels_and_restarts_the_check() {
    let w = World::with(
        &[
            ("Documents/a.dmg", 2 * MB, 1, 10),
            ("Downloads/a.dmg", 2 * MB, 1, 10),
        ],
        None,
        |e| e.debug_hold_dupes(true, false).unwrap(),
    );
    let first = w.generation();
    assert!(w.engine.dupes_status().unwrap().checking);
    // A rescan (here: the snapshot again) while the check waits.
    w.engine.load_snapshot().unwrap().expect("a snapshot");
    let second = w.generation();
    assert!(second > first);
    w.engine.debug_hold_dupes(false, false).unwrap();
    let page = w.page();
    let runs = w.engine.debug_dupes_runs().unwrap();
    // [started, installed, dropped]: two started, only the second's kept.
    assert_eq!(runs[0], 2, "{runs:?}");
    assert_eq!(runs[1], 1, "{runs:?}");
    assert_eq!(page.groups.len(), 1);
    assert!(page
        .groups
        .iter()
        .flat_map(|g| &g.copies)
        .all(|c| c.node.generation == second));
}

#[test]
fn stale_results_are_never_served() {
    let w = World::with(
        &[
            ("Documents/a.dmg", 2 * MB, 1, 10),
            ("Downloads/a.dmg", 2 * MB, 1, 10),
        ],
        None,
        |e| e.debug_hold_dupes(false, true).unwrap(),
    );
    let first = w.generation();
    // The first check has its groups and waits just before handing them
    // over.
    wait_until("the first check is done hashing", || {
        w.engine.debug_dupes_parked().unwrap()
    });
    // A new generation arrives; its own check waits at the start.
    w.engine.debug_hold_dupes(true, true).unwrap();
    w.engine.load_snapshot().unwrap().expect("a snapshot");
    let second = w.generation();
    assert!(second > first);
    // The old check goes on: its groups (old node ids) are dropped.
    w.engine.debug_hold_dupes(true, false).unwrap();
    wait_until("the old check drops its groups", || {
        w.engine.debug_dupes_runs().unwrap()[2] == 1
    });
    let page = w.engine.duplicates().unwrap();
    assert!(page.groups.is_empty(), "{page:#?}");
    assert!(page.status.checking);
    assert_eq!(w.engine.debug_dupes_runs().unwrap()[1], 0);
    // The new generation's own check serves its own groups.
    w.engine.debug_hold_dupes(false, false).unwrap();
    let page = w.page();
    assert_eq!(page.groups.len(), 1);
    assert!(page
        .groups
        .iter()
        .flat_map(|g| &g.copies)
        .all(|c| c.node.generation == second));
}

#[test]
fn min_size_rejects_other_values() {
    let w = World::new(&[
        ("Documents/a.dmg", 2 * MB, 1, 10),
        ("Downloads/a.dmg", 2 * MB, 1, 10),
    ]);
    assert_eq!(w.page().groups.len(), 1);
    for bad in [0, 999_999, 5 * MB, 1 << 20, 1_000_000_000] {
        assert!(
            matches!(
                w.engine.set_dupes_min_size(bad),
                Err(FfiError::Invalid { .. })
            ),
            "{bad}"
        );
    }
    w.engine.set_dupes_min_size(10 * MB).unwrap();
    assert!(w.page().groups.is_empty());
    let started = w.engine.debug_dupes_runs().unwrap()[0];
    assert!(started >= 2, "restarted");
    w.engine.set_dupes_min_size(MB).unwrap();
    assert_eq!(w.page().groups.len(), 1);
    // Remembered for the next launch, before Swift says it again.
    w.engine.set_dupes_min_size(100 * MB).unwrap();
    let data = w._data.path().to_string_lossy().into_owned();
    let again = Engine::new(EngineConfig {
        data_dir: Some(data),
        fixture_root: Some(w.f.root().to_string_lossy().into_owned()),
        tool_path: None,
        demo: false,
    })
    .unwrap();
    again
        .debug_set_home(Some(w.f.root().to_string_lossy().into_owned()))
        .unwrap();
    again.load_snapshot().unwrap().expect("a snapshot");
    assert!(again.debug_wait_dupes().unwrap());
    assert!(again.duplicates().unwrap().groups.is_empty());
}
