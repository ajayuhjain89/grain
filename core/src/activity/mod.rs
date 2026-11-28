//! Live activity: which folders and owners grow, how fast, and what is
//! unusual about it.
//!
//! The live session feeds [`ActivityTracker::record`] the growth of each
//! batch, already attributed to a folder and an owner ([`attribution_folder`]).
//! The tracker keeps the last 24 hours in memory, returns the write
//! [`Bucket`]s to store, reports rates, raises fast-growth alerts and flags
//! owners that write in the background unusually much.

mod alerts;
mod attribution;

pub use alerts::{AlertSettings, HOME_NAME};
pub use attribution::attribution_folder;

use crate::history::{AlertRecord, Bucket, Buckets};
use std::collections::{BTreeMap, HashMap, HashSet};

const MINUTE: i64 = 60;
const HOUR: i64 = 3_600;
const DAY: i64 = 86_400;
/// Minutes of sparkline.
const SPARK_MINUTES: usize = 30;
/// Hours of background history the baseline needs.
pub const BASELINE_MIN_HOURS: usize = 24;
/// Days of background history the baseline reads.
const BASELINE_DAYS: i64 = 30;
/// An hour of background growth must exceed this many times the baseline...
const BACKGROUND_FACTOR: u64 = 3;
/// ...and this many bytes.
const BACKGROUND_MIN_BYTES: u64 = 500_000_000;

/// One folder's recent growth.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderRate {
    pub folder: String,
    pub owner: Option<String>,
    pub last_10_min: i64,
    pub last_hour: i64,
    /// The last 24 hours.
    pub today: i64,
    /// The last 30 minutes, per minute, oldest first.
    pub sparkline: Vec<i64>,
    /// More than half the alert rate.
    pub growing_fast: bool,
    /// Written by something other than the app in front.
    pub background: bool,
}

/// An owner whose background writes in the last hour are unusual.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackgroundWriter {
    pub owner: String,
    pub hour_growth: u64,
    pub baseline: u64,
}

#[derive(Debug, Clone)]
struct Cell {
    owner: Option<String>,
    grew: i64,
    background: bool,
}

/// An alert raised for a folder.
#[derive(Debug, Clone)]
struct Raised {
    id: String,
    at: i64,
    bytes: u64,
}

/// Growth, rates and alerts of the live session.
#[derive(Debug, Clone)]
pub struct ActivityTracker {
    settings: AlertSettings,
    /// `(minute, folder)` to what grew there, the last 24 hours.
    cells: BTreeMap<(i64, String), Cell>,
    /// Minute to the volume's used-space change.
    volume: BTreeMap<i64, i64>,
    /// The alert raised per folder in the last hour: its id, when it was
    /// raised and the amount last reported. One burst keeps one id, even
    /// across the clock hour (final review 9).
    raised: HashMap<String, Raised>,
    names: HashMap<String, String>,
    /// The home folder's path, which alerts call "Your home folder".
    home: Option<String>,
}

fn minute_of(t: i64) -> i64 {
    t.div_euclid(MINUTE) * MINUTE
}

impl ActivityTracker {
    pub fn new(settings: AlertSettings) -> Self {
        ActivityTracker {
            settings,
            cells: BTreeMap::new(),
            volume: BTreeMap::new(),
            raised: HashMap::new(),
            names: HashMap::new(),
            home: None,
        }
    }

    /// Change the alert amount and window.
    pub fn set_settings(&mut self, settings: AlertSettings) {
        self.settings = settings;
    }

    /// The display name of owner `key` (an app's name for its bundle id),
    /// used in alert titles; without one the key itself is shown.
    pub fn set_owner_name(&mut self, key: &str, name: &str) {
        self.names.insert(key.to_string(), name.to_string());
    }

    /// The home folder's path: an alert for it says "Your home folder", not
    /// the account's name.
    pub fn set_home(&mut self, home: Option<String>) {
        self.home = home;
    }

