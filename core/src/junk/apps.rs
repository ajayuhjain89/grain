//! App rules: rules with `unused_days`, evaluated over the installed apps
//! rather than the tree (spec §3.2, "Unused apps").
//!
//! An app is unused when Spotlight's last-used date of its bundle (the
//! newest of its bundles) is `unused_days` or more ago. An app Spotlight has
//! no date for is listed too, with evidence that says "unknown" and is not
//! reliable, so it is never more than low confidence (Task 9): unknown is
//! never "unused". Each app gives one [`Finding`] whose items are its
//! bundles, then every data folder the App lens gives it, each to be ticked
//! on its own.

use super::in_use::AppsInUse;
use super::{eligible, Context, Finding, FindingItem};
use crate::classify::app_data_owner_with_home;
use crate::explain::Evidence;
use crate::index::Index;
use crate::lens::apps::InstalledApp;
use crate::overrides::{ItemKey, Overrides};
use crate::rules::{Matcher, Rule, RuleAction, RuleSet};
use std::collections::HashSet;

const DAY: i64 = 86_400;

/// The rule's `unused_days`, when it is an app rule.
pub(crate) fn app_rule_days(rule: &Rule) -> Option<u32> {
    rule.matchers.iter().find_map(|m| match m {
        Matcher::UnusedDays(d) => Some(*d),
        _ => None,
    })
}

/// Every app rule that is on, over `apps` (from
/// [`crate::lens::apps::installed`]): one finding per unused app. Kept and
/// put-off items are left out, and an app none of whose bundles is left is
/// not listed. An app [`AppsInUse`] says is in use (running, a login item,
/// a menu-bar or background app) is never listed, whatever Spotlight says.
pub fn evaluate_unused_apps(
    rules: &RuleSet,
    cx: &Context,
    apps: &[InstalledApp],
    overrides: &Overrides,
    in_use: &AppsInUse,
) -> Vec<Finding> {
    let index = cx.index;
    let protection = crate::safety::Protection::current();
    let mut out = Vec::new();
    for rule in &rules.rules {
        let Some(days) = app_rule_days(rule) else {
            continue;
        };
        if rule.action != RuleAction::Trash || !overrides.rule_on(&rule.id) {
            continue;
        }
        for app in apps {
            let last = app
                .bundles
                .iter()
                .filter_map(|&b| cx.usage.app_last_used(&index.display_path(b)))
                .max();
            // With no date the rule's title ("Apps you haven't opened in 6
            // months") would claim what nobody knows, so the rule's evidence
            // then says only what it saw.
            let (claim, spotlight) = match last {
                Some(t) => {
                    let unused = (cx.now - t) / DAY;
                    if unused < i64::from(days) {
                        continue;
                    }
                    (
                        rule.title.clone(),
                        Evidence {
                            claim: format!("Last opened {unused} days ago"),
                            source: "Spotlight".into(),
                            reliable: true,
                            observed_at: Some(t),
                        },
                    )
                }
                None => (
                    "Installed in an Applications folder".to_string(),
                    Evidence {
                        claim: "Last used: unknown".into(),
                        source: "Spotlight".into(),
                        reliable: false,
                        observed_at: None,
                    },
                ),
            };
            if app
                .bundles
                .iter()
                .any(|&b| in_use.is_in_use(index, b, &index.display_path(b)))
            {
                continue;
            }
            let evidence = vec![
                Evidence {
                    claim,
                    source: format!("{} rule", rule.pack),
                    reliable: true,
                    observed_at: None,
                },
                spotlight,
            ];
            let usable = |id: crate::index::NodeId| {
                index.is_live(id) && {
                    let path = index.display_path(id);
                    eligible(index.node(id), path.as_bytes(), &protection)
                        && !overrides.is_hidden(&ItemKey {
                            path,
                            inode: index.node(id).inode,
                        })
                }
            };
            let bundles: Vec<_> = app.bundles.iter().copied().filter(|&b| usable(b)).collect();
            if bundles.is_empty() {
                continue;
            }
            let items = bundles
                .into_iter()
                .chain(app.data.iter().copied().filter(|&d| usable(d)))
                .map(|node| FindingItem {
                    node,
                    evidence: evidence.clone(),
                })
                .collect();
            out.push(Finding {
                rule_id: rule.id.clone(),
                items,
            });
        }
    }
    out
}

