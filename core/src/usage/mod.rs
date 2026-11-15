//! Usage signals for apps and projects (spec §3.4).
//!
//! - **Apps:** Spotlight's `kMDItemLastUsedDate` and `kMDItemUseCount` for
//!   each app bundle ([`spotlight::MdItemSource`]). When Spotlight has no
//!   date (indexing off, the volume not indexed, an app that was never
//!   opened through Launch Services) the app's date is `None`, which callers
//!   show as "unknown" and never read as "unused".
//! - **Projects:** the newest git activity ([`git::last_active`]).
//!
//! Both sources sit behind traits so tests inject a fake Spotlight and
//! fixture repos. [`Usage`] holds the answers in memory, keyed by path and
//! the modification time they were read at, and is rebuilt on rescan;
//! [`Usage::refresh`] re-reads only what changed.

pub mod git;
pub mod spotlight;

use crate::classify::Category;
use crate::index::Index;
use std::collections::HashMap;
use std::path::Path;
use std::time::UNIX_EPOCH;

/// The display paths of the project roots in `index` that have a `.git`
/// (classify's project roots: category Projects, no part), for
/// [`Usage::gather`].
pub fn project_roots(index: &Index) -> Vec<String> {
    index
        .ids()
        .filter(|&id| {
            let n = index.node(id);
            n.is_dir()
                && n.part == 0
                && index.builtin_category(id) == Category::Projects as u8
                && index.is_live(id)
                && index.children(id).any(|c| index.name(c) == b".git")
        })
        .map(|id| index.display_path(id))
        .collect()
}

/// The earliest last-used date taken as a real use: 2001-01-01, the start of
/// Mac OS X's clock. Earlier dates are placeholders some apps ship with (every
/// file stamped 1980 or 1970 for reproducible builds), which Spotlight copies
/// into `kMDItemLastUsedDate`; read as a use they'd make a daily app look
/// unused for decades. Such an app is "unknown" instead (spec §2).
pub const PLAUSIBLE_USE: i64 = 978_307_200;

/// What callers ask about usage. Every answer is `None` when unknown.
pub trait UsageLookup {
    /// When the app at `app_path` was last opened, Unix seconds.
    fn app_last_used(&self, app_path: &str) -> Option<i64>;
    /// How many times Spotlight counted the app being opened.
    fn app_use_count(&self, app_path: &str) -> Option<u32>;
    /// When the project at `project_root` last had git activity, Unix seconds.
    fn project_last_active(&self, project_root: &str) -> Option<i64>;
}

/// Where app usage comes from: Spotlight in the app, a fake in tests.
pub trait SpotlightSource {
    /// `(last used, Unix seconds; use count)` for the item at `path`, `None`
    /// when Spotlight has no last-used date for it. A count Spotlight doesn't
    /// have is 0.
    fn last_used(&self, path: &str) -> Option<(i64, u32)>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AppEntry {
    /// The bundle's mtime when read; the cache key with the path.
    mtime: Option<i64>,
    used: Option<(i64, u32)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProjectEntry {
    /// [`git::stamp`] when read; the cache key with the path.
    stamp: Option<i64>,
    last_active: Option<i64>,
}

/// Usage answers for a set of apps and projects.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Usage {
    apps: HashMap<String, AppEntry>,
    projects: HashMap<String, ProjectEntry>,
}

impl Usage {
    /// Read usage for every app bundle path in `apps` (from `spotlight`) and
    /// every project root in `projects` (from git).
    pub fn gather(apps: &[String], projects: &[String], spotlight: &dyn SpotlightSource) -> Usage {
        let mut usage = Usage::default();
        usage.refresh(apps, projects, spotlight);
        usage
    }

    /// Bring the answers up to date for `apps` and `projects`: a path whose
    /// modification time is the same as when it was read keeps its answer,
    /// any other is read again, and paths not listed are dropped. A project's
    /// key is the newest mtime of the git files its date comes from, so it is
    /// never stale. An app's key is its bundle's mtime, which opening the app
    /// doesn't change: a full [`Usage::gather`] (on rescan) reads Spotlight
    /// again for every app.
    pub fn refresh(
        &mut self,
        apps: &[String],
        projects: &[String],
        spotlight: &dyn SpotlightSource,
    ) {
        let mut fresh_apps = HashMap::with_capacity(apps.len());
        for path in apps {
            let mtime = mtime(Path::new(path));
            let entry = match self.apps.remove(path) {
                Some(e) if e.mtime == mtime && mtime.is_some() => e,
                _ => AppEntry {
                    mtime,
                    used: spotlight
                        .last_used(path)
                        .filter(|&(t, _)| t >= PLAUSIBLE_USE),
                },
            };
            fresh_apps.insert(path.clone(), entry);
        }
        let mut fresh_projects = HashMap::with_capacity(projects.len());
        for root in projects {
            let stamp = git::stamp(Path::new(root));
            let entry = match self.projects.remove(root) {
                Some(e) if e.stamp == stamp && stamp.is_some() => e,
                _ => ProjectEntry {
                    stamp,
                    last_active: git::last_active(Path::new(root)),
                },
            };
            fresh_projects.insert(root.clone(), entry);
        }
        self.apps = fresh_apps;
        self.projects = fresh_projects;
    }
}

impl UsageLookup for Usage {
    fn app_last_used(&self, app_path: &str) -> Option<i64> {
        self.apps.get(app_path)?.used.map(|(t, _)| t)
    }

