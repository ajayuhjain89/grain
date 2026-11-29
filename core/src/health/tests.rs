use super::*;
use crate::activity::BackgroundWriter;
use crate::history::{DailySample, FindingRecord, LogEvent};
use std::sync::Arc;

const GB: u64 = 1_000_000_000;
const DAY: i64 = 86_400;

/// A sample for `day`; owners and folders as given.
fn sample(
    day: u32,
    used: u64,
    free: u64,
    owners: &[(&str, u64)],
    folders: &[(&str, u64)],
) -> DailySample {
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
        folders: folders.iter().map(|(k, v)| (Arc::from(*k), *v)).collect(),
    }
}

/// Days `0..=last`: `Docker` at `docker(day)`, used following it.
fn docker_series(last: u32, docker: impl Fn(u32) -> u64) -> Vec<DailySample> {
    (0..=last)
        .map(|d| {
            sample(
                d,
                100 * GB + docker(d),
                300 * GB,
                &[("Docker", docker(d))],
                &[],
            )
        })
        .collect()
}

fn input(samples: Vec<DailySample>) -> HealthInput {
    HealthInput {
        samples,
        capacity: 500 * GB,
        free: 300 * GB,
        ..HealthInput::default()
    }
}

fn now_of(i: &HealthInput) -> i64 {
    i.samples.last().map_or(0, |s| i64::from(s.day)) * DAY + 50_000
}

fn run(i: &HealthInput) -> Vec<Finding> {
    findings(i, &HealthSettings::default(), now_of(i))
}

fn kind(f: &[Finding], k: FindingKind) -> Vec<&Finding> {
    f.iter().filter(|x| x.kind == k).collect()
}

#[test]
fn baseline_needs_14_days() {
    let s13 = docker_series(12, |d| 10 * GB + u64::from(d) * GB / 7);
    assert!(baselines(&s13, &[], 12).is_empty());
    let s14 = docker_series(13, |d| 10 * GB + u64::from(d) * GB / 7);
    let b = baselines(&s14, &[], 13);
    let d = b["Docker"];
    assert!(d.weeks >= 1);
    assert!((d.weekly_median - GB as i64).abs() < 10);
}

#[test]
fn baseline_skips_weeks_with_a_grain_cleanup() {
    // 1 GB a week, except week 28..35 where a cleanup removed 50 GB.
    let s: Vec<DailySample> = (0..=42u32)
        .map(|d| {
            let v = 100 * GB + u64::from(d) * GB / 7;
            let v = if d >= 35 { v - 50 * GB } else { v };
            sample(d, v, 300 * GB, &[], &[("~/Library/Caches/X", v)])
        })
        .collect();
    let with = baselines(&s, &[], 42)["~/Library/Caches/X"];
    assert!(with.weekly_median.abs() < 2 * GB as i64);
    // The cleanup week is excluded: only +1 GB weeks remain.
    let cleaned = vec![("~/Library/Caches/X".to_string(), 34 * DAY + 1)];
    let b = baselines(&s, &cleaned, 42)["~/Library/Caches/X"];
    assert_eq!(b.spread, 0);
    assert!((b.weekly_median - GB as i64).abs() < 10);
    assert!(b.weeks < with.weeks);
}

#[test]
fn fifteen_gb_against_a_1_gb_week_baseline_is_a_jump_with_that_evidence() {
    // Day 47 is a Tuesday; the jump starts on day 40, the Tuesday before.
    let s = docker_series(47, |d| {
        if d <= 40 {
            10 * GB + u64::from(d) * GB / 7
        } else {
            10 * GB + 40 * GB / 7 + 15 * GB * u64::from(d - 40) / 7
        }
    });
    let mut i = input(s);
    i.details.insert("Docker".into(), "Mostly images.".into());
    let f = run(&i);
    let j = kind(&f, FindingKind::Jump);
    assert_eq!(j.len(), 1, "{f:#?}");
    let j = j[0];
    assert_eq!(j.title, "Docker grew 15 GB since last Tuesday");
    assert_eq!(
        j.explanation,
        "Mostly images. It usually grows about 1 GB a week."
    );
    assert!(j.has_baseline && j.unusual);
    let usually = j.evidence.iter().find(|e| e.label == "Usually").unwrap();
    assert_eq!(usually.value, "1 GB a week");
    assert_eq!(usually.source, EvidenceSource::DailySizes);
    let grew = j.evidence.iter().find(|e| e.label == "Grew").unwrap();
    assert_eq!(grew.window, "since last Tuesday");
    assert_eq!(grew.value, "15 GB");
    assert_eq!(j.id, "jump:Docker");
    assert_eq!(j.level, 15 * GB);
}