    /// Take the growth `(folder, owner, bytes)` of one batch at `now`.
    ///
    /// `volume_used_delta` is how much the volume's used space changed
    /// meanwhile. Growth that Grain itself caused (`grain_actions`: folder
    /// and bytes moved in by Put back, or out by a trash) is taken out of
    /// that folder's growth. An owner in `background_owners` wrote in the
    /// background. Returns the buckets to store, one per folder with
    /// growth left, at `now`'s minute.
    pub fn record(
        &mut self,
        now: i64,
        growth: &[(String, Option<String>, i64)],
        volume_used_delta: i64,
        background_owners: &HashSet<String>,
        grain_actions: &[(String, i64)],
    ) -> Vec<Bucket> {
        let minute = minute_of(now);
        self.prune(now);
        let mut own: HashMap<&str, i64> = HashMap::new();
        for (folder, bytes) in grain_actions {
            let slot = own.entry(folder.as_str()).or_insert(0);
            *slot = slot.saturating_add(*bytes);
        }
        let mut out: Vec<Bucket> = Vec::new();
        for (folder, owner, bytes) in growth {
            // Grain's own part is taken out once per folder.
            let grew = bytes.saturating_sub(own.remove(folder.as_str()).unwrap_or(0));
            if grew == 0 {
                continue;
            }
            let background = owner
                .as_ref()
                .is_some_and(|o| background_owners.contains(o));
            let cell = self
                .cells
                .entry((minute, folder.clone()))
                .or_insert_with(|| Cell {
                    owner: owner.clone(),
                    grew: 0,
                    background,
                });
            cell.grew = cell.grew.saturating_add(grew);
            cell.background |= background;
            if owner.is_some() {
                cell.owner = owner.clone();
            }
            out.push(Bucket {
                start: minute,
                folder: folder.clone(),
                owner: owner.clone(),
                grew,
                background,
            });
        }
        if volume_used_delta != 0 {
            let slot = self.volume.entry(minute).or_insert(0);
            *slot = slot.saturating_add(volume_used_delta);
        }
        out
    }

    fn prune(&mut self, now: i64) {
        let keep = minute_of(now - DAY);
        self.cells = self.cells.split_off(&(keep, String::new()));
        self.volume = self.volume.split_off(&keep);
        self.raised.retain(|_, r| now - r.at < HOUR && r.at <= now);
    }

    /// Whether minute `start` overlaps the last `secs` seconds.
    fn within(now: i64, start: i64, secs: i64) -> bool {
        start + MINUTE > now - secs && start <= now
    }

    /// Growth per folder over the last `secs` seconds.
    fn window_growth(&self, now: i64, secs: i64) -> HashMap<&str, i64> {
        let mut by: HashMap<&str, i64> = HashMap::new();
        for ((start, folder), cell) in &self.cells {
            if Self::within(now, *start, secs) {
                let slot = by.entry(folder.as_str()).or_insert(0);
                *slot = slot.saturating_add(cell.grew);
            }
        }
        by
    }

    /// Every folder that grew or shrank in the last 24 hours, fastest
    /// growing first.
    pub fn rates(&self, now: i64) -> Vec<FolderRate> {
        let half_alert = i128::from(self.settings.bytes) / 2;
        let mut by: BTreeMap<&str, FolderRate> = BTreeMap::new();
        let first_spark = minute_of(now) - (SPARK_MINUTES as i64 - 1) * MINUTE;
        let mut in_window: HashMap<&str, i64> = HashMap::new();
        for ((start, folder), cell) in &self.cells {
            if *start > now {
                continue;
            }
            let r = by.entry(folder.as_str()).or_insert_with(|| FolderRate {
                folder: folder.clone(),
                owner: None,
                last_10_min: 0,
                last_hour: 0,
                today: 0,
                sparkline: vec![0; SPARK_MINUTES],
                growing_fast: false,
                background: false,
            });
            if cell.owner.is_some() {
                r.owner = cell.owner.clone();
            }
            r.today = r.today.saturating_add(cell.grew);
            if Self::within(now, *start, HOUR) {
                r.last_hour = r.last_hour.saturating_add(cell.grew);
                r.background |= cell.background && cell.grew > 0;
            }
            if Self::within(now, *start, 600) {
                r.last_10_min = r.last_10_min.saturating_add(cell.grew);
            }
            if Self::within(now, *start, self.settings.window_secs) {
                let slot = in_window.entry(folder.as_str()).or_insert(0);
                *slot = slot.saturating_add(cell.grew);
            }
            if *start >= first_spark {
                let i = ((*start - first_spark) / MINUTE) as usize;
                r.sparkline[i] = r.sparkline[i].saturating_add(cell.grew);
            }
        }
        let mut out: Vec<FolderRate> = by
            .into_iter()
            .map(|(folder, mut r)| {
                let grew = in_window.get(folder).copied().unwrap_or(0);
                r.growing_fast = i128::from(grew) > half_alert;
                r
            })
            .collect();
        out.sort_by(|a, b| {
            b.last_10_min
                .cmp(&a.last_10_min)
                .then_with(|| a.folder.cmp(&b.folder))
        });
        out
    }

