//! Learning from the user's choices (spec §6.4).
//!
//! Each (kind group, folder) has a multiplier that starts at 1.0. Trash
//! multiplies it by 1.1, Keep by 0.8, Not now by 0.94 and Put back by 0.7;
//! it stays within [0.25, 2.0] and drifts back toward 1.0 by 10 % a month
//! (`m ← 1 + (m − 1) × 0.9^(days / 30)`), so old choices fade. A group
//! below 0.5 is hidden: four Keeps do that (0.8³ = 0.512 is still shown;
//! final review M2).
//!
//! One user action is one decision per group ([`Learning::record_once`]):
//! trashing 20 screenshots, or putting them back, moves their group's
//! multiplier once (final review I7).
//!
//! Learning only reorders and filters: [`score`] ranks candidates that
//! already passed the usage and sensitivity checks.
//!
//! Stored at `<support dir>/learning.v1.json`, written to a temp file with
//! mode `0o600` and renamed into place. A file that can't be parsed is moved
//! aside to `learning.v1.json.bad` and learning starts over.

use super::baseline::{Candidate, GroupKey};
use crate::error::{io_error, GrainError, Result};
use crate::overrides::Clock;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The file name in the support folder.
pub const FILE: &str = "learning.v1.json";
const VERSION: u32 = 1;
const MODE: u32 = 0o600;
/// The multiplier's bounds.
pub const MIN: f64 = 0.25;
pub const MAX: f64 = 2.0;
/// Below this a group is hidden.
pub const HIDE_BELOW: f64 = 0.5;
/// How many trashes are remembered for Put back (ruling F31).
pub const TRASHED_KEPT: usize = 1000;
const DAY: f64 = 86_400.0;

/// What the user did with a suggested file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Decision {
    Trash,
    Keep,
    NotNow,
    PutBack,
}