#[test]
fn a_two_day_jump_says_since_the_last_normal_day() {
    // On-screen finding F3: 48 days ending on a Friday (day 50), 1 GB a
    // week, then 15 GB over the last 2 days: the week's comparison said
    // "since Friday" (a week ago, read as today). The last normal day is
    // Wednesday, day 48.
    assert_eq!(weekday_name(50), "Friday");
    assert_eq!(weekday_name(48), "Wednesday");
    let s: Vec<DailySample> = (3..=50u32)
        .map(|d| {
            let docker = if d <= 48 {
                10 * GB + u64::from(d) * GB / 7
            } else {
                10 * GB + 48 * GB / 7 + 15 * GB * u64::from(d - 48) / 2
            };
            sample(d, 100 * GB + docker, 300 * GB, &[("Docker", docker)], &[])
        })
        .collect();
    let f = run(&input(s));
    let j = kind(&f, FindingKind::Jump);
    assert_eq!(j.len(), 1, "{f:#?}");
    assert_eq!(j[0].title, "Docker grew 15 GB since Wednesday");
    let grew = j[0].evidence.iter().find(|e| e.label == "Grew").unwrap();
    assert_eq!(
        (grew.value.as_str(), grew.window.as_str()),
        ("15 GB", "since Wednesday")
    );
    assert_eq!(j[0].level, 15 * GB);
}

fn weekday_name(day: u32) -> &'static str {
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
fn without_baseline_only_over_10_gb_a_day_is_a_jump_and_says_no_baseline() {
    let mk = |jump: u64| docker_series(5, |d| if d == 5 { 5 * GB + jump } else { 5 * GB });
    let f = run(&input(mk(11 * GB)));
    let j = kind(&f, FindingKind::Jump);
    assert_eq!(j.len(), 1);
    assert!(!j[0].has_baseline);
    assert!(j[0].explanation.ends_with("No baseline yet."));
    assert_eq!(j[0].title, "Docker grew 11 GB since yesterday");
    assert!(kind(&run(&input(mk(9 * GB))), FindingKind::Jump).is_empty());
}

#[test]
fn a_move_is_not_a_jump() {
    let s: Vec<DailySample> = (0..=30u32)
        .map(|d| {
            let (a, b) = if d == 30 {
                (30 * GB, 10 * GB)
            } else {
                (20 * GB, 20 * GB)
            };
            sample(d, 200 * GB, 300 * GB, &[], &[("~/A", a), ("~/B", b)])
        })
        .collect();
    assert!(kind(&run(&input(s)), FindingKind::Jump).is_empty());
}

#[test]
fn a_gap_in_samples_is_not_a_jump() {
    let mut s = docker_series(3, |_| 5 * GB);
    s.push(sample(
        25,
        100 * GB + 35 * GB,
        300 * GB,
        &[("Docker", 35 * GB)],
        &[],
    ));
    assert!(kind(&run(&input(s)), FindingKind::Jump).is_empty());
}

fn cache_input(back: u64) -> HealthInput {
    let f = "~/Library/Caches/Spotify";
    let s: Vec<DailySample> = (0..=10u32)
        .map(|d| {
            let v = match d {
                0..=4 => 20 * GB,
                5 => 2 * GB,
                _ => 2 * GB + back * u64::from(d - 5) / 5,
            };
            sample(d, 100 * GB, 300 * GB, &[], &[(f, v)])
        })
        .collect();
    let mut i = input(s);
    i.cleanups.push(Cleanup {
        folder: f.into(),
        bytes: 18 * GB,
        at: 5 * DAY + 100,
    });
    i
}

