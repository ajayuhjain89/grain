//! The findings: what looks unusual, with the evidence for it.

use super::baseline::{baselines_in, median, near, series, weekly_growths, Baseline};
use super::charts::{daily_line, weekly_bars, CACHE_DAYS, LINE_DAYS};
use super::*;
use crate::history::sample::day_of;
use crate::units::fmt_bytes_plain as size;

const GB: i64 = 1_000_000_000;
const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const MAX_JUMPS: usize = 5;
/// Less than this back after a cleanup isn't worth a finding.
const CACHE_MIN_BACK: u64 = 50_000_000;
/// A folder still this many times bigger than what was cleared from it is a
/// container (Library, Application Support), not the cache itself: its
/// growth says nothing about the cleared part coming back.
const CACHE_CONTAINER_RATIO: u64 = 20;

/// Daily sizes per owner and folder ([`series`]).
type Series = std::collections::HashMap<String, std::collections::BTreeMap<u32, u64>>;

fn weekday(day: u32) -> &'static str {
    WEEKDAYS[((u64::from(day) + 4) % 7) as usize]
}

/// What to call `key`: its mapped owner name, a folder's last component,
/// or the key itself.
fn name_of<'a>(input: &'a HealthInput, key: &'a str) -> &'a str {
    if let Some(n) = input.owner_names.get(key) {
        n
    } else if key.starts_with('/') || key.starts_with('~') {
        key.trim_end_matches('/').rsplit('/').next().unwrap_or(key)
    } else {
        key
    }
}

fn is_inside(child: &str, parent: &str) -> bool {
    child.len() > parent.len()
        && child.starts_with(parent)
        && child.as_bytes()[parent.len()] == b'/'
}

fn a_week(b: &Baseline) -> String {
    if b.weekly_median > 0 {
        format!("about {} a week", size(b.weekly_median as u64))
    } else {
        "almost nothing".to_string()
    }
}

fn evidence(label: &str, value: String, source: EvidenceSource, window: &str) -> Evidence {
    Evidence {
        label: label.to_string(),
        value,
        source,
        window: window.to_string(),
    }
}

struct Jump {
    key: String,
    grew: u64,
    since: String,
    baseline: Option<Baseline>,
    chart: Option<FindingChart>,
}

fn jumps(input: &HealthInput, settings: &HealthSettings, all: &Series) -> Vec<Finding> {
    let Some(latest) = input.samples.last() else {
        return Vec::new();
    };
    let d = i64::from(latest.day);
    let used: std::collections::BTreeMap<u32, u64> =
        input.samples.iter().map(|s| (s.day, s.used)).collect();
    let cleaned: Vec<(String, i64)> = input
        .cleanups
        .iter()
        .map(|c| (c.folder.clone(), c.at))
        .collect();
    // The baselines of the samples a week old or older.
    let week_ago = (d - 7).max(0) as u32;
    let base = if d < 7 {
        Default::default()
    } else {
        baselines_in(all, Some(week_ago), &cleaned, week_ago)
    };
    let mult = settings.sensitivity.multiplier();

    let mut found: Vec<Jump> = Vec::new();
    let mut keys: Vec<&String> = all.keys().collect();
    keys.sort();
    for key in keys {
        let s = &all[key];
        let Some(&now_v) = s.get(&latest.day) else {
            continue;
        };
        let b = base.get(key).copied();
        let mut best: Option<(u64, u32)> = None;
        for (back, tol) in [(1i64, 1u32), (7, 2)] {
            let Some((pd, pv)) = near(s, d - back, tol) else {
                continue;
            };
            if i64::from(pd) >= d {
                continue;
            }
            let Some(pu) = used.get(&pd) else { continue };
            let key_growth = now_v as i64 - pv as i64;
            let used_growth = latest.used as i64 - *pu as i64;
            // A move between folders leaves used space flat: not a jump.
            let eff = key_growth.min(used_growth);
            if eff <= 0 {
                continue;
            }
            let hit = match b {
                Some(b) => {
                    let allowed = b.weekly_median + ((mult * b.spread as f64) as i64).max(2 * GB);
                    eff > allowed && eff > 5 * GB
                }
                None => back == 1 && eff > 10 * GB,
            };
            if hit && best.as_ref().is_none_or(|(g, _)| eff as u64 > *g) {
                best = Some((eff as u64, pd));
            }
        }
        if let Some((_, pd)) = best {
            let weekly = b.map_or(0, |b| b.weekly_median);
            let (grew, start) = jump_start(s, &used, pd, latest.day, latest.used, weekly);
            let back = i64::from(latest.day) - i64::from(start);
            let since = if back <= 1 {
                "yesterday".to_string()
            } else if back >= 7 {
                format!("last {}", weekday(start))
            } else {
                weekday(start).to_string()
            };
            found.push(Jump {
                key: key.clone(),
                grew,
                since,
                baseline: b,
                chart: weekly_bars(s, latest.day, b.map(|b| b.weekly_median), false),
            });
        }
    }
    // A parent that grew only because its child did is the child's finding.
    let snapshot: Vec<(String, u64)> = found.iter().map(|j| (j.key.clone(), j.grew)).collect();
    found.retain(|j| {
        !snapshot
            .iter()
            .any(|(k, g)| is_inside(k, &j.key) && *g * 5 >= j.grew * 4)
    });
    found.sort_by(|a, b| b.grew.cmp(&a.grew).then_with(|| a.key.cmp(&b.key)));
    found.truncate(MAX_JUMPS);
    found.into_iter().map(|j| jump_finding(j, input)).collect()
}

