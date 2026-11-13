//! Suggestions, Junk files, rules, overrides, command plans and System Data
//! over the FFI (M3a Tasks 11–12), against fixture trees. Run with the
//! `test-hooks` feature: `cargo test -p grain-ffi --features test-hooks
//! --test reclaim`.
//!
//! Nothing here touches the real disk outside the fixtures: command rules
//! find their tools on a `PATH` of the test's own (empty, or holding a fake
//! `docker`), and Spotlight is a fake.

use grain_core::testkit::Fixture;
use grain_ffi::{
    Engine, EngineConfig, FfiError, ItemKeyRec, JunkTier, NodeRef, SafetyLevel, TrashedItem,
};
use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A fixture outside the system temp dir (`/private/var/folders` is
/// classified as caches and temp files).
fn fixture() -> Fixture {
    Fixture::new_in(Path::new(env!("CARGO_TARGET_TMPDIR")))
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

/// An engine in fixture mode over a fixture, its snapshot loaded.
struct World {
    f: Fixture,
    data: tempfile::TempDir,
    /// The `PATH` the engine's command rules look on.
    #[allow(dead_code)]
    tools: tempfile::TempDir,
    engine: Arc<Engine>,
}

impl World {
    /// `build` fills the fixture; `before_load` runs on the engine before
    /// its snapshot loads (test hooks), with the fixture's root.
    fn new(build: impl FnOnce(&mut Fixture)) -> World {
        World::with(build, |_, _| {}, |_, _| {})
    }

    fn with(
        build: impl FnOnce(&mut Fixture),
        setup: impl FnOnce(&Path, &Path),
        before_load: impl FnOnce(&Engine, &Path),
    ) -> World {
        let mut f = fixture();
        build(&mut f);
        let data = tempfile::tempdir().unwrap();
        let tools = tempfile::tempdir().unwrap();
        setup(f.root(), data.path());
        save_snapshot(&f, data.path());
        let engine = Engine::new(EngineConfig {
            data_dir: Some(data.path().to_string_lossy().into_owned()),
            fixture_root: Some(f.root().to_string_lossy().into_owned()),
            tool_path: Some(tools.path().to_string_lossy().into_owned()),
        })
        .expect("engine");
        before_load(&engine, f.root());
        engine.load_snapshot().unwrap().expect("a snapshot");
        World {
            f,
            data,
            tools,
            engine,
        }
    }

    fn root(&self) -> String {
        self.f.root().to_string_lossy().into_owned()
    }

    fn path(&self, rel: &str) -> String {
        format!("{}/{rel}", self.root())
    }
}

/// Save a snapshot of `f` where fixture mode loads it from.
fn save_snapshot(f: &Fixture, data: &Path) {
    let result = grain_core::scan::scan(
        &grain_core::scan::ScanOptions::new(f.root()),
        &grain_core::scan::NoProgress,
        &grain_core::scan::CancelToken::new(),
    )
    .unwrap();
    let file = data.join("snapshots/fixture.bin");
    grain_core::index::snapshot::save(&result.index, 7, &file).unwrap();
}

/// The row of rule `rule_id`.
fn row_of(engine: &Engine, rule_id: &str) -> Option<grain_ffi::SuggestionRow> {
    engine
        .suggestions()
        .unwrap()
        .rows
        .into_iter()
        .find(|r| r.id.starts_with(&format!("{rule_id}:")))
}

/// A stand-in for the Swift trash: plan, verify, rename into `trash`,
/// record.
fn trash_one(engine: &Engine, node: NodeRef, trash: &Path) {
    let plan = engine.plan_trash(vec![node]).unwrap();
    assert!(plan.refused.is_empty(), "{plan:?}");
    let item = &plan.items[0];
    let verified = engine.verify_target(node).unwrap();
    let to = trash.join(&item.name);
    std::fs::rename(&verified.path, &to).unwrap();
    engine
        .record_trashed(vec![TrashedItem {
            node,
            original_path: verified.path.clone(),
            trash_path: to.to_string_lossy().into_owned(),
            bytes: item.bytes,
            reclaimable: item.reclaimable,
            dev: verified.dev,
            inode: verified.inode,
            source: "Suggestions".into(),
        }])
        .unwrap();
}

const MB: u64 = 1_000_000;

// ---- Task 11 ---------------------------------------------------------------

#[test]
fn suggestions_are_computed_once_per_content_version() {
    let w = World::new(|f| {
        idle_project(f, "proj", 2 * MB);
        idle_project(f, "other", MB);
        f.file("Docs/report.pdf", 90_000);
    });
    let first = w.engine.suggestions().unwrap();
    assert!(!first.rows.is_empty(), "{first:?}");
    let second = w.engine.suggestions().unwrap();
    assert_eq!(first, second);
    assert_eq!(w.engine.debug_reclaim_passes().unwrap(), 1, "one junk pass");
    assert_eq!(w.engine.debug_suggest_builds().unwrap(), 1, "one build");
    // Other calls read the same cache.
    w.engine.junk_findings().unwrap();
    w.engine.rules().unwrap();
    let id = first.rows[0].id.clone();
    w.engine.suggestion_detail(id).unwrap();
    assert_eq!(w.engine.debug_reclaim_passes().unwrap(), 1);
    assert_eq!(w.engine.debug_suggest_builds().unwrap(), 1);

    // An override builds the suggestions again, without a junk pass.
    let row = row_of(&w.engine, "projects.build_output").unwrap();
    let detail = w.engine.suggestion_detail(row.id).unwrap();
    w.engine.not_now(detail.items[0].key.clone()).unwrap();
    w.engine.suggestions().unwrap();
    assert_eq!(w.engine.debug_reclaim_passes().unwrap(), 1);
    assert_eq!(w.engine.debug_suggest_builds().unwrap(), 2);

    // A trash changes the content: everything is computed again.
    let trash = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let node = detail.items[1].node.unwrap();
    trash_one(&w.engine, node, trash.path());
    w.engine.suggestions().unwrap();
    assert_eq!(w.engine.debug_reclaim_passes().unwrap(), 2);
    assert_eq!(w.engine.debug_suggest_builds().unwrap(), 3);
}

#[test]
fn detail_items_tick_into_plan_trash() {
    let w = World::new(|f| {
        idle_project(f, "a", 2 * MB);
        idle_project(f, "b", MB);
    });
    let row = row_of(&w.engine, "projects.build_output").expect("build output row");
    assert_eq!(row.safety, SafetyLevel::Safe);
    assert_eq!(row.item_count, 2);
    let detail = w.engine.suggestion_detail(row.id.clone()).unwrap();
    assert_eq!(detail.row, row);
    assert_eq!(detail.rule_id, "projects.build_output");
    assert!(detail.stays.is_some());
    assert_eq!(detail.action, grain_ffi::ActionRec::Trash);
    assert_eq!(detail.comes_back, grain_ffi::ComesBackRec::Automatically);
    assert!(!detail.evidence.is_empty());
    let nodes: Vec<NodeRef> = detail.items.iter().map(|i| i.node.unwrap()).collect();
    let plan = w.engine.plan_trash(nodes.clone()).unwrap();
    assert!(plan.refused.is_empty(), "{plan:?}");
    assert_eq!(plan.reclaimable, row.reclaimable);
    let totals = w.engine.totals(nodes).unwrap();
    assert_eq!(totals.reclaimable, row.reclaimable);
    assert_eq!(totals.on_disk, row.on_disk);
    assert_eq!(totals.shared, totals.on_disk - totals.reclaimable);
    // Unticking one: Frees is what's left.
    let one = w
        .engine
        .totals(vec![detail.items[0].node.unwrap()])
        .unwrap();
    assert_eq!(one.reclaimable, detail.items[0].reclaimable);
    assert!(one.reclaimable < row.reclaimable);
    assert_eq!(w.engine.totals(Vec::new()).unwrap().reclaimable, 0);
}

#[test]
fn keep_hides_a_row_and_clear_brings_it_back() {
    let w = World::new(|f| idle_project(f, "proj", 2 * MB));
    let row = row_of(&w.engine, "projects.build_output").unwrap();
    let detail = w.engine.suggestion_detail(row.id.clone()).unwrap();
    let key = detail.items[0].key.clone();
    assert_eq!(key.path, w.path("proj/target"));
    w.engine.keep(key.clone()).unwrap();
    assert!(row_of(&w.engine, "projects.build_output").is_none());
    let rules = w.engine.rules().unwrap();
    assert!(
        rules
            .kept
            .iter()
            .any(|k| k.key == key && k.name == "target"),
        "{:?}",
        rules.kept
    );
    // Saved: a new engine over the same data dir still keeps it.
    let saved = std::fs::read_to_string(w.data.path().join("overrides.json")).unwrap();
    assert!(saved.contains("proj/target"), "{saved}");

    w.engine.clear_override(key.clone()).unwrap();
    assert_eq!(
        row_of(&w.engine, "projects.build_output"),
        Some(row.clone())
    );
    assert!(w.engine.rules().unwrap().kept.is_empty());

    // Not now hides it too.
    w.engine.not_now(key.clone()).unwrap();
    assert!(row_of(&w.engine, "projects.build_output").is_none());
    w.engine.clear_override(key).unwrap();
    assert!(row_of(&w.engine, "projects.build_output").is_some());
    assert_eq!(w.engine.overrides_notice().unwrap(), None);
}

#[test]
fn a_rule_turned_off_disappears_from_suggestions_and_junk() {
    let w = World::new(|f| idle_project(f, "proj", 2 * MB));
    let in_junk = |e: &Engine| {
        e.junk_findings()
            .unwrap()
            .iter()
            .flat_map(|g| g.rules.iter())
            .any(|r| r.id == "projects.build_output")
    };
    assert!(in_junk(&w.engine));
    let info = |e: &Engine| {
        e.rules()
            .unwrap()
            .rules
            .into_iter()
            .find(|r| r.id == "projects.build_output")
            .unwrap()
    };
    let before = info(&w.engine);
    assert!(before.on);
    assert_eq!(before.item_count, 1);
    assert_eq!(before.pack, "Projects");

    w.engine
        .set_rule_enabled("projects.build_output".into(), false)
        .unwrap();
    assert!(row_of(&w.engine, "projects.build_output").is_none());
    assert!(!in_junk(&w.engine));
    let off = info(&w.engine);
    assert!(!off.on);
    assert_eq!(off.item_count, 1, "what it would find");
    let saved = std::fs::read_to_string(w.data.path().join("overrides.json")).unwrap();
    assert!(saved.contains("projects.build_output"), "{saved}");

    w.engine
        .set_rule_enabled("projects.build_output".into(), true)
        .unwrap();
    assert!(row_of(&w.engine, "projects.build_output").is_some());
    assert!(in_junk(&w.engine));
    // A command rule with no tool says why.
    let docker = w
        .engine
        .rules()
        .unwrap()
        .rules
        .into_iter()
        .find(|r| r.id == "docker.unused_images")
        .unwrap();
    assert_eq!(docker.problem.as_deref(), Some("docker isn't installed"));
}

#[test]
fn purgeable_is_reported_apart_and_not_in_totals() {
    let w = World::new(|f| idle_project(f, "proj", 2 * MB));
    let before = w.engine.suggestions().unwrap();
    assert_eq!(before.purgeable, 0, "fixture mode has none");
    w.engine.debug_set_purgeable(4 * MB).unwrap();
    let page = w.engine.suggestions().unwrap();
    assert_eq!(page.purgeable, 4 * MB);
    assert_eq!(page.totals, before.totals);
    assert_eq!(page.safe_totals, before.safe_totals);
}

#[test]
fn the_trash_is_reported_apart_and_not_in_totals() {
    let w = World::with(
        |f| {
            idle_project(f, "proj", 2 * MB);
            f.file(".Trash/old.mov", 3 * MB);
        },
        |_, _| {},
        |e, root| e.debug_set_home(Some(root.display().to_string())).unwrap(),
    );
    let page = w.engine.suggestions().unwrap();
    assert!(page.in_trash >= 3 * MB, "{page:?}");
    assert!(page.totals.reclaimable < 3 * MB, "{page:?}");
    let row = row_of(&w.engine, "projects.build_output").unwrap();
    assert_eq!(page.totals.reclaimable, row.reclaimable);
}

/// Restores a folder's permissions when dropped, so the fixture can be
/// deleted even when the test fails.
struct ReadOnly(PathBuf);

impl ReadOnly {
    fn set(path: PathBuf) -> ReadOnly {
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o555)).unwrap();
        ReadOnly(path)
    }
}

