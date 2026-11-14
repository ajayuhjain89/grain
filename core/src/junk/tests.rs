//! Rule evaluation over fixture trees, with inline rules and fake usage.

use super::*;
use crate::overrides::Clock;
use crate::scan::{scan, CancelToken, NoProgress, ScanOptions};
use crate::testkit::Fixture;
use crate::{classify, rules, safety};
use std::sync::Arc;

const DAY: i64 = 86_400;

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

struct FixedClock(i64);

impl Clock for FixedClock {
    fn now(&self) -> i64 {
        self.0
    }
}

/// Usage with fixed answers, by display path.
#[derive(Default)]
struct FakeUsage {
    apps: HashMap<String, i64>,
    projects: HashMap<String, i64>,
}

impl UsageLookup for FakeUsage {
    fn app_last_used(&self, app_path: &str) -> Option<i64> {
        self.apps.get(app_path).copied()
    }
    fn app_use_count(&self, app_path: &str) -> Option<u32> {
        self.apps.get(app_path).map(|_| 1)
    }
    fn project_last_active(&self, project_root: &str) -> Option<i64> {
        self.projects.get(project_root).copied()
    }
}

/// A scanned, classified fixture whose root is the home folder, and
/// everything else a [`Context`] needs.
struct World {
    _f: Fixture,
    index: Index,
    home: String,
    usage: FakeUsage,
    installed: HashSet<String>,
    excluded: Vec<PathBuf>,
    defaults: HashMap<Toolchain, String>,
    _ov_dir: tempfile::TempDir,
    ov: Overrides,
}

impl World {
    fn new(f: Fixture) -> World {
        let mut index = scan(
            &ScanOptions::new(f.root()),
            &NoProgress,
            &CancelToken::new(),
        )
        .expect("scan")
        .index;
        let home = index.display_path(index.root());
        classify::apply_with_home(&mut index, Some(&home));
        safety::apply_with_home(&mut index, Some(&home));
        let defaults = toolchains::read_defaults(&home);
        let ov_dir = tempfile::tempdir().unwrap();
        let (ov, _) = Overrides::load(ov_dir.path(), Arc::new(FixedClock(now())));
        World {
            _f: f,
            index,
            home,
            usage: FakeUsage::default(),
            installed: HashSet::new(),
            excluded: Vec::new(),
            defaults,
            _ov_dir: ov_dir,
            ov,
        }
    }

    /// The display path of `rel` below the home.
    fn path(&self, rel: &str) -> String {
        format!("{}/{rel}", self.home)
    }

    fn id(&self, rel: &str) -> NodeId {
        self.index
            .find(&self.index.root_path().join(rel))
            .unwrap_or_else(|| panic!("no node {rel}"))
    }

    fn key(&self, rel: &str) -> ItemKey {
        ItemKey {
            path: self.path(rel),
            inode: self.index.node(self.id(rel)).inode,
        }
    }

    fn eval(&self, rules_toml: &str) -> Vec<Finding> {
        let set = rules::load(
            &[("test.toml", &format!("pack = \"Test\"\n\n{rules_toml}"))],
            None,
        );
        assert!(set.errors.is_empty(), "{:?}", set.errors);
        let cx = Context {
            index: &self.index,
            home: &self.home,
            now: now(),
            usage: &self.usage,
            installed_apps: &self.installed,
            excluded: &self.excluded,
            toolchain_defaults: &self.defaults,
        };
        evaluate(&set, &cx, &self.ov)
    }

    /// The items of `rule` in `findings`, as paths relative to the home,
    /// sorted.
    fn items(&self, findings: &[Finding], rule: &str) -> Vec<String> {
        let prefix = format!("{}/", self.home);
        let mut out: Vec<String> = findings
            .iter()
            .filter(|f| f.rule_id == rule)
            .flat_map(|f| &f.items)
            .map(|it| {
                self.index
                    .display_path(it.node)
                    .strip_prefix(&prefix)
                    .unwrap()
                    .to_string()
            })
            .collect();
        out.sort();
        out
    }
}

