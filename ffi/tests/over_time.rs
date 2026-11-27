//! Storage over time over the bridge: daily samples, Growth, Live activity,
//! Storage Health, the forecast and the notification requests. Run with the
//! `test-hooks` feature:
//! `cargo test -p grain-ffi --features test-hooks --test over_time`.
//!
//! Every engine here has its own temp data dir; fixture mode keeps its
//! history in `<data dir>/history-fixture.v1.log`, which some tests seed
//! before the engine opens it.

use grain_core::history::{DailySample, HistoryStore};
use grain_core::testkit::Fixture;
use grain_ffi::{
    ActivityBy, ActivityRange, Engine, EngineConfig, FfiError, FindingChartKind, FsChangeRecord,
    GrowthBy, GrowthRange, LiveState, NotifyKind, NotifyKinds, OverTimeSettings, Route,
    SampleReason, ScanListener, ScanProgressInfo, ScanRequest, ScanSummary,
};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const GB: u64 = 1_000_000_000;
const MB: u64 = 1_000_000;
const DAY: i64 = 86_400;
const HOUR: i64 = 3_600;

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

fn today() -> u32 {
    (now() / DAY) as u32
}

fn fixture() -> Fixture {
    let mut f = Fixture::new_in(Path::new(env!("CARGO_TARGET_TMPDIR")));
    f.file("Media/clip.mov", 400_000)
        .file("Docs/report.pdf", 90_000)
        .file("Plain/readme.txt", 10_000);
    f
}

fn engine_for(f: &Fixture, data: &Path) -> Arc<Engine> {
    Engine::new(EngineConfig {
        data_dir: Some(data.to_string_lossy().into_owned()),
        fixture_root: Some(f.root().to_string_lossy().into_owned()),
        ..Default::default()
    })
    .expect("engine")
}

fn history_file(data: &Path) -> PathBuf {
    data.join("history-fixture.v1.log")
}

/// Write `samples` where fixture mode's engine reads its history.
fn seed(data: &Path, samples: Vec<DailySample>) {
    let (mut store, _) = HistoryStore::open(&history_file(data));
    for s in samples {
        store.append_sample(s).unwrap();
    }
    store.flush().unwrap();
}

fn sample(day: u32, used: u64, free: u64, owners: &[(&str, u64)]) -> DailySample {
    DailySample {
        day,
        taken_at: i64::from(day) * DAY + 43_200,
        used,
        free,
        purgeable: 0,
        freed_by_grain: 0,
        reclaimable: 0,
        categories: vec![],
        owners: owners.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
        folders: vec![],
    }
}

/// 48 days ending today: Docker grows 1 GB a week, then 15 GB in the last
/// 2 days; used space follows it. With `two`, "AI models" jumps too.
fn docker_jump(two: bool) -> Vec<DailySample> {
    let t = today();
    (0..=47u32)
        .map(|d| {
            let docker = if d <= 45 {
                10 * GB + u64::from(d) * GB / 7
            } else {
                10 * GB + 45 * GB / 7 + 15 * GB * u64::from(d - 45) / 2
            };
            let ai = if two && d > 45 { 30 * GB } else { 5 * GB };
            sample(
                t - 47 + d,
                100 * GB + docker + ai,
                300 * GB,
                &[("Docker", docker), ("AI models", ai)],
            )
        })
        .collect()
}

#[derive(Default)]
struct Recorder {
    done: Mutex<Option<Result<ScanSummary, FfiError>>>,
    cv: Condvar,
}

impl Recorder {
    fn wait(&self) -> ScanSummary {
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut done = self.done.lock().unwrap();
        while done.is_none() {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "the scan never ended");
            done = self.cv.wait_timeout(done, left).unwrap().0;
        }
        done.clone().unwrap().expect("scan finished")
    }
}

impl ScanListener for Recorder {
    fn on_progress(&self, _p: ScanProgressInfo) {}
    fn on_finished(&self, s: ScanSummary) {
        *self.done.lock().unwrap() = Some(Ok(s));
        self.cv.notify_all();
    }
    fn on_failed(&self, e: FfiError) {
        *self.done.lock().unwrap() = Some(Err(e));
        self.cv.notify_all();
    }
}