#[test]
fn cache_comes_back_over_half_within_14_days() {
    let f = run(&cache_input(10 * GB));
    let c = kind(&f, FindingKind::CacheComesBack);
    assert_eq!(c.len(), 1, "{f:#?}");
    assert_eq!(c[0].title, "Spotify keeps coming back");
    assert!(c[0]
        .evidence
        .iter()
        .any(|e| e.source == EvidenceSource::CleanupHistory));
    assert!(matches!(c[0].action, SuggestedAction::ShowInMap(_)));
    assert!(kind(&run(&cache_input(8 * GB)), FindingKind::CacheComesBack).is_empty());
}

#[test]
fn cache_ignores_containers_and_small_amounts() {
    // 15 MB cleared from a 40 GB folder that then grew 2 GB: the folder's
    // own growth, not the cleared part coming back.
    let f = "~/Library";
    let s: Vec<DailySample> = (0..=10u32)
        .map(|d| {
            let v = if d <= 5 {
                40 * GB
            } else {
                40 * GB + 2 * GB * u64::from(d - 5) / 5
            };
            sample(d, 100 * GB, 300 * GB, &[], &[(f, v)])
        })
        .collect();
    let mut i = input(s);
    i.cleanups.push(Cleanup {
        folder: f.into(),
        bytes: 15_000_000,
        at: 5 * DAY + 100,
    });
    assert!(kind(&run(&i), FindingKind::CacheComesBack).is_empty());

    // 61 KB cleared, 193 KB back: real, but too small to mention.
    let f = "~/Library/Caches/pip";
    let s: Vec<DailySample> = (0..=10u32)
        .map(|d| {
            let v = match d {
                0..=4 => 61_000,
                5 => 0,
                _ => 193_000 * u64::from(d - 5) / 5,
            };
            sample(d, 100 * GB, 300 * GB, &[], &[(f, v)])
        })
        .collect();
    let mut i = input(s);
    i.cleanups.push(Cleanup {
        folder: f.into(),
        bytes: 61_000,
        at: 5 * DAY + 100,
    });
    assert!(kind(&run(&i), FindingKind::CacheComesBack).is_empty());
}

#[test]
fn build_artifacts_over_10_gb_in_30_days() {
    let mk = |grew: u64| {
        let mut i = input(docker_series(40, |_| GB));
        i.build_series = (0..=40u32)
            .map(|d| (d, 5 * GB + grew * u64::from(d.saturating_sub(10)) / 30))
            .collect();
        i.build_action = Some(SuggestedAction::OpenSuggestion("dev".into()));
        i
    };
    let f = run(&mk(12 * GB));
    let b = kind(&f, FindingKind::BuildArtifacts);
    assert_eq!(b.len(), 1);
    assert_eq!(b[0].action, SuggestedAction::OpenSuggestion("dev".into()));
    assert!(!b[0].unusual);
    assert!(kind(&run(&mk(8 * GB)), FindingKind::BuildArtifacts).is_empty());
}

fn free_input(last_week_per_day: u64) -> HealthInput {
    // 60 days losing 0.3 GB a day, then the last 7 days at `last_week_per_day`.
    let mut free = 400 * GB;
    let mut s = Vec::new();
    for d in 0..=60u32 {
        if d > 0 {
            free -= if d > 53 {
                last_week_per_day
            } else {
                3 * GB / 10
            };
        }
        s.push(sample(d, 100 * GB, free, &[], &[]));
    }
    let mut i = input(s);
    i.free = free;
    i
}

#[test]
fn free_space_falling_twice_as_fast_and_over_1_gb_a_day() {
    let f = run(&free_input(2 * GB));
    assert_eq!(kind(&f, FindingKind::FreeSpaceFalling).len(), 1, "{f:#?}");
    // Fast but under 1 GB a day: nothing.
    assert!(kind(
        &run(&free_input(GB * 9 / 10)),
        FindingKind::FreeSpaceFalling
    )
    .is_empty());
    // Over 1 GB a day but not twice the long-run pace.
    let mut slow = free_input(0);
    for (n, s) in slow.samples.iter_mut().enumerate() {
        s.free = 500 * GB - (n as u64) * 12 * GB / 10;
    }
    assert!(kind(&run(&slow), FindingKind::FreeSpaceFalling).is_empty());
}

#[test]
fn low_space_under_10_percent() {
    let mut i = input(vec![]);
    i.free = 40 * GB;
    let f = run(&i);
    assert_eq!(kind(&f, FindingKind::LowSpace).len(), 1);
    assert_eq!(f[0].action, SuggestedAction::OpenSuggestions);
    i.free = 60 * GB;
    assert!(run(&i).is_empty());
}