/// A rule in TOML. A safe rule comes back automatically, a review one not.
fn rule(id: &str, safety: &str, matchers: &str) -> String {
    let cb = if safety == "safe" {
        "\"automatically\""
    } else {
        "\"no\""
    };
    format!(
        "[[rule]]\nid = \"{id}\"\ntitle = \"{id} title\"\nsafety = \"{safety}\"\n\
         explanation = \"x\"\nconsequence = \"c\"\ncomes_back = {cb}\nevidence = [\"rule\"]\n\
         action = \"trash\"\nmatch = {{ {matchers} }}\n\n"
    )
}

fn total(w: &World, findings: &[Finding]) -> u64 {
    findings
        .iter()
        .flat_map(|f| &f.items)
        .map(|it| w.index.node(it.node).allocated)
        .sum()
}

#[test]
fn path_glob_dir_name_and_file_ext_match() {
    let mut f = Fixture::new();
    f.file("Library/Caches/com.app/blob", 4096)
        .file("stuff/node_modules/left-pad/index.js", 100)
        .file("stuff/a.DMG", 100)
        .file("stuff/b.txt", 100)
        // A file named like the folder isn't a folder.
        .file("other/node_modules", 10);
    let w = World::new(f);
    let found = w.eval(
        &(rule("caches", "safe", "path_glob = \"~/Library/Caches/*\"")
            + &rule("deps", "review", "dir_name = \"NODE_MODULES\"")
            + &rule("images", "review", "file_ext = [\"dmg\", \"iso\"]")),
    );
    assert_eq!(w.items(&found, "caches"), ["Library/Caches/com.app"]);
    assert_eq!(w.items(&found, "deps"), ["stuff/node_modules"]);
    assert_eq!(w.items(&found, "images"), ["stuff/a.DMG"]);
    let ev = &found[0].items[0].evidence;
    assert_eq!(ev.len(), 1);
    assert_eq!(ev[0].claim, "caches title");
    assert_eq!(ev[0].source, "Test rule");
    assert!(ev[0].reliable);
}

#[test]
fn outermost_match_wins() {
    let mut f = Fixture::new();
    f.file("Library/Caches/app/x.log", 100)
        .file("elsewhere/y.log", 100);
    let w = World::new(f);
    // The extension rule loads first; the folder still wins.
    let found = w.eval(
        &(rule("logs", "safe", "file_ext = \"log\"")
            + &rule("caches", "safe", "path_glob = \"~/Library/Caches/*\"")),
    );
    assert_eq!(w.items(&found, "caches"), ["Library/Caches/app"]);
    assert_eq!(w.items(&found, "logs"), ["elsewhere/y.log"]);
}

#[test]
fn specific_beats_broad_on_the_same_node() {
    let mut f = Fixture::new();
    f.file("Library/Caches/ms-playwright/chromium/chrome", 8192)
        .file("Library/Caches/com.app/blob", 4096);
    let w = World::new(f);
    let found = w.eval(
        &(rule("app_caches", "safe", "path_glob = \"~/Library/Caches/*\"")
            + &rule(
                "playwright",
                "review",
                "path_glob = \"~/Library/Caches/ms-playwright\"",
            )),
    );
    assert_eq!(
        w.items(&found, "playwright"),
        ["Library/Caches/ms-playwright"]
    );
    assert_eq!(w.items(&found, "app_caches"), ["Library/Caches/com.app"]);
}

#[test]
fn specific_beats_broad_inside_a_folder() {
    let mut f = Fixture::new();
    f.file(".cache/x/models/m.bin", 40_000)
        .file(".cache/x/other/o.bin", 20_000)
        .file(".cache/x/loose.txt", 5_000)
        .file(".cache/y/z.bin", 1_000);
    let w = World::new(f);
    let found = w.eval(
        &(rule("other_caches", "review", "path_glob = \"~/.cache/*\"")
            + &rule("models", "review", "path_glob = \"~/.cache/*/models\"")),
    );
    assert_eq!(w.items(&found, "models"), [".cache/x/models"]);
    assert_eq!(
        w.items(&found, "other_caches"),
        [".cache/x/loose.txt", ".cache/x/other", ".cache/y"]
    );
    // Every byte of the cache folder once.
    assert_eq!(total(&w, &found), w.index.node(w.id(".cache")).allocated);
    let x: u64 = found
        .iter()
        .flat_map(|f| &f.items)
        .filter(|it| {
            w.index
                .display_path(it.node)
                .starts_with(&w.path(".cache/x/"))
        })
        .map(|it| w.index.node(it.node).allocated)
        .sum();
    assert_eq!(x, w.index.node(w.id(".cache/x")).allocated);
}