fn scan(engine: &Engine) -> ScanSummary {
    let rec = Arc::new(Recorder::default());
    engine
        .start_scan(ScanRequest::default(), rec.clone())
        .expect("start");
    rec.wait()
}

fn wait_until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < deadline, "never: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Scan, and wait for the scan-end sample.
fn scan_and_sample(engine: &Engine) {
    scan(engine);
    wait_until("the scan-end sample", || {
        engine
            .growth(GrowthRange::Week, GrowthBy::App)
            .unwrap()
            .points
            .len()
            == 1
    });
}

fn change(path: &Path) -> FsChangeRecord {
    FsChangeRecord {
        path: path.to_string_lossy().into_owned(),
        flags: 0,
        id: 0,
    }
}

fn grow(engine: &Engine, folder: &Path, name: &str, bytes: usize) {
    std::fs::create_dir_all(folder).unwrap();
    std::fs::write(folder.join(name), vec![7u8; bytes]).unwrap();
    let s = engine.apply_changes(vec![change(folder)], 0).unwrap();
    assert!(s.grew > 0, "{s:?}");
}

fn only(kinds: NotifyKinds) -> OverTimeSettings {
    OverTimeSettings {
        notify: kinds,
        ..OverTimeSettings::default()
    }
}

const NONE: NotifyKinds = NotifyKinds {
    fast_growth: false,
    low_space: false,
    health: false,
    weekly: false,
    new_reclaimable: false,
};

fn weekday(day: u32) -> &'static str {
    [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ][((day + 4) % 7) as usize]
}

#[test]
fn scan_end_records_a_sample() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    scan_and_sample(&engine);
    let g = engine.growth(GrowthRange::Week, GrowthBy::App).unwrap();
    let p = &g.points[0];
    assert_eq!(p.day, today());
    assert!(p.used > 0 && p.free > 0, "{p:?}");
    assert!(g.recording_since.is_some());
    // Flushed at the sample: the file holds it.
    let (store, _) = HistoryStore::open(&history_file(data.path()));
    assert_eq!(store.samples().len(), 1);
    assert!(store.samples()[0]
        .folders
        .iter()
        .any(|(p, _)| p.ends_with("/Media")));
}

#[test]
fn launch_seeds_day_zero_once() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    // Nothing loaded: nothing to sample.
    assert!(engine.record_sample(SampleReason::Launch).is_err());
    // A snapshot from an earlier version of Grain (no history yet).
    let walked = grain_core::scan::scan(
        &grain_core::scan::ScanOptions::new(f.root()),
        &grain_core::scan::NoProgress,
        &grain_core::scan::CancelToken::new(),
    )
    .unwrap();
    grain_core::index::snapshot::save(&walked.index, 1, &data.path().join("snapshots/fixture.bin"))
        .unwrap();
    engine.load_snapshot().unwrap().expect("a snapshot");
    engine.record_sample(SampleReason::Launch).unwrap();
    let (store, _) = HistoryStore::open(&history_file(data.path()));
    assert_eq!(store.samples().len(), 1);
    let first = store.samples()[0].clone();
    assert_eq!(first.day, today());
    assert!(first.used > 0);
    // Today has a sample now: a second launch takes none.
    std::thread::sleep(Duration::from_millis(1_100));
    engine.record_sample(SampleReason::Launch).unwrap();
    engine.flush_history();
    let (store, _) = HistoryStore::open(&history_file(data.path()));
    assert_eq!(store.samples().len(), 1);
    assert_eq!(store.samples()[0].taken_at, first.taken_at);
    let g = engine.growth(GrowthRange::Week, GrowthBy::App).unwrap();
    assert_eq!(g.points.len(), 1);
}