impl Drop for ReadOnly {
    fn drop(&mut self) {
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
    }
}

#[test]
fn an_item_in_a_read_only_folder_needs_admin_and_is_left_out_of_totals() {
    let w = World::new(|f| {
        idle_project(f, "mine", 2 * MB);
        idle_project(f, "locked", 3 * MB);
    });
    let _guard = ReadOnly::set(w.f.root().join("locked"));
    let page = w.engine.suggestions().unwrap();
    let row = row_of(&w.engine, "projects.build_output").unwrap();
    let detail = w.engine.suggestion_detail(row.id.clone()).unwrap();
    let locked = detail
        .items
        .iter()
        .find(|i| i.path == w.path("locked/target"))
        .expect("listed");
    assert!(locked.needs_admin);
    let mine = detail
        .items
        .iter()
        .find(|i| i.path == w.path("mine/target"))
        .unwrap();
    assert!(!mine.needs_admin);
    // Left out of every total, reported on its own.
    assert_eq!(row.reclaimable, mine.reclaimable);
    assert_eq!(page.totals.reclaimable, mine.reclaimable);
    assert_eq!(page.safe_totals.reclaimable, mine.reclaimable);
    assert_eq!(page.safe_count, 1);
    assert_eq!(page.needs_admin, locked.reclaimable);
    assert!(locked.reclaimable >= 3 * MB);
    let junk = w.engine.junk_findings().unwrap();
    let rule = junk
        .iter()
        .flat_map(|g| g.rules.iter())
        .find(|r| r.id == "projects.build_output")
        .unwrap();
    assert_eq!(rule.totals.reclaimable, mine.reclaimable);
    assert_eq!(rule.items.len(), 2);
}