#[test]
fn a_specific_match_deep_inside_narrows_every_folder_on_the_way() {
    let mut f = Fixture::new();
    f.file(".cache/x/a/models/m.bin", 4096)
        .file(".cache/x/a/b.bin", 4096)
        .file(".cache/x/c.bin", 4096);
    let w = World::new(f);
    let found = w.eval(
        &(rule("other_caches", "review", "path_glob = \"~/.cache/*\"")
            + &rule("models", "review", "path_glob = \"~/.cache/**/models\"")),
    );
    assert_eq!(w.items(&found, "models"), [".cache/x/a/models"]);
    assert_eq!(
        w.items(&found, "other_caches"),
        [".cache/x/a/b.bin", ".cache/x/c.bin"]
    );
    assert_eq!(total(&w, &found), w.index.node(w.id(".cache/x")).allocated);
}

#[test]
fn equal_specificity_ties_go_to_the_first_loaded() {
    let mut f = Fixture::new();
    f.file("Library/Caches/com.app/blob", 100)
        .file("Library/Stuff/com.app/blob", 100)
        .file("stuff/thing.cache/data", 100);
    let w = World::new(f);
    let a = rule("first", "safe", "path_glob = \"~/Library/Caches/*\"");
    let b = rule("second", "safe", "path_glob = \"~/Library/Caches/com.*\"");
    let found = w.eval(&(a.clone() + &b));
    assert_eq!(w.items(&found, "first"), ["Library/Caches/com.app"]);
    assert!(w.items(&found, "second").is_empty());
    let found = w.eval(&(b + &a));
    assert_eq!(w.items(&found, "second"), ["Library/Caches/com.app"]);
    assert!(w.items(&found, "first").is_empty());

    // No path_glob on either: both count 0.
    let by_name = rule("by_name", "review", "dir_name = \"thing.cache\"");
    let by_ext = rule("by_ext", "review", "file_ext = \"cache\"");
    let found = w.eval(&(by_name.clone() + &by_ext));
    assert_eq!(w.items(&found, "by_name"), ["stuff/thing.cache"]);
    assert!(w.items(&found, "by_ext").is_empty());
    let found = w.eval(&(by_ext + &by_name));
    assert_eq!(w.items(&found, "by_ext"), ["stuff/thing.cache"]);

    // Nested at equal specificity: the outer match keeps everything.
    let found = w.eval(
        &(rule(
            "inner",
            "review",
            "path_glob = \"~/Library/Stuff*/com.app\"",
        ) + &rule("outer", "review", "path_glob = \"~/Library/Stuff\"")),
    );
    assert_eq!(w.items(&found, "outer"), ["Library/Stuff"]);
    assert!(w.items(&found, "inner").is_empty());
}

