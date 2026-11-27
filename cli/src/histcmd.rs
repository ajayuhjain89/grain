//! `grain history`, `grain health` and `grain activity`: read-only views of
//! the history store, so checks can run without the app.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use grain_core::accounting;
use grain_core::activity::{ActivityTracker, AlertSettings};
use grain_core::health::forecast::{forecast, forecast_text};
use grain_core::health::{self, Finding, HealthInput, HealthSettings, SuggestedAction};
use grain_core::history::{DailySample, HistoryStore};
use grain_core::store;
use grain_core::units::fmt_bytes;
use serde::Serialize;

use crate::{emit, Ctx, Failure};

const HOUR: i64 = 3_600;
const DAY: i64 = 86_400;
const NO_HISTORY: &str = "Grain hasn't recorded any history yet.\n";

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// The history file to read. With `--data-dir`, the only `history-*.v1.log`
/// in it; with several, the one of the current container; the current
/// container's name when none exists. Without it, the current container's.
fn history_file(data_dir: Option<&Path>) -> Result<PathBuf, Failure> {
    let Some(dir) = data_dir else {
        let c = accounting::read_container()?;
        return Ok(store::history_store_file(&c)?);
    };
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("history-") && n.ends_with(".v1.log"))
                })
                .collect()
        })
        .unwrap_or_default();
    found.sort();
    match found.len() {
        0 => Ok(dir.join("history-none.v1.log")),
        1 => Ok(found.remove(0)),
        _ => {
            let name = accounting::read_container()
                .ok()
                .and_then(|c| store::history_store_file(&c).ok())
                .and_then(|p| p.file_name().map(|n| n.to_owned()));
            Ok(name
                .map(|n| dir.join(n))
                .filter(|p| found.contains(p))
                .unwrap_or_else(|| found.remove(0)))
        }
    }
}

/// The store, or `None` (after saying so) when nothing was recorded.
fn open(ctx: &Ctx, data_dir: Option<&Path>) -> Result<Option<HistoryStore>, Failure> {
    let file = history_file(data_dir)?;
    // Read only: the app may be appending to it (final review 12).
    let (store, notice) = HistoryStore::open_read_only(&file);
    if let Some(n) = notice {
        ctx.note(&n);
    }
    if store.samples().is_empty() && store.buckets().is_empty() && store.events().is_empty() {
        emit(ctx, &Empty::default(), |_| NO_HISTORY.to_string())?;
        return Ok(None);
    }
    Ok(Some(store))
}

#[derive(Serialize, Default)]
struct Empty {
    recorded: bool,
}

/// `yyyy-mm-dd` of a day number (days since the Unix epoch).
fn date(day: u32) -> String {
    let z = i64::from(day) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

#[derive(Serialize)]
struct DayRow {
    date: String,
    used: u64,
    free: u64,
    freed: u64,
    top_grower: Option<String>,
    top_grower_bytes: u64,
}

fn owner_map(s: &DailySample) -> HashMap<&str, u64> {
    s.owners.iter().map(|(k, v)| (k.as_str(), *v)).collect()
}

pub fn history(ctx: &Ctx, days: usize, data_dir: Option<PathBuf>) -> Result<(), Failure> {
    let Some(store) = open(ctx, data_dir.as_deref())? else {
        return Ok(());
    };
    let samples = store.samples();
    let from = samples.len().saturating_sub(days);
    let rows: Vec<DayRow> = (from..samples.len())
        .map(|i| {
            let s = &samples[i];
            let prev = if i > 0 {
                owner_map(&samples[i - 1])
            } else {
                HashMap::new()
            };
            let top = s
                .owners
                .iter()
                .filter(|(k, v)| i > 0 && *v > prev.get(k.as_str()).copied().unwrap_or(0))
                .map(|(k, v)| (k, v - prev.get(k.as_str()).copied().unwrap_or(0)))
                .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(a.0)));
            DayRow {
                date: date(s.day),
                used: s.used,
                free: s.free,
                freed: s.freed_by_grain,
                top_grower: top.map(|(k, _)| k.clone()),
                top_grower_bytes: top.map_or(0, |t| t.1),
            }
        })
        .collect();
    emit(ctx, &rows, |rows| {
        let mut out = String::new();
        for r in rows {
            let top = match &r.top_grower {
                Some(k) => format!("{k} (+{})", fmt_bytes(r.top_grower_bytes)),
                None => "none".to_string(),
            };
            let _ = writeln!(
                out,
                "{}  used {}  free {}  freed {}  top grower {top}",
                r.date,
                fmt_bytes(r.used),
                fmt_bytes(r.free),
                fmt_bytes(r.freed)
            );
        }
        out
    })
}

#[derive(Serialize)]
struct EvidenceRow {
    label: String,
    value: String,
    window: String,
}