/// The names `app_not_installed` compares app data folders with
/// ([`Context::installed_apps`]), lowercased, from the App lens: each
/// installed app's name, its bundles' ids and names, and the owner names of
/// the data folders the lens gives it (so `MathWorks` counts as installed
/// while MATLAB is, though no bundle is called that).
pub fn installed_names(
    index: &Index,
    home: Option<&str>,
    apps: &[InstalledApp],
) -> HashSet<String> {
    let mut names = HashSet::new();
    let mut add = |s: &str| {
        if !s.is_empty() {
            names.insert(s.to_lowercase());
        }
    };
    for app in apps {
        add(&app.name);
        for &b in &app.bundles {
            if let Some(info) = index.bundle(b) {
                add(&info.id);
                add(&info.name);
                add(&info.display_name);
            }
        }
        for &d in &app.data {
            if !index.is_live(d) {
                continue;
            }
            let path = index.display_path(d);
            if let Some(owner) = app_data_owner_with_home(&path, home) {
                add(owner);
            }
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::BundleInfo;
    use crate::lens::testing::{Tree, World, MB, NOW};
    use crate::overrides::Clock;
    use crate::rules;
    use crate::usage::UsageLookup;
    use std::collections::HashMap;
    use std::path::Path;
    use std::sync::Arc;

    struct FixedClock;
    impl Clock for FixedClock {
        fn now(&self) -> i64 {
            NOW
        }
    }

    #[derive(Default)]
    struct FakeUsage(HashMap<String, i64>);
    impl UsageLookup for FakeUsage {
        fn app_last_used(&self, app_path: &str) -> Option<i64> {
            self.0.get(app_path).copied()
        }
        fn app_use_count(&self, _: &str) -> Option<u32> {
            None
        }
        fn project_last_active(&self, _: &str) -> Option<i64> {
            None
        }
    }

    const SUPPORT: &str = "Users/me/Library/Application Support";
    const CONTAINERS: &str = "Users/me/Library/Containers";

    /// Old.app with two data folders, and a recent app.
    fn world() -> World {
        let mut t = Tree::new();
        for app in ["Old", "Fresh"] {
            t.package(&format!("Applications/{app}.app"));
            t.file(
                &format!("Applications/{app}.app/Contents/MacOS/main"),
                50 * MB,
            );
        }
        t.file(&format!("{SUPPORT}/Old/db"), 5 * MB);
        t.file(&format!("{CONTAINERS}/com.example.old/Data/x"), 3 * MB);
        let mut index = t.finish();
        for (app, id) in [("Old", "com.example.old"), ("Fresh", "com.example.fresh")] {
            let node = index
                .find(Path::new(&format!("/Applications/{app}.app")))
                .unwrap();
            index.set_bundle(
                node,
                BundleInfo {
                    id: id.into(),
                    name: app.into(),
                    display_name: String::new(),
                },
            );
        }
        World::new(index)
    }

    fn eval(w: &World, usage: &FakeUsage, ov: &Overrides) -> Vec<Finding> {
        let set = rules::load(rules::builtin(), None);
        assert!(set.errors.is_empty(), "{:?}", set.errors);
        let apps = crate::lens::apps::installed(&w.ctx());
        let installed = HashSet::new();
        let defaults = HashMap::new();
        let cx = Context {
            index: &w.index,
            home: "/Users/me",
            now: NOW,
            usage,
            installed_apps: &installed,
            excluded: &[],
            toolchain_defaults: &defaults,
        };
        evaluate_unused_apps(&set, &cx, &apps, ov, &AppsInUse::none())
    }

    fn paths(w: &World, f: &Finding) -> Vec<String> {
        f.items
            .iter()
            .map(|it| w.index.display_path(it.node))
            .collect()
    }

    #[test]
    fn unused_app_lists_the_bundle_and_its_data_folders() {
        let w = world();
        let dir = tempfile::tempdir().unwrap();
        let (ov, _) = Overrides::load(dir.path(), Arc::new(FixedClock));
        let mut usage = FakeUsage::default();
        usage
            .0
            .insert("/Applications/Fresh.app".into(), NOW - 3 * DAY);

        usage
            .0
            .insert("/Applications/Old.app".into(), NOW - 200 * DAY);
        let found = eval(&w, &usage, &ov);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].rule_id, "apps.unused");
        let mut got = paths(&w, &found[0]);
        assert_eq!(got[0], "/Applications/Old.app", "the bundle first");
        got.sort();
        assert_eq!(
            got,
            [
                "/Applications/Old.app".to_string(),
                format!("/{SUPPORT}/Old"),
                format!("/{CONTAINERS}/com.example.old"),
            ]
        );
        let ev = &found[0].items[0].evidence;
        assert_eq!(ev[1].claim, "Last opened 200 days ago");
        assert!(ev[1].reliable);

        usage
            .0
            .insert("/Applications/Old.app".into(), NOW - 10 * DAY);
        assert!(eval(&w, &usage, &ov).is_empty());

        // No Spotlight date: listed, but as unknown and unreliable.
        usage.0.remove("/Applications/Old.app");
        let found = eval(&w, &usage, &ov);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].items.len(), 3);
        let ev = &found[0].items[0].evidence;
        let spotlight = &ev[1];
        assert_eq!(spotlight.source, "Spotlight");
        assert_eq!(spotlight.claim, "Last used: unknown");
        assert!(!spotlight.reliable);
        // Nothing says it wasn't opened: the rule's own title would.
        assert!(
            ev.iter()
                .all(|e| !e.claim.contains("haven't opened") && !e.claim.contains("Not opened")),
            "{ev:?}"
        );
    }

    #[test]
    fn installed_names_take_the_data_folders_the_app_lens_gives_each_app() {
        let mut t = Tree::new();
        t.package("Applications/MATLAB_R2024b.app");
        t.file("Applications/MATLAB_R2024b.app/Contents/MacOS/matlab", MB);
        t.file(&format!("{SUPPORT}/MathWorks/MATLAB/R2024b/x"), MB);
        t.file(&format!("{SUPPORT}/OldApp/db"), MB);
        t.file(&format!("{SUPPORT}/com.oldapp.app/db"), MB);
        let mut index = t.finish();
        let node = index
            .find(Path::new("/Applications/MATLAB_R2024b.app"))
            .unwrap();
        index.set_bundle(
            node,
            BundleInfo {
                id: "com.mathworks.matlab".into(),
                name: "MATLAB".into(),
                display_name: "MATLAB R2024b".into(),
            },
        );
        let w = World::new(index);
        let apps = crate::lens::apps::installed(&w.ctx());
        let names = installed_names(&w.index, Some("/Users/me"), &apps);
        for name in [
            "matlab",
            "matlab r2024b",
            "com.mathworks.matlab",
            "mathworks",
        ] {
            assert!(names.contains(name), "{name} not in {names:?}");
        }
        assert!(!names.contains("oldapp"), "{names:?}");

        let set = rules::load(rules::builtin(), None);
        let defaults = HashMap::new();
        let usage = FakeUsage::default();
        let cx = Context {
            index: &w.index,
            home: "/Users/me",
            now: NOW,
            usage: &usage,
            installed_apps: &names,
            excluded: &[],
            toolchain_defaults: &defaults,
        };
        let dir = tempfile::tempdir().unwrap();
        let (ov, _) = Overrides::load(dir.path(), Arc::new(FixedClock));
        let found = crate::junk::evaluate(&set, &cx, &ov);
        let leftovers: Vec<String> = found
            .iter()
            .filter(|f| f.rule_id == "leftovers.deleted_apps")
            .flat_map(|f| paths(&w, f))
            .collect();
        assert_eq!(leftovers, [format!("/{SUPPORT}/com.oldapp.app")]);
    }

    #[test]
    fn a_kept_bundle_hides_its_app_and_a_kept_folder_only_itself() {
        let w = world();
        let dir = tempfile::tempdir().unwrap();
        let (mut ov, _) = Overrides::load(dir.path(), Arc::new(FixedClock));
        let mut usage = FakeUsage::default();
        usage
            .0
            .insert("/Applications/Old.app".into(), NOW - 200 * DAY);
        usage
            .0
            .insert("/Applications/Fresh.app".into(), NOW - 3 * DAY);
        let key = |p: &str| ItemKey {
            path: p.to_string(),
            inode: w.index.node(w.id(p)).inode,
        };
        ov.keep(&key(&format!("/{SUPPORT}/Old")));
        let found = eval(&w, &usage, &ov);
        assert_eq!(found[0].items.len(), 2);
        ov.keep(&key("/Applications/Old.app"));
        assert!(eval(&w, &usage, &ov).is_empty());
    }
}
