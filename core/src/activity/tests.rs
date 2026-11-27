use super::*;
use crate::index::Index;
use crate::live::{plan_batch, FsChange};
use crate::testkit::{VirtualTree, VIRTUAL_HOME};
use std::path::{Path, PathBuf};

const GB: i64 = 1_000_000_000;
const T0: i64 = 1_700_000_040;

fn home() -> PathBuf {
    PathBuf::from(VIRTUAL_HOME)
}

fn grow(folder: &str, owner: Option<&str>, bytes: i64) -> (String, Option<String>, i64) {
    (folder.to_string(), owner.map(str::to_string), bytes)
}

fn none() -> HashSet<String> {
    HashSet::new()
}

fn node(index: &Index, path: &str) -> crate::index::NodeId {
    index.find(Path::new(path)).unwrap()
}

#[test]
fn owner_folder_wins_over_depth_rule() {
    let mut t = VirtualTree::new(T0);
    t.file(
        "~/Library/Containers/com.docker.docker/Data/vms/0/data/Docker.raw",
        1_000,
        0,
    );
    let index = t.finish();
    let n = node(
        &index,
        "/Users/me/Library/Containers/com.docker.docker/Data/vms/0/data/Docker.raw",
    );
    let top: HashSet<_> = [node(&index, "/Users/me/Library")].into();
    let (folder, owner) = attribution_folder(&index, n, Some(&home()), &top);
    assert_eq!(owner.as_deref(), Some("Docker"));
    assert_eq!(
        index.display_path(folder),
        "/Users/me/Library/Containers/com.docker.docker"
    );
}

#[test]
fn app_bundles_and_app_data_attribute_to_the_bundle_id() {
    let mut t = VirtualTree::new(T0);
    t.app("/Applications/Big.app", "com.big.app", 10);
    t.file("~/Library/Application Support/Big/data.bin", 5, 0);
    t.file("~/Library/Containers/com.big.app/Data/x", 5, 0);
    let index = t.finish();
    let top = HashSet::new();
    for p in [
        "/Applications/Big.app/Contents/MacOS/main",
        "/Users/me/Library/Application Support/Big/data.bin",
        "/Users/me/Library/Containers/com.big.app/Data/x",
    ] {
        let (_, owner) = attribution_folder(&index, node(&index, p), Some(&home()), &top);
        assert_eq!(owner.as_deref(), Some("com.big.app"), "{p}");
    }
}

#[test]
fn unowned_changes_roll_up_to_depth_4() {
    let mut t = VirtualTree::new(T0);
    t.file("~/Documents/a/b/c/d/e/f.bin", 1, 0);
    t.file("~/Movies/x.mov", 1, 0);
    let index = t.finish();
    let d4 = node(&index, "/Users/me/Documents/a/b/c");
    let d1 = node(&index, "/Users/me/Documents");
    let deep = node(&index, "/Users/me/Documents/a/b/c/d/e/f.bin");

    // No top folder: the folder at depth 4 (Documents/a/b/c).
    let (f, o) = attribution_folder(&index, deep, Some(&home()), &HashSet::new());
    assert_eq!((f, o), (d4, None));
    // A top folder at depth 1 is the nearest one within depth 4... but the
    // deepest allowed top folder wins.
    let top: HashSet<_> = [d1, d4].into();
    assert_eq!(attribution_folder(&index, deep, Some(&home()), &top).0, d4);
    let top: HashSet<_> = [d1].into();
    assert_eq!(attribution_folder(&index, deep, Some(&home()), &top).0, d1);
    // A file in a shallow folder counts in its folder.
    let m = node(&index, "/Users/me/Movies/x.mov");
    assert_eq!(
        attribution_folder(&index, m, Some(&home()), &HashSet::new()).0,
        node(&index, "/Users/me/Movies")
    );
}

#[test]
fn the_home_is_never_the_bucket_of_a_change_in_a_subfolder() {
    // On-screen finding F2: the home is always a top folder, so a change
    // in a small subfolder (Desktop) or a new one went to the home.
    let mut t = VirtualTree::new(T0);
    t.file("~/Desktop/live-check/big.bin", 1, 0);
    t.file("~/alert-check/big.bin", 1, 0);
    t.file("~/loose.bin", 1, 0);
    let index = t.finish();
    let home_id = node(&index, VIRTUAL_HOME);
    let top: HashSet<_> = [home_id, node(&index, "/Users")].into();
    let at = |p: &str| {
        let (f, o) = attribution_folder(&index, node(&index, p), Some(&home()), &top);
        assert_eq!(o, None, "{p}");
        index.display_path(f)
    };
    // The new folder itself, not the home and not /Users.
    assert_eq!(
        at("/Users/me/Desktop/live-check"),
        "/Users/me/Desktop/live-check"
    );
    assert_eq!(
        at("/Users/me/Desktop/live-check/big.bin"),
        "/Users/me/Desktop/live-check"
    );
    assert_eq!(at("/Users/me/alert-check"), "/Users/me/alert-check");
    // A top folder below the home still wins over the new folder.
    let top: HashSet<_> = [home_id, node(&index, "/Users/me/Desktop")].into();
    let (f, _) = attribution_folder(
        &index,
        node(&index, "/Users/me/Desktop/live-check"),
        Some(&home()),
        &top,
    );
    assert_eq!(index.display_path(f), "/Users/me/Desktop");
    // A file right in the home, or the home itself, counts in the home.
    assert_eq!(at("/Users/me/loose.bin"), "/Users/me");
    assert_eq!(at("/Users/me"), "/Users/me");
}

