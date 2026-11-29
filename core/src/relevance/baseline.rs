//! "Your usual window": how long this person keeps going back to each kind
//! of file in each folder, and which files are past it (spec §6.2).
//!
//! - **Window:** the 90th percentile (nearest rank) of "last use − date
//!   added" over the group's files that were used at least once.
//! - **Groups:** a kind group in a folder: the top-level folder under home,
//!   or the file's own folder when that has 20 or more such files. With
//!   fewer than 20 the kind's window over all folders is used, and below 20
//!   there too the window is 180 days and confidence drops one level.
//! - **Past the window:** not used for `max(2 × window, 14 days)` and added
//!   at least that long ago. A file never opened counts only with proof
//!   that use is recorded there: 5 other files in its group used after it
//!   was added.
//! - A kind with fewer than 5 real opens recorded ([`PROOF`]) is never
//!   suggested: it doesn't record use on this Mac (user decision D1,
//!   2026-11-14, replacing "10 % of its files have a used date"; arrival
//!   stamps don't count).
//! - A file never opened, with its proof from its own kind and folder, is
//!   Medium on the 180-day default window too (D1); without that proof it
//!   is never a candidate.
//!
//! **The last-opened fallback** (Spotlight off, user decision 2026-11-14):
//! a file's own last-opened date and creation time, no count, no per-day
//! history ([`Usage::fallback`]). The rules are the same, but such a
//! candidate is at most Medium, and one with a last-opened date on a
//! fallback window is Low (never suggested).
//!
//! **An arrival stamp is not an open** (ruling, Task 12): browsers and
//! `screencapture` write the last-opened date when the file is created. A
//! last-opened date within [`ARRIVAL_STAMP`] (120 s) of the date added
//! records no open: the file is never opened (its proof applies), it adds
//! nothing to windows, recording or anyone's proof, and its reason says it
//! arrived N ago, not opened since.
//!
//! **Impossible dates are missing, and spoil the file** (ruling F2): a date
//! before [`PLAUSIBLE_USE`], in the future, or a use more than a day before
//! the file was added (a file moved into place keeps its old uses). Such a
//! file is never a candidate and adds nothing to any window: read as gaps,
//! its dates would make a used file look never opened.

use super::features::{FileFeatures, FileKey, Usage};
use super::floor::{floor_for, is_installer_name};
use super::kind::{is_renamed, kind_of, KindGroup, Scope};
use crate::explain::Confidence;
use crate::usage::PLAUSIBLE_USE;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

const DAY: i64 = 86_400;
/// Files used at least once a group needs for a window of its own.
pub const MIN_REOPENED: usize = 20;
/// The window when there are too few (spec §6.2).
pub const FALLBACK_DAYS: u32 = 180;
/// The shortest "past the window", in days.
pub const MIN_PAST_DAYS: u32 = 14;
/// Other files used after this one arrived: the proof that use is recorded.
pub const PROOF: usize = 5;
/// Opened this many times or more: the user keeps going back to it.
pub const OFTEN: u32 = 3;
/// Spotlight keeps one used date per day (at the day's start), so a use on
/// the day a file was added can read up to a day earlier than the add.
const SLACK: i64 = DAY;
/// Browsers and `screencapture` stamp a file's last-opened date when it is
/// created: a last-opened date this close to the date added is the
/// arrival, not an open (ruling, Task 12).
pub const ARRIVAL_STAMP: i64 = 120;

/// A kind group in a folder: what a window is learned for.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct GroupKey {
    pub kind: KindGroup,
    /// The display path of the folder.
    pub folder: String,
}

/// A group's window, in days. `fallback` when it is the 180-day default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub days: u32,
    pub fallback: bool,
}

/// `max(2 × window, 14)` days: how long a file must go unused.
pub fn past_days(w: Window) -> u32 {
    w.days.saturating_mul(2).max(MIN_PAST_DAYS)
}

/// A file Grain could suggest, before its content is judged.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub key: FileKey,
    pub group: GroupKey,
    /// Time unused ÷ the past-window threshold (≥ 1).
    pub ratio: f64,
    /// Seconds unused: since the last use, or since it was added when never
    /// opened.
    pub idle: i64,
    pub never_opened: bool,
    pub confidence: Confidence,
    pub reason: String,
    /// The usage came from the last-opened fallback (Spotlight off), not
    /// from Spotlight: at most Medium.
    pub fallback: bool,
    /// Its only last-opened date is the stamp from its arrival: never
    /// opened, and the reason says it arrived rather than "was never
    /// reopened".
    pub arrived: bool,
    /// The fixed-rule floor in days that decided it ([`floor_for`]), or
    /// `None` when a learned window did.
    pub floor: Option<u32>,
}

/// A file's usage with impossible dates taken out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Clean {
    added: Option<i64>,
    /// The newest use, never before `added`.
    last_use: Option<i64>,
    /// Distinct days with a use.
    used_days: u32,
    /// Times opened: the larger of the use count and the used days.
    opens: u32,
    /// Spotlight counts opens but gave no date.
    count_without_dates: bool,
    /// Some date was impossible: trust none of them.
    spoiled: bool,
    /// The last-opened date is the arrival stamp ([`ARRIVAL_STAMP`]): no
    /// open is recorded.
    arrival_stamp: bool,
}

fn clean(u: &Usage, now: i64) -> Clean {
    let plausible = |t: i64| (PLAUSIBLE_USE..=now).contains(&t);
    let mut c = Clean::default();
    match u.date_added {
        Some(t) if plausible(t) => c.added = Some(t),
        Some(_) => c.spoiled = true,
        None => {}
    }
    let mut days = HashSet::new();
    let uses = u.used_dates.iter().map(|&t| (t, true));
    for (t, dated) in uses.chain(u.last_used.map(|t| (t, false))) {
        if !plausible(t) || c.added.is_some_and(|a| t < a - SLACK) {
            c.spoiled = true;
            continue;
        }
        let t = c.added.map_or(t, |a| t.max(a));
        c.last_use = Some(c.last_use.map_or(t, |l| l.max(t)));
        if dated {
            days.insert(t.div_euclid(DAY));
        }
    }
    c.used_days = days.len() as u32;
    // A last-opened date within ARRIVAL_STAMP of the date added is the
    // stamp written when the file arrived. When it is also the newest use,
    // every recorded use is that arrival (a Spotlight used date on the
    // arrival day is the same event): no open is recorded.
    if let (Some(a), Some(l), Some(newest)) = (c.added, u.last_used, c.last_use) {
        if (l - a).abs() <= ARRIVAL_STAMP && newest <= a + ARRIVAL_STAMP {
            c.arrival_stamp = true;
            c.last_use = None;
            c.used_days = 0;
        }
    }
    let count = u.use_count.unwrap_or(0);
    c.opens = count.max(c.used_days);
    c.count_without_dates = count > 0 && c.last_use.is_none();
    if c.spoiled {
        c.last_use = None;
    }
    c
}

