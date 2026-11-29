//! Smart suggestion groups over an in-memory home with synthetic features
//! (stage 3b, spec §6.4–§6.7): the anti-goals, the groups, protection over
//! 3a findings, learning, renamed files and iCloud.

mod smart {
    use grain_core::explain::{ComesBack, Confidence};
    use grain_core::index::{Index, NodeId};
    use grain_core::junk::{evaluate, Context, Finding};
    use grain_core::overrides::{Clock, ItemKey, Overrides};
    use grain_core::relevance::baseline::{candidates, Baselines, GroupKey};
    use grain_core::relevance::features::{
        Content, FeatureStore, FileFeatures, FileKey, Meta, SensitiveCategory, Usage, VisionResult,
    };
    use grain_core::relevance::kind::{KindGroup, Scope};
    use grain_core::relevance::learn::{Decision, Learning};
    use grain_core::relevance::sensitive::{text_hits, verhoeff};
    use grain_core::relevance::smart::{
        self, annotate, claimed_by, group_of, protect_rule_findings, Protected, SmartGroup,
        SmartInput, SmartOutput, ICLOUD_CONSEQUENCE,
    };
    use grain_core::rules::{self, builtin, Matcher, RuleAction, RuleSafety, RuleSet};
    use grain_core::suggest::{self, ItemTarget, Suggestion};
    use grain_core::testkit::{VirtualTree, VIRTUAL_HOME};
    use grain_core::usage::UsageLookup;
    use std::collections::{HashMap, HashSet};
    use std::path::Path;
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::Arc;

    const NOW: i64 = 1_800_000_000;
    const DAY: i64 = 86_400;
    const KB: u64 = 1024;

    struct FakeClock(AtomicI64);
    impl Clock for FakeClock {
        fn now(&self) -> i64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    struct NoUsage;
    impl UsageLookup for NoUsage {
        fn app_last_used(&self, _: &str) -> Option<i64> {
            None
        }
        fn app_use_count(&self, _: &str) -> Option<u32> {
            None
        }
        fn project_last_active(&self, _: &str) -> Option<i64> {
            None
        }
    }

    fn days_ago(n: i64) -> i64 {
        NOW - n * DAY
    }

    fn full(rel: &str) -> String {
        format!("{VIRTUAL_HOME}/{rel}")
    }

    // ------------------------------------------------------------ usage

    fn never(added: i64) -> Usage {
        Usage {
            date_added: Some(days_ago(added)),
            ..Usage::default()
        }
    }

    fn opened(added: i64, used: &[i64]) -> Usage {
        Usage {
            last_used: used.iter().min().map(|&d| days_ago(d)),
            use_count: Some(used.len() as u32),
            used_dates: used.iter().map(|&d| days_ago(d)).collect(),
            date_added: Some(days_ago(added)),
            where_from: None,
            fallback: false,
        }
    }

    /// What the last-opened fallback reads (Spotlight off): the file's
    /// last-opened date and its creation time, no count, no history.
    fn from_disk(added: i64, last: Option<i64>) -> Usage {
        Usage {
            last_used: last.map(days_ago),
            date_added: Some(days_ago(added)),
            fallback: true,
            ..Usage::default()
        }
    }

    // ------------------------------------------------------------ content

    fn text(t: &str) -> Option<Content> {
        Some(Content {
            text_hits: Some(text_hits(t)),
            readable: true,
            ..Content::default()
        })
    }

    fn vision(v: VisionResult) -> Option<Content> {
        Some(Content {
            vision: Some(v),
            readable: true,
            ..Content::default()
        })
    }

    fn clean_image() -> Option<Content> {
        vision(VisionResult::default())
    }

    fn metadata_read() -> Option<Content> {
        Some(Content {
            readable: true,
            ..Content::default()
        })
    }

    /// A valid Aadhaar-shaped number with its Verhoeff digit.
    fn aadhaar() -> String {
        let base = "23456789012";
        let c = (0..10).find(|c| verhoeff(&format!("{base}{c}"))).unwrap();
        let n = format!("{base}{c}");
        format!("{} {} {}", &n[..4], &n[4..8], &n[8..])
    }

    // ------------------------------------------------------------ world

    /// One file: where its node is, the path its features were collected
    /// at (the same unless renamed since), and its features.
    #[derive(Clone)]
    struct Spec {
        rel: String,
        /// The node's path when it differs (renamed since collection).
        tree_rel: Option<String>,
        bytes: u64,
        usage: Usage,
        meta: Meta,
        content: Option<Content>,
        /// The node's mtime differs from the features' (edited since).
        edited: bool,
    }

    fn spec(rel: &str, usage: Usage, content: Option<Content>) -> Spec {
        Spec {
            rel: rel.to_string(),
            tree_rel: None,
            bytes: 2 * KB,
            usage,
            meta: Meta::default(),
            content,
            edited: false,
        }
    }

    fn shot(rel: &str, usage: Usage, content: Option<Content>) -> Spec {
        let mut s = spec(rel, usage, content);
        s.meta.is_screen_capture = true;
        s.meta.content_type = "public.png".into();
        s
    }

    /// 20 screenshots in `~/Documents` reopened 1…20 days after being added
    /// 400 days ago: a window of 18 days (ruling F1).
    fn screenshot_history() -> Vec<Spec> {
        (0..20)
            .map(|i| {
                shot(
                    &format!("Documents/Screenshot h{i}.png"),
                    opened(400, &[400 - (i + 1)]),
                    clean_image(),
                )
            })
            .collect()
    }

    /// 20 files of each kind in `~/Downloads` added 300 days ago and
    /// reopened 1…20 days later: windows of 18 days, and proof of use for
    /// anything added there before.
    fn downloads_history() -> Vec<Spec> {
        let mut v = Vec::new();
        for i in 0..20i64 {
            let u = || opened(300, &[300 - (i + 1)]);
            v.push(spec(&format!("Downloads/h{i}.pdf"), u(), text("hello")));
            v.push(spec(&format!("Downloads/h{i}.dat"), u(), text("data")));
            v.push(spec(&format!("Downloads/h{i}.png"), u(), clean_image()));
            let mut cam = spec(
                &format!("Downloads/IMG_{}.HEIC", 1000 + i),
                u(),
                clean_image(),
            );
            cam.meta.camera_make = Some("Apple".into());
            v.push(cam);
        }
        v
    }

    struct World {
        specs: Vec<Spec>,
        /// Nodes with no features at all.
        bare: Vec<String>,
        user_pack: Option<String>,
        clock: Arc<FakeClock>,
        learning_dir: tempfile::TempDir,
        ov_dir: tempfile::TempDir,
    }