#[test]
fn toolchain_not_default_skips_the_default() {
    let nvm_rule = rule("old_node", "review", "toolchain_not_default = \"nvm\"");
    let versions = ["v23.7.0", "v24.13.0", "v25.6.0"];
    let nvm = |alias: Option<&str>| {
        let mut f = Fixture::new();
        for v in versions {
            f.file(&format!(".nvm/versions/node/{v}/bin/node"), 100);
        }
        if let Some(a) = alias {
            std::fs::create_dir_all(f.root().join(".nvm/alias")).unwrap();
            std::fs::write(f.root().join(".nvm/alias/default"), a).unwrap();
        }
        let w = World::new(f);
        let found = w.eval(&nvm_rule);
        w.items(&found, "old_node")
    };
    let stale = [".nvm/versions/node/v23.7.0", ".nvm/versions/node/v24.13.0"];
    assert_eq!(nvm(Some("v25.6.0\n")), stale);
    assert_eq!(nvm(Some("node")), stale);
    assert_eq!(
        nvm(Some("24")),
        [".nvm/versions/node/v23.7.0", ".nvm/versions/node/v25.6.0"]
    );
    assert!(nvm(None).is_empty());

    let mut f = Fixture::new();
    f.file(
        ".rustup/toolchains/stable-aarch64-apple-darwin/bin/rustc",
        100,
    )
    .file(
        ".rustup/toolchains/nightly-aarch64-apple-darwin/bin/rustc",
        100,
    )
    .file(".pyenv/versions/3.11.9/bin/python", 100)
    .file(".pyenv/versions/3.12.4/bin/python", 100);
    std::fs::write(
        f.root().join(".rustup/settings.toml"),
        "version = \"12\"\ndefault_toolchain = \"stable-aarch64-apple-darwin\"\n",
    )
    .unwrap();
    std::fs::write(f.root().join(".pyenv/version"), "3.12.4\n").unwrap();
    let w = World::new(f);
    let found = w.eval(
        &(rule("old_rust", "review", "toolchain_not_default = \"rustup\"")
            + &rule("old_python", "review", "toolchain_not_default = \"pyenv\"")),
    );
    assert_eq!(
        w.items(&found, "old_rust"),
        [".rustup/toolchains/nightly-aarch64-apple-darwin"]
    );
    assert_eq!(w.items(&found, "old_python"), [".pyenv/versions/3.11.9"]);
}

#[test]
fn protected_managed_and_package_contents_never_match() {
    let mut f = Fixture::new();
    f.file("Foo.app/Contents/Resources/inside.log", 100)
        .file("Library/Application Support/Grain/grain.log", 100)
        .file("Pics.photoslibrary/database/x.log", 100)
        .file("managed/sys.log", 100)
        .file("plain/ok.log", 100);
    let mut w = World::new(f);
    let managed = w.id("managed/sys.log");
    w.index.node_mut(managed).safety = Safety::Managed as u8;
    let found = w.eval(&rule("logs", "safe", "file_ext = \"log\""));
    assert_eq!(w.items(&found, "logs"), ["plain/ok.log"]);
}

#[test]
fn user_exclusions_never_match() {
    let mut f = Fixture::new();
    f.file("Library/Caches/keep/a", 100)
        .file("Library/Caches/gone/a", 100)
        .file("Library/Caches/big/precious/p", 4096)
        .file("Library/Caches/big/rest", 4096);
    let mut w = World::new(f);
    w.excluded = vec![
        PathBuf::from(w.path("Library/Caches/keep")),
        w.index.root_path().join("Library/Caches/big/precious"),
    ];
    let found = w.eval(&rule(
        "caches",
        "safe",
        "path_glob = \"~/Library/Caches/*\"",
    ));
    // An exclusion inside a matched folder narrows it.
    assert_eq!(
        w.items(&found, "caches"),
        ["Library/Caches/big/rest", "Library/Caches/gone"]
    );
    // Nothing below an exclusion matches either.
    let found = w.eval(&rule(
        "any",
        "review",
        "path_glob = \"~/Library/Caches/keep/*\"",
    ));
    assert!(found.is_empty());
}

#[test]
fn a_rule_turned_off_finds_nothing() {
    let mut f = Fixture::new();
    f.file("Library/Caches/ms-playwright/c", 100)
        .file("Library/Caches/com.app/c", 100);
    let mut w = World::new(f);
    let rules = rule("app_caches", "safe", "path_glob = \"~/Library/Caches/*\"")
        + &rule(
            "playwright",
            "review",
            "path_glob = \"~/Library/Caches/ms-playwright\"",
        );
    w.ov.set_rule("app_caches", false);
    let found = w.eval(&rules);
    assert_eq!(found.len(), 1);
    assert_eq!(
        w.items(&found, "playwright"),
        ["Library/Caches/ms-playwright"]
    );
    w.ov.set_rule("app_caches", true);
    w.ov.set_rule("playwright", false);
    let found = w.eval(&rules);
    assert_eq!(
        w.items(&found, "app_caches"),
        ["Library/Caches/com.app", "Library/Caches/ms-playwright"]
    );
}