#[test]
fn the_home_folder_is_named_so_in_alerts() {
    let mut a = ActivityTracker::new(AlertSettings::default());
    a.set_home(Some("/Users/me".into()));
    a.record(T0, &[grow("/Users/me", None, 6 * GB)], 6 * GB, &none(), &[]);
    let alerts = a.poll_alerts(T0 + 60);
    assert_eq!(alerts.len(), 1);
    assert_eq!(
        alerts[0].title,
        "Your home folder grew 6 GB in the last 10 minutes."
    );
}

#[test]
fn six_gb_in_ten_minutes_raises_one_alert_naming_the_owner() {
    let mut a = ActivityTracker::new(AlertSettings::default());
    a.set_owner_name("Docker", "Docker");
    a.record(
        T0,
        &[grow("/d", Some("Docker"), 3 * GB)],
        3 * GB,
        &none(),
        &[],
    );
    a.record(
        T0 + 300,
        &[grow("/d", Some("Docker"), 3 * GB)],
        3 * GB,
        &none(),
        &[],
    );
    let alerts = a.poll_alerts(T0 + 301);
    assert_eq!(alerts.len(), 1);
    let r = &alerts[0];
    assert_eq!(r.title, "Docker's data grew 6 GB in the last 10 minutes.");
    assert_eq!((r.bytes, r.window_secs), (6_000_000_000, 600));
    assert_eq!(r.owner.as_deref(), Some("Docker"));
    assert_eq!(r.folder, "/d");
    // No change: no repeat.
    assert!(a.poll_alerts(T0 + 302).is_empty());
}

#[test]
fn unowned_alert_names_the_folder() {
    let mut a = ActivityTracker::new(AlertSettings::default());
    a.record(
        T0,
        &[grow("/Users/me/Movies", None, 6 * GB)],
        6 * GB,
        &none(),
        &[],
    );
    let alerts = a.poll_alerts(T0 + 1);
    assert_eq!(alerts[0].title, "Movies grew 6 GB in the last 10 minutes.");
}

#[test]
fn a_still_growing_folder_updates_the_same_alert_within_the_hour() {
    let mut a = ActivityTracker::new(AlertSettings::default());
    a.record(T0, &[grow("/d", None, 6 * GB)], 6 * GB, &none(), &[]);
    let first = a.poll_alerts(T0 + 1);
    a.record(T0 + 120, &[grow("/d", None, 2 * GB)], 2 * GB, &none(), &[]);
    let second = a.poll_alerts(T0 + 121);
    assert_eq!((first.len(), second.len()), (1, 1));
    assert_eq!(first[0].id, second[0].id);
    assert!(second[0].bytes > first[0].bytes);
    assert!(first[0].id.starts_with("/d"));
}

#[test]
fn a_burst_across_the_hour_keeps_one_alert() {
    // Final review 9: 14:58 and 15:00 are the same burst.
    let mut a = ActivityTracker::new(AlertSettings::default());
    let before_hour = (T0.div_euclid(3600) + 1) * 3600 - 120;
    a.record(
        before_hour,
        &[grow("/d", None, 6 * GB)],
        6 * GB,
        &none(),
        &[],
    );
    let first = a.poll_alerts(before_hour + 1);
    a.record(
        before_hour + 180,
        &[grow("/d", None, 2 * GB)],
        2 * GB,
        &none(),
        &[],
    );
    let second = a.poll_alerts(before_hour + 181);
    assert_eq!((first.len(), second.len()), (1, 1));
    assert_eq!(first[0].id, second[0].id);
    // A new burst over an hour later is a new alert.
    let later = before_hour + 2 * 3600;
    a.record(later, &[grow("/d", None, 6 * GB)], 6 * GB, &none(), &[]);
    let third = a.poll_alerts(later + 1);
    assert_eq!(third.len(), 1);
    assert_ne!(third[0].id, first[0].id);
}

#[test]
fn a_move_between_folders_raises_no_alert() {
    let mut a = ActivityTracker::new(AlertSettings::default());
    a.record(
        T0,
        &[grow("/from", None, -6 * GB), grow("/to", None, 6 * GB)],
        0,
        &none(),
        &[],
    );
    assert!(a.poll_alerts(T0 + 1).is_empty());
}

#[test]
fn put_back_is_not_alert_growth() {
    let mut a = ActivityTracker::new(AlertSettings::default());
    let buckets = a.record(
        T0,
        &[grow("/d", None, 6 * GB)],
        6 * GB,
        &none(),
        &[("/d".to_string(), 6 * GB)],
    );
    assert!(buckets.is_empty());
    assert!(a.poll_alerts(T0 + 1).is_empty());
}