#[test]
fn background_writer_becomes_a_finding_with_its_baseline() {
    let mut i = input(vec![]);
    i.background.push(BackgroundWriter {
        owner: "Photos".into(),
        hour_growth: 3 * GB,
        baseline: 100_000_000,
    });
    let f = run(&i);
    assert_eq!(f.len(), 1);
    assert!(f[0].has_baseline);
    assert_eq!(f[0].evidence[0].source, EvidenceSource::LiveGrowth);
}

fn f(kind: FindingKind, key: &str, level: u64, unusual: bool) -> Finding {
    Finding {
        id: kind.id(key),
        kind,
        key: key.into(),
        title: format!("{key} t"),
        explanation: String::new(),
        evidence: vec![],
        action: SuggestedAction::None,
        level,
        has_baseline: true,
        unusual,
        chart: None,
        dismissed_at: None,
    }
}

fn dismissed(id: &str, level: u64, at: i64) -> LogEvent {
    LogEvent::Dismissed {
        id: id.into(),
        at,
        level,
    }
}

#[test]
fn dismissed_stays_until_50_percent_worse_then_returns() {
    let id = FindingKind::Jump.id("Docker");
    let log = vec![dismissed(&id, 10 * GB, 100)];
    let at = |level| status(&[f(FindingKind::Jump, "Docker", level, true)], &log, 1000);
    let v = at(10 * GB);
    assert_eq!((v.dismissed.len(), v.unusual.len()), (1, 0));
    assert_eq!(v.status_line, "Storage is behaving normally");
    assert_eq!(at(14 * GB).dismissed.len(), 1);
    let v = at(15 * GB);
    assert_eq!((v.dismissed.len(), v.unusual.len()), (0, 1));
}

#[test]
fn restored_finding_comes_back() {
    let id = FindingKind::Jump.id("Docker");
    let log = vec![
        dismissed(&id, 10 * GB, 100),
        LogEvent::Restored { id, at: 200 },
    ];
    let v = status(&[f(FindingKind::Jump, "Docker", 10 * GB, true)], &log, 1000);
    assert_eq!((v.dismissed.len(), v.unusual.len()), (0, 1));
}

#[test]
fn resolved_shows_7_days_then_disappears() {
    let id = FindingKind::Jump.id("Docker");
    let t = 1_000_000;
    let log = vec![
        LogEvent::Finding(FindingRecord {
            id: id.clone(),
            kind: FindingKind::Jump.code(),
            at: t - 100,
            level: 9 * GB,
            title: "Docker grew 9 GB".into(),
        }),
        LogEvent::Resolved { id, at: t },
    ];
    let v = status(&[], &log, t + 6 * DAY);
    assert_eq!(v.resolved.len(), 1);
    assert_eq!(v.resolved[0].title, "Docker grew 9 GB");
    assert!(status(&[], &log, t + 8 * DAY).resolved.is_empty());
    // And pending_events writes the Resolved once, then raises it afresh.
    let gone = pending_events(&[], &log[..1], t);
    assert!(matches!(gone[..], [LogEvent::Resolved { .. }]));
    assert!(pending_events(&[], &log, t).is_empty());
    let back = pending_events(&[f(FindingKind::Jump, "Docker", GB, true)], &log, t);
    assert!(matches!(back[..], [LogEvent::Finding(_)]));
}

#[test]
fn status_line_counts_unusual_only() {
    let one = [
        f(FindingKind::Jump, "A", GB, true),
        f(FindingKind::BuildArtifacts, "build", GB, false),
    ];
    assert_eq!(
        status(&[], &[], 0).status_line,
        "Storage is behaving normally"
    );
    let v = status(&one, &[], 0);
    assert_eq!(v.status_line, "1 thing looks unusual");
    assert_eq!(v.other.len(), 1);
    let two = [
        f(FindingKind::Jump, "A", GB, true),
        f(FindingKind::Jump, "B", GB, true),
    ];
    assert_eq!(status(&two, &[], 0).status_line, "2 things look unusual");
}

