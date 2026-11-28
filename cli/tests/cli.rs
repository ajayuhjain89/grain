//! End-to-end tests of the `grain` binary against fixture trees.

use std::path::Path;
use std::process::{Command, Output};

use grain_core::testkit::Fixture;
use serde_json::Value;

/// A fixture outside the system temp dir: `/private/var/folders` is itself
/// classified (Caches and temp), which would hide every other category.
fn fixture() -> Fixture {
    Fixture::new_in(Path::new(env!("CARGO_TARGET_TMPDIR")))
}

/// `grain` with its own empty Grain folder (`GRAIN_SUPPORT_DIR`), never the
/// developer's `~/Library/Application Support/Grain`.
fn grain(args: &[&str]) -> Output {
    let support = tempfile::tempdir().expect("temp dir");
    Command::new(env!("CARGO_BIN_EXE_grain"))
        .args(args)
        .env("GRAIN_SUPPORT_DIR", support.path())
        .output()
        .expect("run grain")
}

fn root(f: &Fixture) -> &str {
    f.root().to_str().expect("fixture path is UTF-8")
}

fn stdout_json(out: &Output) -> Value {
    assert!(
        out.status.success(),
        "grain failed: {:?}\nstderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "stdout is not JSON ({e}): {}",
            String::from_utf8_lossy(&out.stdout)
        )
    })
}

#[test]
fn scan_json_has_totals() {
    let mut f = fixture();
    f.file("a.txt", 10_000)
        .file("sub/b.txt", 20_000)
        .file("sub/deeper/c.txt", 30_000);
    let json = stdout_json(&grain(&["scan", root(&f), "--json", "--no-snapshot"]));
    assert_eq!(json["files"], 3);
    assert!(json["allocated"].as_u64().unwrap() >= 60_000);
    assert_eq!(json["skipped"], Value::Array(vec![]));
}

#[test]
fn scan_counts_hard_links_once() {
    let mut f = fixture();
    f.file("a.bin", 100_000)
        .hardlink("a.bin", "sub/b.bin")
        .file("c.bin", 10_000);
    let json = stdout_json(&grain(&["scan", root(&f), "--json", "--no-snapshot"]));
    // Two distinct files, like `allocated`.
    assert_eq!(json["files"], 2);
    let allocated = json["allocated"].as_u64().unwrap();
    assert!((110_000..200_000).contains(&allocated), "{allocated}");
}

#[test]
fn categories_json_lists_videos() {
    let mut f = fixture();
    f.file("clip.mov", 2_000_000).file("notes.txt", 1_000);
    let json = stdout_json(&grain(&["categories", root(&f), "--json"]));
    let cats = json["categories"].as_array().expect("categories array");
    let videos = cats
        .iter()
        .find(|c| c["category"] == "Videos")
        .unwrap_or_else(|| panic!("no Videos in {json}"));
    assert!(videos["bytes"].as_u64().unwrap() >= 2_000_000);
    // Largest first.
    assert_eq!(cats[0]["category"], "Videos");
}