#[test]
fn kept_and_snoozed_items_are_left_out() {
    let mut f = Fixture::new();
    f.file("Library/Caches/a/x", 100)
        .file("Library/Caches/b/x", 100)
        .file("Library/Caches/c/x", 100)
        .file("Library/Caches/d/models/m", 100)
        .file("Library/Caches/d/rest", 100);
    let mut w = World::new(f);
    let (a, b, models) = (
        w.key("Library/Caches/a"),
        w.key("Library/Caches/b"),
        w.key("Library/Caches/d/models"),
    );
    w.ov.keep(&a);
    w.ov.not_now(&b);
    w.ov.keep(&models);
    let found = w.eval(
        &(rule("caches", "safe", "path_glob = \"~/Library/Caches/*\"")
            + &rule(
                "models",
                "review",
                "path_glob = \"~/Library/Caches/*/models\"",
            )),
    );
    // The kept models folder still claims its bytes: the broader rule
    // doesn't offer it as part of `d`.
    assert_eq!(
        w.items(&found, "caches"),
        ["Library/Caches/c", "Library/Caches/d/rest"]
    );
    assert!(w.items(&found, "models").is_empty());
}

#[test]
fn inside_project_and_project_untouched_days() {
    let f = Fixture::new();
    let old = f.project("code/old", ".git");
    let new = f.project("code/new", "Cargo.toml");
    let unknown = f.project("code/unknown", "package.json");
    for p in [&old, &new, &unknown] {
        std::fs::create_dir_all(p.join("target")).unwrap();
        std::fs::write(p.join("target/out.bin"), [0u8; 100]).unwrap();
    }
    std::fs::create_dir_all(f.root().join("misc/target")).unwrap();
    std::fs::write(f.root().join("misc/target/x"), [0u8; 100]).unwrap();
    let mut w = World::new(f);
    w.usage
        .projects
        .insert(w.path("code/old"), now() - 200 * DAY);
    w.usage
        .projects
        .insert(w.path("code/new"), now() - 10 * DAY);
    let found = w.eval(&rule(
        "build",
        "safe",
        "dir_name = \"target\", inside_project = true, project_untouched_days = 183",
    ));
    assert_eq!(w.items(&found, "build"), ["code/old/target"]);
    let ev = &found[0].items[0].evidence;
    assert_eq!(ev.len(), 2);
    assert_eq!(ev[1].source, "git");
    assert!(ev[1].reliable);
    assert_eq!(ev[1].claim, "Project untouched for 200 days");

    // Without the age matcher, every project's build output, and still not
    // the `target` outside a project.
    let found = w.eval(&rule(
        "build",
        "safe",
        "dir_name = \"target\", inside_project = true",
    ));
    assert_eq!(
        w.items(&found, "build"),
        ["code/new/target", "code/old/target", "code/unknown/target"]
    );
}

#[test]
fn app_not_installed_matches_leftovers_only() {
    let mut f = Fixture::new();
    f.file("Library/Application Support/com.old.app/data/x", 100)
        .file(
            "Library/Application Support/com.maker.installed/data/x",
            100,
        )
        .file("Library/Application Support/com.maker.helper/data/x", 100)
        .file("Library/Application Support/OldApp/data/x", 100);
    let mut w = World::new(f);
    let leftovers = rule("leftovers", "review", "app_not_installed = true");
    // No list of installed apps: unknown, nothing matches.
    assert!(w.eval(&leftovers).is_empty());
    w.installed = HashSet::from(["com.maker.installed".to_string(), "Safari".to_string()]);
    let found = w.eval(&leftovers);
    // A plain name (`OldApp`) is never sure to be an app's; a bundle id of
    // the installed app's vendor is that vendor's.
    assert_eq!(
        w.items(&found, "leftovers"),
        ["Library/Application Support/com.old.app"]
    );
}

#[test]
fn in_downloads_and_older_than_days() {
    let f = Fixture::new();
    f.file_aged("Downloads/old.dmg", 100, 40);
    f.file_aged("Downloads/new.dmg", 100, 5);
    f.file_aged("Downloads/sub/older.pkg", 100, 90);
    f.file_aged("Desktop/old.dmg", 100, 40);
    let w = World::new(f);
    let found = w.eval(&rule(
        "installers",
        "review",
        "file_ext = [\"dmg\", \"pkg\"], in_downloads = true, older_than_days = 30",
    ));
    assert_eq!(
        w.items(&found, "installers"),
        ["Downloads/old.dmg", "Downloads/sub/older.pkg"]
    );
    let ev = &found[0].items[0].evidence;
    assert_eq!(ev.len(), 2);
    assert!(!ev[1].reliable, "a modification time is weak evidence");
    assert!(
        ev[1].claim.starts_with("Not modified for "),
        "{}",
        ev[1].claim
    );
}

