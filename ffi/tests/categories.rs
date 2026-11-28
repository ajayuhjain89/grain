//! Your category rules over the FFI (stage 3c Task 10): saving rules moves
//! bytes on the map and in the sidebar, rules survive a restart, the live
//! preview equals what a save moves, "What's still in Other" shrinks after
//! "Put in…", refused targets, and no Suggestions or Junk files row
//! changes. Run with the `test-hooks` feature: `cargo test -p grain-ffi
//! --features test-hooks --test categories`.
//!
//! Nothing here reads outside the fixtures.

use grain_core::classify::Category;
use grain_core::testkit::Fixture;
use grain_ffi::{
    CategoryRuleRec, Engine, EngineConfig, FfiError, FilterSpec, LayoutRequest, Lens, RuleKindRec,
};
use std::path::Path;
use std::sync::Arc;

const MB: u64 = 1_000_000;

/// A fixture home (the engine's home is its root) with its snapshot loaded.
struct World {
    f: Fixture,
    data: tempfile::TempDir,
    engine: Arc<Engine>,
}

impl World {
    fn new(build: impl FnOnce(&mut Fixture)) -> World {
        let mut f = Fixture::new_in(Path::new(env!("CARGO_TARGET_TMPDIR")));
        build(&mut f);
        let data = tempfile::tempdir().unwrap();
        save_snapshot(&f, data.path());
        let engine = start(&f, data.path());
        World { f, data, engine }
    }

    fn path(&self, rel: &str) -> String {
        format!("{}/{rel}", self.f.root().to_string_lossy())
    }

    fn shown(&self, c: Category) -> u64 {
        self.engine.disk().unwrap().category_bytes[c.index()]
    }

    /// The Type root's block for `c` (0 when it has none).
    fn block(&self, c: Category) -> u64 {
        let view = self.engine.root_view(Lens::Type).unwrap();
        self.engine
            .layout(LayoutRequest {
                view,
                w: 1200.0,
                h: 800.0,
                show_free: true,
                filter: FilterSpec::default(),
            })
            .unwrap()
            .into_iter()
            .find(|b| b.key == 1000 + u64::from(c as u8))
            .map_or(0, |b| b.bytes)
    }
}