/// A minimal `Info.plist` for a bundle.
fn info_plist(id: &str, name: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>{id}</string>
<key>CFBundleName</key><string>{name}</string>
</dict></plist>
"#
    )
}

#[test]
fn detail_items_carry_their_owning_app() {
    // Not opened for 200 days: an unused app, its bundle owned by itself.
    // (The fixture is classified against the real home, so its Library
    // folders aren't app data the App lens would give Foo.)
    let w = World::with(
        |f| {
            f.file("Applications/Foo.app/Contents/MacOS/Foo", 500_000);
        },
        |root, _| {
            std::fs::write(
                root.join("Applications/Foo.app/Contents/Info.plist"),
                info_plist("com.example.foo", "Foo"),
            )
            .unwrap();
        },
        |e, root| {
            e.debug_set_home(Some(root.display().to_string())).unwrap();
            e.debug_set_spotlight(HashMap::from([(
                format!("{}/Applications/Foo.app", root.display()),
                grain_now() - 200 * 86_400,
            )]))
            .unwrap();
        },
    );
    let row = row_of(&w.engine, "apps.unused").expect("an unused app");
    assert_eq!(row.title, "Foo");
    assert_eq!(row.reason, "Not opened in 6 months");
    let detail = w.engine.suggestion_detail(row.id).unwrap();
    let bundle = &detail.items[0];
    assert_eq!(bundle.path, w.path("Applications/Foo.app"));
    assert_eq!(bundle.owner_bundle_id.as_deref(), Some("com.example.foo"));
    assert_eq!(bundle.owner_name.as_deref(), Some("Foo"));
    assert!(bundle.last_used.is_some());
}