/// `unused_days` makes an app rule: it is evaluated over the installed apps
/// (`evaluate_unused_apps`), and the tree pass finds nothing for it.
#[test]
fn app_rules_find_nothing_in_the_tree_pass() {
    let mut f = Fixture::new();
    f.file("Applications/Old.app/Contents/MacOS/old", 100);
    let mut w = World::new(f);
    w.usage
        .apps
        .insert(w.path("Applications/Old.app"), now() - 400 * DAY);
    let found = w.eval(&rule("unused", "review", "unused_days = 183"));
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn globs_without_a_literal_folder_and_dotted_extensions() {
    let mut f = Fixture::new();
    f.file("a/b/iPhone.IPSW", 100)
        .file("a/models/m", 100)
        .file("c/backup.tar.gz", 100)
        .file("c/other.gz", 100);
    let w = World::new(f);
    let found = w.eval(
        &(rule("ipsw", "review", "path_glob = \"/**/*.ipsw\"")
            + &rule("models", "review", "path_glob = \"/**/models\"")
            + &rule("tarballs", "review", "file_ext = \"tar.gz\"")),
    );
    // Globs are case-sensitive, like the paths they match.
    assert!(w.items(&found, "ipsw").is_empty());
    assert_eq!(w.items(&found, "models"), ["a/models"]);
    assert_eq!(w.items(&found, "tarballs"), ["c/backup.tar.gz"]);
    let found = w.eval(&rule("ipsw", "review", "path_glob = \"/**/*.IPSW\""));
    assert_eq!(w.items(&found, "ipsw"), ["a/b/iPhone.IPSW"]);
}

#[test]
fn each_glob_of_a_rule_has_its_own_specificity_and_one_finding() {
    let mut f = Fixture::new();
    f.file("Library/Caches/ms-playwright/chromium/chrome", 8192)
        .file("Library/Caches/com.app/blob", 4096)
        .file(".cache/puppeteer/chrome/x", 4096)
        .file(".cache/other/x", 4096);
    let w = World::new(f);
    // The browser rule loads last: its `~/Library/Caches/ms-playwright` (4)
    // still beats app caches (3), and its `~/.cache/puppeteer` (3) beats
    // `~/.cache/*` (2), though the rule's broadest glob would tie neither.
    let found = w.eval(
        &(rule("app_caches", "safe", "path_glob = \"~/Library/Caches/*\"")
            + &rule("xdg", "review", "path_glob = \"~/.cache/*\"")
            + &rule(
                "browsers",
                "review",
                "path_glob = [\"~/Library/Caches/ms-playwright\", \"~/.cache/puppeteer\"]",
            )),
    );
    assert_eq!(
        w.items(&found, "browsers"),
        [".cache/puppeteer", "Library/Caches/ms-playwright"]
    );
    assert_eq!(found.iter().filter(|f| f.rule_id == "browsers").count(), 1);
    assert_eq!(w.items(&found, "app_caches"), ["Library/Caches/com.app"]);
    assert_eq!(w.items(&found, "xdg"), [".cache/other"]);
}

#[test]
fn project_part_takes_only_what_classify_made_that_part() {
    let mut f = Fixture::new();
    f.project("code/app", "package.json");
    f.file("code/app/node_modules/a/index.js", 100)
        .file("code/app/node_modules/a/node_modules/b/index.js", 100)
        .file("code/app/build/out.js", 100)
        .file("code/app/src/build/script.sh", 100)
        .file("loose/build/out.js", 100);
    let w = World::new(f);
    let found = w.eval(
        &(rule("deps", "review", "project_part = \"dependencies\"")
            + &rule(
                "out",
                "safe",
                "dir_name = \"build\", project_part = \"build_output\"",
            )),
    );
    assert_eq!(w.items(&found, "deps"), ["code/app/node_modules"]);
    assert_eq!(w.items(&found, "out"), ["code/app/build"]);
}