#[test]
fn new_reclaimable_over_20_gb_notifies_when_enabled() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    scan_and_sample(&engine);
    let kinds = NotifyKinds {
        new_reclaimable: true,
        ..NONE
    };
    engine.set_over_time_settings(only(kinds));
    engine.debug_override_reclaimable(Some(GB)).unwrap();
    engine.record_sample(SampleReason::ScanEnd).unwrap();
    assert!(engine.pending_notifications(now(), false).is_empty());
    // +21 GB since the previous sample.
    engine.debug_override_reclaimable(Some(22 * GB)).unwrap();
    engine.record_sample(SampleReason::ScanEnd).unwrap();
    let n = engine.pending_notifications(now(), false);
    assert_eq!(n.len(), 1, "{n:?}");
    assert_eq!(n[0].kind, NotifyKind::NewReclaimable);
    assert_eq!(n[0].route, Route::Suggestions);
    assert!(n[0].body.contains("21 GB"), "{n:?}");
    // Sent: not again.
    assert!(engine.pending_notifications(now(), false).is_empty());
    // A rise of 1 GB is nothing new; and with the kind off nothing comes.
    engine.debug_override_reclaimable(Some(23 * GB)).unwrap();
    engine.record_sample(SampleReason::ScanEnd).unwrap();
    assert!(engine
        .pending_notifications(now() + DAY + 60, false)
        .is_empty());
    engine.set_over_time_settings(only(NONE));
    engine.debug_override_reclaimable(Some(60 * GB)).unwrap();
    engine.record_sample(SampleReason::ScanEnd).unwrap();
    assert!(engine
        .pending_notifications(now() + 2 * DAY, false)
        .is_empty());
}

#[test]
fn growth_by_app_lists_the_biggest_changes_first_with_shrinks_after() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let t = today();
    seed(
        data.path(),
        vec![
            sample(
                t - 3,
                100 * GB,
                200 * GB,
                &[
                    ("A", 10 * GB),
                    ("B", 10 * GB),
                    ("C", 10 * GB),
                    ("D", 10 * GB),
                    ("E", 3 * GB),
                ],
            ),
            sample(
                t - 1,
                103 * GB + 500 * MB,
                196 * GB + 500 * MB,
                &[
                    ("A", 15 * GB),
                    ("B", 11 * GB),
                    ("C", 8 * GB),
                    ("D", 9 * GB + 500 * MB),
                    ("E", 3 * GB),
                ],
            ),
        ],
    );
    let engine = engine_for(&f, data.path());
    let g = engine.growth(GrowthRange::Week, GrowthBy::App).unwrap();
    let keys: Vec<&str> = g.rows.iter().map(|r| r.key.as_str()).collect();
    assert_eq!(keys, ["A", "B", "C", "D"]);
    assert_eq!(g.rows[0].delta, 5 * GB as i64);
    assert_eq!((g.rows[0].start, g.rows[0].end), (10 * GB, 15 * GB));
    assert_eq!(g.rows[2].delta, -2 * GB as i64);
    assert_eq!(g.change, (3 * GB + 500 * MB) as i64);
    assert_eq!(g.points.len(), 2);
    assert_eq!(g.available_ranges, vec![GrowthRange::Week]);
    assert_eq!(g.daily_samples, 2);
    // Labels, not apps of the index: no bundle, no path.
    assert_eq!(
        (g.rows[0].bundle_id.as_deref(), g.rows[0].path.as_deref()),
        (None, None)
    );
}

#[test]
fn growth_with_one_sample_compares_snapshot_to_now() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    scan_and_sample(&engine);
    grow(&engine, &f.root().join("Media"), "new.mov", 300_000);
    let g = engine.growth(GrowthRange::Week, GrowthBy::Folder).unwrap();
    assert_eq!(g.points.len(), 1);
    let media = g
        .rows
        .iter()
        .find(|r| r.key.ends_with("/Media"))
        .unwrap_or_else(|| panic!("no Media row in {:?}", g.rows));
    assert!(media.delta >= 300_000, "{media:?}");
    assert_eq!(media.name, "Media");
    assert!(media.node.is_some());
    assert_eq!(media.path.as_deref(), Some(media.key.as_str()));
    assert_eq!(media.bundle_id, None);
    assert_eq!(g.daily_samples, 1);
    assert_eq!(g.rows[0].key, media.key, "{:?}", g.rows);
    // By category it shows as Videos.
    let c = engine
        .growth(GrowthRange::Week, GrowthBy::Category)
        .unwrap();
    assert!(
        c.rows
            .iter()
            .any(|r| r.name == "Videos" && r.delta >= 300_000),
        "{c:?}"
    );
    assert!(c.by_category_ring.iter().any(|s| s.name == "Videos"));
}