#[test]
fn grains_own_dir_is_ignored() {
    let mut t = VirtualTree::new(T0);
    t.file("~/Library/Application Support/Grain/history.log", 10, 0);
    t.file("~/Documents/x", 1, 0);
    let index = t.finish();
    let own = PathBuf::from("/Users/me/Library/Application Support/Grain");
    let changes = [FsChange::new(own.join("history.log"), 0)];
    let batch = plan_batch(&index, &changes, &[], &[own]);
    assert!(batch.shallow.is_empty() && batch.deep.is_empty());
    // Nothing planned, so nothing reaches the tracker.
    let mut a = ActivityTracker::new(AlertSettings::default());
    let growth: Vec<_> = batch
        .shallow
        .iter()
        .map(|_| grow("/x", None, 10 * GB))
        .collect();
    assert!(a.record(T0, &growth, 10 * GB, &none(), &[]).is_empty());
    assert!(a.poll_alerts(T0 + 1).is_empty());
    assert!(a.rates(T0 + 1).is_empty());
}

#[test]
fn shrinks_never_alert() {
    let mut a = ActivityTracker::new(AlertSettings::default());
    a.record(T0, &[grow("/d", None, -9 * GB)], -9 * GB, &none(), &[]);
    assert!(a.poll_alerts(T0 + 1).is_empty());
}

fn hours_of_background(b: &mut Buckets, owner: &str, hours: i64, per_hour: i64, now: i64) {
    for h in 0..hours {
        b.add(now - 2 * 3600 - h * 3600, "/f", Some(owner), per_hour, true);
    }
}

#[test]
fn background_writer_needs_24_hours_of_baseline() {
    let now = T0 + 40 * 86_400;
    let a = ActivityTracker::new(AlertSettings::default());
    let mut b = Buckets::default();
    hours_of_background(&mut b, "com.x", 23, 10_000_000, now);
    b.add(now - 120, "/f", Some("com.x"), 2 * GB, true);
    assert!(a.background_flags(now, &b).is_empty());
    hours_of_background(&mut b, "com.x", 24, 10_000_000, now);
    assert_eq!(a.background_flags(now, &b).len(), 1);
}

#[test]
fn background_writer_flags_over_3x_and_500_mb() {
    let now = T0 + 40 * 86_400;
    let a = ActivityTracker::new(AlertSettings::default());
    let mut b = Buckets::default();
    hours_of_background(&mut b, "com.x", 30, 200_000_000, now);
    // 3x baseline (600 MB) is over 500 MB, but must exceed 3x: not flagged.
    b.add(now - 120, "/f", Some("com.x"), 600_000_000, true);
    assert!(a.background_flags(now, &b).is_empty());
    b.add(now - 90, "/f", Some("com.x"), 100_000_000, true);
    let flags = a.background_flags(now, &b);
    assert_eq!(
        flags,
        vec![BackgroundWriter {
            owner: "com.x".into(),
            hour_growth: 700_000_000,
            baseline: 200_000_000
        }]
    );
    // Over 3x a tiny baseline but under 500 MB: not flagged.
    let mut small = Buckets::default();
    hours_of_background(&mut small, "com.y", 30, 1_000_000, now);
    small.add(now - 120, "/f", Some("com.y"), 400_000_000, true);
    assert!(a.background_flags(now, &small).is_empty());
    // Foreground growth is no background writing.
    let mut fg = Buckets::default();
    hours_of_background(&mut fg, "com.z", 30, 1_000_000, now);
    fg.add(now - 120, "/f", Some("com.z"), 2 * GB, false);
    assert!(a.background_flags(now, &fg).is_empty());
}

#[test]
fn growing_fast_is_half_the_alert_rate() {
    let mut a = ActivityTracker::new(AlertSettings::default());
    a.record(T0, &[grow("/slow", None, 2_500_000_000)], GB, &none(), &[]);
    a.record(T0, &[grow("/fast", None, 2_500_000_001)], GB, &none(), &[]);
    let rates = a.rates(T0 + 10);
    let get = |f: &str| rates.iter().find(|r| r.folder == f).unwrap();
    assert!(!get("/slow").growing_fast);
    assert!(get("/fast").growing_fast);
    assert_eq!(get("/fast").last_10_min, 2_500_000_001);
    assert_eq!(get("/fast").sparkline.len(), 30);
    assert_eq!(get("/fast").sparkline[29], 2_500_000_001);
}

#[test]
fn rates_cover_ten_minutes_an_hour_and_a_day_and_mark_background() {
    let mut a = ActivityTracker::new(AlertSettings::default());
    let bg: HashSet<String> = ["com.x".to_string()].into();
    a.record(T0, &[grow("/f", Some("com.x"), 100)], 0, &bg, &[]);
    a.record(T0 + 1_800, &[grow("/f", Some("com.x"), 10)], 0, &bg, &[]);
    a.record(T0 + 7_200, &[grow("/f", Some("com.x"), 1)], 0, &bg, &[]);
    let r = &a.rates(T0 + 7_201)[0];
    assert_eq!((r.last_10_min, r.last_hour, r.today), (1, 1, 111));
    assert!(r.background);
}
