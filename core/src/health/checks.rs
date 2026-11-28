//! "What Grain checks": one line per kind of finding, what it is checked
//! against and what it found; the hero's weekly growth; the dismissed date.

use super::baseline::{median, weekly_growths, MIN_DAYS};
use super::{long_date, Finding, FindingKind, HealthInput, HealthSettings, DAY_SECS};
use crate::history::sample::day_of;
use crate::units::fmt_bytes_plain as size;
use std::collections::BTreeMap;

const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const NO_BASELINE: &str = "No baseline yet, so Grain uses fixed limits";

/// One line of "What Grain checks".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthCheck {
    pub kind: FindingKind,
    /// "Sudden jumps".
    pub title: String,
    /// What it is checked against: "Checked against 4 cleanups".
    pub detail: String,
    /// What it found: "None", "Nothing unusual", "+3.1 GB", "1 unusual".
    pub result: String,
    /// A finding of this kind is listed.
    pub flagged: bool,
}

/// "+3.1 GB", "−2.1 GB" (a real minus sign).
fn signed(bytes: i64) -> String {
    let s = size(bytes.unsigned_abs());
    if bytes < 0 {
        format!("\u{2212}{s}")
    } else {
        format!("+{s}")
    }
}

/// Whether the samples cover [`MIN_DAYS`] days.
fn has_history(input: &HealthInput) -> bool {
    match (input.samples.first(), input.samples.last()) {
        (Some(a), Some(b)) => b.day - a.day + 1 >= MIN_DAYS,
        _ => false,
    }
}

/// The median weekly growth of used space over the recorded weeks (with
/// what Grain freed counted back in, so cleanups don't hide the pace);
/// `None` before [`MIN_DAYS`] days of samples.
pub fn weekly_growth(samples: &[crate::history::DailySample]) -> Option<i64> {
    let (first, last) = (samples.first()?, samples.last()?);
    if last.day - first.day + 1 < MIN_DAYS {
        return None;
    }
    let mut freed = 0u64;
    let used: BTreeMap<u32, u64> = samples
        .iter()
        .map(|s| {
            freed = freed.saturating_add(s.freed_by_grain);
            (s.day, s.used.saturating_add(freed))
        })
        .collect();
    let mut weeks = weekly_growths(&used, first.day, last.day, &[]);
    (!weeks.is_empty()).then(|| median(&mut weeks))
}

/// "Dismissed on Wednesday" within 7 days of `now`, else "Dismissed on 20
/// November"; days in the zone `tz_offset_secs` east of UTC.
pub fn dismissed_text(at: i64, now: i64, tz_offset_secs: i32) -> String {
    let (then, today) = (day_of(at, tz_offset_secs), day_of(now, tz_offset_secs));
    if now >= at && now - at < 7 * DAY_SECS && today - then < 7 {
        format!(
            "Dismissed on {}",
            WEEKDAYS[((u64::from(then) + 4) % 7) as usize]
        )
    } else {
        format!("Dismissed on {}", long_date(then))
    }
}

/// The six checks, in order: sudden jumps, caches that keep coming back,
/// build artifacts, free space falling, low space, background writers.
/// `found` is every current finding (dismissed ones included).
pub fn checks(
    found: &[Finding],
    input: &HealthInput,
    settings: &HealthSettings,
) -> Vec<HealthCheck> {
    let count = |k: FindingKind| found.iter().filter(|f| f.kind == k).count();
    let unusual = |n: usize, none: &str| {
        if n == 0 {
            none.to_string()
        } else {
            format!("{n} unusual")
        }
    };
    let history = has_history(input);
    let line = |kind, title: &str, detail: String, result: String| HealthCheck {
        kind,
        title: title.to_string(),
        detail,
        flagged: count(kind) > 0,
        result,
    };

    let jumps = count(FindingKind::Jump);
    let jump_detail = if history {
        "Every app and top folder grew about as usual"
    } else {
        NO_BASELINE
    };

    let cleanups = input.cleanups.len();
    let cache_detail = match cleanups {
        0 => "No cleanups by Grain to check against yet".to_string(),
        1 => "Checked against 1 cleanup".to_string(),
        n => format!("Checked against {n} cleanups"),
    };

    let build_grew = {
        let s: BTreeMap<u32, u64> = input.build_series.iter().copied().collect();
        s.iter().next_back().and_then(|(&day, &cur)| {
            let (_, then) = super::baseline::near(&s, i64::from(day) - 30, 2)
                .or_else(|| s.iter().next().map(|(d, v)| (*d, *v)))?;
            Some(cur as i64 - then as i64)
        })
    };
    let build_result = match build_grew {
        Some(g) if g != 0 => signed(g),
        _ => "None".to_string(),
    };

    let falling = count(FindingKind::FreeSpaceFalling);
    let (free_detail, free_result) = match weekly_growth(&input.samples) {
        _ if falling > 0 => (
            "Falling faster than usual".to_string(),
            unusual(falling, ""),
        ),
        Some(g) if g > 0 => (
            "Falling at its usual pace".to_string(),
            format!("{} a week", signed(-g)),
        ),
        Some(_) => ("Not falling".to_string(), "None".to_string()),
        None => (
            "Grain needs 2 weeks of recording to know its pace".to_string(),
            "None".to_string(),
        ),
    };

    let pct = (settings.low_space_ratio * 100.0).round();
    let low = count(FindingKind::LowSpace);
    let low_result = if low > 0 {
        unusual(low, "")
    } else if input.capacity > 0 {
        let free = (input.free as f64 / input.capacity as f64 * 100.0).round();
        format!("{free}% free")
    } else {
        "None".to_string()
    };

    let writers = count(FindingKind::BackgroundWriter);
    let writer_detail = if history {
        "Checked against each app's usual pace"
    } else {
        NO_BASELINE
    };

    vec![
        line(
            FindingKind::Jump,
            "Sudden jumps",
            jump_detail.to_string(),
            unusual(jumps, "None"),
        ),
        line(
            FindingKind::CacheComesBack,
            "Caches that keep coming back",
            cache_detail,
            unusual(count(FindingKind::CacheComesBack), "None"),
        ),
        line(
            FindingKind::BuildArtifacts,
            "Build artifacts",
            "Build output and dependencies".to_string(),
            build_result,
        ),
        line(
            FindingKind::FreeSpaceFalling,
            "Free space falling",
            free_detail,
            free_result,
        ),
        line(
            FindingKind::LowSpace,
            "Low space",
            format!("Grain tells you below {pct}%"),
            low_result,
        ),
        line(
            FindingKind::BackgroundWriter,
            "Background writers",
            writer_detail.to_string(),
            unusual(writers, "Nothing unusual"),
        ),
    ]
}
