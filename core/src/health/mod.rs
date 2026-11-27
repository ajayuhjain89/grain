//! Storage Health: baselines and explained findings.
//!
//! Everything here is a pure function of recorded data ([`HealthInput`]), so
//! it needs no disk. A finding names its evidence, its source and its window,
//! and says so when it has no baseline. The forecast lives in its own module.

use crate::history::{FindingRecord, LogEvent};
use std::collections::HashMap;

mod baseline;
mod charts;
mod checks;
mod findings;
pub mod forecast;
#[cfg(test)]
mod tests;

pub use baseline::{baselines, Baseline, MIN_DAYS};
pub use checks::{checks, dismissed_text, weekly_growth, HealthCheck};
pub use findings::findings;

const DAY_SECS: i64 = 86_400;
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// `(year, month 1-12, day of month)` of a day number (days since the Unix
/// epoch).
pub(crate) fn civil(day: u32) -> (i64, u32, u32) {
    let z = i64::from(day) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// "September".
pub(crate) fn month_name(day: u32) -> &'static str {
    MONTHS[(civil(day).1 as usize).saturating_sub(1).min(11)]
}

/// "20 November".
pub(crate) fn long_date(day: u32) -> String {
    format!("{} {}", civil(day).2, month_name(day))
}

/// "5 Nov".
pub(crate) fn short_date(day: u32) -> String {
    format!("{} {}", civil(day).2, &month_name(day)[..3])
}
/// How long a resolved finding stays listed.
pub const RESOLVED_DAYS: i64 = 7;

/// How readily a sudden jump is flagged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sensitivity {
    Low,
    Normal,
    High,
}

impl Sensitivity {
    /// The spread multiplier: Low 6.0, Normal 4.0, High 2.5.
    pub fn multiplier(self) -> f64 {
        match self {
            Sensitivity::Low => 6.0,
            Sensitivity::Normal => 4.0,
            Sensitivity::High => 2.5,
        }
    }
}

/// The adjustable thresholds (Settings).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HealthSettings {
    pub sensitivity: Sensitivity,
    /// Build output and dependencies growth in 30 days that is worth a finding.
    pub build_bytes: u64,
    /// Free space below this share of capacity is low.
    pub low_space_ratio: f64,
}

impl Default for HealthSettings {
    fn default() -> Self {
        HealthSettings {
            sensitivity: Sensitivity::Normal,
            build_bytes: 10_000_000_000,
            low_space_ratio: 0.10,
        }
    }
}

/// A folder Grain cleaned. `folder` is in the same display form as the
/// folders of the daily samples ("~/Library/...").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cleanup {
    pub folder: String,
    pub bytes: u64,
    pub at: i64,
}

/// What the findings are computed from; plain data.
#[derive(Debug, Clone, Default)]
pub struct HealthInput {
    /// Daily samples, oldest first.
    pub samples: Vec<crate::history::DailySample>,
    pub cleanups: Vec<Cleanup>,
    /// From `ActivityTracker::background_flags`.
    pub background: Vec<crate::activity::BackgroundWriter>,
    /// Volume capacity and current free space in bytes.
    pub capacity: u64,
    pub free: u64,
    /// `(day, bytes)`: build output and dependency folders (the classify
    /// build and dependency parts) per day, oldest first.
    pub build_series: Vec<(u32, u64)>,
    /// Seconds east of UTC, to name days.
    pub tz_offset_secs: i32,
    /// Owner or folder key to what to open for it (its suggestion or Junk
    /// rule); a folder without an entry offers Show in map.
    pub actions: HashMap<String, SuggestedAction>,
    /// Owner or folder key to a ready sentence on what grew ("Mostly images.").
    pub details: HashMap<String, String>,
    /// Owner key (a bundle id, say) to its display name ("Docker"); keys
    /// without an entry are shown as they are.
    pub owner_names: HashMap<String, String>,
    /// What the build-artifacts finding opens.
    pub build_action: Option<SuggestedAction>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FindingKind {
    Jump,
    CacheComesBack,
    BuildArtifacts,
    FreeSpaceFalling,
    LowSpace,
    BackgroundWriter,
}

impl FindingKind {
    /// The number stored in the log (the spec's finding numbers).
    pub fn code(self) -> u8 {
        match self {
            FindingKind::Jump => 1,
            FindingKind::CacheComesBack => 2,
            FindingKind::BuildArtifacts => 3,
            FindingKind::FreeSpaceFalling => 4,
            FindingKind::LowSpace => 5,
            FindingKind::BackgroundWriter => 6,
        }
    }