/// Where a jump found against day `pd` starts: the last day from `pd` on
/// before it, so the window ("since Wednesday") names the bytes it counts
/// (on-screen finding F3: a week's comparison said "since Friday" on a
/// Friday for two days' growth). Each sampled day from `pd` to the day
/// before `today` is scored by its growth to today beyond the usual
/// (`weekly` bytes a week); the latest day within 90 % of the best score
/// wins. Returns that growth (capped by used space's, as the rule is) and
/// the day.
fn jump_start(
    s: &std::collections::BTreeMap<u32, u64>,
    used: &std::collections::BTreeMap<u32, u64>,
    pd: u32,
    today: u32,
    used_now: u64,
    weekly: i64,
) -> (u64, u32) {
    let now_v = s.get(&today).copied().unwrap_or(0) as i64;
    let mut scored: Vec<(u32, i64, i64)> = Vec::new();
    for (&day, &v) in s.range(pd..today) {
        let Some(&u) = used.get(&day) else { continue };
        let eff = (now_v - v as i64).min(used_now as i64 - u as i64);
        if eff <= 0 {
            continue;
        }
        let usual = weekly.max(0) * i64::from(today - day) / 7;
        scored.push((day, eff, eff - usual));
    }
    let Some(top) = scored.iter().map(|x| x.2).max() else {
        let eff = (now_v - s.get(&pd).copied().unwrap_or(0) as i64).max(0);
        return (eff as u64, pd);
    };
    let (day, eff, _) = scored
        .iter()
        .rev()
        .find(|x| x.2.saturating_mul(10) >= top.saturating_mul(9))
        .copied()
        .unwrap_or(scored[0]);
    (eff as u64, day)
}

fn jump_finding(j: Jump, input: &HealthInput) -> Finding {
    let detail = input
        .details
        .get(&j.key)
        .map(|d| format!("{d} "))
        .unwrap_or_default();
    let window = format!("since {}", j.since);
    let mut ev = vec![evidence(
        "Grew",
        size(j.grew),
        EvidenceSource::DailySizes,
        &window,
    )];
    let explanation = match j.baseline {
        Some(b) => {
            ev.push(evidence(
                "Usually",
                if b.weekly_median > 0 {
                    format!("{} a week", size(b.weekly_median as u64))
                } else {
                    "almost nothing".to_string()
                },
                EvidenceSource::DailySizes,
                &format!("over {} weeks", b.weeks),
            ));
            if b.weekly_median > 0 {
                format!("{detail}It usually grows {}.", a_week(&b))
            } else {
                format!("{detail}It doesn't usually grow.")
            }
        }
        None => format!("{detail}No baseline yet."),
    };
    let action = match input.actions.get(&j.key) {
        Some(a) => a.clone(),
        None if j.key.starts_with('/') || j.key.starts_with('~') => {
            SuggestedAction::ShowInMap(j.key.clone())
        }
        None => SuggestedAction::None,
    };
    Finding {
        id: FindingKind::Jump.id(&j.key),
        kind: FindingKind::Jump,
        title: format!("{} grew {} {window}", name_of(input, &j.key), size(j.grew)),
        key: j.key,
        explanation,
        evidence: ev,
        action,
        level: j.grew,
        has_baseline: j.baseline.is_some(),
        unusual: true,
        chart: j.chart,
        dismissed_at: None,
    }
}

