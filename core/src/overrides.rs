//! Keep / Not now per item, and rules turned off: the user's overrides.
//!
//! Stored at `<support dir>/overrides.json` (spec §3.5), versioned and written
//! atomically (temp file, then `rename`):
//!
//! ```json
//! {"v":1,"keep":[{"path":"…","inode":1,"at":0}],
//!  "not_now":[{"path":"…","inode":1,"until":0}],"rules_off":["xcode.derived_data"],
//!  "not_sensitive":[{"path":"…","inode":1,"mtime":0,"size":0}]}
//! ```
//!
//! "Not sensitive" (spec §6.3, ruling F22) takes one file out of the smart
//! suggestions' protection. It is keyed by path + inode and the mtime and
//! size the file had when it was marked: a file edited since is judged
//! again, and has to be marked again.
//!
//! Duplicate groups (stage 3c, spec §A3) have their own `duplicates`
//! section, keyed by [`GroupKey`] (a hash of the group's sorted member list
//! of path + inode), so a group's Keep or Not now never hides its files from
//! Suggestions or Junk, and a new copy joining (or a member changing) makes
//! a new group that shows again. The remembered keeper uses the same key:
//!
//! ```json
//! "duplicates":{"keep":[{"key":"…","at":0}],"not_now":[{"key":"…","until":0}],
//!  "keepers":[{"key":"…","path":"…","inode":1}],
//!  "strategy":"newest","min_size":10000000}
//! ```
//!
//! `strategy` is the keeper strategy chosen for every group (absent:
//! Recommended) and `min_size` the smallest file checked (absent: the
//! default, 1 MB).
//!
//! A file written before the section existed loads with it empty.
//!
//! An item is keyed by path + inode ([`ItemKey`]), so a folder deleted and
//! recreated at a kept path is a new item and is suggested again. The other
//! side of that choice: a kept folder that is renamed or moved has a new path,
//! so it is a new key and may be suggested again. That is accepted; following
//! an item across moves would need the inode alone, which the filesystem
//! reuses.
//!
//! A file that can't be parsed is moved aside to `overrides.json.bad` and the
//! overrides start empty, with a one-time notice for the app to show.

use crate::dupes::keep::{GroupKey, Strategy};
use crate::error::{io_error, GrainError, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// How long Not now hides an item.
pub const NOT_NOW_SECS: i64 = 30 * 86_400;

const FILE: &str = "overrides.json";
const VERSION: u32 = 1;

/// One item: its path and inode. A new inode at the same path is a new item.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ItemKey {
    pub path: String,
    pub inode: u64,
}

/// The current time in Unix seconds; tests use a fake.
pub trait Clock: Send + Sync {
    fn now(&self) -> i64;
}

/// The system clock.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    }
}

#[derive(Serialize, Deserialize)]
struct KeepEntry {
    path: String,
    inode: u64,
    at: i64,
}

#[derive(Serialize, Deserialize)]
struct NotNowEntry {
    path: String,
    inode: u64,
    until: i64,
}

#[derive(Serialize, Deserialize)]
struct NotSensitiveEntry {
    path: String,
    inode: u64,
    mtime: i64,
    size: u64,
}

#[derive(Serialize, Deserialize)]
struct GroupKeepEntry {
    key: String,
    at: i64,
}

#[derive(Serialize, Deserialize)]
struct GroupNotNowEntry {
    key: String,
    until: i64,
}

#[derive(Serialize, Deserialize)]
struct KeeperEntry {
    key: String,
    path: String,
    inode: u64,
}

/// The `duplicates` section: per-group Keep, Not now and chosen keeper.
#[derive(Serialize, Deserialize, Default)]
struct DuplicatesFormat {
    #[serde(default)]
    keep: Vec<GroupKeepEntry>,
    #[serde(default)]
    not_now: Vec<GroupNotNowEntry>,
    #[serde(default)]
    keepers: Vec<KeeperEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    strategy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    min_size: Option<u64>,
}

