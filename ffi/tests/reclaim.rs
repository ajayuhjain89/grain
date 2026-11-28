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
        World::with_tools(build, |_| {}, setup, before_load, save_snapshot)
    }

    /// [`World::with`], with `tools_in` filling the engine's `PATH` folder
    /// and `snapshot` saving the snapshot fixture mode loads.
    fn with_tools(
        build: impl FnOnce(&mut Fixture),
        tools_in: impl FnOnce(&Path),
        setup: impl FnOnce(&Path, &Path),
        before_load: impl FnOnce(&Engine, &Path),
        snapshot: impl FnOnce(&Fixture, &Path),
    ) -> World {
        let mut f = fixture();
        build(&mut f);
        let data = tempfile::tempdir().unwrap();
        let tools = tempfile::tempdir().unwrap();
        tools_in(tools.path());
        setup(f.root(), data.path());
        snapshot(&f, data.path());
        let engine = Engine::new(EngineConfig {
            data_dir: Some(data.path().to_string_lossy().into_owned()),
            fixture_root: Some(f.root().to_string_lossy().into_owned()),
            tool_path: Some(tools.path().to_string_lossy().into_owned()),
            demo: false,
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

/// Wait (at most 30 s) until the load's prefetch finished: tools listed,
/// usage read and, unless turned off, the suggestions built.
fn wait_prefetched(engine: &Engine) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !engine.debug_prefetched().unwrap() {
        assert!(
            std::time::Instant::now() < deadline,
            "the prefetch never finished"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn suggestions_are_warm_after_load() {
    let w = World::new(|f| {
        idle_project(f, "proj", 2 * MB);
        f.file("Docs/report.pdf", 90_000);
    });
    wait_prefetched(&w.engine);
    // The prefetch ran the junk pass and built the page on its own.
    assert_eq!(w.engine.debug_reclaim_passes().unwrap(), 1);
    assert_eq!(w.engine.debug_suggest_builds().unwrap(), 1);
    let page = w.engine.suggestions().unwrap();
    assert!(!page.rows.is_empty(), "{page:?}");
    assert_eq!(
        w.engine.debug_reclaim_passes().unwrap(),
        1,
        "the first suggestions() after the prefetch ran no junk pass"
    );
    assert_eq!(w.engine.debug_suggest_builds().unwrap(), 1, "nor a build");
}

#[test]
fn warming_can_be_turned_off_for_the_cold_budget() {
    let w = World::with(
        |f| idle_project(f, "proj", 2 * MB),
        |_, _| {},
        |e, _| e.debug_set_warm(false).unwrap(),
    );
    wait_prefetched(&w.engine);
    assert_eq!(w.engine.debug_reclaim_passes().unwrap(), 0);
    w.engine.suggestions().unwrap();
    assert_eq!(w.engine.debug_reclaim_passes().unwrap(), 1);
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

    // Not now hides it too, and Settings › Cleanup lists it with the day
    // it comes back (user decision D3); Show again is clear_override.
    w.engine.not_now(key.clone()).unwrap();
    assert!(row_of(&w.engine, "projects.build_output").is_none());
    let rules = w.engine.rules().unwrap();
    assert!(rules.kept.is_empty());
    assert_eq!(rules.not_now.len(), 1);
    assert_eq!(rules.not_now[0].key, key);
    assert_eq!(rules.not_now[0].name, "target");
    let in_days = (rules.not_now[0].until - grain_now()) / 86_400;
    assert!((29..=30).contains(&in_days), "{in_days}");
    w.engine.clear_override(key).unwrap();
    assert!(w.engine.rules().unwrap().not_now.is_empty());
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

/// Two apps not opened for 200 days and one Spotlight has no date for.
fn two_unused_apps() -> World {
    World::with(
        |f| {
            for app in ["Foo", "Bar", "Baz"] {
                f.file(
                    &format!("Applications/{app}.app/Contents/MacOS/{app}"),
                    500_000,
                );
            }
        },
        |root, _| {
            for app in ["Foo", "Bar", "Baz"] {
                std::fs::write(
                    root.join(format!("Applications/{app}.app/Contents/Info.plist")),
                    info_plist(&format!("com.example.{}", app.to_lowercase()), app),
                )
                .unwrap();
            }
        },
        |e, root| {
            e.debug_set_home(Some(root.display().to_string())).unwrap();
            let old = grain_now() - 200 * 86_400;
            e.debug_set_spotlight(HashMap::from([
                (format!("{}/Applications/Foo.app", root.display()), old),
                (format!("{}/Applications/Bar.app", root.display()), old),
            ]))
            .unwrap();
        },
    )
}

fn unused_titles(engine: &Engine) -> Vec<String> {
    let mut v: Vec<String> = engine
        .suggestions()
        .unwrap()
        .rows
        .into_iter()
        .filter(|r| r.id.starts_with("apps.unused:") && !r.couldnt_tell)
        .map(|r| r.title)
        .collect();
    v.sort();
    v
}

/// Final review I2: a running app is never offered as unused.
#[test]
fn a_running_app_is_never_unused() {
    let w = two_unused_apps();
    assert_eq!(unused_titles(&w.engine), ["Bar", "Foo"]);
    w.engine
        .set_running_apps(vec![w.path("Applications/Foo.app")])
        .unwrap();
    assert_eq!(unused_titles(&w.engine), ["Bar"]);
    // A helper inside an app counts for the app.
    w.engine
        .set_running_apps(vec![
            w.path("Applications/Bar.app/Contents/Library/LoginItems/Helper.app")
        ])
        .unwrap();
    assert_eq!(unused_titles(&w.engine), ["Foo"]);
    w.engine.set_running_apps(Vec::new()).unwrap();
    assert_eq!(unused_titles(&w.engine), ["Bar", "Foo"]);
}

/// Final review I3/I5, user decisions D4/D6: unknown-date apps are apart,
/// unticked and in no total; Junk files lists one entry per app, unticked;
/// the sidebar's Junk value is what Junk's default ticks count.
#[test]
fn couldnt_tell_apps_and_per_app_junk_entries() {
    let w = two_unused_apps();
    let page = w.engine.suggestions().unwrap();
    let baz = page
        .rows
        .iter()
        .find(|r| r.title == "Baz")
        .expect("Baz is listed apart");
    assert!(baz.couldnt_tell);
    assert_eq!(baz.reason, "Couldn't tell when it was last opened");
    assert_eq!(
        page.rows.last().map(|r| r.id.as_str()),
        Some(baz.id.as_str()),
        "Low ranks last"
    );
    let detail = w.engine.suggestion_detail(baz.id.clone()).unwrap();
    assert!(detail
        .items
        .iter()
        .all(|i| !i.ticked_by_default && i.can_keep));
    // "You could free" leaves Baz out.
    let others: u64 = page
        .rows
        .iter()
        .filter(|r| !r.couldnt_tell)
        .map(|r| r.reclaimable)
        .sum();
    assert_eq!(page.totals.reclaimable, others);

    let groups = w.engine.junk_findings().unwrap();
    let apps: Vec<&grain_ffi::JunkRule> = groups
        .iter()
        .flat_map(|g| &g.rules)
        .filter(|r| r.rule_id == "apps.unused")
        .collect();
    let mut titles: Vec<&str> = apps.iter().map(|r| r.title.as_str()).collect();
    titles.sort();
    assert_eq!(titles, ["Bar", "Foo"], "one per app, Baz left out");
    for r in &apps {
        assert!(r.id.starts_with("apps.unused:"), "{}", r.id);
        assert_eq!(r.action, grain_ffi::ActionRec::Trash);
        assert!(!r.ticked_by_default);
        assert!(r.items.iter().all(|i| !i.ticked_by_default));
    }
    // Nothing in Junk is ticked by default here: the sidebar shows zero.
    assert_eq!(page.junk_ticked.reclaimable, 0);
}

/// User decision D6: the sidebar's Junk value is Junk's default ticks.
#[test]
fn junk_ticked_counts_what_junk_ticks_by_default() {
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
    let ticked: u64 = groups
        .iter()
        .flat_map(|g| &g.rules)
        .flat_map(|r| &r.items)
        .filter(|i| i.ticked_by_default)
        .map(|i| i.reclaimable)
        .sum();
    let page = w.engine.suggestions().unwrap();
    assert_eq!(page.junk_ticked.reclaimable, ticked);
    let gone = groups
        .iter()
        .flat_map(|g| &g.rules)
        .find(|r| r.id == "test.gone")
        .unwrap();
    assert!(!gone.ticked_by_default, "doesn't come back: unticked");
    let safe = groups
        .iter()
        .flat_map(|g| &g.rules)
        .find(|r| r.id == "test.safe")
        .unwrap();
    assert!(safe.ticked_by_default);
    assert_eq!(safe.rule_id, "test.safe");
    assert!((9 * MB..10 * MB).contains(&ticked), "{ticked}");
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
            stopped: false,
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

// ---- Task 12 ---------------------------------------------------------------

/// A fake `docker` in `dir`: four images, one used by a container
/// (postgres), and a build cache whose size is in `<dir>/cache-size`. The
/// engine runs it with `PATH` set to `dir` alone, so it names `/bin/cat`.
fn fake_docker(dir: &Path) {
    let script = format!(
        r#"#!/bin/sh
case "$1 $2" in
  "image ls")
    /bin/cat <<'IMAGES'
{{"ID":"aaa111","Repository":"node","Tag":"20","Size":"1.1GB"}}
{{"ID":"bbb222","Repository":"postgres","Tag":"16","Size":"420MB"}}
{{"ID":"ccc333","Repository":"redis","Tag":"7","Size":"140MB"}}
{{"ID":"eee555","Repository":"old","Tag":"1","Size":"2GB"}}
IMAGES
    ;;
  "ps -a") echo "postgres:16" ;;
  "system df")
    echo "{{\"Type\":\"Build Cache\",\"Reclaimable\":\"$(/bin/cat '{dir}/cache-size')\",\"Size\":\"1GB\"}}"
    ;;
  *) echo "unexpected: $*" >&2; exit 1 ;;
esac
"#,
        dir = dir.display()
    );
    let path = dir.join("docker");
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(dir.join("cache-size"), "850MB").unwrap();
}

fn docker_world() -> World {
    World::with_tools(
        |f| idle_project(f, "proj", MB),
        fake_docker,
        |_, _| {},
        |_, _| {},
        save_snapshot,
    )
}

#[test]
fn plan_command_lists_only_ticked_images() {
    let w = docker_world();
    let row = row_of(&w.engine, "docker.unused_images").expect("unused images");
    let detail = w.engine.suggestion_detail(row.id).unwrap();
    assert!(!detail.all_or_nothing);
    let ids: Vec<String> = detail
        .items
        .iter()
        .map(|i| i.command_item.clone().unwrap())
        .collect();
    assert_eq!(ids.len(), 3, "postgres is in use: {ids:?}");
    assert!(!ids.contains(&"bbb222".to_string()));
    // Ticked out of order, plus an id Grain never listed.
    let plan = w
        .engine
        .plan_command(
            "docker.unused_images".into(),
            vec!["eee555".into(), "aaa111".into(), "zzz999".into()],
        )
        .unwrap();
    assert_eq!(plan.rule_id, "docker.unused_images");
    assert_eq!(
        plan.tool_path,
        w.tools.path().join("docker").to_string_lossy()
    );
    // The listing's order, the unlisted id left out.
    let mut expected = vec!["image", "rm", "--force"];
    expected.extend(
        ids.iter()
            .map(String::as_str)
            .filter(|id| *id == "aaa111" || *id == "eee555"),
    );
    assert_eq!(plan.args, expected);
    let names: Vec<&str> = plan.items.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(names.len(), 2, "{names:?}");
    assert!(
        names.contains(&"node:20") && names.contains(&"old:1"),
        "{names:?}"
    );
    assert_eq!(plan.estimated, 1_100_000_000 + 2_000_000_000);
    assert!(!plan.undoable);
    assert!(!plan.all_or_nothing);
}

/// Final review I6: an all-or-nothing command's items can't be kept, and
/// Junk files says what each rule does (M6).
#[test]
fn all_or_nothing_items_cant_be_kept() {
    let w = docker_world();
    let row = row_of(&w.engine, "docker.build_cache").unwrap();
    let detail = w.engine.suggestion_detail(row.id).unwrap();
    let item = &detail.items[0];
    assert!(!item.can_keep);
    assert!(matches!(
        w.engine.keep(item.key.clone()),
        Err(FfiError::Invalid { .. })
    ));
    assert!(matches!(
        w.engine.not_now(item.key.clone()),
        Err(FfiError::Invalid { .. })
    ));
    let images = row_of(&w.engine, "docker.unused_images").unwrap();
    let images = w.engine.suggestion_detail(images.id).unwrap();
    assert!(images.items.iter().all(|i| i.can_keep));
    w.engine.keep(images.items[0].key.clone()).unwrap();
    let junk = w.engine.junk_findings().unwrap();
    let cache = junk
        .iter()
        .flat_map(|g| &g.rules)
        .find(|r| r.rule_id == "docker.build_cache")
        .unwrap();
    assert!(cache.all_or_nothing);
    assert!(matches!(
        &cache.action,
        grain_ffi::ActionRec::Command { tool, .. } if tool == "docker"
    ));
}

#[test]
fn plan_command_refuses_nothing_ticked() {
    let w = docker_world();
    for ticked in [
        vec![],
        vec!["zzz999".to_string()],
        vec!["--all".to_string()],
    ] {
        assert!(
            matches!(
                w.engine
                    .plan_command("docker.unused_images".into(), ticked.clone()),
                Err(FfiError::Invalid { .. })
            ),
            "{ticked:?}"
        );
    }
    // An all-or-nothing rule takes its items whatever is ticked.
    let plan = w
        .engine
        .plan_command("docker.build_cache".into(), vec![])
        .unwrap();
    assert!(plan.all_or_nothing);
    assert_eq!(plan.args, ["builder", "prune", "-f"]);
    assert_eq!(plan.items.len(), 1);
    assert_eq!(plan.estimated, 850_000_000);
    let row = row_of(&w.engine, "docker.build_cache").unwrap();
    assert!(w.engine.suggestion_detail(row.id).unwrap().all_or_nothing);
    // Not a command rule; no such rule.
    assert!(matches!(
        w.engine
            .plan_command("projects.build_output".into(), vec![]),
        Err(FfiError::Invalid { .. })
    ));
    assert!(matches!(
        w.engine.plan_command("nope".into(), vec![]),
        Err(FfiError::NotFound { .. })
    ));
}

#[test]
fn a_recorded_command_shows_in_history_without_put_back() {
    let w = docker_world();
    let plan = w
        .engine
        .plan_command("docker.build_cache".into(), vec![])
        .unwrap();
    let before = w
        .engine
        .measure_command("docker.build_cache".into())
        .unwrap();
    assert_eq!(before, 850_000_000);
    // The run (Swift's job): the cache is gone.
    std::fs::write(w.tools.path().join("cache-size"), "0B").unwrap();
    let after = w
        .engine
        .measure_command("docker.build_cache".into())
        .unwrap();
    assert_eq!(after, 0);
    let e = w
        .engine
        .record_command(grain_ffi::CommandRunRec {
            rule_id: plan.rule_id.clone(),
            args: plan.args.clone(),
            exit: 0,
            bytes_before: before,
            bytes_after: after,
            stopped: false,
        })
        .unwrap();
    assert_eq!(e.kind, grain_ffi::HistoryKind::Command);
    assert_eq!(e.command, ["docker", "builder", "prune", "-f"]);
    assert_eq!(e.reclaimable, 850_000_000);
    assert_eq!(e.exit, Some(0));
    let history = w.engine.history().unwrap();
    assert_eq!(history, std::slice::from_ref(&e));
    assert_eq!(w.engine.freed_since().unwrap(), 850_000_000);
    assert!(matches!(
        w.engine.record_put_back(vec![e.id.clone()]),
        Err(FfiError::Protected { .. })
    ));
    assert!(w.engine.history().unwrap()[0].put_back_at.is_none());
    // The tools were asked again: the build cache is no longer suggested.
    assert!(row_of(&w.engine, "docker.build_cache").is_none());
    // A failed run frees nothing.
    let failed = w
        .engine
        .record_command(grain_ffi::CommandRunRec {
            rule_id: "docker.unused_images".into(),
            args: vec![
                "image".into(),
                "rm".into(),
                "--force".into(),
                "aaa111".into(),
            ],
            exit: 1,
            bytes_before: 5,
            bytes_after: 5,
            stopped: false,
        })
        .unwrap();
    assert_eq!(failed.reclaimable, 0);
    assert_eq!(failed.exit, Some(1));
    assert!(!failed.stopped);
    // A run the user stopped keeps what it measured (user decision D7).
    let stopped = w
        .engine
        .record_command(grain_ffi::CommandRunRec {
            rule_id: "docker.unused_images".into(),
            args: vec!["image".into(), "rm".into(), "aaa111".into()],
            exit: -15,
            bytes_before: 10,
            bytes_after: 4,
            stopped: true,
        })
        .unwrap();
    assert!(stopped.stopped);
    assert_eq!(stopped.reclaimable, 6);
    assert!(w.engine.history().unwrap()[0].stopped);
    // A tool that is gone can't be measured.
    std::fs::remove_file(w.tools.path().join("docker")).unwrap();
    assert!(w
        .engine
        .measure_command("docker.build_cache".into())
        .is_err());
}

/// System Data's fixture: a home at `/Users/me` (`VirtualTree`), saved as
/// the snapshot fixture mode loads.
fn system_tree(data: &Path) {
    let mut t = grain_core::testkit::VirtualTree::new(grain_now());
    t.file("/private/var/vm/sleepimage", 4 * MB, 1)
        .file("/.Spotlight-V100/Store-V2/store.db", 2 * MB, 1)
        .file("~/Library/Caches/com.example.app/cache.db", 3 * MB, 1)
        .file("~/Library/Caches/com.example.other/data", MB, 1)
        .file(
            "~/Library/Containers/com.docker.docker/Data/vms/0/data/Docker.raw",
            5 * MB,
            1,
        )
        .file("/Library/Caches/com.apple.thing/x", MB, 1)
        .file("/Users/other/Movies/big.mov", 6 * MB, 1)
        .file("~/Library/Application Support/Foo/db.sqlite", 2 * MB, 1)
        .file("~/Documents/report.pdf", MB, 1);
    let index = t.finish();
    grain_core::index::snapshot::save(&index, 7, &data.join("snapshots/fixture.bin")).unwrap();
}

#[test]
fn system_data_puts_every_item_in_one_group_with_an_explanation_and_action() {
    use grain_ffi::{SystemAction, SystemGroup};
    let w = World::with_tools(
        |_| {},
        |_| {},
        |_, _| {},
        |e, _| {
            e.debug_set_home(Some("/Users/me".into())).unwrap();
            e.debug_assume_writable().unwrap();
        },
        |_, data| system_tree(data),
    );
    let page = w.engine.system_data().unwrap();
    let disk = w.engine.disk().unwrap();
    assert!(!page.items.is_empty());
    assert_eq!(page.total, disk.system_data, "{page:#?}");
    let sum: u64 = page.items.iter().map(|i| i.bytes).sum();
    assert_eq!(sum + page.unattributed, page.total);
    for it in &page.items {
        assert!(!it.explanation.is_empty(), "{it:?}");
        assert!(!it.path.is_empty(), "{it:?}");
        let expected = match it.group {
            SystemGroup::ShrinksOnItsOwn => SystemAction::Details,
            SystemGroup::SafeToClear => SystemAction::Trash,
            SystemGroup::WorthReviewing => SystemAction::ShowInMap,
            SystemGroup::NeedsAdmin => SystemAction::Unlock,
        };
        assert_eq!(it.action, expected, "{it:?}");
        assert_eq!(
            it.targets.is_empty(),
            it.action != SystemAction::Trash,
            "{it:?}"
        );
    }
    let find = |path: &str| {
        page.items
            .iter()
            .find(|i| i.path == path)
            .unwrap_or_else(|| panic!("no {path} in {:#?}", page.items))
    };
    assert_eq!(find("/private/var/vm").group, SystemGroup::ShrinksOnItsOwn);
    assert_eq!(
        find("/.Spotlight-V100/Store-V2").group,
        SystemGroup::ShrinksOnItsOwn
    );
    let caches = find("/Users/me/Library/Caches");
    assert_eq!(caches.group, SystemGroup::SafeToClear);
    assert_eq!(caches.bytes, 4 * MB);
    // Move to Trash takes what Suggestions offers in the row, app by app:
    // never the Caches folder itself (final review C2).
    assert_eq!(caches.targets.len(), 2, "{caches:?}");
    assert!(caches
        .targets
        .iter()
        .all(|t| Some(t) != caches.node.as_ref()));
    assert_eq!(
        caches.suggestion_ids,
        ["caches.app_caches:/Users/me/Library/Caches"]
    );
    // ... and plan_trash plans it with the three numbers.
    let plan = w.engine.plan_trash(caches.targets.clone()).unwrap();
    assert!(plan.refused.is_empty(), "{plan:?}");
    assert_eq!(plan.reclaimable, 4 * MB);
    assert_eq!(plan.on_disk, 4 * MB);
    assert_eq!(plan.shared, 0);
    let docker = find("/Users/me/Library/Containers/com.docker.docker/Data/vms/0/data");
    assert_eq!(docker.group, SystemGroup::WorthReviewing);
    assert!(docker.node.is_some());
    assert_eq!(
        find("/Library/Caches/com.apple.thing").group,
        SystemGroup::NeedsAdmin
    );
    assert_eq!(find("/Users/other/Movies").group, SystemGroup::NeedsAdmin);
    assert_eq!(
        find("/Users/me/Library/Application Support/Foo").group,
        SystemGroup::WorthReviewing
    );
    // Documents aren't System Data.
    assert!(page.items.iter().all(|i| !i.path.contains("Documents")));
    // A kept cache folder is not a target any more; with none left the row
    // only shows the map.
    let detail = w
        .engine
        .suggestion_detail(caches.suggestion_ids[0].clone())
        .unwrap();
    for it in &detail.items {
        w.engine.keep(it.key.clone()).unwrap();
    }
    let page = w.engine.system_data().unwrap();
    let caches = page
        .items
        .iter()
        .find(|i| i.path == "/Users/me/Library/Caches")
        .unwrap();
    assert_eq!(caches.action, SystemAction::ShowInMap);
    assert!(caches.targets.is_empty());
    // macOS: read-only.
    let macos = w.engine.macos_items().unwrap();
    assert!(macos.iter().all(|i| i.action == SystemAction::Details));
}