fn caches(input: &HealthInput, now: i64, all: &Series) -> Vec<Finding> {
    let Some(latest) = input.samples.last() else {
        return Vec::new();
    };
    let mut last_cleanup: std::collections::BTreeMap<&str, &Cleanup> = Default::default();
    for c in &input.cleanups {
        if now - c.at <= 14 * DAY_SECS && c.at <= now {
            let e = last_cleanup.entry(c.folder.as_str()).or_insert(c);
            if c.at > e.at {
                *e = c;
            }
        }
    }
    let mut out = Vec::new();
    for (folder, c) in last_cleanup {
        let Some(s) = all.get(folder) else { continue };
        let Some(base_sample) = input.samples.iter().find(|x| x.taken_at >= c.at) else {
            continue;
        };
        let (Some(&base), Some(&cur)) = (s.get(&base_sample.day), s.get(&latest.day)) else {
            continue;
        };
        let back = cur.saturating_sub(base);
        if c.bytes == 0
            || back * 2 <= c.bytes
            || back < CACHE_MIN_BACK
            || base > c.bytes.saturating_mul(CACHE_CONTAINER_RATIO)
        {
            continue;
        }
        let day = day_of(c.at, input.tz_offset_secs);
        let cleaned: Vec<u32> = input
            .cleanups
            .iter()
            .filter(|x| x.folder == folder)
            .filter_map(|x| input.samples.iter().find(|y| y.taken_at >= x.at))
            .map(|y| y.day)
            .collect();
        out.push(Finding {
            id: FindingKind::CacheComesBack.id(folder),
            kind: FindingKind::CacheComesBack,
            key: folder.to_string(),
            title: format!("{} keeps coming back", name_of(input, folder)),
            explanation: "Its app recreates it as you use it, so cleaning it again won't last."
                .to_string(),
            evidence: vec![
                evidence(
                    "Cleared",
                    size(c.bytes),
                    EvidenceSource::CleanupHistory,
                    &format!("on {}", weekday(day)),
                ),
                evidence(
                    "Grown back",
                    size(back),
                    EvidenceSource::DailySizes,
                    &format!("since {}", weekday(day)),
                ),
            ],
            action: SuggestedAction::ShowInMap(folder.to_string()),
            level: back,
            has_baseline: false,
            unusual: true,
            chart: daily_line(
                s,
                latest.day,
                CACHE_DAYS,
                &cleaned,
                day_of(now, input.tz_offset_secs),
            ),
            dismissed_at: None,
        });
    }
    out
}

fn build(input: &HealthInput, settings: &HealthSettings, today: u32) -> Option<Finding> {
    let s: std::collections::BTreeMap<u32, u64> = input.build_series.iter().copied().collect();
    let (&day, &cur) = s.iter().next_back()?;
    let (_, then) = near(&s, i64::from(day) - 30, 2)?;
    let grew = cur.saturating_sub(then);
    if grew <= settings.build_bytes {
        return None;
    }
    Some(Finding {
        id: FindingKind::BuildArtifacts.id("build"),
        kind: FindingKind::BuildArtifacts,
        key: "build".into(),
        title: format!(
            "Build output and dependencies grew {} in 30 days",
            size(grew)
        ),
        explanation:
            "Build folders and downloaded dependencies come back when a project needs them.".into(),
        evidence: vec![evidence(
            "Grew",
            size(grew),
            EvidenceSource::DailySizes,
            "last 30 days",
        )],
        action: input
            .build_action
            .clone()
            .unwrap_or(SuggestedAction::OpenSuggestions),
        level: grew,
        has_baseline: false,
        unusual: false,
        chart: daily_line(&s, day, LINE_DAYS, &[], today),
        dismissed_at: None,
    })
}

fn free_falling(input: &HealthInput) -> Option<Finding> {
    let latest = input.samples.last()?;
    let first = input
        .samples
        .iter()
        .find(|s| i64::from(s.day) >= i64::from(latest.day) - 90 && s.day < latest.day)?;
    if latest.day - first.day < crate::health::MIN_DAYS {
        return None;
    }
    let d = i64::from(latest.day);
    let week = input
        .samples
        .iter()
        .find(|s| i64::from(s.day) >= d - 7 && s.day < latest.day)?;
    let per_day = |from: &crate::history::DailySample| {
        (from.free as f64 - latest.free as f64) / f64::from(latest.day - from.day)
    };
    let (fast, slow) = (per_day(week), per_day(first).max(0.0));
    if fast <= GB as f64 || fast <= 2.0 * slow {
        return None;
    }
    let (fast_b, slow_b) = (fast as u64, slow as u64);
    let free_s: std::collections::BTreeMap<u32, u64> =
        input.samples.iter().map(|s| (s.day, s.free)).collect();
    let mut earlier: Vec<i64> = weekly_growths(&free_s, first.day, latest.day, &[])
        .into_iter()
        .skip(1)
        .map(|g| -g)
        .collect();
    let usual = (!earlier.is_empty()).then(|| median(&mut earlier));
    Some(Finding {
        id: FindingKind::FreeSpaceFalling.id("free"),
        kind: FindingKind::FreeSpaceFalling,
        key: "free".into(),
        title: "Free space is falling faster than usual".into(),
        explanation: format!(
            "Free space has dropped about {} a day this week, against about {} a day over the longer run.",
            size(fast_b),
            size(slow_b)
        ),
        evidence: vec![
            evidence(
                "This week",
                format!("{} a day", size(fast_b)),
                EvidenceSource::FreeSpace,
                &format!("last {} days", latest.day - week.day),
            ),
            evidence(
                "Usually",
                format!("{} a day", size(slow_b)),
                EvidenceSource::FreeSpace,
                &format!("last {} days", latest.day - first.day),
            ),
        ],
        action: SuggestedAction::OpenSuggestions,
        level: fast_b,
        has_baseline: true,
        unusual: true,
        chart: weekly_bars(&free_s, latest.day, usual, true),
        dismissed_at: None,
    })
}