/// How [`Strategy`] is written in the `duplicates` section.
fn strategy_name(s: Strategy) -> &'static str {
    match s {
        Strategy::Recommended => "recommended",
        Strategy::Newest => "newest",
        Strategy::Oldest => "oldest",
        Strategy::ShortestPath => "shortest_path",
    }
}

/// [`strategy_name`] read back; anything else is Recommended.
fn strategy_of(name: &str) -> Strategy {
    match name {
        "newest" => Strategy::Newest,
        "oldest" => Strategy::Oldest,
        "shortest_path" => Strategy::ShortestPath,
        _ => Strategy::Recommended,
    }
}

#[derive(Serialize, Deserialize)]
struct FileFormat {
    v: u32,
    #[serde(default)]
    keep: Vec<KeepEntry>,
    #[serde(default)]
    not_now: Vec<NotNowEntry>,
    #[serde(default)]
    rules_off: Vec<String>,
    #[serde(default)]
    not_sensitive: Vec<NotSensitiveEntry>,
    #[serde(default)]
    duplicates: DuplicatesFormat,
}

/// The user's overrides. They win over every rule.
pub struct Overrides {
    dir: PathBuf,
    clock: Arc<dyn Clock>,
    keep: HashMap<ItemKey, i64>,
    not_now: HashMap<ItemKey, i64>,
    rules_off: BTreeSet<String>,
    /// Files marked "Not sensitive": key → (mtime, size) when marked.
    not_sensitive: HashMap<ItemKey, (i64, u64)>,
    /// Duplicate groups kept for good: key → when.
    group_keep: HashMap<GroupKey, i64>,
    /// Duplicate groups put off: key → when they come back.
    group_not_now: HashMap<GroupKey, i64>,
    /// The copy the user picked to keep, per group: key → (path, inode).
    keepers: HashMap<GroupKey, (String, u64)>,
    /// The keeper strategy for every duplicate group.
    strategy: Strategy,
    /// The smallest file the duplicate check looks at, when chosen.
    min_size: Option<u64>,
}

impl Overrides {
    /// No overrides at all: every rule on, nothing kept. For evaluating
    /// rules before the user's overrides are applied; never saved.
    pub fn empty(clock: Arc<dyn Clock>) -> Overrides {
        Overrides {
            dir: PathBuf::new(),
            clock,
            keep: HashMap::new(),
            not_now: HashMap::new(),
            rules_off: BTreeSet::new(),
            not_sensitive: HashMap::new(),
            group_keep: HashMap::new(),
            group_not_now: HashMap::new(),
            keepers: HashMap::new(),
            strategy: Strategy::Recommended,
            min_size: None,
        }
    }