#[test]
fn since_last_open_needs_12_hours_and_100_mb() {
    let f = fixture();
    let n = now();
    let at = |t: i64, used: u64, xcode: u64| DailySample {
        taken_at: t,
        day: (t / DAY) as u32,
        ..sample(
            0,
            used,
            500 * GB - used,
            &[("Xcode", xcode), ("Music", 5 * GB)],
        )
    };
    let data = tempfile::tempdir().unwrap();
    seed(
        data.path(),
        vec![
            at(n - 3 * DAY, 100 * GB, 20 * GB),
            at(n - 60, 103 * GB + 200 * MB, 22 * GB + 100 * MB),
        ],
    );
    let engine = engine_for(&f, data.path());
    assert_eq!(engine.since_last_open(n - 6 * HOUR), None, "under 12 hours");
    let s = engine.since_last_open(n - 3 * DAY + 60).expect("a card");
    let day = ((n - 3 * DAY) / DAY) as u32;
    assert_eq!(
        s.line,
        format!("Since {}: +3.2 GB, mostly Xcode (+2.1 GB)", weekday(day))
    );
    assert_eq!(s.delta, (3 * GB + 200 * MB) as i64);

    let small = tempfile::tempdir().unwrap();
    seed(
        small.path(),
        vec![
            at(n - 3 * DAY, 100 * GB, 20 * GB),
            at(n - 60, 100 * GB + 60 * MB, 20 * GB + 60 * MB),
        ],
    );
    let engine = engine_for(&f, small.path());
    assert_eq!(
        engine.since_last_open(n - 3 * DAY + 60),
        None,
        "under 100 MB"
    );
}