    struct Outcome {
        index: Index,
        smart: SmartOutput,
        /// 3a findings after protection, plus the smart ones: Junk files.
        all_findings: Vec<Finding>,
        rule_protected: Vec<Protected>,
        suggestions: Vec<Suggestion>,
        store: FeatureStore,
        scope: Scope,
        baselines: Baselines,
        rules: RuleSet,
        claimed: HashSet<NodeId>,
    }

    impl Outcome {
        fn node(&self, rel: &str) -> NodeId {
            self.index
                .find(Path::new(&full(rel)))
                .unwrap_or_else(|| panic!("no node {rel}"))
        }

        fn smart_items(&self) -> HashSet<NodeId> {
            self.smart
                .findings
                .iter()
                .flat_map(|f| f.items.iter().map(|it| it.node))
                .collect()
        }

        fn suggested(&self) -> HashSet<NodeId> {
            self.suggestions
                .iter()
                .flat_map(|s| &s.items)
                .filter_map(|it| match it.target {
                    ItemTarget::Node(id) => Some(id),
                    ItemTarget::Command(_) => None,
                })
                .collect()
        }

        fn junk(&self) -> HashSet<NodeId> {
            self.all_findings
                .iter()
                .flat_map(|f| f.items.iter().map(|it| it.node))
                .collect()
        }

        fn protected(&self) -> HashSet<NodeId> {
            self.smart.protected.iter().map(|p| p.node).collect()
        }

        fn needs(&self, rel: &str) -> bool {
            let f = self
                .store
                .iter()
                .find(|f| f.path == full(rel))
                .unwrap_or_else(|| panic!("no features {rel}"));
            self.smart.needs_content.contains(&f.key)
        }

        fn row(&self, rule: &str) -> Option<&Suggestion> {
            self.suggestions.iter().find(|s| s.rule_id == rule)
        }
    }

    impl World {
        fn new(specs: Vec<Spec>) -> World {
            World {
                specs,
                bare: Vec::new(),
                user_pack: None,
                clock: Arc::new(FakeClock(AtomicI64::new(NOW))),
                learning_dir: tempfile::tempdir().unwrap(),
                ov_dir: tempfile::tempdir().unwrap(),
            }
        }

        fn learning(&self) -> Learning {
            Learning::load(self.learning_dir.path(), self.clock.clone())
        }

        fn overrides(&self) -> Overrides {
            Overrides::load(self.ov_dir.path(), self.clock.clone()).0
        }

        fn run(&self, learning: &Learning, ov: &Overrides) -> Outcome {
            let mut t = VirtualTree::new(NOW);
            t.dir("~/Documents").dir("~/Downloads").dir("~/Movies");
            for s in &self.specs {
                let rel = s.tree_rel.as_deref().unwrap_or(&s.rel);
                t.file(&format!("~/{rel}"), s.bytes, 10);
            }
            for b in &self.bare {
                t.file(&format!("~/{b}"), 2 * KB, 10);
            }
            let index = t.finish();
            let store_dir = tempfile::tempdir().unwrap();
            let mut store = FeatureStore::empty(store_dir.path());
            for s in &self.specs {
                let rel = s.tree_rel.as_deref().unwrap_or(&s.rel);
                let id = index.find(Path::new(&full(rel))).unwrap();
                let n = index.node(id);
                let path = full(&s.rel);
                store.put(FileFeatures {
                    key: FileKey {
                        dev: 1,
                        inode: n.inode,
                        mtime: if s.edited { n.mtime - 60 } else { n.mtime },
                        size: n.logical,
                    },
                    name: path.rsplit('/').next().unwrap().to_string(),
                    path,
                    usage: s.usage.clone(),
                    meta: s.meta.clone(),
                    content: None,
                });
                let key = store.iter().find(|f| f.path == full(&s.rel)).unwrap().key;
                if let Some(c) = &s.content {
                    assert!(store.put_content(&key, c.clone()));
                }
            }
            let scope = Scope::new(VIRTUAL_HOME, "~/Documents", &["~/Downloads".into()], &index);
            let refs: Vec<&FileFeatures> = store.iter().collect();
            let baselines = Baselines::build(&refs, &scope, NOW);
            let user_dir = tempfile::tempdir().unwrap();
            if let Some(p) = &self.user_pack {
                std::fs::write(user_dir.path().join("mine.toml"), p).unwrap();
            }
            let rules = rules::load(builtin(), Some(user_dir.path()));
            assert!(rules.errors.is_empty(), "{:?}", rules.errors);
            let installed = HashSet::new();
            let defaults = HashMap::new();
            let cx = Context {
                index: &index,
                home: VIRTUAL_HOME,
                now: NOW,
                usage: &NoUsage,
                installed_apps: &installed,
                excluded: &[],
                toolchain_defaults: &defaults,
            };
            let mut base = evaluate(&rules, &cx, ov);
            let claimed = claimed_by(&base, &rules, ov);
            let rule_protected = protect_rule_findings(&mut base, &store, &scope, &index);
            let out = smart::evaluate(&SmartInput {
                store: &store,
                index: &index,
                scope: &scope,
                baselines: &baselines,
                learning,
                rules: &rules,
                overrides: ov,
                now: NOW,
                claimed: &claimed,
            });
            let mut all_findings = base;
            all_findings.extend(out.findings.iter().cloned());
            let mut suggestions = suggest::build(&suggest::Input {
                rules: &rules,
                findings: &all_findings,
                commands: &[],
                index: &index,
                usage: &NoUsage,
                overrides: ov,
                apps: &[],
                home: VIRTUAL_HOME,
                now: NOW,
            });
            let multipliers: HashMap<GroupKey, f64> = out
                .groups
                .values()
                .map(|g| (g.clone(), learning.multiplier(g)))
                .collect();
            annotate(&mut suggestions, &out, &multipliers);
            drop(store_dir);
            Outcome {
                index,
                smart: out,
                all_findings,
                rule_protected,
                suggestions,
                store,
                scope,
                baselines,
                rules,
                claimed,
            }
        }
    }

    const PDF_PACK: &str = "pack = \"Mine\"\n\n[[rule]]\nid = \"mine.pdfs\"\ntitle = \"PDFs in Downloads\"\n\
        safety = \"review\"\nexplanation = \"x\"\nconsequence = \"c\"\ncomes_back = \"no\"\n\
        evidence = [\"rule\"]\nstays = \"s\"\naction = \"trash\"\nmatch = { path_glob = \"~/Downloads/*.pdf\" }\n";

    // ------------------------------------------------------------ anti-goal