fn grain_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

/// A user rule pack with one rule per tier, over `<root>/tiers/<name>/*`.
fn tier_rules(root: &Path) -> String {
    let rule = |id: &str, safety: &str, comes_back: &str| {
        format!(
            r#"
[[rule]]
id = "test.{id}"
title = "Test {id}"
safety = "{safety}"
explanation = "Test content {id}."
consequence = "Nothing much."
comes_back = {comes_back}
evidence = ["rule"]
action = "trash"
match = {{ path_glob = "{root}/tiers/{id}/*" }}
"#,
            root = root.display()
        )
    };
    format!(
        "pack = \"Tests\"\n{}{}{}{}",
        rule("safe", "safe", r#""automatically""#),
        rule("auto", "review", r#""automatically""#),
        rule("cmd", "review", r#"{ by_command = "make" }"#),
        rule("gone", "review", r#""no""#),
    )
}

#[test]
fn junk_groups_by_tier() {
    let w = World::with(
        |f| {
            for (name, mb) in [("safe", 4), ("auto", 3), ("cmd", 2), ("gone", 1)] {
                f.file(&format!("tiers/{name}/x.bin"), mb * MB);
            }
        },
        |root, data| {
            std::fs::create_dir_all(data.join("rules")).unwrap();
            std::fs::write(data.join("rules/tests.toml"), tier_rules(root)).unwrap();
        },
        |_, _| {},
    );
    let groups = w.engine.junk_findings().unwrap();
    let tier_of = |id: &str| {
        groups
            .iter()
            .find(|g| g.rules.iter().any(|r| r.id == id))
            .map(|g| g.tier)
            .unwrap_or_else(|| panic!("{id} not in {groups:?}"))
    };
    assert_eq!(tier_of("test.safe"), JunkTier::NothingBreaks);
    assert_eq!(tier_of("test.auto"), JunkTier::ComesBack);
    assert_eq!(tier_of("test.cmd"), JunkTier::ComesBack);
    assert_eq!(tier_of("test.gone"), JunkTier::GoneForGood);
    // Tiers in order, each rule once, with its explanation.
    let tiers: Vec<JunkTier> = groups.iter().map(|g| g.tier).collect();
    assert_eq!(
        tiers,
        [
            JunkTier::NothingBreaks,
            JunkTier::ComesBack,
            JunkTier::GoneForGood
        ]
    );
    let comes_back = &groups[1];
    assert_eq!(comes_back.rules[0].id, "test.auto", "largest first");
    assert_eq!(comes_back.rules[0].explanation, "Test content auto.");
    assert!(comes_back.rules[0].totals.reclaimable >= 3 * MB);
    assert!(w.engine.rules().unwrap().load_errors.is_empty());
}

#[test]
fn a_bad_user_rule_file_is_listed_and_the_rest_load() {
    let w = World::with(
        |f| idle_project(f, "proj", MB),
        |_, data| {
            std::fs::create_dir_all(data.join("rules")).unwrap();
            std::fs::write(
                data.join("rules/broken.toml"),
                "pack = \"X\"\n[[rule]]\nid = 3\n",
            )
            .unwrap();
        },
        |_, _| {},
    );
    let rules = w.engine.rules().unwrap();
    assert!(!rules.load_errors.is_empty());
    assert!(
        rules
            .load_errors
            .iter()
            .all(|e| e.contains("broken.toml:2: ")),
        "{:?}",
        rules.load_errors
    );
    assert!(row_of(&w.engine, "projects.build_output").is_some());
}

#[test]
fn a_stale_suggestion_id_is_not_found() {
    let w = World::new(|f| idle_project(f, "proj", MB));
    assert!(matches!(
        w.engine.suggestion_detail("nope:/nowhere".into()),
        Err(FfiError::NotFound { .. })
    ));
    let row = row_of(&w.engine, "projects.build_output").unwrap();
    let key = w.engine.suggestion_detail(row.id.clone()).unwrap().items[0]
        .key
        .clone();
    w.engine.keep(key).unwrap();
    assert!(matches!(
        w.engine.suggestion_detail(row.id),
        Err(FfiError::NotFound { .. })
    ));
}

#[test]
fn a_damaged_overrides_file_starts_empty_with_a_notice_once() {
    let w = World::with(
        |f| idle_project(f, "proj", MB),
        |_, data| std::fs::write(data.join("overrides.json"), "{not json").unwrap(),
        |_, _| {},
    );
    let notice = w.engine.overrides_notice().unwrap().expect("a notice");
    assert!(notice.contains("started empty"), "{notice}");
    assert_eq!(w.engine.overrides_notice().unwrap(), None, "once");
    assert!(w.data.path().join("overrides.json.bad").exists());
    assert!(row_of(&w.engine, "projects.build_output").is_some());
}

#[test]
fn history_shows_command_runs_and_put_back_refuses_them() {
    let w = World::new(|f| idle_project(f, "proj", MB));
    let history = grain_core::actions::History::open(w.data.path().join("history.jsonl"));
    history
        .record_command(&grain_core::actions::CommandRecord {
            rule_id: "docker.build_cache".into(),
            command: vec!["docker".into(), "builder".into(), "prune".into()],
            exit: 0,
            bytes_before: 5 * MB,
            bytes_after: MB,
            time: 100,
        })
        .unwrap();
    let entries = w.engine.history().unwrap();
    assert_eq!(entries.len(), 1);
    let e = &entries[0];
    assert_eq!(e.kind, grain_ffi::HistoryKind::Command);
    assert_eq!(e.command, ["docker", "builder", "prune"]);
    assert_eq!(e.exit, Some(0));
    assert_eq!(e.reclaimable, 4 * MB);
    assert_eq!(w.engine.freed_since().unwrap(), 4 * MB);
    assert!(matches!(
        w.engine.record_put_back(vec![e.id.clone()]),
        Err(FfiError::Protected { .. })
    ));
    assert!(w.engine.history().unwrap()[0].put_back_at.is_none());
}

#[test]
fn keys_from_another_place_are_kept_as_given() {
    // A key Grain never listed (a command item) can still be kept and
    // cleared; it shows in the kept list.
    let w = World::new(|f| idle_project(f, "proj", MB));
    let key = ItemKeyRec {
        path: "docker.unused_images:sha256:abc".into(),
        inode: 0,
    };
    w.engine.keep(key.clone()).unwrap();
    assert!(w.engine.rules().unwrap().kept.iter().any(|k| k.key == key));
    w.engine.clear_override(key).unwrap();
    assert!(w.engine.rules().unwrap().kept.is_empty());
}