/// A fixture with an app bundle, `Applications/Foo.app` (com.example.foo).
fn app_fixture() -> Fixture {
    let mut f = Fixture::new_in(Path::new(env!("CARGO_TARGET_TMPDIR")));
    f.file("Applications/Foo.app/Contents/MacOS/Foo", 100_000)
        .file("Applications/Foo.app/Contents/Resources/a.bin", 10_000)
        .file("Docs/report.pdf", 90_000);
    std::fs::write(
        f.root().join("Applications/Foo.app/Contents/Info.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>com.example.foo</string>
<key>CFBundleName</key><string>Foo</string>
</dict></plist>
"#,
    )
    .unwrap();
    f
}

#[test]
fn activity_marks_background_owners_from_set_frontmost() {
    let f = app_fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    scan_and_sample(&engine);
    let resources = f.root().join("Applications/Foo.app/Contents/Resources");
    // Nothing known about the apps in front: no background flag.
    grow(&engine, &resources, "b.bin", 50_000);
    let a = engine
        .live_activity(ActivityBy::App, ActivityRange::Hour)
        .unwrap();
    let foo = a.rows.iter().find(|r| r.name == "Foo").expect("Foo grows");
    assert_eq!(foo.key, "com.example.foo");
    assert_eq!(foo.bundle_id.as_deref(), Some("com.example.foo"));
    assert!(
        foo.path.as_deref().is_some_and(|p| p.ends_with("/Foo.app")),
        "{foo:?}"
    );
    assert!(!foo.background, "{foo:?}");
    assert!(foo.last_10_min >= 50_000);
    assert!(foo.node.is_some());
    assert!(a.today_total >= 50_000);
    assert!(!a.live_off);
    assert_eq!(a.timeline.len(), 60);
    // Another app in front: Foo writes in the background.
    engine.set_frontmost(
        Some("com.example.other".into()),
        vec!["com.example.foo".into()],
    );
    grow(&engine, &resources, "c.bin", 50_000);
    let a = engine
        .live_activity(ActivityBy::App, ActivityRange::Hour)
        .unwrap();
    let foo = a.rows.iter().find(|r| r.name == "Foo").unwrap();
    assert!(foo.background, "{foo:?}");
    // By folder: the app bundle is the attribution folder.
    let a = engine
        .live_activity(ActivityBy::Folder, ActivityRange::Day)
        .unwrap();
    let row = a.rows.iter().find(|r| r.key.ends_with("/Foo.app"));
    let row = row.unwrap_or_else(|| panic!("{a:?}"));
    assert_eq!(row.path.as_deref(), Some(row.key.as_str()));
    assert_eq!(row.bundle_id.as_deref(), Some("com.example.foo"));
    assert_eq!(a.timeline.len(), 144);
}

#[test]
fn health_shows_the_fixture_jump() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    seed(data.path(), docker_jump(false));
    let engine = engine_for(&f, data.path());
    let h = engine.health().unwrap();
    assert_eq!(h.status_line, "1 thing looks unusual", "{h:#?}");
    let j = &h.unusual[0];
    assert_eq!(j.id, "jump:Docker");
    // The last normal day is day 45, two days ago (on-screen finding F3).
    assert_eq!(
        j.title,
        format!("Docker grew 15 GB since {}", weekday(today() - 2)),
        "{j:?}"
    );
    assert!(
        j.explanation
            .ends_with("It usually grows about 1 GB a week."),
        "{j:?}"
    );
    assert!(j.has_baseline);
    assert!(j.evidence.iter().any(|e| e.label == "Usually"));
    assert_eq!(h.forecast.text, "Not filling up soon");
    assert!(h.recording_since.is_some());
    assert!(h.dismissed.is_empty() && h.resolved.is_empty());
    // The evidence chart: weekly bars, this week amber, the usual week.
    let c = j.chart.as_ref().expect("a chart");
    assert_eq!(c.kind, FindingChartKind::WeeklyBars);
    assert!(c.points.last().unwrap().highlight);
    assert_eq!(c.baseline_label.as_deref(), Some("Usual week, about 1 GB"));
    assert_eq!(c.end_label, "This week");
    // Docker is a tool, not an app of the index: no path to show.
    assert_eq!(j.path, None);
    assert_eq!(j.dismissed_at, None);
    // The hero's weekly growth and the six checks.
    let g = h.weekly_growth.expect("48 days recorded");
    assert!((g - GB as i64).abs() < GB as i64 / 10, "{g}");
    let titles: Vec<&str> = h.checks.iter().map(|c| c.title.as_str()).collect();
    assert_eq!(
        titles,
        [
            "Sudden jumps",
            "Caches that keep coming back",
            "Build artifacts",
            "Free space falling",
            "Low space",
            "Background writers",
        ]
    );
    assert!(h.checks[0].flagged);
    assert_eq!(h.checks[0].result, "1 unusual");
}

#[test]
fn health_has_no_weekly_growth_before_14_days() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let t = today();
    seed(
        data.path(),
        (0..10u32)
            .map(|d| sample(t - 9 + d, 100 * GB, 300 * GB, &[]))
            .collect(),
    );
    let engine = engine_for(&f, data.path());
    let h = engine.health().unwrap();
    assert_eq!(h.weekly_growth, None);
    assert_eq!(h.checks.len(), 6);
    assert_eq!(
        h.checks[0].detail,
        "No baseline yet, so Grain uses fixed limits"
    );
}

#[test]
fn dismiss_and_restore_round_trip() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    seed(data.path(), docker_jump(false));
    let engine = engine_for(&f, data.path());
    assert_eq!(engine.health().unwrap().unusual.len(), 1);
    engine.dismiss_finding("jump:Docker".into());
    let h = engine.health().unwrap();
    assert!(h.unusual.is_empty());
    assert_eq!(h.dismissed.len(), 1);
    assert_eq!(h.status_line, "Storage is behaving normally");
    let d = &h.dismissed[0];
    let at = d.dismissed_at.expect("dismissed_at");
    assert!((now() - at).abs() < 60, "{at}");
    let text = d.dismissed_text.as_deref().unwrap();
    assert!(text.starts_with("Dismissed on "), "{text}");
    // Kept across launches (the log is flushed).
    drop(engine);
    let engine = engine_for(&f, data.path());
    assert_eq!(engine.health().unwrap().dismissed.len(), 1);
    engine.restore_finding("jump:Docker".into());
    let h = engine.health().unwrap();
    assert_eq!(h.unusual.len(), 1);
    assert!(h.dismissed.is_empty());
    assert_eq!(h.unusual[0].dismissed_at, None);
    assert_eq!(h.unusual[0].dismissed_text, None);
}