    fn app_use_count(&self, app_path: &str) -> Option<u32> {
        self.apps.get(app_path)?.used.map(|(_, n)| n)
    }

    fn project_last_active(&self, project_root: &str) -> Option<i64> {
        self.projects.get(project_root)?.last_active
    }
}

fn mtime(path: &Path) -> Option<i64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    i64::try_from(modified.duration_since(UNIX_EPOCH).ok()?.as_secs()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::collections::HashMap;

    /// A Spotlight with fixed answers that counts its lookups.
    struct FakeSpotlight {
        answers: HashMap<String, (i64, u32)>,
        calls: Cell<usize>,
    }

    impl SpotlightSource for FakeSpotlight {
        fn last_used(&self, path: &str) -> Option<(i64, u32)> {
            self.calls.set(self.calls.get() + 1);
            self.answers.get(path).copied()
        }
    }

    #[test]
    fn gather_uses_the_injected_spotlight_source() {
        let tmp = tempfile::tempdir().unwrap();
        let used = tmp.path().join("Used.app");
        let never = tmp.path().join("Never.app");
        std::fs::create_dir(&used).unwrap();
        std::fs::create_dir(&never).unwrap();
        let used = used.display().to_string();
        let never = never.display().to_string();
        let project = tmp.path().join("proj");
        std::fs::create_dir_all(project.join(".git/logs")).unwrap();
        std::fs::write(
            project.join(".git/logs/HEAD"),
            "0 1 A <a@b> 1700000000 +0000\tcommit: x\n",
        )
        .unwrap();
        let project = project.display().to_string();
        let fake = FakeSpotlight {
            answers: HashMap::from([(used.clone(), (1_690_000_000, 7))]),
            calls: Cell::new(0),
        };

        let mut usage = Usage::gather(
            &[used.clone(), never.clone()],
            &[project.clone(), "/nowhere/at/all".into()],
            &fake,
        );

        assert_eq!(usage.app_last_used(&used), Some(1_690_000_000));
        assert_eq!(usage.app_use_count(&used), Some(7));
        // Spotlight has nothing: unknown, never "unused".
        assert_eq!(usage.app_last_used(&never), None);
        assert_eq!(usage.app_use_count(&never), None);
        // Not gathered: unknown.
        assert_eq!(usage.app_last_used("/Applications/Other.app"), None);
        assert!(usage.project_last_active(&project).unwrap() >= 1_700_000_000);
        assert_eq!(usage.project_last_active("/nowhere/at/all"), None);
        assert_eq!(fake.calls.get(), 2);

        // Unchanged bundles are not looked up again; a dropped one is gone.
        usage.refresh(std::slice::from_ref(&used), &[project], &fake);
        assert_eq!(fake.calls.get(), 2);
        assert_eq!(usage.app_last_used(&used), Some(1_690_000_000));
        assert_eq!(usage.app_use_count(&never), None);
    }

    /// Apps built with every file stamped 1980 (or 1970) carry that stamp as
    /// Spotlight's "last used": a placeholder, not a use. Claude.app did this
    /// on the developer's Mac and was offered as "not opened in 570 months".
    #[test]
    fn a_placeholder_last_used_date_is_unknown_not_unused() {
        let tmp = tempfile::tempdir().unwrap();
        let stamped = tmp.path().join("Stamped.app");
        let epoch = tmp.path().join("Epoch.app");
        let real = tmp.path().join("Real.app");
        for p in [&stamped, &epoch, &real] {
            std::fs::create_dir(p).unwrap();
        }
        let [stamped, epoch, real] = [stamped, epoch, real].map(|p| p.display().to_string());
        let fake = FakeSpotlight {
            answers: HashMap::from([
                // 1979-12-31 18:30 UTC, what mdls showed for Claude.app.
                (stamped.clone(), (315_513_000, 0)),
                (epoch.clone(), (0, 3)),
                // 2001-01-02: the earliest date taken as a real use is 2001.
                (real.clone(), (978_393_600, 1)),
            ]),
            calls: Cell::new(0),
        };
        let usage = Usage::gather(&[stamped.clone(), epoch.clone(), real.clone()], &[], &fake);
        assert_eq!(usage.app_last_used(&stamped), None);
        assert_eq!(usage.app_use_count(&stamped), None);
        assert_eq!(usage.app_last_used(&epoch), None);
        assert_eq!(usage.app_last_used(&real), Some(978_393_600));
    }
}