/// Times opened, by Spotlight: the larger of its use count and the distinct
/// days with a use, impossible dates left out (0 when they spoil the file).
pub fn times_opened(u: &Usage, now: i64) -> u32 {
    let c = clean(u, now);
    if c.spoiled {
        0
    } else {
        c.opens
    }
}

/// The nearest-rank percentile `p` (0–100) of `v`, or `None` when empty.
pub fn percentile(v: &mut [i64], p: u32) -> Option<i64> {
    if v.is_empty() {
        return None;
    }
    v.sort_unstable();
    let n = v.len();
    let rank = (n * p as usize).div_ceil(100).max(1);
    Some(v[rank - 1])
}

/// A reuse span in seconds as whole days, at least 1.
fn span_days(secs: i64) -> u32 {
    let d = (secs.max(0) + DAY - 1) / DAY;
    u32::try_from(d).unwrap_or(u32::MAX).max(1)
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(p, _)| p)
}

/// The windows and the evidence of recording, learned from the user's files.
#[derive(Debug, Clone, Default)]
pub struct Baselines {
    home: String,
    /// Folders below the top level with a group of their own, per kind.
    own_folders: HashMap<KindGroup, HashSet<String>>,
    /// Groups with 20 or more files used at least once.
    windows: HashMap<GroupKey, u32>,
    /// Kinds with 20 or more such files over all folders.
    kind_windows: HashMap<KindGroup, u32>,
    /// Per kind: files with a real open recorded (arrival stamps and
    /// impossible dates left out).
    recorded: HashMap<KindGroup, usize>,
    /// Per group: every file's last use, sorted (for the never-opened proof).
    uses: HashMap<GroupKey, Vec<i64>>,
}

impl Baselines {
    /// Learn from `files`: those in `scope` and downloaded (not iCloud
    /// placeholders). `scope` gives the home the folders are counted from.
    ///
    /// Ruling: the brief's `build(files, now)` also takes the scope — the
    /// group folder is "the top-level folder under home", which needs home,
    /// and files outside scope must not shape a window.
    pub fn build(files: &[&FileFeatures], scope: &Scope, now: i64) -> Baselines {
        let mut b = Baselines {
            home: scope.home().to_string(),
            ..Baselines::default()
        };
        let files: Vec<(&FileFeatures, KindGroup, Clean)> = files
            .iter()
            .filter(|f| !f.meta.dataless && scope.contains(&f.path))
            .map(|f| (*f, kind_of(f), clean(&f.usage, now)))
            .collect();
        let span = |c: &Clean| match (c.added, c.last_use) {
            (Some(a), Some(l)) => Some(l - a),
            _ => None,
        };
        // Folders with enough history of their own.
        let mut per_parent: HashMap<(KindGroup, &str), usize> = HashMap::new();
        for (f, kind, c) in &files {
            if span(c).is_some() {
                *per_parent.entry((*kind, parent(&f.path))).or_default() += 1;
            }
        }
        for ((kind, p), n) in per_parent {
            if n >= MIN_REOPENED {
                b.own_folders.entry(kind).or_default().insert(p.to_string());
            }
        }
        let mut spans: HashMap<GroupKey, Vec<i64>> = HashMap::new();
        let mut kind_spans: HashMap<KindGroup, Vec<i64>> = HashMap::new();
        for (f, kind, c) in &files {
            if c.last_use.is_some() {
                *b.recorded.entry(*kind).or_default() += 1;
            }
            // A file counts in its top-level folder, and in its own folder
            // when that has a group of its own.
            let mut keys = vec![b.top_key(*kind, &f.path)];
            let own = b.group_of_kind(*kind, &f.path);
            if own != keys[0] {
                keys.push(own);
            }
            for key in keys {
                if let Some(l) = c.last_use {
                    b.uses.entry(key.clone()).or_default().push(l);
                }
                if let Some(s) = span(c) {
                    spans.entry(key).or_default().push(s);
                }
            }
            if let Some(s) = span(c) {
                kind_spans.entry(*kind).or_default().push(s);
            }
        }
        for v in b.uses.values_mut() {
            v.sort_unstable();
        }
        for (key, mut v) in spans {
            if v.len() >= MIN_REOPENED {
                let p = percentile(&mut v, 90).unwrap_or(0);
                b.windows.insert(key, span_days(p));
            }
        }
        for (kind, mut v) in kind_spans {
            if v.len() >= MIN_REOPENED {
                let p = percentile(&mut v, 90).unwrap_or(0);
                b.kind_windows.insert(kind, span_days(p));
            }
        }
        b
    }

    /// The group in the top-level folder under home (home itself for a file
    /// right in it).
    fn top_key(&self, kind: KindGroup, path: &str) -> GroupKey {
        let rel = path
            .strip_prefix(self.home.as_str())
            .and_then(|r| r.strip_prefix('/'))
            .unwrap_or("");
        let folder = match rel.split_once('/') {
            Some((top, _)) => format!("{}/{top}", self.home),
            None => self.home.clone(),
        };
        GroupKey { kind, folder }
    }

    fn group_of_kind(&self, kind: KindGroup, path: &str) -> GroupKey {
        let p = parent(path);
        if self.own_folders.get(&kind).is_some_and(|s| s.contains(p)) {
            GroupKey {
                kind,
                folder: p.to_string(),
            }
        } else {
            self.top_key(kind, path)
        }
    }

    /// The group a file belongs to.
    pub fn group_of(&self, f: &FileFeatures) -> GroupKey {
        self.group_of_kind(kind_of(f), &f.path)
    }

    /// The group's window: its own, else its kind's over all folders, else
    /// the 180-day fallback.
    ///
    /// Ruling: spec §6.2's last level, "all files", is skipped — a window
    /// learned from other kinds would be quoted as this kind's habit ("You
    /// usually stop opening screenshots after …"); the 180-day fallback is
    /// the more careful choice.
    pub fn window(&self, g: &GroupKey) -> Window {
        if let Some(&days) = self.windows.get(g) {
            return Window {
                days,
                fallback: false,
            };
        }
        if let Some(&days) = self.kind_windows.get(&g.kind) {
            return Window {
                days,
                fallback: false,
            };
        }
        Window {
            days: FALLBACK_DAYS,
            fallback: true,
        }
    }

    /// Whether the kind records use on this Mac: [`PROOF`] (5) or more of
    /// its files have a real open recorded (user decision D1, 2026-11-14).
    pub fn recorded(&self, kind: KindGroup) -> bool {
        self.recorded.get(&kind).is_some_and(|&n| n >= PROOF)
    }