    /// Load `dir/overrides.json`. A missing file gives empty overrides. A file
    /// that can't be read or parsed gives empty overrides and a notice; a bad
    /// file is first moved aside to `overrides.json.bad`. A leftover
    /// `overrides.json.tmp` from an interrupted save is ignored.
    pub fn load(dir: &Path, clock: Arc<dyn Clock>) -> (Overrides, Option<String>) {
        let mut o = Overrides {
            dir: dir.to_path_buf(),
            clock,
            keep: HashMap::new(),
            not_now: HashMap::new(),
            rules_off: BTreeSet::new(),
            not_sensitive: HashMap::new(),
            group_keep: HashMap::new(),
            group_not_now: HashMap::new(),
            keepers: HashMap::new(),
            strategy: Strategy::Recommended,
            min_size: None,
        };
        let path = dir.join(FILE);
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (o, None),
            Err(e) => {
                return (
                    o,
                    Some(format!(
                        "Grain couldn't read its Keep and Not now list ({e}), so it started empty."
                    )),
                )
            }
        };
        let parsed = serde_json::from_slice::<FileFormat>(&bytes)
            .ok()
            .filter(|f| f.v == VERSION);
        let Some(f) = parsed else {
            let bad = dir.join(format!("{FILE}.bad"));
            let moved = std::fs::rename(&path, &bad).is_ok();
            let notice = if moved {
                format!(
                    "Grain's Keep and Not now list was damaged, so it started empty. The old file is at {}.",
                    bad.display()
                )
            } else {
                "Grain's Keep and Not now list was damaged, so it started empty.".to_string()
            };
            return (o, Some(notice));
        };
        for k in f.keep {
            o.keep.insert(
                ItemKey {
                    path: k.path,
                    inode: k.inode,
                },
                k.at,
            );
        }
        for n in f.not_now {
            o.not_now.insert(
                ItemKey {
                    path: n.path,
                    inode: n.inode,
                },
                n.until,
            );
        }
        o.rules_off = f.rules_off.into_iter().collect();
        for n in f.not_sensitive {
            o.not_sensitive.insert(
                ItemKey {
                    path: n.path,
                    inode: n.inode,
                },
                (n.mtime, n.size),
            );
        }
        for k in f.duplicates.keep {
            o.group_keep.insert(GroupKey(k.key), k.at);
        }
        for n in f.duplicates.not_now {
            o.group_not_now.insert(GroupKey(n.key), n.until);
        }
        for k in f.duplicates.keepers {
            o.keepers.insert(GroupKey(k.key), (k.path, k.inode));
        }
        o.strategy = f
            .duplicates
            .strategy
            .as_deref()
            .map_or(Strategy::Recommended, strategy_of);
        o.min_size = f.duplicates.min_size;
        (o, None)
    }

    /// Never suggest this item again (until [`Overrides::clear`]).
    pub fn keep(&mut self, key: &ItemKey) {
        self.not_now.remove(key);
        self.keep.insert(key.clone(), self.clock.now());
    }

    /// Hide this item for 30 days.
    pub fn not_now(&mut self, key: &ItemKey) {
        self.keep.remove(key);
        self.not_now
            .insert(key.clone(), self.clock.now() + NOT_NOW_SECS);
    }

    /// Forget any Keep or Not now for this item.
    pub fn clear(&mut self, key: &ItemKey) {
        self.keep.remove(key);
        self.not_now.remove(key);
    }

    /// Never show this duplicate group again. Per-item entries are left
    /// alone: its files still show in Suggestions and Junk.
    pub fn keep_group(&mut self, key: &GroupKey) {
        self.group_not_now.remove(key);
        self.group_keep.insert(key.clone(), self.clock.now());
    }

    /// Hide this duplicate group for 30 days.
    pub fn not_now_group(&mut self, key: &GroupKey) {
        self.group_keep.remove(key);
        self.group_not_now
            .insert(key.clone(), self.clock.now() + NOT_NOW_SECS);
    }

    /// Keep the copy at `path` with `inode` in this duplicate group, while
    /// the group's members stay the same.
    pub fn set_keeper(&mut self, key: &GroupKey, path: &str, inode: u64) {
        self.keepers.insert(key.clone(), (path.to_string(), inode));
    }

    /// The duplicate group is kept, or put off and its 30 days are not over.
    pub fn group_hidden(&self, key: &GroupKey) -> bool {
        self.group_keep.contains_key(key)
            || self
                .group_not_now
                .get(key)
                .is_some_and(|&until| self.clock.now() < until)
    }

    /// The copy the user picked to keep in this group: (path, inode).
    pub fn keeper_for(&self, key: &GroupKey) -> Option<(String, u64)> {
        self.keepers.get(key).cloned()
    }

    /// The keeper strategy chosen for every duplicate group.
    pub fn dupe_strategy(&self) -> Strategy {
        self.strategy
    }

    /// Choose the keeper strategy for every duplicate group.
    pub fn set_dupe_strategy(&mut self, s: Strategy) {
        self.strategy = s;
    }

    /// The smallest file the duplicate check looks at, when the user chose
    /// one.
    pub fn dupes_min_size(&self) -> Option<u64> {
        self.min_size
    }

    /// Remember the smallest file the duplicate check looks at.
    pub fn set_dupes_min_size(&mut self, bytes: u64) {
        self.min_size = Some(bytes);
    }

    /// Forget every remembered keeper (a strategy chosen for all groups).
    pub fn clear_keepers(&mut self) {
        self.keepers.clear();
    }

    /// Keep only the remembered keepers whose group `live` says still
    /// exists; true when any was dropped.
    pub fn retain_keepers(&mut self, live: impl Fn(&GroupKey) -> bool) -> bool {
        let before = self.keepers.len();
        self.keepers.retain(|k, _| live(k));
        self.keepers.len() != before
    }

    /// Turn a rule on or off.
    pub fn set_rule(&mut self, id: &str, on: bool) {
        if on {
            self.rules_off.remove(id);
        } else {
            self.rules_off.insert(id.to_string());
        }
    }

    /// The item is kept, or snoozed and its 30 days are not over.
    pub fn is_hidden(&self, key: &ItemKey) -> bool {
        self.keep.contains_key(key)
            || self
                .not_now
                .get(key)
                .is_some_and(|&until| self.clock.now() < until)
    }

    /// Mark a protected file "Not sensitive" as it is now (`mtime`, `size`).
    pub fn mark_not_sensitive(&mut self, key: &ItemKey, mtime: i64, size: u64) {
        self.not_sensitive.insert(key.clone(), (mtime, size));
    }

    /// Protect the file again.
    pub fn unmark_not_sensitive(&mut self, key: &ItemKey) {
        self.not_sensitive.remove(key);
    }

    /// The file was marked "Not sensitive" and hasn't changed since.
    pub fn is_not_sensitive(&self, key: &ItemKey, mtime: i64, size: u64) -> bool {
        self.not_sensitive.get(key) == Some(&(mtime, size))
    }

    /// Only the "Not sensitive" marks of `self`, over [`Overrides::empty`]:
    /// every rule on, nothing kept. For judging files once for every
    /// override state (the FFI's cached smart layer); never saved.
    pub fn only_not_sensitive(&self) -> Overrides {
        let mut o = Overrides::empty(Arc::clone(&self.clock));
        o.not_sensitive = self.not_sensitive.clone();
        o
    }

    /// How many files are marked "Not sensitive" (a cache key for callers).
    pub fn not_sensitive_len(&self) -> usize {
        self.not_sensitive.len()
    }

    /// The rule is on (rules are on unless turned off).
    pub fn rule_on(&self, id: &str) -> bool {
        !self.rules_off.contains(id)
    }

    /// Nothing is kept or put off now (rules may still be off).
    pub fn hides_nothing(&self) -> bool {
        let now = self.clock.now();
        self.keep.is_empty() && self.not_now.values().all(|&until| until <= now)
    }

    /// Every item put off ("Not now") whose 30 days are not over, with the
    /// time it comes back, sorted by path.
    pub fn not_now_items(&self) -> Vec<(ItemKey, i64)> {
        let now = self.clock.now();
        let mut v: Vec<_> = self
            .not_now
            .iter()
            .filter(|(_, &until)| now < until)
            .map(|(k, &until)| (k.clone(), until))
            .collect();
        v.sort();
        v
    }

    /// Every file marked "Not sensitive", with the mtime and size of the
    /// version marked, sorted by path (Settings › Cleanup's "Protect
    /// again": final review I5).
    pub fn not_sensitive_items(&self) -> Vec<(ItemKey, i64, u64)> {
        let mut v: Vec<_> = self
            .not_sensitive
            .iter()
            .map(|(k, &(mtime, size))| (k.clone(), mtime, size))
            .collect();
        v.sort();
        v
    }

    /// Every kept item with the time it was kept, sorted by path.
    pub fn kept(&self) -> Vec<(ItemKey, i64)> {
        let mut v: Vec<_> = self.keep.iter().map(|(k, &at)| (k.clone(), at)).collect();
        v.sort();
        v
    }

    /// Write `overrides.json` atomically: `overrides.json.tmp`, then rename.
    /// Not now entries whose time is over are dropped.
    pub fn save(&self) -> Result<()> {
        let now = self.clock.now();
        let mut keep: Vec<KeepEntry> = self
            .keep
            .iter()
            .map(|(k, &at)| KeepEntry {
                path: k.path.clone(),
                inode: k.inode,
                at,
            })
            .collect();
        keep.sort_by(|a, b| (&a.path, a.inode).cmp(&(&b.path, b.inode)));
        let mut not_now: Vec<NotNowEntry> = self
            .not_now
            .iter()
            .filter(|(_, &until)| now < until)
            .map(|(k, &until)| NotNowEntry {
                path: k.path.clone(),
                inode: k.inode,
                until,
            })
            .collect();
        not_now.sort_by(|a, b| (&a.path, a.inode).cmp(&(&b.path, b.inode)));
        let mut not_sensitive: Vec<NotSensitiveEntry> = self
            .not_sensitive
            .iter()
            .map(|(k, &(mtime, size))| NotSensitiveEntry {
                path: k.path.clone(),
                inode: k.inode,
                mtime,
                size,
            })
            .collect();
        not_sensitive.sort_by(|a, b| (&a.path, a.inode).cmp(&(&b.path, b.inode)));
        let mut dkeep: Vec<GroupKeepEntry> = self
            .group_keep
            .iter()
            .map(|(k, &at)| GroupKeepEntry {
                key: k.0.clone(),
                at,
            })
            .collect();
        dkeep.sort_by(|a, b| a.key.cmp(&b.key));
        let mut dnot_now: Vec<GroupNotNowEntry> = self
            .group_not_now
            .iter()
            .filter(|(_, &until)| now < until)
            .map(|(k, &until)| GroupNotNowEntry {
                key: k.0.clone(),
                until,
            })
            .collect();
        dnot_now.sort_by(|a, b| a.key.cmp(&b.key));
        let mut keepers: Vec<KeeperEntry> = self
            .keepers
            .iter()
            .map(|(k, (path, inode))| KeeperEntry {
                key: k.0.clone(),
                path: path.clone(),
                inode: *inode,
            })
            .collect();
        keepers.sort_by(|a, b| a.key.cmp(&b.key));
        let f = FileFormat {
            v: VERSION,
            keep,
            not_now,
            rules_off: self.rules_off.iter().cloned().collect(),
            not_sensitive,
            duplicates: DuplicatesFormat {
                keep: dkeep,
                not_now: dnot_now,
                keepers,
                strategy: (self.strategy != Strategy::Recommended)
                    .then(|| strategy_name(self.strategy).to_string()),
                min_size: self.min_size,
            },
        };
        let path = self.dir.join(FILE);
        let tmp = self.dir.join(format!("{FILE}.tmp"));
        let bytes = serde_json::to_vec(&f).map_err(|e| GrainError::Io {
            path: path.clone(),
            source: std::io::Error::other(e),
        })?;
        std::fs::create_dir_all(&self.dir).map_err(|e| io_error(&self.dir, e))?;
        // It names the files marked "Not sensitive": only this user reads
        // it (final review M11).
        {
            use std::io::Write;
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)
                .map_err(|e| io_error(&tmp, e))?;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))
                .and_then(|()| file.write_all(&bytes))
                .map_err(|e| io_error(&tmp, e))?;
        }
        std::fs::rename(&tmp, &path).map_err(|e| io_error(&path, e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicI64, Ordering};

    /// A settable clock. `AtomicI64` rather than `Cell`: [`Clock`] is `Sync`.
    struct FakeClock(AtomicI64);

    impl FakeClock {
        fn set(&self, t: i64) {
            self.0.store(t, Ordering::SeqCst);
        }
    }

    impl Clock for FakeClock {
        fn now(&self) -> i64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    fn setup(t: i64) -> (tempfile::TempDir, Arc<FakeClock>, Overrides) {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(FakeClock(AtomicI64::new(t)));
        let (o, notice) = Overrides::load(dir.path(), clock.clone());
        assert!(notice.is_none());
        (dir, clock, o)
    }

    fn key(p: &str, inode: u64) -> ItemKey {
        ItemKey {
            path: p.into(),
            inode,
        }
    }

    #[test]
    fn keep_hides_until_cleared() {
        let (_d, _c, mut o) = setup(1000);
        let k = key("/Users/me/proj/node_modules", 7);
        assert!(!o.is_hidden(&k));
        o.keep(&k);
        assert!(o.is_hidden(&k));
        assert_eq!(o.kept(), vec![(k.clone(), 1000)]);
        o.clear(&k);
        assert!(!o.is_hidden(&k));
        assert!(o.kept().is_empty());
    }

    #[test]
    fn not_now_returns_after_30_days() {
        let t = 1_700_000_000;
        let (_d, c, mut o) = setup(t);
        let k = key("/a", 1);
        o.not_now(&k);
        assert!(o.is_hidden(&k));
        assert!(!o.hides_nothing());
        assert_eq!(o.not_now_items(), vec![(k.clone(), t + 30 * 86_400)]);
        c.set(t + 30 * 86_400 - 1);
        assert!(o.is_hidden(&k));
        c.set(t + 30 * 86_400);
        assert!(!o.is_hidden(&k));
        assert!(o.not_now_items().is_empty());
        assert!(o.hides_nothing());
        // Not now is not Keep.
        assert!(o.kept().is_empty());
        // Show again: clear brings it back before the 30 days are over.
        c.set(t);
        o.not_now(&k);
        o.clear(&k);
        assert!(!o.is_hidden(&k));
        assert!(o.not_now_items().is_empty());
    }

    #[test]
    fn a_new_inode_at_the_same_path_is_not_kept() {
        let (_d, _c, mut o) = setup(0);
        o.keep(&key("/p", 1));
        assert!(o.is_hidden(&key("/p", 1)));
        assert!(!o.is_hidden(&key("/p", 2)));
    }

    #[test]
    fn rules_off_round_trip_through_save_and_load() {
        let (d, c, mut o) = setup(500);
        assert!(o.rule_on("xcode.derived_data"));
        o.set_rule("xcode.derived_data", false);
        o.keep(&key("/k", 3));
        o.not_now(&key("/n", 4));
        o.save().unwrap();

        let (o2, notice) = Overrides::load(d.path(), c.clone());
        assert!(notice.is_none());
        assert!(!o2.rule_on("xcode.derived_data"));
        assert!(o2.rule_on("caches.app"));
        assert!(o2.is_hidden(&key("/k", 3)));
        assert!(o2.is_hidden(&key("/n", 4)));
        assert_eq!(o2.kept(), vec![(key("/k", 3), 500)]);

        // Turning it back on round-trips too.
        let mut o2 = o2;
        o2.set_rule("xcode.derived_data", true);
        o2.save().unwrap();
        let (o3, _) = Overrides::load(d.path(), c);
        assert!(o3.rule_on("xcode.derived_data"));
    }

    #[test]
    fn only_not_sensitive_keeps_the_marks_and_nothing_else() {
        let (_d, _c, mut o) = setup(0);
        let k = key("/Users/me/Downloads/notes.pdf", 9);
        o.mark_not_sensitive(&k, 100, 2000);
        o.keep(&key("/k", 3));
        o.set_rule("smart.screenshots", false);
        let n = o.only_not_sensitive();
        assert!(n.is_not_sensitive(&k, 100, 2000));
        assert!(!n.is_hidden(&key("/k", 3)));
        assert!(n.rule_on("smart.screenshots"));
    }

    #[test]
    fn not_sensitive_is_per_version_and_round_trips() {
        let (d, c, mut o) = setup(0);
        let k = key("/Users/me/Downloads/notes.pdf", 9);
        assert!(!o.is_not_sensitive(&k, 100, 2000));
        o.mark_not_sensitive(&k, 100, 2000);
        assert!(o.is_not_sensitive(&k, 100, 2000));
        // Edited since: protected again.
        assert!(!o.is_not_sensitive(&k, 101, 2000));
        assert!(!o.is_not_sensitive(&k, 100, 2001));
        // Another inode at the path is another file.
        assert!(!o.is_not_sensitive(&key("/Users/me/Downloads/notes.pdf", 10), 100, 2000));
        o.save().unwrap();
        // It names files: only this user reads it (M11).
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(d.path().join("overrides.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        let (mut o2, notice) = Overrides::load(d.path(), c);
        assert!(notice.is_none());
        assert!(o2.is_not_sensitive(&k, 100, 2000));
        assert_eq!(o2.not_sensitive_len(), 1);
        assert_eq!(o2.not_sensitive_items(), [(k.clone(), 100, 2000)]);
        o2.unmark_not_sensitive(&k);
        assert!(!o2.is_not_sensitive(&k, 100, 2000));
        assert!(o2.not_sensitive_items().is_empty());
        // An older file without the list still loads.
        std::fs::write(d.path().join("overrides.json"), r#"{"v":1,"keep":[]}"#).unwrap();
        let (o3, notice) = Overrides::load(d.path(), Arc::new(SystemClock));
        assert!(notice.is_none());
        assert_eq!(o3.not_sensitive_len(), 0);
    }

    #[test]
    fn group_overrides_round_trip_and_leave_items_alone() {
        let t = 1_700_000_000;
        let (d, c, mut o) = setup(t);
        let kept = GroupKey("aa".into());
        let later = GroupKey("bb".into());
        let picked = GroupKey("cc".into());
        o.keep_group(&kept);
        o.not_now_group(&later);
        o.set_keeper(&picked, "/Users/me/Documents/a.bin", 7);
        assert!(o.group_hidden(&kept));
        assert!(o.group_hidden(&later));
        assert!(!o.group_hidden(&picked));
        // Per-item overrides are untouched.
        assert!(o.kept().is_empty());
        assert!(o.not_now_items().is_empty());
        assert!(o.hides_nothing());
        o.save().unwrap();
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(d.path().join("overrides.json")).unwrap())
                .unwrap();
        assert_eq!(written["duplicates"]["keep"][0]["key"], "aa");
        assert_eq!(written["keep"].as_array().unwrap().len(), 0);

        let (o2, notice) = Overrides::load(d.path(), c.clone());
        assert!(notice.is_none());
        assert!(o2.group_hidden(&kept));
        assert!(o2.group_hidden(&later));
        assert_eq!(
            o2.keeper_for(&picked),
            Some(("/Users/me/Documents/a.bin".to_string(), 7))
        );
        assert_eq!(o2.keeper_for(&kept), None);
        c.set(t + NOT_NOW_SECS);
        assert!(!o2.group_hidden(&later));
        assert!(o2.group_hidden(&kept));

        // Keep and Not now replace each other.
        let mut o2 = o2;
        o2.not_now_group(&kept);
        c.set(t + 2 * NOT_NOW_SECS);
        assert!(!o2.group_hidden(&kept));

        // An older file without the section loads with it empty.
        std::fs::write(
            d.path().join("overrides.json"),
            r#"{"v":1,"keep":[{"path":"/k","inode":1,"at":0}]}"#,
        )
        .unwrap();
        let (o3, notice) = Overrides::load(d.path(), c);
        assert!(notice.is_none());
        assert!(!o3.group_hidden(&kept));
        assert_eq!(o3.keeper_for(&picked), None);
        assert!(o3.is_hidden(&key("/k", 1)));
    }

    #[test]
    fn duplicate_settings_round_trip_and_keepers_prune() {
        let t = 1_700_000_000;
        let (d, c, mut o) = setup(t);
        assert_eq!(o.dupe_strategy(), Strategy::Recommended);
        assert_eq!(o.dupes_min_size(), None);
        o.set_dupe_strategy(Strategy::ShortestPath);
        o.set_dupes_min_size(10_000_000);
        o.set_keeper(&GroupKey("aa".into()), "/a", 1);
        o.set_keeper(&GroupKey("bb".into()), "/b", 2);
        o.save().unwrap();
        let (mut o2, notice) = Overrides::load(d.path(), c.clone());
        assert!(notice.is_none());
        assert_eq!(o2.dupe_strategy(), Strategy::ShortestPath);
        assert_eq!(o2.dupes_min_size(), Some(10_000_000));
        // Only the groups that still exist keep their keeper.
        assert!(o2.retain_keepers(|k| k.0 == "aa"));
        assert!(!o2.retain_keepers(|k| k.0 == "aa"), "nothing more to prune");
        assert_eq!(
            o2.keeper_for(&GroupKey("aa".into())),
            Some(("/a".into(), 1))
        );
        assert_eq!(o2.keeper_for(&GroupKey("bb".into())), None);
        o2.clear_keepers();
        assert_eq!(o2.keeper_for(&GroupKey("aa".into())), None);
        // An older section without the settings loads with the defaults.
        std::fs::write(
            d.path().join("overrides.json"),
            r#"{"v":1,"duplicates":{"keep":[]}}"#,
        )
        .unwrap();
        let (o3, _) = Overrides::load(d.path(), c);
        assert_eq!(o3.dupe_strategy(), Strategy::Recommended);
        assert_eq!(o3.dupes_min_size(), None);
    }

    #[test]
    fn a_bad_file_is_moved_aside_and_started_empty() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("overrides.json"), "{ nope").unwrap();
        let clock = Arc::new(FakeClock(AtomicI64::new(0)));
        let (o, notice) = Overrides::load(dir.path(), clock.clone());
        assert!(notice.is_some());
        assert!(o.kept().is_empty());
        assert!(o.rule_on("anything"));
        assert!(dir.path().join("overrides.json.bad").exists());
        assert!(!dir.path().join("overrides.json").exists());
        // The notice is one-time: the next load finds no file.
        let (_, again) = Overrides::load(dir.path(), clock);
        assert!(again.is_none());
    }

    #[test]
    fn an_unknown_version_is_treated_as_bad() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("overrides.json"), r#"{"v":99}"#).unwrap();
        let (_, notice) = Overrides::load(dir.path(), Arc::new(SystemClock));
        assert!(notice.is_some());
        assert!(dir.path().join("overrides.json.bad").exists());
    }

    #[test]
    fn save_is_atomic() {
        let (d, c, mut o) = setup(0);
        o.keep(&key("/k", 1));
        o.save().unwrap();
        // The temp file was renamed into place, not left behind.
        assert!(d.path().join("overrides.json").exists());
        assert!(!d.path().join("overrides.json.tmp").exists());
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(d.path().join("overrides.json")).unwrap())
                .unwrap();
        assert_eq!(written["v"], 1);
        assert_eq!(written["keep"][0]["path"], "/k");

        // A leftover temp file from an interrupted save is ignored.
        std::fs::write(d.path().join("overrides.json.tmp"), "{ half").unwrap();
        let (o2, notice) = Overrides::load(d.path(), c);
        assert!(notice.is_none());
        assert!(o2.is_hidden(&key("/k", 1)));
    }

    #[test]
    fn save_creates_the_directory() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("Grain");
        let (mut o, _) = Overrides::load(&sub, Arc::new(SystemClock));
        o.set_rule("x", false);
        o.save().unwrap();
        assert!(sub.join("overrides.json").exists());
    }
}