fn low_space(input: &HealthInput, settings: &HealthSettings, today: u32) -> Option<Finding> {
    if input.capacity == 0 {
        return None;
    }
    let limit = (input.capacity as f64 * settings.low_space_ratio) as u64;
    if input.free >= limit {
        return None;
    }
    let pct = (settings.low_space_ratio * 100.0).round();
    Some(Finding {
        id: FindingKind::LowSpace.id("free"),
        kind: FindingKind::LowSpace,
        key: "free".into(),
        title: format!("Free space is under {pct}%"),
        explanation: format!(
            "{} is free of {}. Macs slow down when the disk gets this full.",
            size(input.free),
            size(input.capacity)
        ),
        evidence: vec![evidence(
            "Free",
            size(input.free),
            EvidenceSource::FreeSpace,
            "now",
        )],
        action: SuggestedAction::OpenSuggestions,
        level: (limit - input.free).max(1),
        has_baseline: false,
        unusual: true,
        chart: input.samples.last().and_then(|l| {
            let free_s = input.samples.iter().map(|s| (s.day, s.free)).collect();
            daily_line(&free_s, l.day, LINE_DAYS, &[], today)
        }),
        dismissed_at: None,
    })
}

fn writers(input: &HealthInput, all: &Series) -> Vec<Finding> {
    let (base, latest) = match (input.background.is_empty(), input.samples.last()) {
        (false, Some(l)) => {
            let cleaned: Vec<(String, i64)> = input
                .cleanups
                .iter()
                .map(|c| (c.folder.clone(), c.at))
                .collect();
            (baselines_in(all, None, &cleaned, l.day), l.day)
        }
        _ => Default::default(),
    };
    input
        .background
        .iter()
        .map(|w| Finding {
            id: FindingKind::BackgroundWriter.id(&w.owner),
            kind: FindingKind::BackgroundWriter,
            key: w.owner.clone(),
            title: format!("{} is writing a lot in the background", name_of(input, &w.owner)),
            explanation: format!(
                "It wrote about {} in the last hour while you were using something else. It usually writes about {} an hour.",
                size(w.hour_growth),
                size(w.baseline)
            ),
            evidence: vec![
                evidence(
                    "Wrote",
                    size(w.hour_growth),
                    EvidenceSource::LiveGrowth,
                    "last hour",
                ),
                evidence(
                    "Usually",
                    format!("{} an hour", size(w.baseline)),
                    EvidenceSource::LiveGrowth,
                    "last 30 days",
                ),
            ],
            action: input
                .actions
                .get(&w.owner)
                .cloned()
                .unwrap_or(SuggestedAction::None),
            level: w.hour_growth,
            has_baseline: true,
            unusual: true,
            chart: all.get(&w.owner).and_then(|s| {
                weekly_bars(s, latest, base.get(&w.owner).map(|b| b.weekly_median), false)
            }),
            dismissed_at: None,
        })
        .collect()
}

/// Every finding for `input` at `now` (Unix seconds), most important first.
pub fn findings(input: &HealthInput, settings: &HealthSettings, now: i64) -> Vec<Finding> {
    let today = day_of(now, input.tz_offset_secs);
    // Every owner's and folder's daily sizes, built once (final review 5).
    let all = series(&input.samples);
    let mut out = Vec::new();
    out.extend(low_space(input, settings, today));
    out.extend(jumps(input, settings, &all));
    out.extend(caches(input, now, &all));
    out.extend(free_falling(input));
    out.extend(writers(input, &all));
    out.extend(build(input, settings, today));
    out
}