#[test]
fn sensitivity_changes_the_multiplier() {
    // Weekly growths 0, 2, 4, 6, 8 GB (median 4, spread 2), then 10 GB.
    let g = [0u64, 2, 4, 6, 8, 10];
    let s = docker_series(42, |d| {
        let w = (d / 7) as usize;
        let done: u64 = g[..w.min(6)].iter().sum();
        let part = if w < 6 {
            g[w] * u64::from(d % 7) / 7
        } else {
            0
        };
        10 * GB + (done + part) * GB
    });
    let i = input(s);
    let n = |sens| {
        let st = HealthSettings {
            sensitivity: sens,
            ..HealthSettings::default()
        };
        kind(&findings(&i, &st, now_of(&i)), FindingKind::Jump).len()
    };
    assert_eq!(n(Sensitivity::Low), 0);
    assert_eq!(n(Sensitivity::Normal), 0);
    assert_eq!(n(Sensitivity::High), 1);
    assert_eq!(Sensitivity::Low.multiplier(), 6.0);
    assert_eq!(Sensitivity::High.multiplier(), 2.5);
}

#[test]
fn titles_use_owner_names() {
    let s = (0..=47)
        .map(|d| {
            let g = if d <= 40 {
                10 * GB + u64::from(d) * GB / 7
            } else {
                10 * GB + 40 * GB / 7 + 15 * GB * u64::from(d - 40) / 7
            };
            sample(d, 100 * GB + g, 300 * GB, &[("com.docker.docker", g)], &[])
        })
        .collect();
    let mut i = input(s);
    i.owner_names
        .insert("com.docker.docker".into(), "Docker".into());
    let f = run(&i);
    let j = kind(&f, FindingKind::Jump);
    assert_eq!(j.len(), 1, "{f:#?}");
    assert_eq!(j[0].title, "Docker grew 15 GB since last Tuesday");
}

// ---------------------------------------------------------------------------
// Evidence charts, checks, weekly growth, the dismissed date

fn docker_jump_input() -> HealthInput {
    input(docker_series(47, |d| {
        if d <= 40 {
            10 * GB + u64::from(d) * GB / 7
        } else {
            10 * GB + 40 * GB / 7 + 15 * GB * u64::from(d - 40) / 7
        }
    }))
}

#[test]
fn a_jump_charts_weekly_bars_against_the_usual_week() {
    let f = run(&docker_jump_input());
    let j = kind(&f, FindingKind::Jump)[0];
    let c = j.chart.as_ref().expect("a chart");
    assert_eq!(c.kind, ChartKind::WeeklyBars);
    assert!(c.points.len() >= 2 && c.points.len() <= 12, "{c:#?}");
    let (last, rest) = c.points.split_last().unwrap();
    assert!(last.highlight);
    assert!(
        (last.bytes - 15 * GB as i64).abs() < GB as i64 / 10,
        "{last:?}"
    );
    assert!(rest.iter().all(|p| !p.highlight && p.marker.is_none()));
    assert!(rest
        .iter()
        .all(|p| (p.bytes - GB as i64).abs() < GB as i64 / 10));
    let b = c.baseline.unwrap();
    assert!((b - GB as i64).abs() < 10);
    assert_eq!(c.baseline_label.as_deref(), Some("Usual week, about 1 GB"));
    assert_eq!(c.start_label, "January");
    assert_eq!(c.end_label, "This week");
}

#[test]
fn a_jump_without_a_baseline_has_no_bar_chart() {
    let s = docker_series(5, |d| if d < 5 { 10 * GB } else { 30 * GB });
    let f = run(&input(s));
    let j = kind(&f, FindingKind::Jump);
    assert_eq!(j.len(), 1);
    assert!(!j[0].has_baseline);
    assert!(j[0].chart.is_none());
}

#[test]
fn a_cache_that_comes_back_charts_its_daily_size_with_the_cleanup() {
    let f = run(&cache_input(10 * GB));
    let c = kind(&f, FindingKind::CacheComesBack)[0];
    let ch = c.chart.as_ref().expect("a chart");
    assert_eq!(ch.kind, ChartKind::DailyLine);
    assert_eq!(ch.points.len(), 11);
    assert_eq!(ch.points[0].bytes, 20 * GB as i64);
    assert_eq!(ch.points[5].bytes, 2 * GB as i64);
    assert_eq!(ch.points[5].marker.as_deref(), Some("Cleaned"));
    assert_eq!(ch.points.iter().filter(|p| p.marker.is_some()).count(), 1);
    assert!(ch.points.iter().all(|p| !p.highlight));
    assert_eq!(ch.baseline, None);
    assert_eq!(ch.start_label, "1 Jan");
    assert_eq!(ch.end_label, "Today");
}

