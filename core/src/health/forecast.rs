//! The disk-full forecast: a Theil-Sen line through the last 60 days of
//! used space, with the bytes Grain freed added back so cleaning up does not
//! hide the trend.

use crate::history::DailySample;

/// Days of samples the fit looks at.
const WINDOW_DAYS: u32 = 60;
/// Days of recording needed before forecasting.
const MIN_DAYS: u32 = 14;
const TWO_YEARS_DAYS: f64 = 730.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Forecast {
    FullIn { days: u32, text: String },
    NotFillingUp,
    NotFillingUpSoon,
    NeedsHistory { days_recorded: u32 },
}

/// Forecast from daily samples (oldest first). `capacity` is the volume
/// size; the time to full is the latest free space over the slope.
pub fn forecast(samples: &[DailySample], capacity: u64, now_day: u32) -> Forecast {
    let _ = capacity;
    let first = samples.first().map_or(now_day, |s| s.day);
    let recorded = now_day.saturating_sub(first) + u32::from(!samples.is_empty());
    if samples.is_empty() || recorded < MIN_DAYS {
        return Forecast::NeedsHistory {
            days_recorded: recorded,
        };
    }
    let from = now_day.saturating_sub(WINDOW_DAYS);
    let mut freed = 0f64;
    let mut pts: Vec<(f64, f64)> = Vec::new();
    for s in samples {
        // Grain's cleanups accumulate from the start of the history, so the
        // window sees them even when they happened just before it.
        freed += s.freed_by_grain as f64;
        if s.day >= from && s.day <= now_day {
            pts.push((f64::from(s.day), s.used as f64 + freed));
        }
    }
    let span = pts.last().map_or(0, |p| p.0 as u32) - pts.first().map_or(0, |p| p.0 as u32);
    if pts.len() < 2 || span + 1 < MIN_DAYS {
        return Forecast::NeedsHistory {
            days_recorded: recorded,
        };
    }
    let mut slopes = Vec::new();
    for i in 0..pts.len() {
        for j in i + 1..pts.len() {
            slopes.push((pts[j].1 - pts[i].1) / (pts[j].0 - pts[i].0));
        }
    }
    slopes.sort_by(|a, b| a.total_cmp(b));
    let n = slopes.len();
    let slope = if n % 2 == 1 {
        slopes[n / 2]
    } else {
        (slopes[n / 2 - 1] + slopes[n / 2]) / 2.0
    };
    if slope <= 0.0 {
        return Forecast::NotFillingUp;
    }
    let free = samples.last().map_or(0, |s| s.free) as f64;
    let days = free / slope;
    if days > TWO_YEARS_DAYS {
        return Forecast::NotFillingUpSoon;
    }
    let days = days.round().max(0.0) as u32;
    let f = Forecast::FullIn {
        days,
        text: String::new(),
    };
    let text = forecast_text(&f);
    Forecast::FullIn { days, text }
}