#[test]
fn notifications_rate_limited_per_kind() {
    // Fast growth: two alerts in 10 minutes, one request.
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    scan_and_sample(&engine);
    engine.set_over_time_settings(OverTimeSettings {
        alert_bytes: 100_000,
        notify: NotifyKinds {
            fast_growth: true,
            ..NONE
        },
        ..OverTimeSettings::default()
    });
    grow(&engine, &f.root().join("Media"), "a.mov", 200_000);
    grow(&engine, &f.root().join("Docs"), "b.pdf", 300_000);
    let alerts = engine.recent_alerts();
    assert_eq!(alerts.len(), 2, "{alerts:?}");
    let n = engine.pending_notifications(now(), false);
    assert_eq!(n.len(), 1, "{n:?}");
    assert_eq!(n[0].kind, NotifyKind::FastGrowth);
    assert_eq!(n[0].route, Route::LiveActivity);
    assert!(n[0].body.contains("grew"), "{n:?}");
    assert!(engine.pending_notifications(now() + 60, false).is_empty());

    // Health: at most one a day.
    let data = tempfile::tempdir().unwrap();
    seed(data.path(), docker_jump(true));
    let engine = engine_for(&f, data.path());
    engine.set_over_time_settings(only(NotifyKinds {
        health: true,
        ..NONE
    }));
    assert_eq!(engine.health().unwrap().unusual.len(), 2);
    let t = now();
    let first = engine.pending_notifications(t, false);
    assert_eq!(first.len(), 1, "{first:?}");
    assert_eq!(first[0].kind, NotifyKind::Health);
    assert_eq!(first[0].route, Route::Health);
    assert!(engine.pending_notifications(t + HOUR, false).is_empty());
    let next = engine.pending_notifications(t + DAY + 60, false);
    assert_eq!(next.len(), 1, "{next:?}");
    assert_ne!(next[0].id, first[0].id);
}

#[test]
fn no_notifications_during_a_scan() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    seed(data.path(), docker_jump(false));
    let engine = engine_for(&f, data.path());
    assert!(engine.pending_notifications(now(), true).is_empty());
    // Held back, not dropped.
    let n = engine.pending_notifications(now(), false);
    assert_eq!(n.len(), 1, "{n:?}");
    assert_eq!(n[0].kind, NotifyKind::Health);
}

#[test]
fn disabled_kinds_never_notify() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    // A jump, and free space under 10 %.
    let mut s = docker_jump(false);
    for x in &mut s {
        x.free = 10 * GB;
    }
    seed(data.path(), s);
    let engine = engine_for(&f, data.path());
    engine.set_over_time_settings(only(NONE));
    assert_eq!(engine.health().unwrap().unusual.len(), 2);
    assert!(engine.pending_notifications(now(), false).is_empty());
    // On again: both kinds come.
    engine.set_over_time_settings(only(NotifyKinds {
        low_space: true,
        health: true,
        ..NONE
    }));
    let mut kinds: Vec<NotifyKind> = engine
        .pending_notifications(now(), false)
        .iter()
        .map(|n| n.kind)
        .collect();
    kinds.sort_by_key(|k| *k as u8);
    assert_eq!(kinds, vec![NotifyKind::LowSpace, NotifyKind::Health]);
}