#[test]
fn a_cache_line_shows_the_last_21_days() {
    let f = "~/Library/Caches/Spotify";
    let s: Vec<DailySample> = (0..=40u32)
        .map(|d| {
            let v = if d < 35 {
                20 * GB
            } else {
                2 * GB + GB * 3 * u64::from(d - 35)
            };
            sample(d, 100 * GB, 300 * GB, &[], &[(f, v)])
        })
        .collect();
    let mut i = input(s);
    i.cleanups.push(Cleanup {
        folder: f.into(),
        bytes: 18 * GB,
        at: 35 * DAY + 100,
    });
    let found = run(&i);
    let ch = kind(&found, FindingKind::CacheComesBack)[0]
        .chart
        .clone()
        .unwrap();
    assert_eq!(ch.points.len(), 21);
    assert_eq!(ch.points[15].marker.as_deref(), Some("Cleaned"));
}

#[test]
fn build_low_space_and_free_falling_have_charts() {
    let mut i = input(docker_series(40, |_| GB));
    i.build_series = (0..=40u32)
        .map(|d| (d, 5 * GB + 12 * GB * u64::from(d.saturating_sub(10)) / 30))
        .collect();
    let f = run(&i);
    let b = kind(&f, FindingKind::BuildArtifacts)[0]
        .chart
        .clone()
        .unwrap();
    assert_eq!(b.kind, ChartKind::DailyLine);
    assert_eq!(b.points.len(), 30);
    assert_eq!(b.baseline, None);

    let mut low = input(docker_series(40, |_| GB));
    low.free = 40 * GB;
    let f = run(&low);
    let l = kind(&f, FindingKind::LowSpace)[0].chart.clone().unwrap();
    assert_eq!((l.kind, l.points.len()), (ChartKind::DailyLine, 30));

    let f = run(&free_input(2 * GB));
    let c = kind(&f, FindingKind::FreeSpaceFalling)[0]
        .chart
        .clone()
        .unwrap();
    assert_eq!(c.kind, ChartKind::WeeklyBars);
    let last = c.points.last().unwrap();
    assert!(last.highlight);
    assert_eq!(last.bytes, 14 * GB as i64);
    let usual = c.baseline.unwrap();
    assert_eq!(usual, 21 * GB as i64 / 10);
    assert_eq!(
        c.baseline_label.as_deref(),
        Some("Usual week, about 2.1 GB")
    );
}

#[test]
fn no_chart_from_one_point() {
    let mut low = input(vec![sample(3, 100 * GB, 40 * GB, &[], &[])]);
    low.free = 40 * GB;
    let f = run(&low);
    assert!(kind(&f, FindingKind::LowSpace)[0].chart.is_none());
}

fn titles(c: &[HealthCheck]) -> Vec<&str> {
    c.iter().map(|x| x.title.as_str()).collect()
}

#[test]
fn checks_come_in_order_with_their_copy() {
    let mut i = input(docker_series(30, |d| 10 * GB + u64::from(d) * GB / 7));
    for at in [3, 9, 15, 21] {
        i.cleanups.push(Cleanup {
            folder: "~/Library/Caches/X".into(),
            bytes: GB,
            at: at * DAY,
        });
    }
    i.build_series = (0..=30u32)
        .map(|d| (d, 5 * GB + 3_100_000_000 * u64::from(d) / 30))
        .collect();
    i.free = 75 * GB;
    let found = run(&i);
    let c = checks(&found, &i, &HealthSettings::default());
    assert_eq!(
        titles(&c),
        [
            "Sudden jumps",
            "Caches that keep coming back",
            "Build artifacts",
            "Free space falling",
            "Low space",
            "Background writers",
        ]
    );
    let kinds: Vec<FindingKind> = c.iter().map(|x| x.kind).collect();
    assert_eq!(
        kinds,
        [
            FindingKind::Jump,
            FindingKind::CacheComesBack,
            FindingKind::BuildArtifacts,
            FindingKind::FreeSpaceFalling,
            FindingKind::LowSpace,
            FindingKind::BackgroundWriter,
        ]
    );
    assert!(c.iter().all(|x| !x.flagged), "{c:#?}");
    assert_eq!(c[0].detail, "Every app and top folder grew about as usual");
    assert_eq!(c[0].result, "None");
    assert_eq!(c[1].detail, "Checked against 4 cleanups");
    assert_eq!(c[1].result, "None");
    assert_eq!(c[2].detail, "Build output and dependencies");
    assert_eq!(c[2].result, "+3.1 GB");
    assert_eq!(c[3].detail, "Falling at its usual pace");
    assert_eq!(c[3].result, "\u{2212}1 GB a week");
    assert_eq!(c[4].detail, "Grain tells you below 10%");
    assert_eq!(c[4].result, "15% free");
    assert_eq!(c[5].detail, "Checked against each app's usual pace");
    assert_eq!(c[5].result, "Nothing unusual");
}