#[test]
fn large_respects_min_and_top() {
    let mut f = fixture();
    f.file("a.bin", 3_000_000)
        .file("b.bin", 2_000_000)
        .file("c.bin", 1_000_000)
        .file("d.bin", 100_000);
    let names = |args: &[&str]| -> Vec<String> {
        let json = stdout_json(&grain(args));
        json["files"]
            .as_array()
            .expect("files array")
            .iter()
            .map(|e| e["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let r = root(&f);
    assert_eq!(
        names(&["large", r, "--min", "1.5M", "--top", "5", "--json"]),
        ["a.bin", "b.bin"]
    );
    assert_eq!(
        names(&["large", r, "--min", "500K", "--top", "1", "--json"]),
        ["a.bin"]
    );
    assert_eq!(names(&["large", r, "--json"]).len(), 4);
    assert!(names(&["large", r, "--top", "0", "--json"]).is_empty());
    let out = grain(&["large", r, "--top", "0"]);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout), "No files.\n");
}

#[test]
fn json_escapes_newlines_in_names() {
    let mut f = fixture();
    f.file("a\nb.mov", 1_000_000);
    let out = grain(&["large", root(&f), "--json"]);
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        text.contains(r#""a\nb.mov""#),
        "escaped name missing: {text}"
    );
    assert!(!text.contains("a\nb.mov"), "raw newline in JSON: {text}");
    let json = stdout_json(&out);
    assert_eq!(json["files"][0]["name"], "a\nb.mov");
    assert!(json["files"][0]["path"]
        .as_str()
        .unwrap()
        .ends_with("/a\nb.mov"));
}

#[test]
fn cli_reports_unreadable_folders() {
    let mut f = fixture();
    f.file("ok.txt", 1_000).unreadable_dir("locked");
    let out = grain(&["scan", root(&f), "--no-snapshot"]);
    assert!(out.status.success(), "status {:?}", out.status);
    let stderr = String::from_utf8_lossy(&out.stderr);
    // The CLI asks for Full Disk Access only when it lacks it (bug 13); the
    // child has the same access as this test (same responsible process).
    let has_access =
        std::fs::File::open("/Library/Application Support/com.apple.TCC/TCC.db").is_ok();
    let expected = if has_access {
        "1 folder wasn't scanned: macOS doesn't let apps read it."
    } else {
        "Couldn't read 1 folders. Grant Full Disk Access for a complete scan."
    };
    assert!(stderr.contains(expected), "stderr: {stderr}");
}

#[test]
fn unreadable_root_exits_3() {
    let mut f = fixture();
    f.unreadable_dir("locked");
    let locked = f.root().join("locked");
    let out = grain(&["scan", locked.to_str().unwrap(), "--no-snapshot"]);
    assert_eq!(
        out.status.code(),
        Some(3),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn bad_arguments_exit_2() {
    assert_eq!(grain(&["large", "--min", "lots"]).status.code(), Some(2));
    assert_eq!(grain(&["frobnicate"]).status.code(), Some(2));
}

#[test]
fn bench_small_tree_reports_all_metrics() {
    let out = grain(&["bench", "--files", "20000", "--json"]);
    // Exit 1 means a target was missed, which a debug build may do; anything
    // else is a failure of the bench itself.
    assert!(
        matches!(out.status.code(), Some(0 | 1)),
        "status {:?}\nstderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    let json: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "stdout is not JSON ({e}): {}",
            String::from_utf8_lossy(&out.stdout)
        )
    });
    let keys = [
        "scan_ms",
        "snapshot_load_ms",
        "peak_rss_bytes",
        "scan_peak_rss_bytes",
        "search_p95_ms",
        "layout_ms",
    ];
    let obj = json.as_object().expect("JSON object");
    let mut got: Vec<&str> = obj.keys().map(String::as_str).collect();
    got.sort_unstable();
    let mut want = keys.to_vec();
    want.sort_unstable();
    assert_eq!(got, want);
    for k in keys {
        assert!(obj[k].as_f64().is_some_and(|v| v >= 0.0), "{k}: {}", obj[k]);
    }
    assert!(obj["peak_rss_bytes"].as_u64().unwrap() > 1_000_000);
    assert!(obj["scan_peak_rss_bytes"].as_u64().unwrap() > 1_000_000);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(!stdout.contains("load="), "child output leaked: {stdout}");
}

#[test]
fn bench_load_child_is_hidden() {
    let out = grain(&["--help"]);
    let help = String::from_utf8_lossy(&out.stdout);
    assert!(help.contains("bench"), "{help}");
    assert!(!help.contains("__bench-load"), "{help}");
}

/// An idle Rust project in a fixture: git untouched for 200 days, with build
/// output (safe) and a dependency folder (review).
fn idle_project() -> Fixture {
    let f = fixture();
    f.project("proj", "Cargo.toml");
    f.file_aged("proj/.git/HEAD", 20, 200);
    f.file_aged("proj/.git/index", 100, 200);
    f.file_aged("proj/target/debug/app", 2_000_000, 1);
    f.file_aged("proj/src/main.rs", 1_000, 200);
    f
}

/// `grain` with no tools on `PATH`, so command rules skip at once.
fn grain_without_tools(args: &[&str]) -> Output {
    let support = tempfile::tempdir().expect("temp dir");
    grain_without_tools_in(support.path(), args)
}

/// [`grain_without_tools`] with `support` as its Grain folder.
fn grain_without_tools_in(support: &Path, args: &[&str]) -> Output {
    let empty = tempfile::tempdir().expect("temp dir");
    Command::new(env!("CARGO_BIN_EXE_grain"))
        .args(args)
        .env("PATH", empty.path())
        .env("GRAIN_SUPPORT_DIR", support)
        .output()
        .expect("run grain")
}

#[test]
fn the_grain_folder_comes_from_the_environment() {
    let f = idle_project();
    let support = tempfile::tempdir().expect("temp dir");
    std::fs::write(
        support.path().join("overrides.json"),
        r#"{"v":1,"rules_off":["projects.build_output"]}"#,
    )
    .unwrap();
    let json = stdout_json(&grain_without_tools_in(
        support.path(),
        &["suggestions", root(&f), "--json"],
    ));
    let rows = json["suggestions"].as_array().expect("suggestions array");
    assert!(
        rows.iter().all(|r| r["rule"] != "projects.build_output"),
        "the rule turned off in the temp folder still shows: {json}"
    );
}

#[test]
fn suggestions_json_has_confidence_and_top_evidence() {
    let f = idle_project();
    let json = stdout_json(&grain_without_tools(&["suggestions", root(&f), "--json"]));
    let rows = json["suggestions"].as_array().expect("suggestions array");
    let build = rows
        .iter()
        .find(|r| r["rule"] == "projects.build_output")
        .unwrap_or_else(|| panic!("no build output in {json}"));
    for key in [
        "id",
        "title",
        "reason",
        "safety",
        "confidence",
        "top_evidence",
    ] {
        assert!(build.get(key).is_some(), "no {key} in {build}");
    }
    assert_eq!(build["safety"], "safe");
    assert_eq!(build["confidence"], "high");
    assert_eq!(build["top_evidence"]["source"], "git");
    assert!(build["reclaimable"].as_u64().unwrap() >= 2_000_000);
    assert!(json["total"]["reclaimable"].as_u64().unwrap() >= 2_000_000);
    // Docker and xcrun are missing: their rules say why.
    let skipped = json["skipped"].as_array().expect("skipped array");
    assert!(
        skipped
            .iter()
            .any(|s| s["reason"] == "docker isn't installed"),
        "{json}"
    );
    // The text form ranks the same rows.
    let out = grain_without_tools(&["suggestions", root(&f)]);
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("Project build output") || text.contains("build"),
        "{text}"
    );
}