    /// The alerts to raise or update at `now`.
    ///
    /// A folder whose growth in the window is at least the alert amount
    /// (and no more than the volume's used space grew in it) raises at most
    /// one alert per rolling hour, `id` = folder and the hour it was first
    /// raised in. Later calls within the hour return it again only when it
    /// grew further, as an update of that id.
    pub fn poll_alerts(&mut self, now: i64) -> Vec<AlertRecord> {
        let window = self.settings.window_secs;
        let volume: i64 = self
            .volume
            .iter()
            .filter(|(s, _)| Self::within(now, **s, window))
            .fold(0i64, |a, (_, d)| a.saturating_add(*d));
        let owners: HashMap<&str, Option<&str>> = self
            .cells
            .iter()
            .map(|((_, f), c)| (f.as_str(), c.owner.as_deref()))
            .collect();
        let mut found: Vec<AlertRecord> = Vec::new();
        for (folder, grew) in self.window_growth(now, window) {
            let Some(amount) = alerts::alert_amount(grew, volume) else {
                continue;
            };
            if amount < self.settings.bytes {
                continue;
            }
            let owner = owners.get(folder).copied().flatten();
            let name = owner.and_then(|o| self.names.get(o)).map(String::as_str);
            let is_home = owner.is_none() && self.home.as_deref() == Some(folder);
            let name = if is_home {
                Some(alerts::HOME_NAME)
            } else {
                name
            };
            let mut rec = alerts::record(folder, owner, name, amount, window, now);
            let live = self
                .raised
                .get(folder)
                .filter(|r| now - r.at < HOUR && r.at <= now);
            if let Some(r) = live {
                if r.bytes >= amount {
                    continue;
                }
                rec.id = r.id.clone();
            }
            found.push(rec);
        }
        found.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.folder.cmp(&b.folder)));
        for r in &found {
            let at = self
                .raised
                .get(&r.folder)
                .filter(|x| x.id == r.id)
                .map_or(now, |x| x.at);
            self.raised.insert(
                r.folder.clone(),
                Raised {
                    id: r.id.clone(),
                    at,
                    bytes: r.bytes,
                },
            );
        }
        found
    }

    /// The owners whose background writes in the last hour are unusual:
    /// more than 3 times their baseline and over 500 MB. The baseline is
    /// the median of an owner's hourly background growth over the hours of
    /// the last 30 days it has any background buckets in `history` (before
    /// the last hour); it takes at least [`BASELINE_MIN_HOURS`] such hours,
    /// else the owner is not flagged. Largest first.
    pub fn background_flags(&self, now: i64, history: &Buckets) -> Vec<BackgroundWriter> {
        let since = now - BASELINE_DAYS * DAY;
        let cut = now - HOUR;
        let mut hours: HashMap<&str, BTreeMap<i64, i64>> = HashMap::new();
        let series = history.ten_minute_series(since);
        for b in series.iter().filter(|b| b.background && b.start < cut) {
            if let Some(o) = b.owner.as_deref() {
                let h = hours.entry(o).or_default().entry(b.start.div_euclid(HOUR));
                *h.or_insert(0) += b.grew;
            }
        }
        let mut recent: HashMap<&str, i64> = HashMap::new();
        let minutes = history.minute_series(cut);
        for b in minutes.iter().filter(|b| b.background && b.start <= now) {
            if let Some(o) = b.owner.as_deref() {
                *recent.entry(o).or_insert(0) += b.grew;
            }
        }
        let mut out: Vec<BackgroundWriter> = Vec::new();
        for (owner, grew) in recent {
            let Some(per_hour) = hours.get(owner) else {
                continue;
            };
            if per_hour.len() < BASELINE_MIN_HOURS || grew <= 0 {
                continue;
            }
            let mut v: Vec<u64> = per_hour.values().map(|g| (*g).max(0) as u64).collect();
            v.sort_unstable();
            let baseline = if v.len() % 2 == 1 {
                v[v.len() / 2]
            } else {
                (v[v.len() / 2 - 1] + v[v.len() / 2]) / 2
            };
            let hour_growth = grew as u64;
            if hour_growth > baseline.saturating_mul(BACKGROUND_FACTOR)
                && hour_growth > BACKGROUND_MIN_BYTES
            {
                out.push(BackgroundWriter {
                    owner: owner.to_string(),
                    hour_growth,
                    baseline,
                });
            }
        }
        out.sort_by(|a, b| {
            b.hour_growth
                .cmp(&a.hour_growth)
                .then_with(|| a.owner.cmp(&b.owner))
        });
        out
    }
}

#[cfg(test)]
mod tests;