/// The sentence shown: days under 3 weeks, weeks under 3 months, then months.
pub fn forecast_text(f: &Forecast) -> String {
    match f {
        Forecast::FullIn { days, .. } => {
            let (n, unit) = if *days < 21 {
                (*days, "day")
            } else if *days < 91 {
                ((*days + 3) / 7, "week")
            } else {
                ((*days + 15) / 30, "month")
            };
            let n = n.max(1);
            format!("Full in about {n} {unit}{}", if n == 1 { "" } else { "s" })
        }
        Forecast::NotFillingUp => "Not filling up".into(),
        Forecast::NotFillingUpSoon => "Not filling up soon".into(),
        Forecast::NeedsHistory { .. } => "Forecast after 2 weeks of recording".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1_000_000_000;

    fn s(day: u32, used: u64, free: u64, freed: u64) -> DailySample {
        DailySample {
            day,
            taken_at: i64::from(day) * 86_400,
            used,
            free,
            purgeable: 0,
            freed_by_grain: freed,
            reclaimable: 0,
            categories: vec![],
            owners: vec![],
            folders: vec![],
        }
    }

    /// Days 0..=last growing `per_day` bytes a day, `free` at the end.
    fn steady(last: u32, per_day: u64, free: u64) -> Vec<DailySample> {
        (0..=last)
            .map(|d| s(d, 100 * GB + u64::from(d) * per_day, free, 0))
            .collect()
    }

    fn days(f: &Forecast) -> u32 {
        match f {
            Forecast::FullIn { days, .. } => *days,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn under_14_days_needs_history() {
        let f = forecast(&steady(12, GB, 100 * GB), 500 * GB, 12);
        assert_eq!(f, Forecast::NeedsHistory { days_recorded: 13 });
        assert_eq!(forecast_text(&f), "Forecast after 2 weeks of recording");
        assert!(matches!(
            forecast(&[], 500 * GB, 5),
            Forecast::NeedsHistory { days_recorded: 0 }
        ));
        assert!(matches!(
            forecast(&steady(13, GB, 100 * GB), 500 * GB, 13),
            Forecast::FullIn { .. }
        ));
    }

    #[test]
    fn steady_1_gb_a_day_with_100_gb_free_is_about_3_months() {
        let f = forecast(&steady(30, GB, 100 * GB), 500 * GB, 30);
        assert_eq!(days(&f), 100);
        assert_eq!(forecast_text(&f), "Full in about 3 months");
    }

    #[test]
    fn cleanups_are_added_back() {
        // 1 GB a day, but a 30 GB Grain cleanup on day 15 drops used.
        let v: Vec<_> = (0..=30)
            .map(|d| {
                let raw = 100 * GB + u64::from(d) * GB;
                let used = if d >= 15 { raw - 30 * GB } else { raw };
                s(d, used, 100 * GB, if d == 15 { 30 * GB } else { 0 })
            })
            .collect();
        let f = forecast(&v, 500 * GB, 30);
        assert_eq!(days(&f), 100);
    }

    #[test]
    fn flat_or_falling_is_not_filling_up() {
        let flat = steady(30, 0, 100 * GB);
        assert_eq!(forecast(&flat, 500 * GB, 30), Forecast::NotFillingUp);
        let fall: Vec<_> = (0..=30)
            .map(|d| s(d, 200 * GB - u64::from(d) * GB, 100 * GB, 0))
            .collect();
        let f = forecast(&fall, 500 * GB, 30);
        assert_eq!(f, Forecast::NotFillingUp);
        assert_eq!(forecast_text(&f), "Not filling up");
    }

    #[test]
    fn over_two_years_is_not_filling_up_soon() {
        // 100 MB a day against 100 GB free is 1000 days.
        let f = forecast(&steady(30, GB / 10, 100 * GB), 500 * GB, 30);
        assert_eq!(f, Forecast::NotFillingUpSoon);
        assert_eq!(forecast_text(&f), "Not filling up soon");
    }

    #[test]
    fn forecast_ignores_gaps() {
        let v: Vec<_> = (0..=40)
            .filter(|d| !(10..30).contains(d) || d % 7 == 0)
            .map(|d| s(d, 100 * GB + u64::from(d) * GB, 100 * GB, 0))
            .collect();
        assert!(v.len() < 41);
        assert_eq!(days(&forecast(&v, 500 * GB, 40)), 100);
    }

    #[test]
    fn one_outlier_day_barely_moves_it() {
        let mut v = steady(40, GB, 100 * GB);
        v[20].used += 200 * GB;
        assert_eq!(days(&forecast(&v, 500 * GB, 40)), 100);
    }

    #[test]
    fn rounding_days_weeks_months() {
        let t = |days| {
            forecast_text(&Forecast::FullIn {
                days,
                text: String::new(),
            })
        };
        assert_eq!(t(5), "Full in about 5 days");
        assert_eq!(t(20), "Full in about 20 days");
        assert_eq!(t(21), "Full in about 3 weeks");
        assert_eq!(t(14 * 4 + 2), "Full in about 8 weeks");
        assert_eq!(t(90), "Full in about 13 weeks");
        assert_eq!(t(91), "Full in about 3 months");
        assert_eq!(t(120), "Full in about 4 months");
        assert_eq!(t(1), "Full in about 1 day");
    }
}