#[test]
fn checks_without_a_baseline_say_so_and_flag_what_was_found() {
    let i = input(docker_series(5, |d| if d < 5 { 10 * GB } else { 30 * GB }));
    let found = run(&i);
    let c = checks(&found, &i, &HealthSettings::default());
    assert_eq!(c[0].detail, "No baseline yet, so Grain uses fixed limits");
    assert_eq!(c[0].result, "1 unusual");
    assert!(c[0].flagged);
    assert_eq!(c[5].detail, "No baseline yet, so Grain uses fixed limits");
    assert_eq!(c[3].result, "None");

    let i = cache_input(10 * GB);
    let found = run(&i);
    let c = checks(&found, &i, &HealthSettings::default());
    assert_eq!(c[1].detail, "Checked against 1 cleanup");
    assert_eq!((c[1].result.as_str(), c[1].flagged), ("1 unusual", true));
}

#[test]
fn weekly_growth_needs_14_days() {
    let s = docker_series(12, |d| 10 * GB + u64::from(d) * GB / 7);
    assert_eq!(weekly_growth(&s), None);
    assert_eq!(weekly_growth(&[]), None);
    let s = docker_series(27, |d| 10 * GB + u64::from(d) * GB / 7);
    let g = weekly_growth(&s).unwrap();
    assert!((g - GB as i64).abs() < 10, "{g}");
}

#[test]
fn weekly_growth_counts_cleanups_back_in() {
    let mut s = docker_series(27, |d| 10 * GB + u64::from(d) * GB / 7);
    // Day 20: Grain freed 5 GB; used drops by it from then on.
    for x in s.iter_mut().filter(|x| x.day >= 20) {
        x.used -= 5 * GB;
    }
    s[20].freed_by_grain = 5 * GB;
    let g = weekly_growth(&s).unwrap();
    assert!((g - GB as i64).abs() < 10, "{g}");
}

#[test]
fn dismissed_findings_carry_when_and_restore_clears_it() {
    let id = FindingKind::Jump.id("Docker");
    let log = vec![dismissed(&id, 10 * GB, 100)];
    let v = status(&[f(FindingKind::Jump, "Docker", 10 * GB, true)], &log, 1000);
    assert_eq!(v.dismissed[0].dismissed_at, Some(100));
    let log = vec![
        dismissed(&id, 10 * GB, 100),
        LogEvent::Restored { id, at: 200 },
    ];
    let v = status(&[f(FindingKind::Jump, "Docker", 10 * GB, true)], &log, 1000);
    assert_eq!(v.unusual[0].dismissed_at, None);
}

#[test]
fn dismissed_text_names_the_day_within_a_week_else_the_date() {
    // Day 47 is Tuesday 17 February 1970.
    let at = 47 * DAY + 43_200;
    assert_eq!(dismissed_text(at, 49 * DAY, 0), "Dismissed on Tuesday");
    assert_eq!(dismissed_text(at, at + 60, 0), "Dismissed on Tuesday");
    assert_eq!(dismissed_text(at, 60 * DAY, 0), "Dismissed on 17 February");
    // Late on Tuesday in UTC is Wednesday two hours east.
    let late = 47 * DAY + 23 * 3_600;
    assert_eq!(
        dismissed_text(late, 49 * DAY, 7_200),
        "Dismissed on Wednesday"
    );
}