    /// The sensitive and personal fixtures: (rel, in scope, spec builder).
    fn sensitive_specs(usage: &dyn Fn(usize) -> Usage) -> Vec<Spec> {
        let face = VisionResult {
            faces: 1,
            ..VisionResult::default()
        };
        let doc = VisionResult {
            document: true,
            ..VisionResult::default()
        };
        let mut v = vec![
            spec(
                "Downloads/scan_0001.pdf",
                usage(0),
                text(&format!("Ref {}", aadhaar())),
            ),
            spec(
                "Downloads/card.txt",
                usage(1),
                text("Pay with 4111 1111 1111 1111"),
            ),
            spec(
                "Downloads/profile.pdf",
                usage(2),
                text("Curriculum Vitae\nExperience"),
            ),
            spec(
                "Downloads/march.pdf",
                usage(3),
                text("Account Statement for March"),
            ),
            spec("Downloads/.env", usage(4), text("API=x")),
            spec("Downloads/id_ed25519", usage(5), text("-----")),
            spec("Downloads/photo_doc.jpg", usage(6), vision(doc)),
            spec("Downloads/party.png", usage(7), vision(face)),
            spec("Downloads/unread.pdf", usage(8), None),
        ];
        // A camera's own name: a renamed camera photo is user intent (F5),
        // never a candidate at all.
        let mut cam = spec("Downloads/IMG_9999.HEIC", usage(9), clean_image());
        cam.meta.camera_make = Some("Apple".into());
        v.push(cam);
        v.push(shot(
            "Documents/Screenshot 2026-01-01 at 10.00.00.png",
            usage(10),
            vision(VisionResult {
                text_hits: text_hits("Account Statement"),
                ..VisionResult::default()
            }),
        ));
        v
    }

