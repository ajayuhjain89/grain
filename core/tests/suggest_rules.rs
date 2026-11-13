//! Suggestions from the built-in rules over an in-memory home: confidence,
//! safety, ranking, overrides, stable ids, and a file reached two ways
//! counting once (spec §3.5, §3.7).

mod suggest {
    use grain_core::explain::{ComesBack, Confidence, Evidence};
    use grain_core::index::derived::Derived;
    use grain_core::index::{Index, NodeId};
    use grain_core::junk::{
        evaluate, evaluate_unused_apps, installed_names, CommandFinding, CommandItem, Context,
        Finding, FindingItem,
    };
    use grain_core::lens::apps::InstalledApp;
    use grain_core::lens::{DiskTotals, LensCtx, ProjectionCache};
    use grain_core::overrides::{Clock, ItemKey, Overrides};
    use grain_core::rules::{self, builtin, EvidenceKind, RuleSafety, RuleSet};
    use grain_core::safety::Safety;
    use grain_core::suggest::{self, ItemTarget, Suggestion};
    use grain_core::testkit::{VirtualTree, VIRTUAL_HOME};
    use grain_core::usage::UsageLookup;
    use std::collections::HashMap;
    use std::path::Path;
    use std::sync::Arc;

    /// 2026-10-31T00:00:00Z.
    const NOW: i64 = 1_793_404_800;
    const DAY: i64 = 86_400;
    const KB: u64 = 1024;

    struct FixedClock;
    impl Clock for FixedClock {
        fn now(&self) -> i64 {
            NOW
        }
    }

    #[derive(Default, Clone)]
    struct FakeUsage {
        apps: HashMap<String, i64>,
        projects: HashMap<String, i64>,
    }
    impl UsageLookup for FakeUsage {
        fn app_last_used(&self, p: &str) -> Option<i64> {
            self.apps.get(p).copied()
        }
        fn app_use_count(&self, p: &str) -> Option<u32> {
            self.apps.get(p).map(|_| 1)
        }
        fn project_last_active(&self, p: &str) -> Option<i64> {
            self.projects.get(p).copied()
        }
    }

    fn full(path: &str) -> String {
        match path.strip_prefix('~') {
            Some(rest) => format!("{VIRTUAL_HOME}{rest}"),
            None => path.to_string(),
        }
    }

    /// An index, the built-in rules and everything they found.
    struct World {
        index: Index,
        set: RuleSet,
        usage: FakeUsage,
        apps: Vec<InstalledApp>,
        findings: Vec<Finding>,
        commands: Vec<CommandFinding>,
        ov: Overrides,
        _dir: tempfile::TempDir,
    }

    impl World {
        fn new(index: Index, usage: FakeUsage) -> World {
            let set = rules::load(builtin(), None);
            assert!(set.errors.is_empty(), "{:?}", set.errors);
            let dir = tempfile::tempdir().unwrap();
            let (ov, _) = Overrides::load(dir.path(), Arc::new(FixedClock));
            let mut w = World {
                index,
                set,
                usage,
                apps: Vec::new(),
                findings: Vec::new(),
                commands: Vec::new(),
                ov,
                _dir: dir,
            };
            w.evaluate();
            w
        }

        fn evaluate(&mut self) {
            let derived = Derived::build(&self.index);
            let disk = DiskTotals {
                capacity: 0,
                free: 0,
                purgeable: None,
                macos_volumes: Vec::new(),
                vm: 0,
                scanned: 0,
            };
            let cache = ProjectionCache::default();
            let lens = LensCtx {
                index: &self.index,
                derived: &derived,
                disk: &disk,
                home: Some(VIRTUAL_HOME),
                now: NOW,
                cache: &cache,
            };
            self.apps = grain_core::lens::apps::installed(&lens);
            let installed = installed_names(&self.index, Some(VIRTUAL_HOME), &self.apps);
            let defaults = HashMap::new();
            let cx = Context {
                index: &self.index,
                home: VIRTUAL_HOME,
                now: NOW,
                usage: &self.usage,
                installed_apps: &installed,
                excluded: &[],
                toolchain_defaults: &defaults,
            };
            let mut findings = evaluate(&self.set, &cx, &self.ov);
            findings.extend(evaluate_unused_apps(&self.set, &cx, &self.apps, &self.ov));
            self.findings = findings;
        }