#[test]
fn junk_json_groups_findings_by_safety_and_rule() {
    let f = idle_project();
    let json = stdout_json(&grain_without_tools(&["junk", root(&f), "--json"]));
    let groups = json["groups"].as_array().expect("groups array");
    let safe = groups
        .iter()
        .find(|g| g["safety"] == "safe")
        .unwrap_or_else(|| panic!("no safe group in {json}"));
    let rule = safe["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["rule"] == "projects.build_output")
        .unwrap_or_else(|| panic!("no build output in {json}"));
    let items = rule["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert!(items[0]["path"].as_str().unwrap().ends_with("/proj/target"));
    assert!(rule["totals"]["reclaimable"].as_u64().unwrap() >= 2_000_000);
    assert!(safe["totals"]["on_disk"].as_u64().unwrap() >= 2_000_000);
}

/// `grain` with `home` as its home folder (the duplicate finder only looks
/// below home) and its own empty Grain folder.
fn grain_at_home(home: &Path, args: &[&str]) -> Output {
    // As the scan sees it (`/var` is `/private/var`).
    let home = std::fs::canonicalize(home).expect("canonical home");
    let support = tempfile::tempdir().expect("temp dir");
    Command::new(env!("CARGO_BIN_EXE_grain"))
        .args(args)
        .env("HOME", &home)
        .env_remove("SUDO_USER")
        .env("GRAIN_SUPPORT_DIR", support.path())
        .output()
        .expect("run grain")
}

#[test]
fn dupes_json_lists_a_fixture_group_with_one_keeper() {
    // Not under `/Users`: with HOME pointed at the fixture, the developer's
    // own home there would be another account's, which is never looked at.
    let mut f = Fixture::new();
    // `Fixture` writes the same bytes for the same size. The Documents copy
    // is also the older one, so it is kept by place and by age alike.
    f.file_aged("Documents/report.bin", 2_000_000, 30);
    f.file("Downloads/report copy.bin", 2_000_000)
        .file("Documents/other.bin", 1_500_000);
    let json = stdout_json(&grain_at_home(f.root(), &["dupes", root(&f), "--json"]));
    let groups = json["groups"].as_array().expect("groups array");
    assert_eq!(groups.len(), 1, "{json}");
    let g = &groups[0];
    assert_eq!(g["kind"], "file");
    assert_eq!(g["bytes_each"], 2_000_000);
    let copies = g["copies"].as_array().unwrap();
    assert_eq!(copies.len(), 2);
    let keepers: Vec<&Value> = copies.iter().filter(|c| c["keeps"] == true).collect();
    assert_eq!(keepers.len(), 1, "{json}");
    // Documents is more "home" than Downloads.
    assert!(keepers[0]["path"]
        .as_str()
        .unwrap()
        .ends_with("/Documents/report.bin"));
    assert!(g["frees"].as_u64().unwrap() >= 2_000_000);
    assert_eq!(json["total_reclaimable"], g["frees"]);
    assert_eq!(json["unreadable"], 0);
    assert_eq!(json["similar_projects"], Value::Array(vec![]));

    // Over 10 MB nothing is looked at.
    let json = stdout_json(&grain_at_home(
        f.root(),
        &["dupes", root(&f), "--min-size", "10mb", "--json"],
    ));
    assert_eq!(json["groups"], Value::Array(vec![]), "{json}");
    assert_eq!(json["total_reclaimable"], 0);

    // The text form marks the keeper and says the personal check is the app's.
    let out = grain_at_home(f.root(), &["dupes", root(&f)]);
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("keeps"), "{text}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("personal-file check runs in the app"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn dupes_rejects_other_min_sizes() {
    let out = grain(&["dupes", "--min-size", "5mb"]);
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("1mb, 10mb, 100mb"), "{err}");
}

// ---- history, health and activity ------------------------------------------

mod history_cmds {
    use super::*;
    use grain_core::history::{DailySample, HistoryStore};
    use std::sync::Arc;

    const GB: u64 = 1_000_000_000;
    const DAY: i64 = 86_400;

    fn now() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
    }

    fn sample(day: u32, docker: u64, freed: u64) -> DailySample {
        DailySample {
            day,
            taken_at: i64::from(day) * DAY + 43_200,
            used: 100 * GB + docker,
            free: 300 * GB,
            purgeable: 0,
            freed_by_grain: freed,
            reclaimable: 0,
            categories: vec![],
            owners: vec![("Docker".to_string(), docker)],
            folders: Vec::<(Arc<str>, u64)>::new(),
        }
    }

    /// A data dir holding a store: 1 GB a week for 6 weeks, then +15 GB in
    /// the last week for Docker.
    fn jump_store() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("history-ABCD.v1.log");
        let (mut store, _) = HistoryStore::open(&file);
        let today = (now() / DAY) as u32;
        let first = today - 47;
        for i in 0..=47u32 {
            let docker = if i <= 40 {
                10 * GB + u64::from(i) * GB / 7
            } else {
                10 * GB + 40 * GB / 7 + 15 * GB * u64::from(i - 40) / 7
            };
            let freed = if i == 47 { 2 * GB } else { 0 };
            store
                .append_sample(sample(first + i, docker, freed))
                .unwrap();
        }
        store.flush().unwrap();
        dir
    }

    fn run(args: &[&str], dir: &Path) -> (Output, String) {
        let mut a: Vec<&str> = args.to_vec();
        a.push("--data-dir");
        a.push(dir.to_str().unwrap());
        let out = grain(&a);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        (out, text)
    }

    #[test]
    fn history_prints_days_from_a_fixture_store() {
        let dir = jump_store();
        let (_, text) = run(&["history", "--days", "3"], dir.path());
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "{text}");
        let last = lines[2];
        assert!(last.contains("used 131 GB"), "{text}");
        assert!(last.contains("free 300 GB"), "{text}");
        assert!(last.contains("freed 2.0 GB"), "{text}");
        assert!(last.contains("top grower Docker"), "{text}");
        assert!(lines[0] < last, "oldest first: {text}");
    }

    #[test]
    fn health_prints_the_jump_with_evidence() {
        let dir = jump_store();
        let (_, text) = run(&["health"], dir.path());
        assert!(text.starts_with("1 thing looks unusual\n"), "{text}");
        assert!(text.contains("Docker grew 15 GB since"), "{text}");
        assert!(
            text.contains("It usually grows about 1 GB a week."),
            "{text}"
        );
        assert!(text.contains("Usually: 1 GB a week"), "{text}");
        assert!(
            text.contains("Full in about") || text.contains("Not filling up"),
            "{text}"
        );
    }

    #[test]
    fn activity_prints_last_hour() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("history-ABCD.v1.log");
        let (mut store, _) = HistoryStore::open(&file);
        let at = now() - 300;
        let b = |folder: &str, grew: i64| grain_core::history::Bucket {
            start: at.div_euclid(60) * 60,
            folder: folder.into(),
            owner: None,
            grew,
            background: false,
        };
        let old = grain_core::history::Bucket {
            start: (at - 3 * 3600).div_euclid(60) * 60,
            ..b("~/Old", 9 * GB as i64)
        };
        store
            .append_buckets(&[
                b("~/Downloads", 2 * GB as i64),
                b("~/Caches", 500_000_000),
                old,
            ])
            .unwrap();
        store.flush().unwrap();
        let (_, text) = run(&["activity"], dir.path());
        assert!(text.contains("~/Downloads"), "{text}");
        assert!(text.contains("2.0 GB"), "{text}");
        assert!(text.contains("~/Caches"), "{text}");
        assert!(!text.contains("~/Old"), "{text}");
        assert!(
            text.find("~/Downloads").unwrap() < text.find("~/Caches").unwrap(),
            "{text}"
        );
    }

    #[test]
    fn missing_store_says_recording_hasnt_started() {
        let dir = tempfile::tempdir().unwrap();
        for cmd in ["history", "health", "activity"] {
            let (_, text) = run(&[cmd], dir.path());
            assert_eq!(text, "Grain hasn't recorded any history yet.\n", "{cmd}");
        }
    }
}