    /// A seeded LCG (no property-test crate in the workspace).
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self, n: u64) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 33) % n
        }
    }

    fn random_usage(r: &mut Lcg) -> Usage {
        let mut u = random_spotlight_usage(r);
        // A third as the last-opened fallback reads them (Spotlight off).
        if r.next(3) == 0 {
            u.fallback = true;
            u.use_count = None;
            u.used_dates.clear();
        }
        u
    }

    fn random_spotlight_usage(r: &mut Lcg) -> Usage {
        match r.next(7) {
            0 | 1 => never(350),
            2 => opened(350, &[300]),
            3 => opened(350, &[1]),
            4 => opened(350, &[300, 200, 100, 50]),
            5 => Usage::default(),
            _ => Usage {
                // A used date in the future: spoiled.
                used_dates: vec![NOW + 10 * DAY],
                last_used: Some(NOW + 10 * DAY),
                use_count: Some(1),
                date_added: Some(days_ago(350)),
                where_from: None,
                fallback: false,
            },
        }
    }

    #[test]
    fn anti_goal_no_protected_or_unknown_file_is_ever_suggested() {
        let mut r = Lcg(0xA17);
        let mut seen_protected: HashSet<String> = HashSet::new();
        let mut seen_items = 0usize;
        let mut rule_dropped: HashSet<String> = HashSet::new();
        let groups = [
            (KindGroup::Documents, "Downloads"),
            (KindGroup::Other, "Downloads"),
            (KindGroup::OtherImages, "Downloads"),
            (KindGroup::CameraPhotos, "Downloads"),
            (KindGroup::Screenshots, "Documents"),
        ];
        for iteration in 0..60 {
            let usages: Vec<Usage> = (0..11).map(|_| random_usage(&mut r)).collect();
            let sensitive = sensitive_specs(&|i| usages[i].clone());
            let names: Vec<String> = sensitive.iter().map(|s| s.rel.clone()).collect();
            let mut specs = screenshot_history();
            specs.extend(downloads_history());
            specs.extend(sensitive);
            let mut w = World::new(specs);
            if iteration % 2 == 1 {
                w.user_pack = Some(PDF_PACK.to_string());
            }
            let mut learning = w.learning();
            for (kind, folder) in groups {
                let g = GroupKey {
                    kind,
                    folder: full(folder),
                };
                for _ in 0..r.next(5) {
                    let d = [
                        Decision::Trash,
                        Decision::Keep,
                        Decision::NotNow,
                        Decision::PutBack,
                    ][r.next(4) as usize];
                    learning.record(&g, d);
                }
            }
            if r.next(4) == 0 {
                learning.set_enabled(false);
            }
            let ov = w.overrides();
            let o = w.run(&learning, &ov);
            let items = o.smart_items();
            let suggested = o.suggested();
            let junk = o.junk();
            let protected = o.protected();
            seen_items += items.len();
            let refs: Vec<&FileFeatures> = o.store.iter().collect();
            let cands = candidates(&refs, &o.baselines, &o.scope, NOW);
            for rel in &names {
                let id = o.node(rel);
                assert!(
                    !items.contains(&id),
                    "{rel} is a smart item (iteration {iteration})"
                );
                assert!(
                    !suggested.contains(&id),
                    "{rel} is suggested (iteration {iteration})"
                );
                assert!(
                    !junk.contains(&id),
                    "{rel} is in Junk files (iteration {iteration})"
                );
                // Where Grain would have suggested it, it is protected or
                // waiting to be read.
                let f = o.store.iter().find(|f| f.path == full(rel)).unwrap();
                let eligible = cands.iter().find(|c| c.key == f.key).is_some_and(|c| {
                    group_of(&o.scope, f, c).is_some()
                        && !learning.hidden(&c.group)
                        && !o.claimed.contains(&id)
                });
                if eligible {
                    assert!(
                        protected.contains(&id) || o.needs(rel),
                        "{rel} is neither protected nor waiting (iteration {iteration})"
                    );
                }
                if protected.contains(&id) {
                    seen_protected.insert(rel.clone());
                }
                if o.rule_protected.iter().any(|p| p.node == id) {
                    rule_dropped.insert(rel.clone());
                }
            }
            // Totals: no suggestion row's total reaches a protected file.
            let rows: Vec<&Suggestion> = o.suggestions.iter().collect();
            let combined = suggest::combined(&o.index, &rows);
            let clean: Vec<NodeId> = suggested.iter().copied().collect();
            assert_eq!(combined, grain_core::totals::of(&o.index, &clean));
            // The unread file is never protected (it is unknown).
            assert!(!protected.contains(&o.node("Downloads/unread.pdf")));
        }
        // Not vacuous: clean files were suggested, and every in-scope
        // fixture in a group was caught at least once.
        assert!(seen_items > 0);
        for rel in [
            "Downloads/scan_0001.pdf",
            "Downloads/card.txt",
            "Downloads/profile.pdf",
            "Downloads/march.pdf",
            "Downloads/id_ed25519",
            "Downloads/photo_doc.jpg",
            "Downloads/party.png",
            "Downloads/IMG_9999.HEIC",
            "Documents/Screenshot 2026-01-01 at 10.00.00.png",
        ] {
            assert!(seen_protected.contains(rel), "{rel} was never protected");
        }
        // `.env` is hidden, so out of scope: never a candidate at all.
        assert!(!seen_protected.contains("Downloads/.env"));
        // A 3a rule over the PDFs had its sensitive ones dropped (§6.7).
        for rel in [
            "Downloads/scan_0001.pdf",
            "Downloads/profile.pdf",
            "Downloads/march.pdf",
        ] {
            assert!(
                rule_dropped.contains(rel),
                "{rel} not dropped from the 3a finding"
            );
        }
    }

    #[test]
    fn age_alone_never_suggests() {
        // Nothing has any usage signal, however old: nothing is suggested.
        let mut specs = Vec::new();
        for i in 0..30 {
            specs.push(shot(
                &format!("Documents/Screenshot old{i}.png"),
                Usage::default(),
                clean_image(),
            ));
            specs.push(spec(
                &format!("Downloads/old{i}.pdf"),
                Usage::default(),
                text("hi"),
            ));
            specs.push(spec(
                &format!("Downloads/added{i}.pdf"),
                never(3000),
                text("hi"),
            ));
        }
        let w = World::new(specs);
        let o = w.run(&w.learning(), &w.overrides());
        assert!(o.smart.findings.is_empty(), "{:?}", o.smart.findings);
        assert!(o.smart.protected.is_empty());
        assert!(o
            .suggestions
            .iter()
            .all(|s| !s.rule_id.starts_with("smart.")));
        // With history around, a file with no signals of its own still
        // never appears.
        let mut specs = screenshot_history();
        specs.extend(downloads_history());
        specs.push(spec("Downloads/nothing.pdf", Usage::default(), text("hi")));
        specs.push(shot(
            "Documents/Screenshot nothing.png",
            Usage::default(),
            clean_image(),
        ));
        let w = World::new(specs);
        let o = w.run(&w.learning(), &w.overrides());
        let items = o.smart_items();
        assert!(!items.is_empty());
        assert!(!items.contains(&o.node("Downloads/nothing.pdf")));
        assert!(!items.contains(&o.node("Documents/Screenshot nothing.png")));
    }

    #[test]
    fn smart_rules_load_only_as_review_no_trash() {
        let set = rules::load(builtin(), None);
        assert!(set.errors.is_empty(), "{:?}", set.errors);
        let want = [
            (
                "smart.screenshots",
                SmartGroup::Screenshots,
                "Screenshots you don't go back to",
            ),
            (
                "smart.downloads_unopened",
                SmartGroup::DownloadsUnopened,
                "Downloads you never opened",
            ),
            (
                "smart.ai_images",
                SmartGroup::AiImages,
                "AI images you made once",
            ),
            (
                "smart.videos_unwatched",
                SmartGroup::VideosUnwatched,
                "Videos you haven't watched in a year",
            ),
            (
                "smart.installers_used",
                SmartGroup::InstallersUsed,
                "Installers you already used",
            ),
        ];
        for (id, group, title) in want {
            let r = set
                .rules
                .iter()
                .find(|r| r.id == id)
                .unwrap_or_else(|| panic!("{id}"));
            assert_eq!(r.title, title);
            assert_eq!(r.safety, RuleSafety::Review, "{id}");
            assert_eq!(r.comes_back, ComesBack::No, "{id}");
            assert_eq!(r.action, RuleAction::Trash, "{id}");
            assert_eq!(r.matchers, vec![Matcher::Smart(group)], "{id}");
            assert_eq!(
                r.stays.as_deref(),
                Some("Anything you renamed, tagged, filed or keep opening, and anything that looks personal")
            );
        }
        // A user pack can't define one.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("mine.toml"),
            "pack = \"Mine\"\n[[rule]]\nid = \"mine.s\"\ntitle = \"S\"\nsafety = \"review\"\n\
             explanation = \"x\"\nconsequence = \"c\"\ncomes_back = \"no\"\nevidence = [\"spotlight\"]\n\
             action = \"trash\"\nmatch = { smart = \"screenshots\" }\n",
        )
        .unwrap();
        let set = rules::load(builtin(), Some(dir.path()));
        assert!(set.rules.iter().all(|r| r.id != "mine.s"));
        assert_eq!(set.errors.len(), 1);
    }

    #[test]
    fn screenshots_in_documents_become_a_group_with_a_baseline_reason() {
        let mut specs = screenshot_history();
        specs.push(shot(
            "Documents/Screenshot 2026-05-01 at 09.00.00.png",
            opened(150, &[120]),
            clean_image(),
        ));
        // Too young: used 20 days ago, past window is 36.
        specs.push(shot(
            "Documents/Screenshot recent.png",
            opened(150, &[20]),
            clean_image(),
        ));
        let w = World::new(specs);
        let o = w.run(&w.learning(), &w.overrides());
        let row = o.row("smart.screenshots").expect("a screenshots row");
        assert_eq!(row.title, "Screenshots you don't go back to");
        let old = o.node("Documents/Screenshot 2026-05-01 at 09.00.00.png");
        let ids: Vec<NodeId> = row
            .items
            .iter()
            .filter_map(|it| match it.target {
                ItemTarget::Node(id) => Some(id),
                ItemTarget::Command(_) => None,
            })
            .collect();
        assert!(ids.contains(&old));
        assert!(!ids.contains(&o.node("Documents/Screenshot recent.png")));
        // The row's reason quotes the baseline and describes the group,
        // never one file (final review I4); the item has its own words.
        // (22 reopened screenshots: nearest-rank p90 is the 20th, 20 days.)
        let habit = "You usually stop opening screenshots after 20 days.";
        let n = row.items.len();
        assert_eq!(
            row.reason,
            format!(
                "You usually stop opening screenshots in Documents after 20 days. \
                 These {n} haven't been opened in that time."
            )
        );
        assert!(!row.reason.contains("You last opened it"), "{}", row.reason);
        assert_eq!(row.top_evidence.source, "Spotlight");
        assert_eq!(row.top_evidence.claim, habit);
        assert!(row
            .evidence
            .iter()
            .any(|e| e.claim == "Content checked on this Mac"));
        // One evidence line per claim, not per file.
        assert!(row.evidence.len() <= 3, "{:?}", row.evidence);
        assert_eq!(row.confidence, Confidence::High);
        assert_eq!(row.safety, grain_core::safety::Safety::Review);
        assert!(row.items.iter().all(|it| !it.ticked));
        let item = row
            .items
            .iter()
            .find(|it| it.target == ItemTarget::Node(old))
            .unwrap();
        assert_eq!(item.times_opened, Some(1));
        assert_eq!(item.last_used, Some(days_ago(120)));
        assert_eq!(
            item.reason.as_deref(),
            Some("You usually stop opening screenshots after 20 days. You last opened it 4 months ago.")
        );
        assert_eq!(o.smart.use_counts.get(&old), Some(&1));
        // Items in score order (older, larger first).
        let f = &o.smart.findings[0];
        assert_eq!(f.rule_id, "smart.screenshots");
    }

    #[test]
    fn last_opened_fallback_suggests_at_most_medium() {
        // Spotlight off: every file read by the fallback.
        let mut specs: Vec<Spec> = (0..20)
            .map(|i| {
                shot(
                    &format!("Documents/Screenshot h{i}.png"),
                    from_disk(400, Some(400 - (i + 1))),
                    clean_image(),
                )
            })
            .collect();
        let old = "Documents/Screenshot 2026-05-01 at 09.00.00.png";
        specs.push(shot(old, from_disk(150, Some(120)), clean_image()));
        // Neither date: unknown, never suggested.
        let bare = "Documents/Screenshot bare.png";
        specs.push(shot(
            bare,
            Usage {
                fallback: true,
                ..Usage::default()
            },
            clean_image(),
        ));
        let w = World::new(specs);
        let o = w.run(&w.learning(), &w.overrides());
        let row = o.row("smart.screenshots").expect("a screenshots row");
        assert_eq!(row.confidence, Confidence::Medium);
        assert_eq!(row.top_evidence.source, grain_core::suggest::LAST_OPENED);
        assert!(
            row.reason.contains("haven't been opened in that time")
                || row.reason.contains("hasn't been opened in that time"),
            "{}",
            row.reason
        );
        assert!(
            !row.evidence
                .iter()
                .any(|e| e.source == grain_core::suggest::USAGE_BASELINE),
            "no High baseline line: {:?}",
            row.evidence
        );
        let id = o.node(old);
        let item = row
            .items
            .iter()
            .find(|it| it.target == ItemTarget::Node(id))
            .expect("the old screenshot is suggested");
        // The fallback has no count: "times opened" is unknown, never 0
        // ("never opened") and never a guess.
        assert_eq!(item.times_opened, None);
        assert!(item
            .reason
            .as_deref()
            .unwrap_or("")
            .contains("You last opened it"));
        assert_eq!(item.last_used, Some(days_ago(120)));
        assert!(!o.suggested().contains(&o.node(bare)));
    }

    // ------------------------------------------- fixed-rule floor (M5)
    // Spotlight off, no learned windows (design 2026-11-29).

    fn ai_img(rel: &str, usage: Usage) -> Spec {
        spec(rel, usage, clean_image())
    }

    /// Five AI images opened recently: the kind records use, no window.
    fn ai_recorded() -> Vec<Spec> {
        (0..5)
            .map(|i| {
                ai_img(
                    &format!("Downloads/ChatGPT Image r{i}.png"),
                    from_disk(20, Some(10)),
                )
            })
            .collect()
    }

    fn row_nodes(row: &Suggestion) -> HashSet<NodeId> {
        row.items
            .iter()
            .filter_map(|it| match it.target {
                ItemTarget::Node(id) => Some(id),
                ItemTarget::Command(_) => None,
            })
            .collect()
    }

    #[test]
    fn spotlight_off_ai_images_row() {
        let mut specs = ai_recorded();
        let old: Vec<String> = [61, 100, 150, 200, 250, 280]
            .iter()
            .map(|d| format!("Downloads/ChatGPT Image o{d}.png"))
            .collect();
        for (rel, d) in old.iter().zip([61, 100, 150, 200, 250, 280]) {
            specs.push(ai_img(rel, from_disk(d, None)));
        }
        let w = World::new(specs);
        let o = w.run(&w.learning(), &w.overrides());
        let row = o.row("smart.ai_images").expect("an AI images row");
        let want: HashSet<NodeId> = old.iter().map(|r| o.node(r)).collect();
        assert_eq!(row_nodes(row), want);
        assert_eq!(row.confidence, Confidence::Medium);
        assert!(
            row.reason
                .starts_with("Grain suggests AI images it hasn't seen opened in 60 days."),
            "{}",
            row.reason
        );
        assert!(
            row.reason
                .contains("haven't been seen opened since they arrived"),
            "{}",
            row.reason
        );
    }

    #[test]
    fn spotlight_off_screenshots_row() {
        let mut specs: Vec<Spec> = (0..5)
            .map(|i| {
                shot(
                    &format!("Documents/Screenshot r{i}.png"),
                    from_disk(20, Some(10)),
                    clean_image(),
                )
            })
            .collect();
        specs.push(shot(
            "Documents/Screenshot a.png",
            from_disk(400, Some(31)),
            clean_image(),
        ));
        specs.push(shot(
            "Documents/Screenshot b.png",
            from_disk(400, Some(60)),
            clean_image(),
        ));
        let w = World::new(specs);
        let o = w.run(&w.learning(), &w.overrides());
        let row = o.row("smart.screenshots").expect("a screenshots row");
        assert_eq!(row.items.len(), 2);
        assert!(
            row.reason
                .starts_with("Grain suggests screenshots it hasn't seen opened in 30 days."),
            "{}",
            row.reason
        );
    }

    #[test]
    fn spotlight_off_installers_row() {
        let mut tool = spec("Downloads/Tool.dmg", from_disk(31, None), None);
        tool.usage.where_from = Some("https://example.com/Tool.dmg".into());
        // No download source: Unknown, never suggested (ruling F9).
        let mine = spec("Downloads/Mine.dmg", from_disk(31, None), None);
        let w = World::new(vec![tool, mine]);
        let o = w.run(&w.learning(), &w.overrides());
        let row = o.row("smart.installers_used").expect("an installers row");
        assert_eq!(row.items.len(), 1);
        assert_eq!(
            row.items[0].reason.as_deref(),
            Some("Downloaded 1 month ago. Grain hasn't seen it opened.")
        );
        assert!(!o.suggested().contains(&o.node("Downloads/Mine.dmg")));
        assert!(o.needs("Downloads/Mine.dmg"));
    }

    #[test]
    fn spotlight_off_large_download_joins_downloads_row() {
        let mut specs: Vec<Spec> = (0..5)
            .map(|i| {
                spec(
                    &format!("Downloads/r{i}.mkv"),
                    from_disk(20, Some(10)),
                    None,
                )
            })
            .collect();
        let mut big = spec(
            "Downloads/movie.mkv",
            from_disk(200, Some(91)),
            metadata_read(),
        );
        big.bytes = 100_000_000;
        specs.push(big);
        let w = World::new(specs);
        let o = w.run(&w.learning(), &w.overrides());
        let row = o.row("smart.downloads_unopened").expect("a downloads row");
        assert!(row_nodes(row).contains(&o.node("Downloads/movie.mkv")));
    }

    #[test]
    fn floor_keeps_every_exclusion() {
        let mut specs = ai_recorded();
        let ok = "Downloads/ChatGPT Image ok.png";
        specs.push(ai_img(ok, from_disk(200, None)));
        let mut renamed = ai_img("Downloads/logo.png", from_disk(200, None));
        renamed.meta.ai_source = true;
        specs.push(renamed);
        let mut tagged = ai_img("Downloads/ChatGPT Image t.png", from_disk(200, None));
        tagged.meta.tags = vec!["Red".into()];
        specs.push(tagged);
        specs.push(ai_img(
            "Downloads/Art/ChatGPT Image f.png",
            from_disk(200, None),
        ));
        let kept = "Downloads/ChatGPT Image k.png";
        specs.push(ai_img(kept, from_disk(200, None)));
        let id = "Downloads/ChatGPT Image id.png";
        specs.push(spec(
            id,
            from_disk(200, None),
            text(&format!("Ref {}", aadhaar())),
        ));
        let w = World::new(specs);
        let mut ov = w.overrides();
        let o = w.run(&w.learning(), &ov);
        let n = o.index.node(o.node(kept));
        ov.keep(&ItemKey {
            path: full(kept),
            inode: n.inode,
        });
        let o = w.run(&w.learning(), &ov);
        let got = o.suggested();
        assert!(
            got.contains(&o.node(ok)),
            "the fixture suggests a plain one"
        );
        for rel in [
            "Downloads/logo.png",
            "Downloads/ChatGPT Image t.png",
            "Downloads/Art/ChatGPT Image f.png",
            kept,
            id,
        ] {
            assert!(!got.contains(&o.node(rel)), "{rel} must not be suggested");
        }
        assert!(o.protected().contains(&o.node(id)));
    }

    fn ai_group() -> GroupKey {
        GroupKey {
            kind: KindGroup::AiImages,
            folder: full("Downloads"),
        }
    }

    #[test]
    fn keep_stretches_the_floor() {
        let mut specs = ai_recorded();
        let a = "Downloads/ChatGPT Image a.png";
        let b = "Downloads/ChatGPT Image b.png";
        specs.push(ai_img(a, from_disk(80, None)));
        specs.push(ai_img(b, from_disk(130, None)));
        let w = World::new(specs);
        let mut learning = w.learning();
        let o = w.run(&learning, &w.overrides());
        assert_eq!(o.row("smart.ai_images").unwrap().items.len(), 2);
        // One Keep: 0.8, the floor becomes 75 days.
        learning.record(&ai_group(), Decision::Keep);
        let o = w.run(&learning, &w.overrides());
        let row = o.row("smart.ai_images").unwrap();
        assert_eq!(row.items.len(), 2);
        assert!(row.reason.contains("in 75 days."), "{}", row.reason);
        // Three Keeps: 0.512, 117 days.
        learning.record(&ai_group(), Decision::Keep);
        learning.record(&ai_group(), Decision::Keep);
        let o = w.run(&learning, &w.overrides());
        let row = o.row("smart.ai_images").unwrap();
        assert_eq!(row_nodes(row), HashSet::from([o.node(b)]));
        assert!(row.reason.contains("in 117 days."), "{}", row.reason);
    }

    #[test]
    fn trash_never_shortens_the_floor() {
        let mut specs = ai_recorded();
        let young = "Downloads/ChatGPT Image y.png";
        let old = "Downloads/ChatGPT Image o.png";
        specs.push(ai_img(young, from_disk(50, None)));
        specs.push(ai_img(old, from_disk(61, None)));
        let w = World::new(specs);
        let mut learning = w.learning();
        for _ in 0..3 {
            learning.record(&ai_group(), Decision::Trash);
        }
        let o = w.run(&learning, &w.overrides());
        let row = o.row("smart.ai_images").unwrap();
        assert_eq!(row_nodes(row), HashSet::from([o.node(old)]));
        assert!(row.reason.contains("in 60 days."), "{}", row.reason);
    }

    #[test]
    fn hidden_beats_stretch() {
        let mut specs = ai_recorded();
        specs.push(ai_img(
            "Downloads/ChatGPT Image z.png",
            from_disk(300, None),
        ));
        let w = World::new(specs);
        let mut learning = w.learning();
        for _ in 0..4 {
            learning.record(&ai_group(), Decision::Keep);
        }
        let o = w.run(&learning, &w.overrides());
        assert!(o.row("smart.ai_images").is_none());
    }

    #[test]
    fn mixed_kind_floor_row_says_only_what_grain_saw() {
        // A PDF and a JPG in Downloads, both never opened, both on the
        // 90-day floor: no habit, no "180 days" (final review I1).
        let mut specs = Vec::new();
        for i in 0..5 {
            specs.push(spec(
                &format!("Downloads/r{i}.pdf"),
                from_disk(20, Some(10)),
                text("hi"),
            ));
            specs.push(spec(
                &format!("Downloads/r{i}.jpg"),
                from_disk(20, Some(10)),
                clean_image(),
            ));
        }
        specs.push(spec("Downloads/old.pdf", from_disk(120, None), text("hi")));
        specs.push(spec(
            "Downloads/old.jpg",
            from_disk(120, None),
            clean_image(),
        ));
        let w = World::new(specs);
        let o = w.run(&w.learning(), &w.overrides());
        let row = o.row("smart.downloads_unopened").expect("a downloads row");
        assert_eq!(row.items.len(), 2);
        assert!(!row.reason.contains("You open"), "{}", row.reason);
        assert!(!row.reason.contains("180"), "{}", row.reason);
        assert!(row.reason.contains("seen opened"), "{}", row.reason);
    }

    #[test]
    fn split_stretch_row_quotes_no_wrong_wait() {
        // Screenshots in Documents and on the Desktop, one Keep on the
        // Desktop group only: floors of 30 and 38 days (final review I1).
        let mut specs: Vec<Spec> = (0..5)
            .map(|i| {
                shot(
                    &format!("Documents/Screenshot r{i}.png"),
                    from_disk(20, Some(10)),
                    clean_image(),
                )
            })
            .collect();
        specs.push(shot(
            "Documents/Screenshot a.png",
            from_disk(200, None),
            clean_image(),
        ));
        specs.push(shot(
            "Desktop/Screenshot b.png",
            from_disk(200, None),
            clean_image(),
        ));
        let w = World::new(specs);
        let mut learning = w.learning();
        learning.record(
            &GroupKey {
                kind: KindGroup::Screenshots,
                folder: full("Desktop"),
            },
            Decision::Keep,
        );
        let o = w.run(&learning, &w.overrides());
        let row = o.row("smart.screenshots").expect("a screenshots row");
        assert_eq!(row.items.len(), 2);
        assert!(!row.reason.contains("180"), "{}", row.reason);
        assert!(row.reason.contains("seen opened"), "{}", row.reason);
    }

    #[test]
    fn installers_used_replaces_installers_old() {
        let dl = |rel: &str, u: Usage| {
            let mut s = spec(rel, u, None);
            s.usage.where_from = Some(format!(
                "https://example.com/{}",
                rel.rsplit('/').next().unwrap()
            ));
            s
        };
        let specs = vec![
            dl("Downloads/Tool.dmg", opened(420, &[400])),
            dl("Downloads/Fresh.pkg", opened(420, &[10])),
            dl("Desktop/Tool.dmg", opened(420, &[400])),
            // No download source: Unknown, never suggested (ruling F9).
            spec("Downloads/Mine.dmg", opened(420, &[400]), None),
        ];
        // Fixed-rule floor (design 2026-11-29): an installer in Downloads
        // waits 30 days with no proof that its kind records use, so four
        // installers are enough. Fresh.pkg was opened 10 days ago: too soon.
        let w = World::new(specs.clone());
        let o = w.run(&w.learning(), &w.overrides());
        let row = o.row("smart.installers_used").expect("an installers row");
        assert_eq!(row.items.len(), 1);
        assert_eq!(
            row.items[0].target,
            ItemTarget::Node(o.node("Downloads/Tool.dmg"))
        );
        // A fifth, used recently (too young to suggest), changes nothing.
        let mut specs = specs;
        specs.push(dl("Downloads/Other.pkg", opened(30, &[20])));
        let w = World::new(specs);
        let o = w.run(&w.learning(), &w.overrides());
        assert!(o.rules.rules.iter().all(|r| r.id != "installers.old"));
        let row = o.row("smart.installers_used").expect("an installers row");
        assert_eq!(row.title, "Installers you already used");
        let nodes: Vec<NodeId> = row
            .items
            .iter()
            .filter_map(|it| match it.target {
                ItemTarget::Node(id) => Some(id),
                ItemTarget::Command(_) => None,
            })
            .collect();
        assert_eq!(nodes, [o.node("Downloads/Tool.dmg")]);
        // A fallback window and no content read: Medium at most.
        assert_eq!(row.confidence, Confidence::Medium);
        assert!(o.needs("Downloads/Mine.dmg"));
    }

    #[test]
    fn downloads_videos_is_gone() {
        let set = rules::load(builtin(), None);
        assert!(set.rules.iter().all(|r| r.id != "downloads.videos"));
        // An old video in Downloads with no usage is not offered by anything.
        let w = World::new(vec![spec(
            "Downloads/talk.mp4",
            Usage::default(),
            metadata_read(),
        )]);
        let o = w.run(&w.learning(), &w.overrides());
        assert!(o.suggested().is_empty());
        // A video unused for over a year, with history, is a smart item.
        let mut specs: Vec<Spec> = (0..20)
            .map(|i| {
                spec(
                    &format!("Movies/h{i}.mov"),
                    opened(800, &[800 - (i + 1)]),
                    metadata_read(),
                )
            })
            .collect();
        specs.push(spec(
            "Movies/old talk.mov",
            opened(800, &[500]),
            metadata_read(),
        ));
        specs.push(spec(
            "Movies/recent.mov",
            opened(800, &[200]),
            metadata_read(),
        ));
        let w = World::new(specs);
        let o = w.run(&w.learning(), &w.overrides());
        let row = o.row("smart.videos_unwatched").expect("a videos row");
        let ids: HashSet<NodeId> = row
            .items
            .iter()
            .filter_map(|it| match it.target {
                ItemTarget::Node(id) => Some(id),
                ItemTarget::Command(_) => None,
            })
            .collect();
        assert!(ids.contains(&o.node("Movies/old talk.mov")));
        assert!(!ids.contains(&o.node("Movies/recent.mov")));
    }

    #[test]
    fn a_renamed_file_is_rejudged() {
        let mut base = downloads_history();
        // Collected as notes.pdf (clean); renamed to passport.pdf since.
        let mut renamed = spec("Downloads/notes.pdf", never(350), text("hello"));
        renamed.tree_rel = Some("Downloads/Passport Number.pdf".into());
        base.push(renamed);
        // Edited since it was read: a new mtime.
        let mut edited = spec("Downloads/report.pdf", never(350), text("hello"));
        edited.edited = true;
        base.push(edited);
        let control = spec("Downloads/clean.pdf", never(350), text("hello"));
        base.push(control);
        let w = World::new(base.clone());
        let o = w.run(&w.learning(), &w.overrides());
        let items = o.smart_items();
        assert!(items.contains(&o.node("Downloads/clean.pdf")));
        let renamed_node = o.node("Downloads/Passport Number.pdf");
        assert!(!items.contains(&renamed_node));
        assert!(!o.suggested().contains(&renamed_node));
        assert!(!items.contains(&o.node("Downloads/report.pdf")));
        assert!(!o.suggested().contains(&o.node("Downloads/report.pdf")));
        // Collected again under its new name (pass 1 drops the content
        // read under the old one), it is protected by its name.
        let mut again = base;
        let at = again
            .iter()
            .position(|s| s.rel == "Downloads/notes.pdf")
            .unwrap();
        again[at] = spec("Downloads/Passport Number.pdf", never(350), text("hello"));
        let w = World::new(again);
        let o = w.run(&w.learning(), &w.overrides());
        let node = o.node("Downloads/Passport Number.pdf");
        assert!(o.protected().contains(&node));
        assert!(!o.suggested().contains(&node));
    }

    #[test]
    fn rule_findings_drop_protected_user_files() {
        let mut specs = vec![
            spec(
                "Downloads/statement.pdf",
                opened(10, &[1, 2, 3]),
                text("Account Statement"),
            ),
            spec("Downloads/fine.pdf", opened(10, &[1, 2, 3]), text("hello")),
            spec("Downloads/notyet.pdf", opened(10, &[1, 2, 3]), None),
        ];
        specs[0].bytes = 5 * KB;
        let mut w = World::new(specs);
        w.bare.push("Downloads/unknown.pdf".into());
        w.user_pack = Some(PDF_PACK.to_string());
        let o = w.run(&w.learning(), &w.overrides());
        let junk = o.junk();
        let statement = o.node("Downloads/statement.pdf");
        assert!(!junk.contains(&statement));
        assert!(!o.suggested().contains(&statement));
        assert_eq!(
            o.rule_protected
                .iter()
                .map(|p| (p.node, p.category))
                .collect::<Vec<_>>(),
            [(statement, SensitiveCategory::Financial)]
        );
        assert!(o.rule_protected[0]
            .reason
            .starts_with("Looks like a financial record"));
        // Judged No: kept. Unknown with features: dropped. No features at
        // all: left as 3a found it.
        assert!(junk.contains(&o.node("Downloads/fine.pdf")));
        assert!(!junk.contains(&o.node("Downloads/notyet.pdf")));
        assert!(junk.contains(&o.node("Downloads/unknown.pdf")));
        let row = o.row("mine.pdfs").unwrap();
        assert_eq!(row.items.len(), 2);
    }

    #[test]
    fn hidden_group_produces_nothing() {
        let mut specs = screenshot_history();
        specs.push(shot(
            "Documents/Screenshot keep.png",
            opened(150, &[120]),
            clean_image(),
        ));
        specs.push(shot(
            "Documents/Screenshot unread.png",
            opened(150, &[120]),
            None,
        ));
        let w = World::new(specs);
        let mut learning = w.learning();
        let g = GroupKey {
            kind: KindGroup::Screenshots,
            folder: full("Documents"),
        };
        for _ in 0..3 {
            learning.record(&g, Decision::Keep);
        }
        let o = w.run(&learning, &w.overrides());
        assert!(
            o.row("smart.screenshots").is_some(),
            "0.512 is still visible"
        );
        learning.record(&g, Decision::Keep);
        let o = w.run(&learning, &w.overrides());
        assert!(o.smart.findings.is_empty());
        assert!(o.smart.protected.is_empty());
        assert!(o.smart.needs_content.is_empty());
        assert!(o.row("smart.screenshots").is_none());
        // Off, learning is neutral and the group is back.
        learning.set_enabled(false);
        let o = w.run(&learning, &w.overrides());
        assert!(o.row("smart.screenshots").is_some());
    }

    #[test]
    fn icloud_items_say_they_leave_other_devices() {
        let mut specs = screenshot_history();
        let mut synced = shot(
            "Documents/Screenshot synced.png",
            opened(150, &[120]),
            clean_image(),
        );
        synced.meta.icloud = true;
        specs.push(synced);
        let w = World::new(specs);
        let o = w.run(&w.learning(), &w.overrides());
        let row = o.row("smart.screenshots").unwrap();
        assert!(
            row.consequence.contains(ICLOUD_CONSEQUENCE),
            "{}",
            row.consequence
        );
        assert!(row
            .evidence
            .iter()
            .all(|e| !e.claim.contains(ICLOUD_CONSEQUENCE)));
        assert!(o
            .smart
            .icloud
            .contains(&o.node("Documents/Screenshot synced.png")));
        // Without one, it isn't said.
        let w = World::new(screenshot_history());
        let o = w.run(&w.learning(), &w.overrides());
        let row = o.row("smart.screenshots").unwrap();
        assert!(!row.consequence.contains(ICLOUD_CONSEQUENCE));
    }

    #[test]
    fn one_rule_per_byte_with_3a() {
        let mut specs = downloads_history();
        specs.push(spec("Downloads/never.pdf", never(350), text("hello")));
        specs.push(spec("Downloads/never.dat", never(350), text("hello")));
        let mut w = World::new(specs);
        w.user_pack = Some(PDF_PACK.to_string());
        let o = w.run(&w.learning(), &w.overrides());
        let items = o.smart_items();
        // The 3a rule owns the PDFs; the smart group takes the rest.
        assert!(!items.contains(&o.node("Downloads/never.pdf")));
        assert!(items.contains(&o.node("Downloads/never.dat")));
        assert!(o.claimed.contains(&o.node("Downloads/never.pdf")));
        let mut seen = HashSet::new();
        for s in &o.suggestions {
            for it in &s.items {
                if let ItemTarget::Node(id) = it.target {
                    assert!(
                        seen.insert(id),
                        "{} is in two rows",
                        o.index.display_path(id)
                    );
                }
            }
        }
        // Without the 3a rule, the smart group has it.
        let mut w2 = World::new(w.specs.clone());
        w2.user_pack = None;
        let o = w2.run(&w2.learning(), &w2.overrides());
        assert!(o.smart_items().contains(&o.node("Downloads/never.pdf")));
        let row = o.row("smart.downloads_unopened").unwrap();
        assert_eq!(row.confidence, Confidence::Medium);
        assert!(
            row.reason.contains("since it arrived") || row.reason.contains("since they arrived"),
            "{}",
            row.reason
        );
        let never = o.node("Downloads/never.pdf");
        let item = row
            .items
            .iter()
            .find(|it| it.target == ItemTarget::Node(never))
            .unwrap();
        assert_eq!(item.times_opened, Some(0));
    }

    #[test]
    fn not_sensitive_releases_that_version_only() {
        let mut specs = downloads_history();
        specs.push(spec(
            "Downloads/invoice.pdf",
            never(350),
            text("an invoice"),
        ));
        let w = World::new(specs);
        let o = w.run(&w.learning(), &w.overrides());
        let id = o.node("Downloads/invoice.pdf");
        assert!(o.protected().contains(&id));
        let f = o
            .store
            .iter()
            .find(|f| f.path == full("Downloads/invoice.pdf"))
            .unwrap();
        let mut ov = w.overrides();
        let key = ItemKey {
            path: f.path.clone(),
            inode: f.key.inode,
        };
        // Marked for another version: still protected.
        ov.mark_not_sensitive(&key, f.key.mtime + 1, f.key.size);
        let o2 = w.run(&w.learning(), &ov);
        assert!(o2.protected().contains(&id));
        ov.mark_not_sensitive(&key, f.key.mtime, f.key.size);
        let o3 = w.run(&w.learning(), &ov);
        assert!(!o3.protected().contains(&id));
        assert!(o3.smart_items().contains(&id));
    }

    #[test]
    fn rules_turned_off_produce_nothing() {
        let mut specs = screenshot_history();
        specs.push(shot(
            "Documents/Screenshot x.png",
            opened(150, &[120]),
            clean_image(),
        ));
        let w = World::new(specs);
        let mut ov = w.overrides();
        ov.set_rule("smart.screenshots", false);
        let o = w.run(&w.learning(), &ov);
        assert!(o.smart.findings.is_empty());
        assert!(o.smart.protected.is_empty() && o.smart.needs_content.is_empty());
    }
}