        fn build(&self) -> Vec<Suggestion> {
            suggest::build(&suggest::Input {
                rules: &self.set,
                findings: &self.findings,
                commands: &self.commands,
                index: &self.index,
                usage: &self.usage,
                overrides: &self.ov,
                apps: &self.apps,
                home: VIRTUAL_HOME,
                now: NOW,
            })
        }

        fn id(&self, path: &str) -> NodeId {
            let p = full(path);
            self.index
                .find(Path::new(&p))
                .unwrap_or_else(|| panic!("no node {p}"))
        }

        fn key(&self, path: &str) -> ItemKey {
            let id = self.id(path);
            ItemKey {
                path: self.index.display_path(id),
                inode: self.index.node(id).inode,
            }
        }

        fn rule_evidence(&self, rule_id: &str) -> Evidence {
            let r = self.set.rules.iter().find(|r| r.id == rule_id).unwrap();
            Evidence {
                claim: r.title.clone(),
                source: format!("{} rule", r.pack),
                reliable: true,
                observed_at: None,
            }
        }
    }

    fn by_rule<'a>(s: &'a [Suggestion], rule: &str) -> Option<&'a Suggestion> {
        s.iter().find(|x| x.rule_id == rule)
    }

    fn node_paths(w: &World, s: &Suggestion) -> Vec<String> {
        s.items
            .iter()
            .filter_map(|it| match &it.target {
                ItemTarget::Node(id) => Some(w.index.display_path(*id)),
                ItemTarget::Command(_) => None,
            })
            .collect()
    }

    fn ev(source: &str, reliable: bool) -> Evidence {
        Evidence {
            claim: format!("{source} says so"),
            source: source.into(),
            reliable,
            observed_at: None,
        }
    }

    #[test]
    fn confidence_table() {
        use EvidenceKind::*;
        let rule = ev("Caches rule", true);
        let tool = ev("docker", true);
        let spot = ev("Spotlight", true);
        let spot_unknown = ev("Spotlight", false);
        let mtime = ev("Modification date", false);
        let rows: &[(&[Evidence], &[EvidenceKind], Confidence)] = &[
            (&[rule.clone(), tool], &[Rule, Tool], Confidence::High),
            (std::slice::from_ref(&rule), &[Rule], Confidence::Medium),
            (&[rule.clone(), spot], &[Rule, Spotlight], Confidence::High),
            (
                &[rule.clone(), spot_unknown],
                &[Rule, Spotlight],
                Confidence::Low,
            ),
            (
                std::slice::from_ref(&rule),
                &[Rule, Spotlight],
                Confidence::Low,
            ),
            (&[rule.clone(), mtime], &[Rule, Mtime], Confidence::Medium),
        ];
        for (i, (evidence, needs, want)) in rows.iter().enumerate() {
            assert_eq!(
                suggest::confidence(evidence, needs),
                *want,
                "row {i}: {evidence:?} needs {needs:?}"
            );
        }
        assert_eq!(suggest::evidence_kind(&ev("git", true)), Git);
    }

    fn idle_project_home() -> Index {
        let mut t = VirtualTree::new(NOW);
        t.file("~/code/idle/.git/HEAD", 10, 200)
            .file("~/code/idle/package.json", 10, 200)
            .file("~/code/idle/node_modules/x/index.js", 300 * KB, 200)
            .file("~/code/idle/target/debug/app", 100 * KB, 200)
            .file("~/code/idle/src/main.rs", KB, 200);
        t.finish()
    }

    fn idle_usage() -> FakeUsage {
        let mut u = FakeUsage::default();
        u.projects.insert(full("~/code/idle"), NOW - 200 * DAY);
        u
    }

    #[test]
    fn low_confidence_is_never_safe() {
        let mut w = World::new(idle_project_home(), idle_usage());
        let built = w.build();
        let out = by_rule(&built, "projects.build_output").unwrap();
        assert_eq!(out.confidence, Confidence::High);
        assert_eq!(out.safety, Safety::Safe);
        // The same item with the needed git signal missing.
        let target = w.id("~/code/idle/target");
        w.findings = vec![Finding {
            rule_id: "projects.build_output".into(),
            items: vec![FindingItem {
                node: target,
                evidence: vec![w.rule_evidence("projects.build_output")],
            }],
        }];
        let built = w.build();
        let out = by_rule(&built, "projects.build_output").unwrap();
        assert_eq!(out.confidence, Confidence::Low);
        assert_eq!(out.safety, Safety::Review);
        for s in &built {
            assert!(!(s.confidence == Confidence::Low && s.safety == Safety::Safe));
        }
    }

    #[test]
    fn dependencies_suggest_as_review() {
        let w = World::new(idle_project_home(), idle_usage());
        let built = w.build();
        let deps = by_rule(&built, "projects.dependencies").unwrap();
        assert_eq!(deps.safety, Safety::Review);
        assert_eq!(node_paths(&w, deps), [full("~/code/idle/node_modules")]);
        assert_eq!(deps.comes_back, ComesBack::ByCommand("npm install".into()));
        assert_eq!(deps.totals.reclaimable, 300 * KB);
        let out = by_rule(&built, "projects.build_output").unwrap();
        assert_eq!(out.safety, Safety::Safe);
        assert!(out.stays.is_some());
        assert_eq!(out.id, format!("projects.build_output:{VIRTUAL_HOME}"));
    }

    fn ranking_home(review_kb: u64) -> Index {
        let mut t = VirtualTree::new(NOW);
        t.file("~/Library/Caches/com.example.app/Cache.db", 100 * KB, 1)
            .file(
                "~/Library/Developer/Xcode/Archives/2026-01-01/App.xcarchive/x",
                review_kb * KB,
                1,
            );
        t.finish()
    }

    #[test]
    fn ranking_weights_safe_by_1_6() {
        // 100 KB safe scores 160 and beats 150 KB review...
        let w = World::new(ranking_home(150), FakeUsage::default());
        let built = w.build();
        let order: Vec<&str> = built.iter().map(|s| s.rule_id.as_str()).collect();
        assert_eq!(order, ["caches.app_caches", "xcode.archives"]);
        assert_eq!(built[0].safety, Safety::Safe);
        // ...but not 170 KB review.
        let w = World::new(ranking_home(170), FakeUsage::default());
        let order: Vec<String> = w.build().into_iter().map(|s| s.rule_id).collect();
        assert_eq!(order, ["xcode.archives", "caches.app_caches"]);
    }

    #[test]
    fn managed_and_protected_never_appear() {
        let mut t = VirtualTree::new(NOW);
        t.file("/System/Library/Caches/x", 50 * KB, 1)
            .file("/private/var/vm/sleepimage", 500 * KB, 1)
            .file("~/Library/Caches/com.example.app/Cache.db", 10 * KB, 1);
        let mut w = World::new(t.finish(), FakeUsage::default());
        let managed = w.id("/private/var/vm/sleepimage");
        assert_eq!(
            Safety::from_u8(w.index.node(managed).safety),
            Some(Safety::Managed)
        );
        let ok = w.id("~/Library/Caches/com.example.app");
        let items = [w.id("/System/Library/Caches/x"), managed, ok];
        let evidence = vec![w.rule_evidence("caches.app_caches")];
        w.findings = vec![Finding {
            rule_id: "caches.app_caches".into(),
            items: items
                .iter()
                .map(|&node| FindingItem {
                    node,
                    evidence: evidence.clone(),
                })
                .collect(),
        }];
        let built = w.build();
        assert_eq!(built.len(), 1);
        assert_eq!(
            node_paths(&w, &built[0]),
            [full("~/Library/Caches/com.example.app")]
        );
        assert_eq!(built[0].totals.reclaimable, 10 * KB);
    }

    #[test]
    fn one_file_in_two_findings_counts_once_in_combined() {
        let mut t = VirtualTree::new(NOW);
        t.file("~/Library/Caches/proj/target/x.o", 10 * KB, 1).file(
            "~/Library/Caches/other/y",
            5 * KB,
            1,
        );
        let mut w = World::new(t.finish(), FakeUsage::default());
        let file = w.id("~/Library/Caches/proj/target/x.o");
        let target = w.id("~/Library/Caches/proj/target");
        let other = w.id("~/Library/Caches/other");
        w.findings = vec![
            Finding {
                rule_id: "caches.app_caches".into(),
                items: [file, other]
                    .iter()
                    .map(|&node| FindingItem {
                        node,
                        evidence: vec![w.rule_evidence("caches.app_caches")],
                    })
                    .collect(),
            },
            Finding {
                rule_id: "projects.build_output".into(),
                items: vec![FindingItem {
                    node: target,
                    evidence: vec![
                        w.rule_evidence("projects.build_output"),
                        Evidence {
                            claim: "Project untouched for 200 days".into(),
                            source: "git".into(),
                            reliable: true,
                            observed_at: Some(NOW - 200 * DAY),
                        },
                    ],
                }],
            },
        ];
        let built = w.build();
        let refs: Vec<&Suggestion> = built.iter().collect();
        let all = suggest::combined(&w.index, &refs);
        assert_eq!(all.reclaimable, 15 * KB);
        assert_eq!(all.on_disk, 15 * KB);
        // The file shows once in Suggestions, and each suggestion's own
        // totals hold only what it lists.
        let listed: Vec<String> = built.iter().flat_map(|s| node_paths(&w, s)).collect();
        let file_or_target: Vec<&String> = listed.iter().filter(|p| p.contains("/proj/")).collect();
        assert_eq!(file_or_target.len(), 1, "{listed:?}");
        let sum: u64 = built.iter().map(|s| s.totals.reclaimable).sum();
        assert_eq!(sum, 15 * KB);
    }

    #[test]
    fn kept_items_vanish_and_reappear_after_clear() {
        let mut t = VirtualTree::new(NOW);
        t.file("~/Library/Caches/com.example.app/Cache.db", 10 * KB, 1)
            .file("~/Library/Caches/com.other/Cache.db", 20 * KB, 1);
        let mut w = World::new(t.finish(), FakeUsage::default());
        let both = w.build();
        assert_eq!(node_paths(&w, &both[0]).len(), 2);

        let key = w.key("~/Library/Caches/com.example.app");
        w.ov.keep(&key);
        let built = w.build();
        assert_eq!(
            node_paths(&w, &built[0]),
            [full("~/Library/Caches/com.other")]
        );
        assert_eq!(built[0].totals.reclaimable, 20 * KB);
        assert_eq!(built[0].items[0].key, w.key("~/Library/Caches/com.other"));

        // Items under a kept folder are gone too.
        let caches = w.key("~/Library/Caches");
        w.ov.keep(&caches);
        assert!(w.build().is_empty());

        w.ov.clear(&caches);
        w.ov.clear(&key);
        assert_eq!(w.build(), both);

        // Not now hides, a rule turned off hides everything it found.
        w.ov.not_now(&key);
        assert_eq!(node_paths(&w, &w.build()[0]).len(), 1);
        w.ov.set_rule("caches.app_caches", false);
        assert!(w.build().is_empty());
    }

    fn apps_home() -> (Index, FakeUsage) {
        let mut t = VirtualTree::new(NOW);
        t.app("/Applications/Unused.app", "com.example.unused", 50 * KB)
            .file("~/Library/Application Support/Unused/db", 10 * KB, 200)
            .app("/Applications/Mystery.app", "com.example.mystery", 40 * KB)
            .file("~/Library/Caches/com.example.app/Cache.db", 10 * KB, 1)
            .file(
                "/Library/Application Support/GarageBand/Instrument Library/x",
                30 * KB,
                1,
            );
        let mut u = FakeUsage::default();
        u.apps
            .insert("/Applications/Unused.app".into(), NOW - 200 * DAY);
        (t.finish(), u)
    }

    #[test]
    fn ids_are_stable_across_rebuilds() {
        let (index, usage) = apps_home();
        let w = World::new(index, usage.clone());
        let ids = |s: &[Suggestion]| -> Vec<String> {
            let mut v: Vec<String> = s.iter().map(|x| x.id.clone()).collect();
            v.sort();
            v
        };
        let first = w.build();
        assert_eq!(ids(&first), ids(&w.build()));
        assert!(
            ids(&first).contains(&"apps.unused:/Applications/Unused.app".to_string()),
            "{:?}",
            ids(&first)
        );
        assert!(ids(&first).contains(&format!("caches.app_caches:{VIRTUAL_HOME}/Library/Caches")));

        // A new cache folder changes the items, not the id.
        let mut t = VirtualTree::new(NOW);
        t.app("/Applications/Unused.app", "com.example.unused", 50 * KB)
            .file("~/Library/Application Support/Unused/db", 10 * KB, 200)
            .app("/Applications/Mystery.app", "com.example.mystery", 40 * KB)
            .file("~/Library/Caches/com.example.app/Cache.db", 10 * KB, 1)
            .file("~/Library/Caches/com.new/Cache.db", 10 * KB, 1)
            .file(
                "/Library/Application Support/GarageBand/Instrument Library/x",
                30 * KB,
                1,
            );
        let w2 = World::new(t.finish(), usage);
        assert_eq!(ids(&first), ids(&w2.build()));
    }

    #[test]
    fn unused_apps_say_when_or_unknown_and_unknown_is_low() {
        let (index, usage) = apps_home();
        let w = World::new(index, usage);
        let built = w.build();
        let unused = built
            .iter()
            .find(|s| s.id == "apps.unused:/Applications/Unused.app")
            .unwrap();
        assert_eq!(unused.reason, "Not opened in 6 months");
        assert_eq!(unused.confidence, Confidence::High);
        assert_eq!(unused.top_evidence.source, "Spotlight");
        assert_eq!(unused.title, "Unused");
        let data = unused
            .items
            .iter()
            .find(|it| it.name == "Unused")
            .expect("its data folder");
        assert_eq!(
            data.owner_app,
            Some(("com.example.unused".into(), "Unused".into()))
        );
        assert_eq!(unused.items[0].last_used, Some(NOW - 200 * DAY));

        let mystery = built
            .iter()
            .find(|s| s.id == "apps.unused:/Applications/Mystery.app")
            .expect("an app with no date is still listed");
        assert_eq!(mystery.reason, "Last used: unknown");
        assert_eq!(mystery.confidence, Confidence::Low);
        assert_eq!(mystery.safety, Safety::Review);
        assert_eq!(mystery.top_evidence.claim, "Last used: unknown");
        assert_eq!(mystery.items[0].last_used, None);
        let claims = mystery
            .evidence
            .iter()
            .map(|e| e.claim.as_str())
            .chain([mystery.reason.as_str()]);
        for c in claims {
            assert!(
                !c.contains("Not opened") && !c.contains("haven't opened"),
                "{c}"
            );
        }
        // Known beats unknown at the same size? Mystery is Low and smaller.
        let pos = |id: &str| built.iter().position(|s| s.id == id).unwrap();
        assert!(
            pos("apps.unused:/Applications/Unused.app")
                < pos("apps.unused:/Applications/Mystery.app")
        );
    }

    #[test]
    fn app_extras_keep_the_app() {
        let (index, usage) = apps_home();
        let w = World::new(index, usage);
        let built = w.build();
        let slim = by_rule(&built, "extras.garageband_sounds").unwrap();
        assert_eq!(slim.title, "Slim GarageBand");
        assert_eq!(
            slim.reason,
            "Keeps GarageBand; removes what it downloads again by itself"
        );
        let explained = slim.explained();
        assert_eq!(explained.stays, slim.stays);
        assert_eq!(explained.action, slim.action);
        assert_eq!(explained.confidence, slim.confidence);
    }

    #[test]
    fn command_findings_become_suggestions_with_tool_evidence() {
        let mut w = World::new(VirtualTree::new(NOW).finish(), FakeUsage::default());
        w.commands = vec![
            CommandFinding {
                rule_id: "docker.unused_images".into(),
                items: vec![
                    CommandItem {
                        id: "sha256:aaa".into(),
                        name: "postgres:15".into(),
                        bytes: 400 * KB,
                        last_used: Some(NOW - 10 * DAY),
                    },
                    CommandItem {
                        id: "sha256:bbb".into(),
                        name: "redis:7".into(),
                        bytes: 100 * KB,
                        last_used: None,
                    },
                ],
                skipped: None,
                all_or_nothing: false,
            },
            CommandFinding {
                rule_id: "simulators.unavailable".into(),
                items: Vec::new(),
                skipped: Some("xcrun isn't installed".into()),
                all_or_nothing: true,
            },
        ];
        w.ov.keep(&grain_core::junk::item_key(
            "docker.unused_images",
            "sha256:bbb",
        ));
        let built = w.build();
        assert_eq!(built.len(), 1, "a skipped rule suggests nothing");
        let d = &built[0];
        assert_eq!(d.confidence, Confidence::High);
        assert_eq!(d.top_evidence.source, "docker");
        assert_eq!(d.totals.reclaimable, 400 * KB);
        assert_eq!(d.items.len(), 1);
        assert_eq!(d.items[0].target, ItemTarget::Command("sha256:aaa".into()));
        assert_eq!(
            d.items[0].key,
            grain_core::junk::item_key("docker.unused_images", "sha256:aaa")
        );
        assert!(!d.all_or_nothing);
        assert_eq!(d.id, "docker.unused_images:docker");
    }

    // ---- age never makes safe (property test) ----

    /// A small deterministic generator (xorshift64*).
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
        fn pick<'a>(&mut self, xs: &[&'a str]) -> &'a str {
            xs[self.below(xs.len() as u64) as usize]
        }
    }

    const PLACES: &[&str] = &[
        "~/Library/Caches/com.app{n}",
        "~/Library/Caches/Homebrew/downloads",
        "~/Library/Logs/App{n}",
        "~/Library/Developer/Xcode/DerivedData/App-{n}",
        "~/Library/Developer/Xcode/Archives/2026-0{n}",
        "~/Downloads",
        "~/Downloads/sub{n}",
        "~/.cache/tool{n}",
        "~/.cache/tool{n}/models",
        "~/.npm/_cacache",
        "~/code/p{n}/node_modules/dep",
        "~/code/p{n}/target/debug",
        "~/code/p{n}/build",
        "~/code/p{n}/src",
        "~/.claude/projects/s{n}",
        "~/Library/Application Support/Gone{n}",
        "~/Documents/stuff{n}",
    ];
    const NAMES: &[&str] = &[
        "a.bin", "b.dmg", "c.pkg", "d.mp4", "e.log", "f.o", "g.json", "h.ipsw",
    ];

    fn random_home(rng: &mut Rng) -> (Index, FakeUsage) {
        let mut t = VirtualTree::new(NOW);
        let mut usage = FakeUsage::default();
        for n in 0..4 {
            let root = format!("~/code/p{n}");
            t.file(&format!("{root}/package.json"), 10, 0).file(
                &format!("{root}/.git/HEAD"),
                10,
                0,
            );
            let days = rng.below(400) as i64;
            usage.projects.insert(full(&root), NOW - days * DAY);
        }
        for n in 0..3 {
            let app = format!("/Applications/App{n}.app");
            t.app(&app, &format!("com.example.app{n}"), KB);
            if rng.below(3) > 0 {
                let days = rng.below(400) as i64;
                usage.apps.insert(app, NOW - days * DAY);
            }
        }
        for _ in 0..40 {
            let place = rng.pick(PLACES).replace("{n}", &rng.below(4).to_string());
            let name = rng.pick(NAMES);
            let days = rng.below(500) as u32;
            let bytes = (1 + rng.below(100)) * KB;
            t.file(&format!("{place}/{name}"), bytes, days);
        }
        (t.finish(), usage)
    }

    fn is_age(e: &Evidence) -> bool {
        matches!(
            suggest::evidence_kind(e),
            EvidenceKind::Git | EvidenceKind::Spotlight | EvidenceKind::Mtime
        )
    }

    #[test]
    fn age_never_makes_safe() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let mut seen_safe = 0;
        for round in 0..40 {
            let (index, usage) = random_home(&mut rng);
            let w = World::new(index, usage);
            for s in w.build() {
                if s.safety != Safety::Safe {
                    continue;
                }
                seen_safe += 1;
                let rule = w.set.rules.iter().find(|r| r.id == s.rule_id).unwrap();
                assert_eq!(rule.safety, RuleSafety::Safe, "round {round}: {}", s.id);
                assert_eq!(rule.comes_back, ComesBack::Automatically, "{}", s.id);
                assert_ne!(s.confidence, Confidence::Low, "{}", s.id);
                let reliable: Vec<&Evidence> = s.evidence.iter().filter(|e| e.reliable).collect();
                assert!(
                    reliable.iter().any(|e| !is_age(e)),
                    "round {round}: {} is safe on age alone: {:?}",
                    s.id,
                    s.evidence
                );
            }
        }
        assert!(seen_safe > 0, "the generator never made a safe suggestion");
    }
}
