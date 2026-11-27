//! The evidence charts of the findings: what each one was computed from,
//! small enough for a card.

use super::baseline::weekly_growths;
use super::{month_name, short_date, ChartKind, ChartPoint, FindingChart};
use crate::units::fmt_bytes_plain as size;
use std::collections::BTreeMap;

/// Weeks a bar chart shows.
pub(crate) const WEEKS: usize = 12;
/// Days a cache's line shows.
pub(crate) const CACHE_DAYS: u32 = 21;
/// Days the build and free-space lines show.
pub(crate) const LINE_DAYS: u32 = 30;

/// "Usual week, about 1 GB" (or "almost nothing").
fn usual_week(bytes: i64) -> String {
    if bytes > 0 {
        format!("Usual week, about {}", size(bytes as u64))
    } else {
        "Usual week, almost nothing".to_string()
    }
}

/// Up to [`WEEKS`] weekly bars of `s` ending on `latest`, oldest first, the
/// current week highlighted, against `baseline` (the usual week). With
/// `falling`, a bar is how much the value dropped. `None` without a baseline
/// or with fewer than 2 weeks.
pub(crate) fn weekly_bars(
    s: &BTreeMap<u32, u64>,
    latest: u32,
    baseline: Option<i64>,
    falling: bool,
) -> Option<FindingChart> {
    let baseline = baseline?;
    let (&first, _) = s.iter().next()?;
    let mut weeks = weekly_growths(s, first, latest, &[]);
    weeks.truncate(WEEKS);
    if weeks.len() < 2 {
        return None;
    }
    let n = weeks.len();
    let start_day = latest.saturating_sub(7 * n as u32).max(first);
    let points = weeks
        .into_iter()
        .rev()
        .enumerate()
        .map(|(i, g)| ChartPoint {
            bytes: if falling { -g } else { g },
            highlight: i + 1 == n,
            marker: None,
        })
        .collect();
    Some(FindingChart {
        kind: ChartKind::WeeklyBars,
        points,
        baseline: Some(baseline),
        baseline_label: Some(usual_week(baseline)),
        start_label: month_name(start_day).to_string(),
        end_label: "This week".to_string(),
    })
}

/// A line of `s` over the `days` up to `latest`, one point per recorded
/// day, with "Cleaned" on the days in `cleaned`. `None` with fewer than 2
/// points.
pub(crate) fn daily_line(
    s: &BTreeMap<u32, u64>,
    latest: u32,
    days: u32,
    cleaned: &[u32],
    today: u32,
) -> Option<FindingChart> {
    let from = latest.saturating_sub(days - 1);
    let picked: Vec<(u32, u64)> = s.range(from..=latest).map(|(d, v)| (*d, *v)).collect();
    if picked.len() < 2 {
        return None;
    }
    let points = picked
        .iter()
        .map(|(d, v)| ChartPoint {
            bytes: i64::try_from(*v).unwrap_or(i64::MAX),
            highlight: false,
            marker: cleaned.contains(d).then(|| "Cleaned".to_string()),
        })
        .collect();
    Some(FindingChart {
        kind: ChartKind::DailyLine,
        points,
        baseline: None,
        baseline_label: None,
        start_label: short_date(picked[0].0),
        end_label: if latest == today {
            "Today".to_string()
        } else {
            short_date(latest)
        },
    })
}