#[test]
fn weekly_summary_text() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let t = today();
    // 4 GB a week, all Photos; 86 GB free: about 150 days.
    let s: Vec<DailySample> = (0..=20u32)
        .map(|d| {
            let photos = 50 * GB + u64::from(d) * 4 * GB / 7;
            sample(
                t - 20 + d,
                100 * GB + photos,
                86 * GB,
                &[("Photos", photos), ("Music", 5 * GB)],
            )
        })
        .collect();
    seed(data.path(), s);
    let engine = engine_for(&f, data.path());
    engine.set_over_time_settings(only(NotifyKinds {
        weekly: true,
        ..NONE
    }));
    let n = engine.pending_notifications(now(), false);
    assert_eq!(n.len(), 1, "{n:?}");
    assert_eq!(n[0].kind, NotifyKind::Weekly);
    assert_eq!(n[0].route, Route::Growth);
    assert_eq!(
        n[0].body,
        "This week: +4 GB, mostly Photos. Full in about 5 months."
    );
    // Once a week.
    assert!(engine
        .pending_notifications(now() + 3 * DAY, false)
        .is_empty());
}

#[test]
fn health_is_reused_until_what_it_reads_changes() {
    // Final review 5: two pollers a minute shouldn't recompute it.
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    seed(data.path(), docker_jump(false));
    let engine = engine_for(&f, data.path());
    engine.set_over_time_settings(only(NONE));
    let first = engine.health().unwrap();
    let runs = engine.debug_health_runs();
    assert!(runs >= 1);
    let again = engine.health().unwrap();
    assert_eq!(engine.debug_health_runs(), runs, "reused");
    assert_eq!(again.status_line, first.status_line);
    // A dismissal changes the log: computed again, and it shows.
    engine.dismiss_finding("jump:Docker".into());
    let h = engine.health().unwrap();
    assert!(engine.debug_health_runs() > runs);
    assert!(h.unusual.is_empty());
    // A settings change too.
    let runs = engine.debug_health_runs();
    engine.set_over_time_settings(OverTimeSettings {
        sensitivity: grain_ffi::Sensitivity::High,
        ..only(NONE)
    });
    engine.health().unwrap();
    assert_eq!(engine.debug_health_runs(), runs + 1);
}

#[test]
fn an_unreadable_history_says_so_once_and_records_again() {
    // Final review 7: the reset notice reaches the app, once.
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    std::fs::write(history_file(data.path()), b"not a history file at all").unwrap();
    let engine = engine_for(&f, data.path());
    assert_eq!(
        engine.history_notice().as_deref(),
        Some("Grain couldn't read its history and started recording again.")
    );
    assert_eq!(engine.history_notice(), None);
    let bad = data.path().join("history-fixture.v1.log.bad");
    assert_eq!(std::fs::read(&bad).unwrap(), b"not a history file at all");
    // Recording goes on in a new file.
    scan_and_sample(&engine);
    drop(engine);
    let (store, notice) = HistoryStore::open(&history_file(data.path()));
    assert!(notice.is_none());
    assert_eq!(store.samples().len(), 1);
}

#[test]
fn a_readable_history_has_no_notice() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    seed(data.path(), docker_jump(false));
    let engine = engine_for(&f, data.path());
    assert_eq!(engine.history_notice(), None);
}

fn record(path: &Path, flags: u32, id: u64) -> FsChangeRecord {
    FsChangeRecord {
        path: path.to_string_lossy().into_owned(),
        flags,
        id,
    }
}