    /// Files in group `g` last used after `t`.
    fn used_after(&self, g: &GroupKey, t: i64) -> usize {
        self.uses
            .get(g)
            .map_or(0, |v| v.len() - v.partition_point(|&u| u <= t))
    }
}

/// "1 day", "6 days".
fn days_words(d: u32) -> String {
    if d == 1 {
        "1 day".to_string()
    } else {
        format!("{d} days")
    }
}

/// An age as the app words it: "20 days", "4 months", "2 years" (the units
/// of 3a's "Last used" formatter).
pub fn age_words(secs: i64) -> String {
    let days = secs.max(0) / DAY;
    let count = |n: i64, unit: &str| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    match days {
        ..30 => count(days, "day"),
        30..365 => count(days / 30, "month"),
        _ => count(days / 365, "year"),
    }
}

/// The group's habit in one sentence, quoting its window: "You usually stop
/// opening screenshots after 6 days." The same for every file of the group
/// (the evidence line); [`Candidate::reason`] adds the file's own part.
pub fn habit(kind: KindGroup, w: Window) -> String {
    if w.fallback {
        // Ruling: a fallback window is not the user's habit, so it isn't
        // quoted as one.
        format!(
            "Grain hasn't learned how long you keep opening {} yet, so it waits {}.",
            kind.plural(),
            days_words(w.days)
        )
    } else {
        format!(
            "You usually stop opening {} after {}.",
            kind.plural(),
            days_words(w.days)
        )
    }
}

/// The reason a candidate is shown, quoting the group's window.
fn reason(kind: KindGroup, w: Window, never_opened: bool, arrived: bool, idle: i64) -> String {
    let habit = habit(kind, w);
    if arrived {
        format!(
            "{habit} This one arrived {} ago, not opened since.",
            age_words(idle)
        )
    } else if never_opened {
        format!(
            "{habit} This one is {} old and was never reopened.",
            age_words(idle)
        )
    } else {
        format!("{habit} You last opened it {} ago.", age_words(idle))
    }
}

/// A floor's group line: "Grain suggests AI images it hasn't seen opened in
/// 60 days." It says what Grain saw, never a habit it hasn't learned.
pub fn floor_line(kind: KindGroup, days: u32) -> String {
    format!(
        "Grain suggests {} it hasn't seen opened in {}.",
        kind.plural(),
        days_words(days)
    )
}

/// The reason a floor candidate is shown: what Grain saw, since with
/// Spotlight off a Quick Look, an upload or a drag leaves no trace.
fn floor_reason(kind: KindGroup, never_opened: bool, idle: i64) -> String {
    let age = age_words(idle);
    match (kind == KindGroup::Installers, never_opened) {
        (true, true) => format!("Downloaded {age} ago. Grain hasn't seen it opened."),
        (true, false) => format!("You opened this installer {age} ago."),
        (false, true) => format!("Grain hasn't seen this opened since it arrived {age} ago."),
        (false, false) => format!("Grain hasn't seen this opened in {age}."),
    }
}