/// An engine over `f` with `data` as its data dir, its snapshot loaded.
fn start(f: &Fixture, data: &Path) -> Arc<Engine> {
    let tools = data.join("no-tools");
    std::fs::create_dir_all(&tools).unwrap();
    let engine = Engine::new(EngineConfig {
        data_dir: Some(data.to_string_lossy().into_owned()),
        fixture_root: Some(f.root().to_string_lossy().into_owned()),
        tool_path: Some(tools.to_string_lossy().into_owned()),
        demo: false,
    })
    .unwrap();
    engine
        .debug_set_home(Some(f.root().to_string_lossy().into_owned()))
        .unwrap();
    engine.debug_assume_writable().unwrap();
    engine.load_snapshot().unwrap().expect("a snapshot");
    engine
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

fn rule(id: &str, kind: RuleKindRec, value: &str, target: Category) -> CategoryRuleRec {
    CategoryRuleRec {
        id: id.into(),
        kind,
        value: value.into(),
        target: target as u8,
        subgroup: None,
        moves: 0,
    }
}

fn mixed(f: &mut Fixture) {
    f.file("Work/Renders/a.bin", 3 * MB);
    f.file("Work/Renders/b.bin", 2 * MB);
    f.file("Documents/report.pdf", MB);
    f.file("misc/thing.xyz", 4 * MB);
    f.file("misc/other.xyz", MB);
}

#[test]
fn set_rules_moves_bytes_in_the_map_and_sidebar_totals() {
    let w = World::new(mixed);
    let page = w.engine.category_rules().unwrap();
    assert!(page.rules.is_empty());
    assert_eq!(page.notice, None);
    assert!(page.targets.contains(&(Category::Videos as u8)));
    assert!(!page.targets.contains(&(Category::MacOS as u8)));
    let (videos, other) = (w.shown(Category::Videos), w.shown(Category::Other));
    let (videos_block, other_block) = (w.block(Category::Videos), w.block(Category::Other));

    let mut r = rule(
        "",
        RuleKindRec::FolderIs,
        "~/Work/Renders/",
        Category::Videos,
    );
    r.subgroup = Some("Renders".into());
    let page = w.engine.set_category_rules(vec![r]).unwrap();
    assert_eq!(page.rules.len(), 1);
    let saved = &page.rules[0];
    assert!(!saved.id.is_empty(), "an id is given");
    assert_eq!(saved.subgroup.as_deref(), Some("Renders"));
    let moved = saved.moves;
    assert!(moved >= 5 * MB, "{moved}");

    assert_eq!(w.shown(Category::Videos), videos + moved);
    assert_eq!(w.shown(Category::Other), other - moved);
    assert_eq!(w.block(Category::Videos), videos_block + moved);
    assert_eq!(w.block(Category::Other), other_block - moved);

    // Deleting the rule puts everything back.
    let page = w.engine.set_category_rules(Vec::new()).unwrap();
    assert!(page.rules.is_empty());
    assert_eq!(w.shown(Category::Videos), videos);
    assert_eq!(w.block(Category::Other), other_block);
}

#[test]
fn rules_survive_a_restart() {
    let w = World::new(mixed);
    let other = w.shown(Category::Other);
    let mut r = rule(
        "ext",
        RuleKindRec::ExtensionIs,
        ".XYZ, bin",
        Category::Archives,
    );
    r.subgroup = Some("Mine".into());
    let page = w.engine.set_category_rules(vec![r]).unwrap();
    let moved = page.rules[0].moves;
    assert!(moved >= 10 * MB, "{moved}");
    assert_eq!(page.rules[0].value, "xyz, bin");
    let mode = std::fs::metadata(w.data.path().join("category-rules.json"))
        .map(|m| std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o777)
        .unwrap();
    assert_eq!(mode, 0o600);

    let again = start(&w.f, w.data.path());
    let page = again.category_rules().unwrap();
    assert_eq!(page.rules.len(), 1);
    assert_eq!(page.rules[0].id, "ext");
    assert_eq!(page.rules[0].kind, RuleKindRec::ExtensionIs);
    assert_eq!(page.rules[0].subgroup.as_deref(), Some("Mine"));
    assert_eq!(page.rules[0].moves, moved);
    assert_eq!(
        again.disk().unwrap().category_bytes[Category::Other.index()],
        other - moved
    );
}

#[test]
fn preview_matches_after_save() {
    let w = World::new(mixed);
    let candidate = rule("x", RuleKindRec::ExtensionIs, "xyz", Category::Documents);
    let preview = w.engine.preview_rule(candidate.clone()).unwrap();
    assert_eq!(preview.files, 2);
    assert!(preview.bytes >= 5 * MB);
    assert_eq!(preview.from.len(), 1);
    assert_eq!(preview.from[0].category, Category::Other as u8);
    assert_eq!(preview.from[0].bytes, preview.bytes);

    let page = w
        .engine
        .set_category_rules(vec![candidate.clone()])
        .unwrap();
    assert_eq!(page.rules[0].moves, preview.bytes);
    // Previewing the saved rule again (an edit of itself) says the same.
    let after = w.engine.preview_rule(candidate).unwrap();
    assert_eq!((after.bytes, after.files), (preview.bytes, preview.files));
    // A half-typed rule previews nothing rather than failing.
    let empty = w
        .engine
        .preview_rule(rule("y", RuleKindRec::NameContains, "  ", Category::Audio))
        .unwrap();
    assert_eq!((empty.bytes, empty.files), (0, 0));
}

#[test]
fn other_report_shrinks_after_put_in() {
    let w = World::new(mixed);
    let report = w.engine.other_report().unwrap();
    assert_eq!(report.used_bytes, w.engine.disk().unwrap().used);
    assert!(report.other_bytes >= 10 * MB);
    let misc = report
        .folders
        .iter()
        .find(|f| f.path == w.path("misc"))
        .unwrap_or_else(|| panic!("misc listed: {report:#?}"))
        .clone();
    assert!(misc.bytes >= 5 * MB);
    assert!(report.extensions.iter().any(|e| e.ext == "xyz"));
    assert_eq!(
        w.engine.node_path(misc.node).unwrap(),
        w.path("misc"),
        "the folder's ref names it"
    );

    // "Put in…" Archives: a Folder is rule on that folder.
    let put = rule("put", RuleKindRec::FolderIs, &misc.path, Category::Archives);
    w.engine.set_category_rules(vec![put]).unwrap();
    let after = w.engine.other_report().unwrap();
    assert_eq!(after.other_bytes, report.other_bytes - misc.bytes);
    assert!(!after.folders.iter().any(|f| f.path == misc.path));
    assert!(!after.extensions.iter().any(|e| e.ext == "xyz"));
}

#[test]
fn invalid_target_is_refused() {
    let w = World::new(mixed);
    let ok = rule("ok", RuleKindRec::NameContains, "thing", Category::Audio);
    w.engine.set_category_rules(vec![ok.clone()]).unwrap();
    let other = w.shown(Category::Other);
    for target in [Category::MacOS as u8, Category::Unattributed as u8, 0, 200] {
        let mut bad = rule("bad", RuleKindRec::FolderIs, "~/misc", Category::Audio);
        bad.target = target;
        assert!(
            matches!(
                w.engine.set_category_rules(vec![ok.clone(), bad.clone()]),
                Err(FfiError::Invalid { .. })
            ),
            "target {target}"
        );
        assert!(matches!(
            w.engine.preview_rule(bad),
            Err(FfiError::Invalid { .. })
        ));
    }
    // Empty values and repeated ids are refused too.
    let empty = rule("e", RuleKindRec::ExtensionIs, " , .", Category::Audio);
    assert!(matches!(
        w.engine.set_category_rules(vec![empty]),
        Err(FfiError::Invalid { .. })
    ));
    assert!(matches!(
        w.engine.set_category_rules(vec![ok.clone(), ok.clone()]),
        Err(FfiError::Invalid { .. })
    ));
    // Nothing changed: the saved rule and its effect stay.
    let page = w.engine.category_rules().unwrap();
    assert_eq!(page.rules.len(), 1);
    assert_eq!(page.rules[0].id, "ok");
    assert_eq!(w.shown(Category::Other), other);
}

/// An idle Rust project at `rel`: git untouched for 200 days, with build
/// output (`projects.build_output`, safe) of `bytes`.
fn idle_project(f: &Fixture, rel: &str, bytes: u64) {
    f.project(rel, "Cargo.toml");
    f.file_aged(&format!("{rel}/.git/HEAD"), 20, 200);
    f.file_aged(&format!("{rel}/.git/index"), 100, 200);
    f.file_aged(&format!("{rel}/target/debug/app"), bytes, 1);
    f.file_aged(&format!("{rel}/src/main.rs"), 1_000, 200);
}

#[test]
fn rules_change_no_suggestion_or_junk_row() {
    let w = World::new(|f| {
        idle_project(f, "Code/app", 2 * MB);
        f.file("Library/Caches/com.example.app/cache.db", 3 * MB);
        f.file("Docs/report.pdf", 90_000);
    });
    let suggestions = w.engine.suggestions().unwrap();
    assert!(
        suggestions
            .rows
            .iter()
            .any(|r| r.id.starts_with("projects.build_output:")),
        "{suggestions:#?}"
    );
    let junk = w.engine.junk_findings().unwrap();
    let projects = w.shown(Category::Projects);

    let rules = vec![
        rule("code", RuleKindRec::FolderIs, "~/Code", Category::Documents),
        rule(
            "caches",
            RuleKindRec::FolderIs,
            "~/Library/Caches",
            Category::Documents,
        ),
        rule(
            "target",
            RuleKindRec::NameContains,
            "target",
            Category::Photos,
        ),
        rule("db", RuleKindRec::ExtensionIs, "db, rs", Category::Videos),
    ];
    let page = w.engine.set_category_rules(rules).unwrap();
    assert!(page.rules[0].moves > 0, "{page:#?}");
    assert!(w.shown(Category::Projects) < projects, "the rules show");

    assert_eq!(w.engine.suggestions().unwrap().rows, suggestions.rows);
    assert_eq!(w.engine.junk_findings().unwrap(), junk);
}

#[test]
fn a_rules_save_keeps_an_idle_duplicate_check() {
    // Two identical files (Fixture fills by size, so same size = same bytes).
    let w = World::new(|f| {
        f.file("Documents/a.dmg", 3 * MB);
        f.file("Downloads/a.dmg", 3 * MB);
        f.file("Downloads/other.txt", 10);
    });
    assert!(w.engine.debug_wait_dupes().unwrap());
    let before = w.engine.duplicates().unwrap();
    assert_eq!(before.groups.len(), 1, "{before:#?}");
    let runs = w.engine.debug_dupes_runs().unwrap();
    let r = rule(
        "r",
        RuleKindRec::FolderIs,
        "~/Downloads",
        Category::Documents,
    );
    w.engine.set_category_rules(vec![r]).unwrap();
    assert!(w.engine.debug_wait_dupes().unwrap());
    // The check reads built-in values only: nothing was hashed again.
    assert_eq!(w.engine.debug_dupes_runs().unwrap()[0], runs[0]);
    let after = w.engine.duplicates().unwrap();
    assert_eq!(after.groups.len(), 1);
    assert_eq!(after.groups[0].key, before.groups[0].key);
    w.engine.set_category_rules(Vec::new()).unwrap();
    assert_eq!(w.engine.debug_dupes_runs().unwrap()[0], runs[0]);
}