#[test]
fn replayed_history_updates_the_index_but_is_not_growth_now() {
    // On-screen finding F1: a launch's catch-up showed days of changes as
    // growth in the last 10 minutes and raised alerts for them.
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    scan_and_sample(&engine);
    engine.set_over_time_settings(OverTimeSettings {
        alert_bytes: 100_000,
        ..OverTimeSettings::default()
    });
    engine.set_live_state(LiveState::CatchingUp);
    let media = f.root().join("Media");
    let docs = f.root().join("Docs");
    let plain = f.root().join("Plain");
    std::fs::write(media.join("old.mov"), vec![7u8; 300_000]).unwrap();
    let s = engine.apply_changes(vec![record(&media, 0, 5)], 5).unwrap();
    assert!(s.grew > 0, "the index takes the replay: {s:?}");
    assert_eq!(s.state, LiveState::CatchingUp);
    let quiet = |engine: &Engine| {
        let a = engine
            .live_activity(ActivityBy::Folder, ActivityRange::Hour)
            .unwrap();
        assert!(a.rows.iter().all(|r| r.last_10_min == 0), "{a:?}");
        assert_eq!(a.today_total, 0, "{a:?}");
        assert!(engine.recent_alerts().is_empty());
    };
    quiet(&engine);
    // One batch with the end of the history and a change after it: only
    // that change is growth now.
    std::fs::write(docs.join("old.pdf"), vec![7u8; 300_000]).unwrap();
    std::fs::write(plain.join("new.txt"), vec![7u8; 300_000]).unwrap();
    let s = engine
        .apply_changes(
            vec![
                record(&docs, 0, 6),
                record(Path::new(""), 0x10, 7),
                record(&plain, 0, 8),
            ],
            8,
        )
        .unwrap();
    assert_eq!(s.state, LiveState::Watching);
    assert_eq!(s.applied_event_id, 8);
    let a = engine
        .live_activity(ActivityBy::Folder, ActivityRange::Hour)
        .unwrap();
    let grew: Vec<&str> = a
        .rows
        .iter()
        .filter(|r| r.last_10_min > 0)
        .map(|r| r.name.as_str())
        .collect();
    assert_eq!(grew, ["Plain"], "{a:?}");
    let alerts = engine.recent_alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].folder.ends_with("/Plain"), "{alerts:?}");
    // Watching: a live batch alerts as before.
    std::fs::write(media.join("live.mov"), vec![7u8; 300_000]).unwrap();
    engine.apply_changes(vec![record(&media, 0, 9)], 9).unwrap();
    assert_eq!(engine.recent_alerts().len(), 2);
}

#[test]
fn a_new_folder_in_the_home_is_its_own_row_and_the_home_is_named_so() {
    // On-screen finding F2: a new `~/grain-alert-check` was credited to the
    // home, shown as the account's name.
    let mut f = Fixture::new_in(Path::new(env!("CARGO_TARGET_TMPDIR")));
    f.file("home/Desktop/note.txt", 10_000)
        .file("home/Documents/a.pdf", 90_000);
    let home = f.root().join("home");
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    engine
        .debug_set_home(Some(home.to_string_lossy().into_owned()))
        .unwrap();
    scan_and_sample(&engine);
    // A new folder right in the home, and one in Desktop.
    std::fs::create_dir_all(home.join("alert-check")).unwrap();
    std::fs::write(home.join("alert-check/big.bin"), vec![7u8; 300_000]).unwrap();
    std::fs::create_dir_all(home.join("Desktop/live-check")).unwrap();
    std::fs::write(home.join("Desktop/live-check/big.bin"), vec![7u8; 200_000]).unwrap();
    engine
        .apply_changes(
            vec![record(&home, 0, 0), record(&home.join("Desktop"), 0, 0)],
            0,
        )
        .unwrap();
    let a = engine
        .live_activity(ActivityBy::Folder, ActivityRange::Hour)
        .unwrap();
    let names: Vec<(&str, &str)> = a
        .rows
        .iter()
        .map(|r| (r.name.as_str(), r.key.as_str()))
        .collect();
    let key_of = |p: &Path| p.to_string_lossy().into_owned();
    assert!(
        a.rows
            .iter()
            .any(|r| r.name == "alert-check" && r.key == key_of(&home.join("alert-check"))),
        "{names:?}"
    );
    // Desktop is among the sample's top folders here: the nearest one
    // below the home takes the new folder in it.
    assert!(
        a.rows
            .iter()
            .any(|r| r.name == "Desktop" && r.key == key_of(&home.join("Desktop"))),
        "{names:?}"
    );
    assert!(!a.rows.iter().any(|r| r.key == key_of(&home)), "{names:?}");
    // A file right in the home: the home's row, named so.
    std::fs::write(home.join("loose.bin"), vec![7u8; 100_000]).unwrap();
    engine.apply_changes(vec![record(&home, 0, 0)], 0).unwrap();
    let a = engine
        .live_activity(ActivityBy::Folder, ActivityRange::Hour)
        .unwrap();
    let row = a.rows.iter().find(|r| r.key == key_of(&home));
    assert_eq!(
        row.map(|r| r.name.as_str()),
        Some("Your home folder"),
        "{:?}",
        a.rows
    );
}