#[derive(Serialize)]
struct FindingRow {
    id: String,
    title: String,
    explanation: String,
    unusual: bool,
    evidence: Vec<EvidenceRow>,
    action: String,
}

#[derive(Serialize)]
struct HealthReport {
    status: String,
    findings: Vec<FindingRow>,
    forecast: String,
}

fn action_text(a: &SuggestedAction) -> String {
    match a {
        SuggestedAction::OpenSuggestion(_) | SuggestedAction::OpenSuggestions => {
            "Review the suggestions".into()
        }
        SuggestedAction::OpenJunkRule(_) => "Review the cleanup rule in Junk".into(),
        SuggestedAction::ShowInMap(p) => format!("Show {p} in the map"),
        SuggestedAction::None => "Nothing to do".into(),
    }
}

fn finding_row(f: &Finding) -> FindingRow {
    FindingRow {
        id: f.id.clone(),
        title: f.title.clone(),
        explanation: f.explanation.clone(),
        unusual: f.unusual,
        evidence: f
            .evidence
            .iter()
            .map(|e| EvidenceRow {
                label: e.label.clone(),
                value: e.value.clone(),
                window: e.window.clone(),
            })
            .collect(),
        action: action_text(&f.action),
    }
}

pub fn health(ctx: &Ctx, data_dir: Option<PathBuf>) -> Result<(), Failure> {
    let Some(store) = open(ctx, data_dir.as_deref())? else {
        return Ok(());
    };
    let now = now();
    let samples = store.samples().to_vec();
    let Some(latest) = samples.last() else {
        emit(ctx, &Empty::default(), |_| NO_HISTORY.to_string())?;
        return Ok(());
    };
    let tracker = ActivityTracker::new(AlertSettings::default());
    let input = HealthInput {
        capacity: latest.used.saturating_add(latest.free),
        free: latest.free,
        background: tracker.background_flags(now, store.buckets()),
        samples: samples.clone(),
        ..HealthInput::default()
    };
    let found = health::findings(&input, &HealthSettings::default(), now);
    let view = health::status(&found, store.events(), now);
    let now_day = (now / DAY).max(0) as u32;
    let f = forecast(&samples, input.capacity, now_day);
    let report = HealthReport {
        status: view.status_line.clone(),
        findings: view
            .unusual
            .iter()
            .chain(view.other.iter())
            .map(finding_row)
            .collect(),
        forecast: forecast_text(&f),
    };
    emit(ctx, &report, |r| {
        let mut out = format!("{}\n", r.status);
        for f in &r.findings {
            let _ = write!(out, "\n{}\n", f.title);
            if !f.explanation.is_empty() {
                let _ = writeln!(out, "  {}", f.explanation);
            }
            for e in &f.evidence {
                let _ = writeln!(out, "  {}: {} ({})", e.label, e.value, e.window);
            }
            let _ = writeln!(out, "  Action: {}", f.action);
        }
        let _ = write!(out, "\n{}\n", r.forecast);
        out
    })
}

#[derive(Serialize)]
struct ActivityRow {
    folder: String,
    grew: i64,
    background: bool,
}

#[derive(Serialize)]
struct ActivityReport {
    newest_flush: Option<i64>,
    folders: Vec<ActivityRow>,
}

pub fn activity(ctx: &Ctx, data_dir: Option<PathBuf>) -> Result<(), Failure> {
    let Some(store) = open(ctx, data_dir.as_deref())? else {
        return Ok(());
    };
    let now = now();
    let mut by: HashMap<String, (i64, bool)> = HashMap::new();
    for b in store.buckets().minute_series(now - HOUR) {
        if b.start + 60 <= now - HOUR || b.start > now {
            continue;
        }
        let e = by.entry(b.folder).or_insert((0, false));
        e.0 += b.grew;
        e.1 |= b.background;
    }
    let mut folders: Vec<ActivityRow> = by
        .into_iter()
        .map(|(folder, (grew, background))| ActivityRow {
            folder,
            grew,
            background,
        })
        .collect();
    folders.sort_by(|a, b| b.grew.cmp(&a.grew).then_with(|| a.folder.cmp(&b.folder)));
    let report = ActivityReport {
        newest_flush: store.buckets().newest(),
        folders,
    };
    emit(ctx, &report, |r| {
        if r.folders.is_empty() {
            let ago = r.newest_flush.map_or(String::new(), |t| {
                format!(" (newest write {} min ago)", (now - t).max(0) / 60)
            });
            return format!("No growth recorded in the last hour{ago}.\n");
        }
        let mut out = String::from("Growth in the last hour\n");
        for f in &r.folders {
            let sign = if f.grew < 0 { "-" } else { "+" };
            let bg = if f.background { "  (background)" } else { "" };
            let _ = writeln!(
                out,
                "{sign}{:>8}  {}{bg}",
                fmt_bytes(f.grew.unsigned_abs()),
                f.folder
            );
        }
        out
    })
}