    pub fn from_code(c: u8) -> Option<FindingKind> {
        Some(match c {
            1 => FindingKind::Jump,
            2 => FindingKind::CacheComesBack,
            3 => FindingKind::BuildArtifacts,
            4 => FindingKind::FreeSpaceFalling,
            5 => FindingKind::LowSpace,
            6 => FindingKind::BackgroundWriter,
            _ => return None,
        })
    }

    fn slug(self) -> &'static str {
        match self {
            FindingKind::Jump => "jump",
            FindingKind::CacheComesBack => "cache",
            FindingKind::BuildArtifacts => "build",
            FindingKind::FreeSpaceFalling => "free-falling",
            FindingKind::LowSpace => "low-space",
            FindingKind::BackgroundWriter => "background",
        }
    }

    /// The finding id for `key`: kind and key.
    pub fn id(self, key: &str) -> String {
        format!("{}:{key}", self.slug())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvidenceSource {
    DailySizes,
    LiveGrowth,
    CleanupHistory,
    FreeSpace,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Evidence {
    pub label: String,
    pub value: String,
    pub source: EvidenceSource,
    pub window: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SuggestedAction {
    OpenSuggestion(String),
    OpenJunkRule(String),
    ShowInMap(String),
    OpenSuggestions,
    None,
}

/// How a finding's evidence chart is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChartKind {
    /// One bar a week, against the usual week.
    WeeklyBars,
    /// One point a day.
    DailyLine,
}

/// One bar or point of an evidence chart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChartPoint {
    pub bytes: i64,
    /// The bar that is unusual (this week).
    pub highlight: bool,
    /// A label on the point ("Cleaned").
    pub marker: Option<String>,
}

/// The small chart on a finding card: what the finding was computed from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindingChart {
    pub kind: ChartKind,
    /// Oldest first.
    pub points: Vec<ChartPoint>,
    /// The usual week, drawn as a dashed line.
    pub baseline: Option<i64>,
    /// "Usual week, about 1 GB".
    pub baseline_label: Option<String>,
    /// Under the first point ("September", "5 Nov").
    pub start_label: String,
    /// Under the last ("This week", "Today").
    pub end_label: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Finding {
    /// Kind and key.
    pub id: String,
    pub kind: FindingKind,
    pub key: String,
    pub title: String,
    pub explanation: String,
    pub evidence: Vec<Evidence>,
    pub action: SuggestedAction,
    /// The number that must grow 50 % to bring a dismissed finding back.
    pub level: u64,
    pub has_baseline: bool,
    /// Counts toward the status line.
    pub unusual: bool,
    /// The evidence chart, when there is enough recorded to draw one.
    pub chart: Option<FindingChart>,
    /// When it was dismissed (Unix seconds); set by [`status`] on the
    /// dismissed ones.
    pub dismissed_at: Option<i64>,
}

/// What Storage Health shows.
#[derive(Debug, Clone, PartialEq)]
pub struct HealthView {
    pub status_line: String,
    pub unusual: Vec<Finding>,
    pub other: Vec<Finding>,
    pub dismissed: Vec<Finding>,
    pub resolved: Vec<Finding>,
}

#[derive(Debug, Clone, Copy)]
enum Last {
    Dismissed { level: u64, at: i64 },
    Restored,
    Resolved(i64),
}

/// The latest user/system decision per finding id, in log order.
fn fold(log: &[LogEvent]) -> HashMap<&str, Last> {
    let mut out = HashMap::new();
    for e in log {
        match e {
            LogEvent::Dismissed { id, level, at } => {
                out.insert(
                    id.as_str(),
                    Last::Dismissed {
                        level: *level,
                        at: *at,
                    },
                );
            }
            LogEvent::Restored { id, .. } => {
                out.insert(id.as_str(), Last::Restored);
            }
            LogEvent::Resolved { id, at } => {
                out.insert(id.as_str(), Last::Resolved(*at));
            }
            LogEvent::Finding(r) => {
                if matches!(out.get(r.id.as_str()), Some(Last::Resolved(_))) {
                    out.remove(r.id.as_str());
                }
            }
            _ => {}
        }
    }
    out
}

fn finding_from_record(r: &FindingRecord) -> Finding {
    let kind = FindingKind::from_code(r.kind).unwrap_or(FindingKind::Jump);
    let key =
        r.id.split_once(':')
            .map_or(r.id.as_str(), |(_, k)| k)
            .to_string();
    Finding {
        id: r.id.clone(),
        kind,
        key,
        title: r.title.clone(),
        explanation: String::new(),
        evidence: Vec::new(),
        action: SuggestedAction::None,
        level: r.level,
        has_baseline: false,
        unusual: false,
        chart: None,
        dismissed_at: None,
    }
}

/// Fold the log into what to show: dismissed findings stay hidden until
/// their level is 50 % worse than when dismissed (or until restored);
/// resolved ones are listed for [`RESOLVED_DAYS`] days.
pub fn status(findings: &[Finding], log: &[LogEvent], now: i64) -> HealthView {
    let last = fold(log);
    let mut view = HealthView {
        status_line: String::new(),
        unusual: Vec::new(),
        other: Vec::new(),
        dismissed: Vec::new(),
        resolved: Vec::new(),
    };
    for f in findings {
        match last.get(f.id.as_str()) {
            Some(Last::Dismissed { level, at }) if f.level < level + level / 2 => {
                let mut d = f.clone();
                d.dismissed_at = Some(*at);
                view.dismissed.push(d);
            }
            _ if f.unusual => view.unusual.push(f.clone()),
            _ => view.other.push(f.clone()),
        }
    }
    for (id, l) in &last {
        let Last::Resolved(at) = l else { continue };
        if now - at >= RESOLVED_DAYS * DAY_SECS || findings.iter().any(|f| f.id == *id) {
            continue;
        }
        let record = log.iter().rev().find_map(|e| match e {
            LogEvent::Finding(r) if r.id == *id => Some(r),
            _ => None,
        });
        if let Some(r) = record {
            view.resolved.push(finding_from_record(r));
        }
    }
    view.resolved.sort_by(|a, b| a.id.cmp(&b.id));
    view.status_line = match view.unusual.len() {
        0 => "Storage is behaving normally".to_string(),
        1 => "1 thing looks unusual".to_string(),
        n => format!("{n} things look unusual"),
    };
    view
}

/// The log events to append for the current `findings`: a `Finding` record
/// for each one not yet raised (or raised again after being resolved), and a
/// `Resolved` for each one raised earlier that is gone. Dismissed findings
/// that are gone resolve too.
pub fn pending_events(findings: &[Finding], log: &[LogEvent], now: i64) -> Vec<LogEvent> {
    let last = fold(log);
    let mut raised: HashMap<&str, ()> = HashMap::new();
    for e in log {
        if let LogEvent::Finding(r) = e {
            raised.insert(r.id.as_str(), ());
        }
    }
    let mut out = Vec::new();
    for f in findings {
        let fresh = !raised.contains_key(f.id.as_str())
            || matches!(last.get(f.id.as_str()), Some(Last::Resolved(_)));
        if fresh {
            out.push(LogEvent::Finding(FindingRecord {
                id: f.id.clone(),
                kind: f.kind.code(),
                at: now,
                level: f.level,
                title: f.title.clone(),
            }));
        }
    }
    let mut ids: Vec<&str> = raised.keys().copied().collect();
    ids.sort_unstable();
    for id in ids {
        if !findings.iter().any(|f| f.id == id) && !matches!(last.get(id), Some(Last::Resolved(_)))
        {
            out.push(LogEvent::Resolved {
                id: id.to_string(),
                at: now,
            });
        }
    }
    out
}
