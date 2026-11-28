//! Baselines: how much an owner or folder usually grows in a week.

use crate::history::DailySample;
use std::collections::{BTreeMap, HashMap};

const DAY_SECS: i64 = 86_400;
/// Days of samples a key needs before it has a baseline.
pub const MIN_DAYS: u32 = 14;
/// How far from a week boundary the nearest sample may be.
const TOLERANCE_DAYS: u32 = 2;

/// What a key usually does in a week.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Baseline {
    /// Median weekly growth in bytes (may be negative).
    pub weekly_median: i64,
    /// Median absolute deviation of the weekly growths.
    pub spread: i64,
    /// Weeks it is based on.
    pub weeks: u32,
}

/// `(day, bytes)` per key, oldest first.
pub(crate) fn series(samples: &[DailySample]) -> HashMap<String, BTreeMap<u32, u64>> {
    let mut out: HashMap<String, BTreeMap<u32, u64>> = HashMap::new();
    for s in samples {
        for (k, b) in &s.owners {
            out.entry(k.clone()).or_default().insert(s.day, *b);
        }
        for (k, b) in &s.folders {
            out.entry(k.to_string()).or_default().insert(s.day, *b);
        }
    }
    out
}

/// The value on `day`, else of the nearest sample within the tolerance
/// (the earlier one first).
pub(crate) fn near(s: &BTreeMap<u32, u64>, day: i64, tol: u32) -> Option<(u32, u64)> {
    if day < 0 {
        return None;
    }
    for d in 0..=i64::from(tol) {
        for c in [day - d, day + d] {
            if c >= 0 {
                if let Some(v) = s.get(&(c as u32)) {
                    return Some((c as u32, *v));
                }
            }
        }
    }
    None
}

/// The growth of each recorded week of `s`, newest first: weeks end on
/// `now_day`, `now_day - 7`, ... back to `first`, each from the nearest
/// samples to its ends. Weeks holding one of `cleaned` (day numbers) and
/// weeks without samples near both ends are left out.
pub(crate) fn weekly_growths(
    s: &BTreeMap<u32, u64>,
    first: u32,
    now_day: u32,
    cleaned: &[i64],
) -> Vec<i64> {
    let mut growths = Vec::new();
    let mut end = i64::from(now_day);
    while end - 7 >= i64::from(first) - i64::from(TOLERANCE_DAYS) {
        let start = end - 7;
        let skip = cleaned.iter().any(|d| *d > start && *d <= end);
        if !skip {
            if let (Some(a), Some(b)) =
                (near(s, start, TOLERANCE_DAYS), near(s, end, TOLERANCE_DAYS))
            {
                growths.push(b.1 as i64 - a.1 as i64);
            }
        }
        end = start;
    }
    growths
}

pub(crate) fn median(v: &mut [i64]) -> i64 {
    v.sort_unstable();
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2
    }
}

fn touches(cleaned: &str, key: &str) -> bool {
    let inside = |a: &str, b: &str| a == b || a.strip_prefix(b).is_some_and(|r| r.starts_with('/'));
    inside(cleaned, key) || inside(key, cleaned)
}

/// Typical weekly growth per owner or folder: the median of its weekly
/// growths over the recorded weeks counted back from `now_day`, leaving out
/// weeks in which Grain cleaned that folder (`cleanups`: folder, time). A key
/// needs [`MIN_DAYS`] days of samples; before that it has no entry.
pub fn baselines(
    samples: &[DailySample],
    cleanups: &[(String, i64)],
    now_day: u32,
) -> HashMap<String, Baseline> {
    baselines_in(&series(samples), None, cleanups, now_day)
}

/// [`baselines`] from a [`series`] built once, counting only the samples
/// up to day `upto` when it is given (the same as building the series of
/// those samples alone).
pub(crate) fn baselines_in(
    all: &HashMap<String, BTreeMap<u32, u64>>,
    upto: Option<u32>,
    cleanups: &[(String, i64)],
    now_day: u32,
) -> HashMap<String, Baseline> {
    let mut out = HashMap::new();
    for (key, full) in all {
        let cut: BTreeMap<u32, u64>;
        let s = match upto {
            Some(u) if full.keys().next_back().is_some_and(|&d| d > u) => {
                cut = full.range(..=u).map(|(d, b)| (*d, *b)).collect();
                &cut
            }
            _ => full,
        };
        let (Some((&first, _)), Some((&last, _))) = (s.iter().next(), s.iter().next_back()) else {
            continue;
        };
        let last = last.min(now_day);
        if last < first || last - first + 1 < MIN_DAYS {
            continue;
        }
        let cleaned: Vec<i64> = cleanups
            .iter()
            .filter(|(f, _)| touches(f, key))
            .map(|(_, at)| at.div_euclid(DAY_SECS))
            .collect();
        let mut growths = weekly_growths(s, first, now_day, &cleaned);
        if growths.is_empty() {
            continue;
        }
        let m = median(&mut growths);
        let mut dev: Vec<i64> = growths.iter().map(|g| (g - m).abs()).collect();
        out.insert(
            key.clone(),
            Baseline {
                weekly_median: m,
                spread: median(&mut dev),
                weeks: growths.len() as u32,
            },
        );
    }
    out
}