impl Decision {
    pub fn factor(self) -> f64 {
        match self {
            Decision::Trash => 1.1,
            Decision::Keep => 0.8,
            Decision::NotNow => 0.94,
            Decision::PutBack => 0.7,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Weight {
    m: f64,
    /// When `m` was set, Unix seconds: drift counts from here.
    at: i64,
}

#[derive(Serialize, Deserialize)]
struct GroupEntry {
    group: GroupKey,
    m: f64,
    at: i64,
}

#[derive(Serialize, Deserialize)]
struct TrashedEntry {
    id: String,
    group: GroupKey,
}

#[derive(Serialize, Deserialize)]
struct FileFormat {
    v: u32,
    #[serde(default = "on")]
    enabled: bool,
    #[serde(default)]
    groups: Vec<GroupEntry>,
    #[serde(default)]
    trashed: Vec<TrashedEntry>,
}

fn on() -> bool {
    true
}

/// The learned multipliers, and whether learning is on.
pub struct Learning {
    dir: PathBuf,
    clock: Arc<dyn Clock>,
    enabled: bool,
    weights: HashMap<GroupKey, Weight>,
    /// History id → the group of the file trashed, newest last.
    trashed: VecDeque<(String, GroupKey)>,
}

impl Learning {
    /// Fresh learning (on, nothing learned) that saves into `dir`.
    pub fn empty(dir: &Path, clock: Arc<dyn Clock>) -> Learning {
        Learning {
            dir: dir.to_path_buf(),
            clock,
            enabled: true,
            weights: HashMap::new(),
            trashed: VecDeque::new(),
        }
    }

    /// Load `dir/learning.v1.json`. A missing file gives fresh learning; a
    /// file that can't be read or parsed too, and a bad one is moved aside
    /// first.
    pub fn load(dir: &Path, clock: Arc<dyn Clock>) -> Learning {
        let mut l = Learning::empty(dir, clock);
        let path = dir.join(FILE);
        let Ok(bytes) = std::fs::read(&path) else {
            return l;
        };
        let parsed = serde_json::from_slice::<FileFormat>(&bytes)
            .ok()
            .filter(|f| f.v == VERSION);
        let Some(f) = parsed else {
            let _ = std::fs::rename(&path, dir.join(format!("{FILE}.bad")));
            return l;
        };
        l.enabled = f.enabled;
        for g in f.groups {
            if g.m.is_finite() {
                l.weights.insert(
                    g.group,
                    Weight {
                        m: g.m.clamp(MIN, MAX),
                        at: g.at,
                    },
                );
            }
        }
        l.trashed = f.trashed.into_iter().map(|t| (t.id, t.group)).collect();
        while l.trashed.len() > TRASHED_KEPT {
            l.trashed.pop_front();
        }
        l
    }

    /// `w` drifted to now.
    fn drifted(&self, w: Weight) -> f64 {
        let days = ((self.clock.now() - w.at) as f64 / DAY).max(0.0);
        (1.0 + (w.m - 1.0) * 0.9f64.powf(days / 30.0)).clamp(MIN, MAX)
    }

    /// The group's multiplier now, drift applied; 1.0 when learning is off.
    pub fn multiplier(&self, g: &GroupKey) -> f64 {
        if !self.enabled {
            return 1.0;
        }
        self.weights.get(g).map_or(1.0, |&w| self.drifted(w))
    }

    /// The group is hidden: its multiplier is below 0.5.
    pub fn hidden(&self, g: &GroupKey) -> bool {
        self.multiplier(g) < HIDE_BELOW
    }

    /// Learn from a decision on a file of group `g`. Nothing when off.
    pub fn record(&mut self, g: &GroupKey, d: Decision) {
        if !self.enabled {
            return;
        }
        let m = (self.multiplier(g) * d.factor()).clamp(MIN, MAX);
        self.weights.insert(
            g.clone(),
            Weight {
                m,
                at: self.clock.now(),
            },
        );
    }

    /// Remember the group of the file trashed as history entry `id`, so a
    /// Put back can be learned from after its features are gone (ruling
    /// F31). The last [`TRASHED_KEPT`] are kept.
    pub fn note_trashed(&mut self, id: &str, g: &GroupKey) {
        self.trashed.retain(|(i, _)| i != id);
        self.trashed.push_back((id.to_string(), g.clone()));
        while self.trashed.len() > TRASHED_KEPT {
            self.trashed.pop_front();
        }
    }

    /// One user action on many files: `d` once per distinct group (final
    /// review I7: a batch trash, Undo or Put back moves each group's
    /// multiplier once, not once per file).
    pub fn record_once<'a>(&mut self, groups: impl IntoIterator<Item = &'a GroupKey>, d: Decision) {
        let mut seen: Vec<&GroupKey> = Vec::new();
        for g in groups {
            if !seen.contains(&g) {
                seen.push(g);
                self.record(g, d);
            }
        }
    }

    /// The group of the file trashed as history entry `id`, if remembered.
    pub fn trashed_group(&self, id: &str) -> Option<&GroupKey> {
        self.trashed.iter().find(|(i, _)| i == id).map(|(_, g)| g)
    }

    /// Turn learning on or off. Off, every multiplier reads 1.0 and nothing
    /// is learned; what was learned is kept for when it is turned back on.
    pub fn set_enabled(&mut self, on: bool) {
        self.enabled = on;
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Forget every multiplier ("Reset what Grain learned").
    pub fn reset(&mut self) {
        self.weights.clear();
    }

    /// Write `learning.v1.json`: a `0o600` temp file, synced, then renamed.
    pub fn save(&self) -> Result<()> {
        let mut groups: Vec<GroupEntry> = self
            .weights
            .iter()
            .map(|(g, w)| GroupEntry {
                group: g.clone(),
                m: w.m,
                at: w.at,
            })
            .collect();
        groups.sort_by(|a, b| a.group.cmp(&b.group));
        let f = FileFormat {
            v: VERSION,
            enabled: self.enabled,
            groups,
            trashed: self
                .trashed
                .iter()
                .map(|(id, group)| TrashedEntry {
                    id: id.clone(),
                    group: group.clone(),
                })
                .collect(),
        };
        let path = self.dir.join(FILE);
        let tmp = self.dir.join(format!("{FILE}.tmp"));
        let bytes = serde_json::to_vec(&f).map_err(|e| GrainError::Io {
            path: path.clone(),
            source: std::io::Error::other(e),
        })?;
        std::fs::create_dir_all(&self.dir).map_err(|e| io_error(&self.dir, e))?;
        let _ = std::fs::remove_file(&tmp);
        let result = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(MODE)
            .open(&tmp)
            .and_then(|mut file| {
                file.set_permissions(std::fs::Permissions::from_mode(MODE))?;
                file.write_all(&bytes)?;
                file.sync_all()
            })
            .map_err(|e| io_error(&tmp, e))
            .and_then(|()| std::fs::rename(&tmp, &path).map_err(|e| io_error(&path, e)));
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result
    }
}

const MB: f64 = 1_048_576.0;

/// A candidate's rank among smart suggestions (spec §6.4):
/// `min(ratio, 4) × 1.2 if never opened × 1.1 if it has its default name ×
/// (1 + log10(max(size, 1 MB) / 1 MB)) × m`.
pub fn score(c: &Candidate, size: u64, default_name: bool, m: f64) -> f64 {
    let never = if c.never_opened { 1.2 } else { 1.0 };
    let named = if default_name { 1.1 } else { 1.0 };
    let size = 1.0 + ((size as f64).max(MB) / MB).log10();
    c.ratio.min(4.0) * never * named * size * m
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::explain::Confidence;
    use crate::relevance::features::FileKey;
    use crate::relevance::kind::KindGroup;
    use std::sync::atomic::{AtomicI64, Ordering};

    struct FakeClock(AtomicI64);
    impl Clock for FakeClock {
        fn now(&self) -> i64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    const T0: i64 = 1_800_000_000;

    fn setup() -> (tempfile::TempDir, Arc<FakeClock>, Learning) {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(FakeClock(AtomicI64::new(T0)));
        let l = Learning::load(dir.path(), clock.clone());
        (dir, clock, l)
    }

    fn g(folder: &str) -> GroupKey {
        GroupKey {
            kind: KindGroup::Screenshots,
            folder: format!("/Users/me/{folder}"),
        }
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn factors_and_bounds() {
        let (_d, _c, mut l) = setup();
        assert_eq!(l.multiplier(&g("Documents")), 1.0);
        for _ in 0..10 {
            l.record(&g("Documents"), Decision::Trash);
        }
        assert_eq!(l.multiplier(&g("Documents")), MAX);
        for _ in 0..10 {
            l.record(&g("Desktop"), Decision::Keep);
        }
        assert_eq!(l.multiplier(&g("Desktop")), MIN);
        // One of each from 1.0.
        for (d, want) in [
            (Decision::Trash, 1.1),
            (Decision::Keep, 0.8),
            (Decision::NotNow, 0.94),
            (Decision::PutBack, 0.7),
        ] {
            let key = g(&format!("{d:?}"));
            l.record(&key, d);
            assert!(close(l.multiplier(&key), want), "{d:?}");
        }
    }

    #[test]
    fn four_keeps_hide_a_group() {
        let (_d, _c, mut l) = setup();
        let k = g("Documents");
        for _ in 0..3 {
            l.record(&k, Decision::Keep);
        }
        assert!(close(l.multiplier(&k), 0.512));
        assert!(!l.hidden(&k));
        l.record(&k, Decision::Keep);
        assert!(close(l.multiplier(&k), 0.4096));
        assert!(l.hidden(&k));
        // Keep, Keep, Not now: 0.6016, visible; one more Keep: 0.48128.
        let m = g("Desktop");
        l.record(&m, Decision::Keep);
        l.record(&m, Decision::Keep);
        l.record(&m, Decision::NotNow);
        assert!(close(l.multiplier(&m), 0.6016));
        assert!(!l.hidden(&m));
        l.record(&m, Decision::Keep);
        assert!(close(l.multiplier(&m), 0.48128));
        assert!(l.hidden(&m));
        // A trash from that group elsewhere brings it back: 0.529408.
        l.record(&m, Decision::Trash);
        assert!(close(l.multiplier(&m), 0.529408));
        assert!(!l.hidden(&m));
    }

    #[test]
    fn put_back_lowers_more_than_keep() {
        let (_d, _c, mut l) = setup();
        l.record(&g("a"), Decision::Keep);
        l.record(&g("b"), Decision::PutBack);
        assert!(l.multiplier(&g("b")) < l.multiplier(&g("a")));
        // Trash then Put back ends lower than where it started.
        l.record(&g("c"), Decision::Trash);
        l.record(&g("c"), Decision::PutBack);
        assert!(close(l.multiplier(&g("c")), 0.77));
    }

    #[test]
    fn drift_is_ten_percent_a_month_toward_one() {
        let (_d, c, mut l) = setup();
        let k = g("Documents");
        // Start from exactly 0.5.
        l.weights.insert(k.clone(), Weight { m: 0.5, at: T0 });
        c.0.store(T0 + 30 * 86_400, Ordering::SeqCst);
        assert!(close(l.multiplier(&k), 0.55));
        c.0.store(T0 + 60 * 86_400, Ordering::SeqCst);
        assert!(close(l.multiplier(&k), 0.595));
        // Above 1.0 drifts down: 2.0 → 1.9 after 30 days.
        let up = g("Desktop");
        l.weights.insert(up.clone(), Weight { m: 2.0, at: T0 });
        assert!(close(l.multiplier(&up), 1.0 + 0.81));
        // A hidden group comes back once it drifts above 0.5.
        let h = g("Movies");
        l.weights.insert(
            h.clone(),
            Weight {
                m: 0.45,
                at: T0 + 60 * 86_400,
            },
        );
        assert!(l.hidden(&h));
        c.0.store(T0 + 90 * 86_400, Ordering::SeqCst);
        assert!(!l.hidden(&h));
        // A decision builds on the drifted value.
        l.record(&k, Decision::Keep);
        assert!(close(l.multiplier(&k), (1.0 - 0.5 * 0.729) * 0.8));
    }

    #[test]
    fn disabled_is_neutral() {
        let (d, c, mut l) = setup();
        l.record(&g("a"), Decision::Keep);
        l.set_enabled(false);
        assert!(!l.enabled());
        assert_eq!(l.multiplier(&g("a")), 1.0);
        assert!(!l.hidden(&g("a")));
        l.record(&g("b"), Decision::Keep);
        l.set_enabled(true);
        assert_eq!(l.multiplier(&g("b")), 1.0);
        // What was learned before is back.
        assert!(close(l.multiplier(&g("a")), 0.8));
        // Off is saved.
        l.set_enabled(false);
        l.save().unwrap();
        let again = Learning::load(d.path(), c);
        assert!(!again.enabled());
    }

    #[test]
    fn reset_restores_one() {
        let (_d, _c, mut l) = setup();
        for _ in 0..4 {
            l.record(&g("a"), Decision::Keep);
        }
        assert!(l.hidden(&g("a")));
        l.reset();
        assert_eq!(l.multiplier(&g("a")), 1.0);
        assert!(!l.hidden(&g("a")));
    }

    #[test]
    fn saves_atomically_with_mode_0600_and_loads_back() {
        let (d, c, mut l) = setup();
        l.record(&g("a"), Decision::Keep);
        l.note_trashed("h1", &g("b"));
        l.save().unwrap();
        let path = d.path().join(FILE);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert!(!d.path().join(format!("{FILE}.tmp")).exists());
        let again = Learning::load(d.path(), c.clone());
        assert!(close(again.multiplier(&g("a")), 0.8));
        assert_eq!(again.trashed_group("h1"), Some(&g("b")));
        assert_eq!(again.trashed_group("h2"), None);
        // A damaged file is moved aside and learning starts over.
        std::fs::write(&path, "{ nope").unwrap();
        let fresh = Learning::load(d.path(), c);
        assert_eq!(fresh.multiplier(&g("a")), 1.0);
        assert!(fresh.enabled());
        assert!(d.path().join(format!("{FILE}.bad")).exists());
    }

    #[test]
    fn one_action_on_many_files_is_one_decision_per_group() {
        let (_d, _c, mut l) = setup();
        let (a, b) = (g("Documents"), g("Desktop"));
        // 20 trashed screenshots of one group, 3 of another: one each.
        let batch: Vec<GroupKey> = (0..20)
            .map(|_| a.clone())
            .chain((0..3).map(|_| b.clone()))
            .collect();
        l.record_once(&batch, Decision::Trash);
        assert!(close(l.multiplier(&a), 1.1));
        assert!(close(l.multiplier(&b), 1.1));
        // Undo puts them all back: once each, and the group stays shown.
        l.record_once(&batch, Decision::PutBack);
        assert!(close(l.multiplier(&a), 0.77));
        assert!(!l.hidden(&a));
    }

    #[test]
    fn trashed_groups_keep_the_last_thousand() {
        let (_d, _c, mut l) = setup();
        for i in 0..TRASHED_KEPT + 5 {
            l.note_trashed(&format!("h{i}"), &g("a"));
        }
        assert_eq!(l.trashed_group("h0"), None);
        assert_eq!(l.trashed_group("h4"), None);
        assert!(l.trashed_group("h5").is_some());
    }

    #[test]
    fn score_formula() {
        let c = |ratio: f64, never_opened: bool| Candidate {
            key: FileKey {
                dev: 1,
                inode: 1,
                mtime: 0,
                size: 0,
            },
            group: g("a"),
            ratio,
            idle: 0,
            never_opened,
            confidence: Confidence::High,
            reason: String::new(),
            fallback: false,
            arrived: false,
            floor: None,
        };
        let mb = 1_048_576;
        assert!(close(score(&c(2.0, false), mb, false, 1.0), 2.0));
        // Ratio caps at 4; small files count as 1 MB.
        assert!(close(score(&c(9.0, false), 10, false, 1.0), 4.0));
        // Never opened ×1.2, default name ×1.1, 10 MB → ×2, m ×0.5.
        let s = score(&c(2.0, true), 10 * mb, true, 0.5);
        assert!(close(s, 2.0 * 1.2 * 1.1 * 2.0 * 0.5), "{s}");
        // 100 MB → ×3.
        assert!(close(score(&c(1.0, false), 100 * mb, false, 1.0), 3.0));
    }
}