/// The files past their window, with confidence Medium or High.
///
/// Never a candidate: a file outside `scope`, an iCloud placeholder, a file
/// the user filed, tagged or renamed, one opened 3 or more times, one in a
/// kind group that doesn't record use, one with no date added or with an
/// impossible date, one Spotlight counts as opened without a date, and one
/// never opened without proof from its own kind and folder.
pub fn candidates(
    files: &[&FileFeatures],
    b: &Baselines,
    scope: &Scope,
    now: i64,
) -> Vec<Candidate> {
    let mut out = Vec::new();
    for f in files {
        if f.meta.dataless
            || !scope.contains(&f.path)
            || scope.is_filed(&f.path)
            || f.meta.tags.iter().any(|t| !t.trim().is_empty())
            || is_renamed(f)
        {
            continue;
        }
        let kind = kind_of(f);
        let c = clean(&f.usage, now);
        let Some(added) = c.added else { continue };
        if c.spoiled || c.opens >= OFTEN || c.count_without_dates {
            continue;
        }
        let group = b.group_of_kind(kind, &f.path);
        let w = b.window(&group);
        // No learned window: a throwaway kind waits a fixed floor instead
        // of twice the 180-day default (design 2026-11-29).
        let throwaway = floor_for(
            kind,
            &f.name,
            f.key.size,
            scope.in_download_dir(&f.path),
            c.last_use.is_none(),
        );
        let mut floor = if w.fallback { throwaway } else { None };
        // An installer's job is done once used, and its reason never claims
        // an open Grain didn't see: no proof that its kind records use.
        let installer = kind == KindGroup::Installers && is_installer_name(&f.name);
        let needs_record = !(floor.is_some() && installer);
        if needs_record && !b.recorded(kind) {
            continue;
        }
        let mut past = match floor {
            Some(days) => i64::from(days) * DAY,
            None => i64::from(past_days(w)) * DAY,
        };
        if now - added < past {
            continue;
        }
        let from_disk = f.usage.fallback;
        let (idle, never_opened, confidence) = match c.last_use {
            Some(l) => {
                let conf = if floor.is_some() {
                    Confidence::Medium
                } else if from_disk {
                    // The last-opened fallback has no count and no per-day
                    // history: at most Medium, and a fallback window drops
                    // it one more level, to Low (never suggested).
                    if w.fallback {
                        continue;
                    }
                    Confidence::Medium
                } else if !w.fallback && c.used_days > 0 {
                    Confidence::High
                } else {
                    Confidence::Medium
                };
                (now - l, false, conf)
            }
            None => {
                // Never opened: only with proof from its own kind and
                // folder (its group). That proof keeps it Medium on the
                // 180-day window too (user decision D1, 2026-11-14).
                if floor.is_none() && b.used_after(&group, added) < PROOF {
                    // With Spotlight off later opens are too rare to prove
                    // it, so a short-lived kind (AI images, screenshots,
                    // installers) is decided by its floor instead: never
                    // sooner than the floor, worded as what Grain saw
                    // (final review C1). Other downloads keep the proof.
                    let short_lived =
                        matches!(kind, KindGroup::AiImages | KindGroup::Screenshots) || installer;
                    match throwaway.filter(|_| short_lived) {
                        Some(days) => {
                            floor = Some(days);
                            past = past.max(i64::from(days) * DAY);
                        }
                        None => continue,
                    }
                }
                (now - added, true, Confidence::Medium)
            }
        };
        if idle < past {
            continue;
        }
        let reason = match floor {
            Some(_) => floor_reason(kind, never_opened, idle),
            None => reason(kind, w, never_opened, c.arrival_stamp, idle),
        };
        out.push(Candidate {
            key: f.key,
            ratio: idle as f64 / past as f64,
            idle,
            never_opened,
            confidence,
            reason,
            group,
            fallback: from_disk,
            arrived: c.arrival_stamp,
            floor,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::relevance::features::{FileKey, Meta};
    use crate::testkit::{VirtualTree, VIRTUAL_HOME};
    use std::cell::Cell;

    const NOW: i64 = 1_800_000_000;

    thread_local! {
        static INODE: Cell<u64> = const { Cell::new(100) };
    }

    fn days(n: i64) -> i64 {
        n * DAY
    }

    /// A screenshot at `~/<rel>`, added `added` days ago, used on each of
    /// `used` (days ago).
    fn shot(rel: &str, added: i64, used: &[i64]) -> FileFeatures {
        let inode = INODE.with(|c| {
            c.set(c.get() + 1);
            c.get()
        });
        let path = format!("{VIRTUAL_HOME}/{rel}");
        FileFeatures {
            key: FileKey {
                dev: 1,
                inode,
                mtime: NOW - days(added),
                size: 1000,
            },
            name: path.rsplit('/').next().unwrap().to_string(),
            path,
            usage: Usage {
                last_used: used.iter().min().map(|d| NOW - days(*d)),
                use_count: Some(used.len() as u32),
                used_dates: used.iter().map(|d| NOW - days(*d)).collect(),
                date_added: Some(NOW - days(added)),
                where_from: None,
                fallback: false,
            },
            meta: Meta {
                content_type: "public.png".into(),
                is_screen_capture: true,
                ..Meta::default()
            },
            content: None,
        }
    }

    /// `n` screenshots in `~/Documents` reopened `span(i)` days after being
    /// added 400 days ago.
    fn history(n: usize, span: impl Fn(usize) -> i64) -> Vec<FileFeatures> {
        (0..n)
            .map(|i| {
                shot(
                    &format!("Documents/Screenshot h{i}.png"),
                    400,
                    &[400 - span(i)],
                )
            })
            .collect()
    }

    fn scope() -> Scope {
        Scope::new(
            VIRTUAL_HOME,
            "~/Documents",
            &["~/Downloads".to_string()],
            &VirtualTree::new(NOW).finish(),
        )
    }

    fn run(files: &[FileFeatures]) -> (Baselines, Vec<Candidate>) {
        let refs: Vec<&FileFeatures> = files.iter().collect();
        let s = scope();
        let b = Baselines::build(&refs, &s, NOW);
        let c = candidates(&refs, &b, &s, NOW);
        (b, c)
    }

    fn find<'a>(c: &'a [Candidate], f: &FileFeatures) -> Option<&'a Candidate> {
        c.iter().find(|c| c.key == f.key)
    }

    /// `f` as a PDF in the same folder: a kind with no fixed-rule floor,
    /// for the tests of the generic fallback rules.
    fn pdf(mut f: FileFeatures) -> FileFeatures {
        f.path = f
            .path
            .replace("Screenshot ", "Doc ")
            .replace(".png", ".pdf");
        f.name = f.path.rsplit('/').next().unwrap().to_string();
        f.meta.is_screen_capture = false;
        f.meta.content_type = "com.adobe.pdf".into();
        f
    }

    fn pdfs() -> GroupKey {
        GroupKey {
            kind: KindGroup::Documents,
            folder: format!("{VIRTUAL_HOME}/Documents"),
        }
    }

    fn docs() -> GroupKey {
        GroupKey {
            kind: KindGroup::Screenshots,
            folder: format!("{VIRTUAL_HOME}/Documents"),
        }
    }

    // ------------------------------------------------ fixed-rule floor
    // (design 2026-11-29-fixed-rule-floor)

    /// A file at `~/<rel>` read by the last-opened fallback (Spotlight
    /// off): added `added` days ago, last opened `last` days ago.
    fn disk(rel: &str, added: i64, last: Option<i64>, size: u64) -> FileFeatures {
        let mut f = shot(rel, added, &[]);
        f.meta.is_screen_capture = false;
        f.key.size = size;
        f.usage = Usage {
            last_used: last.map(|d| NOW - days(d)),
            date_added: Some(NOW - days(added)),
            fallback: true,
            ..Usage::default()
        };
        f
    }

    fn disk_shot(rel: &str, added: i64, last: Option<i64>) -> FileFeatures {
        let mut f = disk(rel, added, last, 1000);
        f.meta.is_screen_capture = true;
        f
    }

    /// Five recently opened files: the kind records use (user decision D1)
    /// without learning a window (that needs 20).
    fn recorded(make: impl Fn(usize) -> FileFeatures) -> Vec<FileFeatures> {
        (0..5).map(make).collect()
    }

    fn ai(i: usize) -> FileFeatures {
        disk(
            &format!("Downloads/ChatGPT Image r{i}.png"),
            20,
            Some(10),
            1000,
        )
    }

    #[test]
    fn floor_suggests_ai_image_at_60_days() {
        let mut files = recorded(ai);
        let old = disk("Downloads/ChatGPT Image old.png", 61, None, 1000);
        let young = disk("Downloads/ChatGPT Image young.png", 59, None, 1000);
        files.push(old.clone());
        files.push(young.clone());
        let (_, c) = run(&files);
        let got = find(&c, &old).expect("the 61-day AI image");
        assert_eq!(got.floor, Some(60));
        assert_eq!(got.confidence, Confidence::Medium);
        assert!(
            got.reason
                .starts_with("Grain hasn't seen this opened since it arrived"),
            "{}",
            got.reason
        );
        assert!(find(&c, &young).is_none());
    }

    #[test]
    fn floor_screenshot_counts_from_last_open() {
        let mut files =
            recorded(|i| disk_shot(&format!("Documents/Screenshot r{i}.png"), 20, Some(10)));
        let recent = disk_shot("Documents/Screenshot recent.png", 400, Some(29));
        let idle = disk_shot("Documents/Screenshot idle.png", 400, Some(31));
        files.push(recent.clone());
        files.push(idle.clone());
        let (_, c) = run(&files);
        assert!(find(&c, &recent).is_none());
        let got = find(&c, &idle).expect("the screenshot idle 31 days");
        assert_eq!(got.floor, Some(30));
        assert_eq!(got.reason, "Grain hasn't seen this opened in 1 month.");
    }

    #[test]
    fn floor_installer_ignores_recorded_gate() {
        let tool = disk("Downloads/Tool.dmg", 31, None, 1000);
        let (_, c) = run(std::slice::from_ref(&tool));
        let got = find(&c, &tool).expect("a lone installer past 30 days");
        assert_eq!(got.floor, Some(30));
        assert_eq!(
            got.reason,
            "Downloaded 1 month ago. Grain hasn't seen it opened."
        );
        let opened = disk("Downloads/Used.pkg", 100, Some(40), 1000);
        let (_, c) = run(std::slice::from_ref(&opened));
        assert_eq!(
            find(&c, &opened).expect("an opened installer").reason,
            "You opened this installer 1 month ago."
        );
    }

    #[test]
    fn floor_large_opened_download() {
        let mut files = recorded(|i| disk(&format!("Downloads/r{i}.zip"), 20, Some(10), 1000));
        let big = disk("Downloads/big.zip", 200, Some(91), 100_000_000);
        let small = disk("Downloads/small.zip", 200, Some(91), 99_999_999);
        files.push(big.clone());
        files.push(small.clone());
        let (_, c) = run(&files);
        assert_eq!(find(&c, &big).expect("the 100 MB download").floor, Some(90));
        assert!(find(&c, &small).is_none());
    }

    #[test]
    fn learned_window_beats_floor() {
        // 20 reopened screenshots learn an 18-day window (past 36 days).
        let mut files = history(20, |i| i as i64 + 1);
        let a = shot("Documents/Screenshot a.png", 400, &[31]);
        let b = shot("Documents/Screenshot b.png", 400, &[40]);
        files.push(a.clone());
        files.push(b.clone());
        let (_, c) = run(&files);
        assert!(find(&c, &a).is_none(), "the floor (30) must not apply");
        let got = find(&c, &b).expect("past the learned window");
        assert_eq!(got.floor, None);
        assert!(
            got.reason
                .contains("You usually stop opening screenshots after"),
            "{}",
            got.reason
        );
    }

    #[test]
    fn floor_kind_without_proof_falls_back_to_its_floor() {
        // A learned 18-day window (past 36 days) from 20 reopened
        // screenshots, all opened long before `never` arrived: no proof, so
        // the floor decides it, with floor wording (final review C1).
        let mut files: Vec<FileFeatures> = history(20, |i| i as i64 + 1);
        let never = disk_shot("Documents/Screenshot n.png", 100, None);
        files.push(never.clone());
        let (b, c) = run(&files);
        assert!(!b.window(&docs()).fallback);
        let hit = find(&c, &never).expect("a never-opened screenshot past 36 days");
        assert_eq!(hit.floor, Some(30));
        assert_eq!(hit.confidence, Confidence::Medium);
        assert!(
            hit.reason.starts_with("Grain hasn't seen this opened"),
            "{}",
            hit.reason
        );
    }

    #[test]
    fn a_short_learned_window_never_beats_the_floor_without_proof() {
        // 20 screenshots reopened within a day: a 1-day window, past 14
        // days. A never-opened one 15 days old has no proof: the 30-day
        // floor holds it back (final review C1).
        let mut files: Vec<FileFeatures> = history(20, |_| 1);
        let young = disk_shot("Documents/Screenshot y.png", 15, None);
        let old = disk_shot("Documents/Screenshot o.png", 31, None);
        files.push(young.clone());
        files.push(old.clone());
        let (b, c) = run(&files);
        assert_eq!(b.window(&docs()).days, 1);
        assert!(find(&c, &young).is_none());
        assert_eq!(find(&c, &old).expect("past the floor").floor, Some(30));
    }

    #[test]
    fn downloads_catch_all_keeps_its_proof_on_a_learned_window() {
        // 20 PDFs in Downloads reopened long ago: a learned window. A
        // never-opened PDF there with no later opens stays out (C1).
        let mut files: Vec<FileFeatures> = (0..20)
            .map(|i| {
                pdf(shot(
                    &format!("Downloads/Screenshot h{i}.png"),
                    400,
                    &[400 - (i + 1)],
                ))
            })
            .collect();
        let never = pdf(disk_shot("Downloads/Screenshot n.png", 200, None));
        files.push(never.clone());
        let (_, c) = run(&files);
        assert!(find(&c, &never).is_none());
    }
    #[test]
    fn often_opened_never_floor() {
        let mut files = recorded(ai);
        let mut f = disk("Downloads/ChatGPT Image often.png", 400, Some(200), 1000);
        f.usage.fallback = false;
        f.usage.use_count = Some(3);
        f.usage.used_dates = vec![NOW - days(200), NOW - days(250), NOW - days(300)];
        files.push(f.clone());
        let (_, c) = run(&files);
        assert!(find(&c, &f).is_none());
    }

    #[test]
    fn percentile_is_nearest_rank() {
        let mut ten: Vec<i64> = (1..=10).collect();
        assert_eq!(percentile(&mut ten, 90), Some(9));
        let mut twenty: Vec<i64> = (1..=20).rev().collect();
        assert_eq!(percentile(&mut twenty, 90), Some(18));
        assert_eq!(percentile(&mut [5], 90), Some(5));
        assert_eq!(percentile(&mut [], 90), None);
    }

    #[test]
    fn window_is_p90_of_reuse_span() {
        // Ruling F1: 20 files with spans 1…20 days → 18 days.
        let files = history(20, |i| i as i64 + 1);
        let (b, _) = run(&files);
        assert_eq!(
            b.window(&docs()),
            Window {
                days: 18,
                fallback: false
            }
        );
    }

    #[test]
    fn past_window_uses_max_of_twice_window_and_14_days() {
        let w = |days| Window {
            days,
            fallback: false,
        };
        assert_eq!(past_days(w(3)), 14);
        assert_eq!(past_days(w(7)), 14);
        assert_eq!(past_days(w(30)), 60);
        // Through candidates: a 30-day window needs 60 days unused.
        let mut files = history(20, |_| 30);
        let recent = shot("Documents/Screenshot r.png", 100, &[59]);
        let old = shot("Documents/Screenshot o.png", 100, &[61]);
        let young = shot("Documents/Screenshot y.png", 59, &[59]);
        files.extend([recent.clone(), old.clone(), young.clone()]);
        let (b, c) = run(&files);
        assert_eq!(b.window(&docs()).days, 30);
        assert!(find(&c, &recent).is_none());
        assert!(find(&c, &young).is_none(), "added less than 60 days ago");
        let hit = find(&c, &old).unwrap();
        assert!(!hit.never_opened);
        assert_eq!(hit.confidence, Confidence::High);
        assert!((hit.ratio - 61.0 / 60.0).abs() < 1e-9);
        // A 3-day window still waits 14 days.
        let mut files = history(20, |_| 3);
        let thirteen = shot("Documents/Screenshot a.png", 100, &[13]);
        let fifteen = shot("Documents/Screenshot b.png", 100, &[15]);
        files.extend([thirteen.clone(), fifteen.clone()]);
        let (_, c) = run(&files);
        assert!(find(&c, &thirteen).is_none());
        assert!(find(&c, &fifteen).is_some());
    }

    #[test]
    fn never_opened_needs_five_later_opens_in_group() {
        // 20 files with history, added 400 days ago, last used 390 days ago.
        // The never-opened file arrived 380 days ago: none of them is later.
        let base: Vec<FileFeatures> = history(20, |_| 10).into_iter().map(pdf).collect();
        let never = pdf(shot("Documents/Screenshot n.png", 380, &[]));
        for later in [4usize, 5] {
            let mut files = base.clone();
            files.push(never.clone());
            // Files opened after the never-opened one arrived (once, 100
            // days ago, after being added 200 days ago).
            for i in 0..later {
                files.push(pdf(shot(
                    &format!("Documents/Screenshot l{i}.png"),
                    105,
                    &[100],
                )));
            }
            let (_, c) = run(&files);
            let hit = find(&c, &never);
            if later < 5 {
                assert!(hit.is_none(), "{later} later opens are no proof");
            } else {
                let hit = hit.unwrap();
                assert!(hit.never_opened);
                assert_eq!(hit.confidence, Confidence::Medium);
                assert_eq!(hit.ratio, 380.0 / 20.0);
            }
        }
        // Proof in another folder doesn't count.
        let mut files = base.clone();
        let elsewhere = pdf(shot("Desktop/Screenshot n.png", 380, &[]));
        files.push(elsewhere.clone());
        for i in 0..5 {
            files.push(pdf(shot(
                &format!("Documents/Screenshot l{i}.png"),
                200,
                &[100],
            )));
        }
        let (_, c) = run(&files);
        assert!(find(&c, &elsewhere).is_none());
    }

    #[test]
    fn fallback_is_180_days_and_lowers_confidence() {
        // 19 reopened screenshots in all: 13 of history, 5 opened after the
        // never-opened file arrived (its proof), and `used`.
        let mut base = history(13, |_| 5).into_iter().map(pdf).collect::<Vec<_>>();
        for i in 0..5 {
            base.push(pdf(shot(
                &format!("Documents/Screenshot l{i}.png"),
                200,
                &[100],
            )));
        }
        let never = pdf(shot("Documents/Screenshot n.png", 380, &[]));
        base.push(never.clone());
        let used = pdf(shot("Documents/Screenshot u.png", 400, &[361]));
        let mut files = base.clone();
        files.push(used.clone());
        let (b, c) = run(&files);
        assert_eq!(
            b.window(&pdfs()),
            Window {
                days: 180,
                fallback: true
            }
        );
        let hit = find(&c, &used).unwrap();
        assert_eq!(
            hit.confidence,
            Confidence::Medium,
            "fallback drops High to Medium"
        );
        assert!(hit.reason.contains("180 days"));
        // Never opened with its proof from the same kind and folder stays
        // Medium on the 180-day window (user decision D1, 2026-11-14).
        let hit = find(&c, &never).unwrap();
        assert!(hit.never_opened);
        assert_eq!(hit.confidence, Confidence::Medium);
        // Without that proof it is not a candidate.
        let mut lone = history(13, |_| 5).into_iter().map(pdf).collect::<Vec<_>>();
        lone.push(never.clone());
        let (b, c) = run(&lone);
        assert!(b.window(&pdfs()).fallback);
        assert!(find(&c, &never).is_none());
        // 360 days unused is the threshold: 359 is too soon.
        let soon = pdf(shot("Documents/Screenshot s.png", 400, &[359]));
        let mut files = base;
        files.push(soon.clone());
        let (b, c) = run(&files);
        assert!(b.window(&pdfs()).fallback);
        assert!(find(&c, &soon).is_none());
    }

    #[test]
    fn unrecorded_kind_groups_are_skipped() {
        // User decision D1 (2026-11-14): a kind records use once 5 real
        // opens of it are recorded, however many files it has.
        // 100 screenshots, 4 opened.
        let mut files: Vec<FileFeatures> = (0..96)
            .map(|i| shot(&format!("Documents/Screenshot z{i}.png"), 400, &[]))
            .collect();
        let used: Vec<FileFeatures> = (0..4)
            .map(|i| shot(&format!("Documents/Screenshot u{i}.png"), 400, &[370]))
            .collect();
        files.extend(used.iter().cloned());
        let (b, c) = run(&files);
        assert!(!b.recorded(KindGroup::Screenshots));
        assert!(c.is_empty());
        // The fifth open: 5 of 100 (5 %, under the old 10 % rule) records.
        files.remove(0);
        files.push(shot("Documents/Screenshot u4.png", 400, &[370]));
        let (b, c) = run(&files);
        assert!(b.recorded(KindGroup::Screenshots));
        assert!(find(&c, &used[0]).is_some());
        // A kind with no files at all records nothing.
        assert!(!b.recorded(KindGroup::Videos));
        // Arrival stamps are not opens: 50 stamped screenshots and 4 real
        // opens don't record.
        let mut files: Vec<FileFeatures> = (0..50)
            .map(|i| stamped(shot(&format!("Documents/Screenshot s{i}.png"), 400, &[]), 3))
            .collect();
        files.extend(used.iter().cloned());
        let (b, _) = run(&files);
        assert!(!b.recorded(KindGroup::Screenshots));
    }

    #[test]
    fn no_usage_signals_is_never_a_candidate() {
        let mut files: Vec<FileFeatures> = history(20, |_| 5).into_iter().map(pdf).collect();
        // No usage at all, however old.
        let mut bare = pdf(shot("Documents/Screenshot bare.png", 3000, &[]));
        bare.usage = Usage::default();
        // A date added only, no proof of recording (history used long ago).
        let added_only = pdf(shot("Documents/Screenshot a.png", 100, &[]));
        // Opened (a count) but Spotlight gave no date: unknown, not unused.
        let mut counted = pdf(shot("Documents/Screenshot c.png", 3000, &[]));
        counted.usage.use_count = Some(1);
        files.extend([bare.clone(), added_only.clone(), counted.clone()]);
        let (_, c) = run(&files);
        for f in [&bare, &added_only, &counted] {
            assert!(find(&c, f).is_none(), "{}", f.name);
        }
        // Even with proof of recording, a missing date added is no
        // candidate, and a count without dates isn't "never opened".
        for i in 0..6 {
            files.push(pdf(shot(
                &format!("Documents/Screenshot l{i}.png"),
                30,
                &[20],
            )));
        }
        let (_, c) = run(&files);
        assert!(find(&c, &bare).is_none());
        assert!(find(&c, &counted).is_none());
        assert!(
            find(&c, &added_only).is_some(),
            "the proof makes it a candidate"
        );
    }

    #[test]
    fn future_or_inverted_dates_count_as_missing() {
        let mut files = history(20, |_| 5);
        // Plenty of proof that use is recorded.
        for i in 0..6 {
            files.push(shot(&format!("Documents/Screenshot l{i}.png"), 30, &[20]));
        }
        let mut future_use = shot("Documents/Screenshot f.png", 400, &[]);
        future_use.usage.last_used = Some(NOW + days(30));
        let mut future_added = shot("Documents/Screenshot g.png", 400, &[300]);
        future_added.usage.date_added = Some(NOW + days(1));
        let mut inverted = shot("Documents/Screenshot i.png", 100, &[]);
        inverted.usage.last_used = Some(NOW - days(300));
        inverted.usage.used_dates = vec![NOW - days(300)];
        let mut placeholder = shot("Documents/Screenshot p.png", 400, &[]);
        placeholder.usage.last_used = Some(315_532_800); // 1980
        let mut old_added = shot("Documents/Screenshot o.png", 400, &[300]);
        old_added.usage.date_added = Some(315_532_800);
        let mut no_added = shot("Documents/Screenshot n.png", 400, &[300]);
        no_added.usage.date_added = None;
        let cases = [
            future_use,
            future_added,
            inverted,
            placeholder,
            old_added,
            no_added,
        ];
        files.extend(cases.iter().cloned());
        let (_, c) = run(&files);
        for f in &cases {
            assert!(find(&c, f).is_none(), "{}", f.name);
        }
        // A use on the day it was added (Spotlight's day-start date, a few
        // hours before the add) is no impossible date.
        let mut same_day = shot("Documents/Screenshot d.png", 400, &[]);
        same_day.usage.used_dates = vec![NOW - days(400) - 3600];
        same_day.usage.last_used = Some(NOW - days(400) - 3600);
        same_day.usage.use_count = Some(1);
        files.push(same_day.clone());
        let (_, c) = run(&files);
        assert!(find(&c, &same_day).is_some());
    }

    #[test]
    fn filed_tagged_and_often_reopened_are_never_candidates() {
        let mut files = history(20, |_| 5);
        let control = shot("Documents/Screenshot ok.png", 400, &[300]);
        let filed = shot("Documents/Trips/Screenshot x.png", 400, &[300]);
        let mut tagged = shot("Documents/Screenshot t.png", 400, &[300]);
        tagged.meta.tags = vec!["Important".into()];
        let often = shot("Documents/Screenshot o.png", 400, &[300, 301, 302]);
        let mut counted = shot("Documents/Screenshot c.png", 400, &[300]);
        counted.usage.use_count = Some(3);
        let renamed = shot("Documents/Passport.png", 400, &[300]);
        let mut placeholder = shot("Documents/Screenshot d.png", 400, &[300]);
        placeholder.meta.dataless = true;
        let cases = [filed, tagged, often, counted, renamed, placeholder];
        files.extend(cases.iter().cloned());
        files.push(control.clone());
        let (_, c) = run(&files);
        assert!(find(&c, &control).is_some());
        for f in &cases {
            assert!(find(&c, f).is_none(), "{}", f.path);
        }
        // A folder that is a project (a marker, no git) is out of scope.
        let mut t = VirtualTree::new(NOW);
        t.file("~/Documents/package.json", 1, 0);
        let s = Scope::new(VIRTUAL_HOME, "~/Documents", &[], &t.finish());
        let refs: Vec<&FileFeatures> = files.iter().collect();
        let b = Baselines::build(&refs, &s, NOW);
        assert!(candidates(&refs, &b, &s, NOW).is_empty());
    }

    #[test]
    fn folders_with_enough_history_get_their_own_group() {
        // 20 reopened in ~/Pictures/Shots with a 2-day window, 20 in
        // ~/Pictures itself with a 40-day window.
        let mut files: Vec<FileFeatures> = (0..20)
            .map(|i| shot(&format!("Pictures/Shots/Screenshot s{i}.png"), 400, &[398]))
            .collect();
        files.extend((0..20).map(|i| shot(&format!("Pictures/Screenshot p{i}.png"), 400, &[360])));
        let (b, _) = run(&files);
        let shots = GroupKey {
            kind: KindGroup::Screenshots,
            folder: format!("{VIRTUAL_HOME}/Pictures/Shots"),
        };
        let pictures = GroupKey {
            kind: KindGroup::Screenshots,
            folder: format!("{VIRTUAL_HOME}/Pictures"),
        };
        assert_eq!(b.window(&shots).days, 2);
        // The top-level group holds all 40: p90 is 40 days.
        assert_eq!(b.window(&pictures).days, 40);
        assert_eq!(b.group_of(&files[0]), shots);
        assert_eq!(b.group_of(&files[39]), pictures);
        // A folder without its own group falls back to its kind's window.
        let other = GroupKey {
            kind: KindGroup::Screenshots,
            folder: format!("{VIRTUAL_HOME}/Desktop"),
        };
        assert_eq!(
            b.window(&other),
            Window {
                days: 40,
                fallback: false
            }
        );
    }

    /// `f` as the last-opened fallback reads it (Spotlight off): the
    /// last-opened date only, no count, no per-day history.
    fn from_disk(mut f: FileFeatures) -> FileFeatures {
        f.usage.used_dates.clear();
        f.usage.use_count = None;
        f.usage.fallback = true;
        f
    }

    #[test]
    fn fallback_evidence_is_at_most_medium() {
        // The same files as a High case, read by the fallback.
        let mut files: Vec<FileFeatures> = history(20, |_| 30).into_iter().map(from_disk).collect();
        let old = from_disk(shot("Documents/Screenshot o.png", 100, &[70]));
        files.push(old.clone());
        let (b, c) = run(&files);
        assert_eq!(
            b.window(&docs()).days,
            30,
            "the window learns from last-opened dates"
        );
        let hit = find(&c, &old).unwrap();
        assert!(hit.fallback);
        assert_eq!(hit.confidence, Confidence::Medium);
        // Even if a fallback record carried a per-day history, it stays
        // Medium: the cap is on the source, not on what it holds.
        let mut odd = shot("Documents/Screenshot p.png", 100, &[70]);
        odd.usage.fallback = true;
        files.push(odd.clone());
        let (_, c) = run(&files);
        assert_eq!(find(&c, &odd).unwrap().confidence, Confidence::Medium);
        // A Spotlight record beside it is still High.
        let spot = shot("Documents/Screenshot q.png", 100, &[70]);
        files.push(spot.clone());
        let (_, c) = run(&files);
        assert_eq!(find(&c, &spot).unwrap().confidence, Confidence::High);
        assert!(!find(&c, &spot).unwrap().fallback);
    }

    #[test]
    fn fallback_on_a_fallback_window_is_never_a_candidate() {
        // 13 files of history: the window is the 180-day fallback. Spotlight
        // evidence would be Medium; fallback evidence drops to Low.
        let mut files: Vec<FileFeatures> = history(13, |_| 5)
            .into_iter()
            .map(pdf)
            .map(from_disk)
            .collect();
        let used = from_disk(pdf(shot("Documents/Screenshot u.png", 400, &[361])));
        files.push(used.clone());
        let (b, c) = run(&files);
        assert!(b.window(&pdfs()).fallback);
        assert!(find(&c, &used).is_none());
        let spot = pdf(shot("Documents/Screenshot s.png", 400, &[361]));
        let mut files: Vec<FileFeatures> = history(13, |_| 5)
            .into_iter()
            .map(pdf)
            .map(from_disk)
            .collect();
        files.push(spot.clone());
        let (_, c) = run(&files);
        assert_eq!(find(&c, &spot).unwrap().confidence, Confidence::Medium);
    }

    #[test]
    fn fallback_never_opened_still_needs_its_proof() {
        let base: Vec<FileFeatures> = history(20, |_| 10)
            .into_iter()
            .map(pdf)
            .map(from_disk)
            .collect();
        let never = from_disk(pdf(shot("Documents/Screenshot n.png", 380, &[])));
        for later in [4usize, 5] {
            let mut files = base.clone();
            files.push(never.clone());
            for i in 0..later {
                files.push(from_disk(pdf(shot(
                    &format!("Documents/Screenshot l{i}.png"),
                    105,
                    &[100],
                ))));
            }
            let (_, c) = run(&files);
            match find(&c, &never) {
                None => assert!(later < 5, "5 later opens are proof"),
                Some(hit) => {
                    assert!(later >= 5, "{later} later opens are no proof");
                    assert!(hit.never_opened);
                    assert_eq!(hit.confidence, Confidence::Medium);
                }
            }
        }
        // Neither date: unknown, never a candidate, however much proof.
        let mut files = base.clone();
        let mut bare = from_disk(pdf(shot("Documents/Screenshot bare.png", 3000, &[])));
        bare.usage.date_added = None;
        files.push(bare.clone());
        for i in 0..6 {
            files.push(from_disk(pdf(shot(
                &format!("Documents/Screenshot l{i}.png"),
                30,
                &[20],
            ))));
        }
        let (_, c) = run(&files);
        assert!(find(&c, &bare).is_none());
        // Impossible dates spoil a fallback file too.
        let mut before = from_disk(pdf(shot("Documents/Screenshot b.png", 100, &[])));
        before.usage.last_used = Some(NOW - days(300));
        let mut placeholder = from_disk(pdf(shot("Documents/Screenshot p.png", 400, &[])));
        placeholder.usage.last_used = Some(315_532_800);
        let mut future = from_disk(pdf(shot("Documents/Screenshot f.png", 400, &[])));
        future.usage.last_used = Some(NOW + days(3));
        files.extend([before.clone(), placeholder.clone(), future.clone()]);
        let (_, c) = run(&files);
        for f in [&before, &placeholder, &future] {
            assert!(find(&c, f).is_none(), "{}", f.name);
        }
    }

    /// `f` with its last-opened date `secs` after it was added (a browser
    /// or `screencapture` stamps it at arrival).
    fn stamped(mut f: FileFeatures, secs: i64) -> FileFeatures {
        let added = f.usage.date_added.unwrap();
        f.usage.last_used = Some(added + secs);
        f.usage.used_dates.clear();
        f.usage.use_count = None;
        f
    }

    #[test]
    fn a_last_opened_stamp_at_arrival_is_not_an_open() {
        for fallback in [true, false] {
            let disk = |f: FileFeatures| {
                let mut f = f;
                f.usage.fallback = fallback;
                f
            };
            let base: Vec<FileFeatures> =
                history(20, |_| 10).into_iter().map(pdf).map(disk).collect();
            // Stamped 30 s after it arrived 380 days ago, never opened since.
            let arrived = disk(stamped(
                pdf(shot("Documents/Screenshot n.png", 380, &[])),
                30,
            ));
            // Without proof it is no candidate: the stamp is no open, so the
            // never-opened rule applies.
            let mut files = base.clone();
            files.push(arrived.clone());
            let (_, c) = run(&files);
            assert!(
                find(&c, &arrived).is_none(),
                "no proof, fallback {fallback}"
            );
            // Stamps on other files are no proof either.
            for i in 0..6 {
                files.push(disk(stamped(
                    pdf(shot(&format!("Documents/Screenshot s{i}.png"), 105, &[])),
                    -60,
                )));
            }
            let (b, c) = run(&files);
            assert!(find(&c, &arrived).is_none(), "stamps prove nothing");
            assert_eq!(b.window(&pdfs()).days, 10, "stamps shape no window");
            // With 5 real opens after it arrived, it is a never-opened file.
            for i in 0..5 {
                files.push(disk(pdf(shot(
                    &format!("Documents/Screenshot l{i}.png"),
                    105,
                    &[100],
                ))));
            }
            let (_, c) = run(&files);
            let hit = find(&c, &arrived).expect("proof makes it a candidate");
            assert!(hit.never_opened);
            assert_eq!(hit.confidence, Confidence::Medium);
            assert_eq!(hit.idle, days(380), "idle counts from arrival");
            assert_eq!(
                hit.reason,
                "You usually stop opening documents after 10 days. This one arrived 1 year ago, not opened since."
            );
            assert!(!hit.reason.contains("You last opened"));
            // 121 s after arrival is an open.
            let opened = disk(stamped(
                pdf(shot("Documents/Screenshot o.png", 380, &[])),
                121,
            ));
            files.push(opened.clone());
            let (_, c) = run(&files);
            let hit = find(&c, &opened).expect("an open at 121 s");
            assert!(!hit.never_opened);
            assert!(hit.reason.contains("You last opened it"));
        }
    }

    #[test]
    fn reason_quotes_the_window() {
        let mut files = history(20, |_| 6);
        let opened = shot("Documents/Screenshot a.png", 400, &[120]);
        let never = shot("Documents/Screenshot n.png", 120, &[]);
        for i in 0..5 {
            files.push(shot(&format!("Documents/Screenshot l{i}.png"), 56, &[50]));
        }
        files.extend([opened.clone(), never.clone()]);
        let (b, c) = run(&files);
        assert_eq!(b.window(&docs()).days, 6);
        assert_eq!(
            find(&c, &opened).unwrap().reason,
            "You usually stop opening screenshots after 6 days. You last opened it 4 months ago."
        );
        assert_eq!(
            find(&c, &never).unwrap().reason,
            "You usually stop opening screenshots after 6 days. This one is 4 months old and was never reopened."
        );
        assert_eq!(age_words(days(1)), "1 day");
        assert_eq!(age_words(days(20)), "20 days");
        assert_eq!(age_words(days(45)), "1 month");
        assert_eq!(age_words(days(800)), "2 years");
        // A fallback window isn't called a habit.
        let fallback = reason(
            KindGroup::AiImages,
            Window {
                days: 180,
                fallback: true,
            },
            false,
            false,
            days(400),
        );
        assert_eq!(
            fallback,
            "Grain hasn't learned how long you keep opening AI images yet, so it waits 180 days. You last opened it 1 year ago."
        );
    }
}
