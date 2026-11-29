//! Smart suggestions over the FFI (stage 3b Task 7): ingest from the
//! relevance passes, smart rows in Suggestions, "Probably important to
//! you", "Not sensitive" and learning, against fixture trees whose features
//! are handed over as Swift's passes would. Run with the `test-hooks`
//! feature: `cargo test -p grain-ffi --features test-hooks --test
//! relevance`.
//!
//! Nothing here touches the real disk outside the fixtures, and nothing
//! runs Spotlight: the features are made up by the tests.

use grain_core::testkit::Fixture;
use grain_ffi::{
    CategoryRec, ContentRec, Engine, EngineConfig, FfiError, FileKeyRec, FileUsageRec, JunkTier,
    KindRec, MetaRec, TextHitsRec, TrashedItem, UsageRec, VisionRec,
};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

const DAY: i64 = 86_400;
const SMART_SHOTS: &str = "smart.screenshots";

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

fn days_ago(n: i64) -> i64 {
    now() - n * DAY
}

/// Added `added` days ago and opened on each of `used` (days ago).
fn opened(added: i64, used: &[i64]) -> UsageRec {
    UsageRec {
        last_used: used.iter().min().map(|&d| days_ago(d)),
        use_count: Some(used.len() as u32),
        used_dates: used.iter().map(|&d| days_ago(d)).collect(),
        date_added: Some(days_ago(added)),
        where_from: None,
        fallback: false,
    }
}

/// The last-opened fallback's reading (Spotlight off): last opened `last`
/// days ago, created `added` days ago, no count and no history.
fn from_disk(added: i64, last: i64) -> UsageRec {
    UsageRec {
        last_used: Some(days_ago(last)),
        date_added: Some(days_ago(added)),
        fallback: true,
        ..UsageRec::default()
    }
}

fn shot_meta() -> MetaRec {
    MetaRec {
        content_type: "public.png".into(),
        is_screen_capture: true,
        ..MetaRec::default()
    }
}

/// Vision read it: no document, no face, no text of note.
fn clean_image() -> ContentRec {
    ContentRec {
        vision: Some(VisionRec::default()),
        readable: true,
        ..ContentRec::default()
    }
}

/// Vision read a bank statement in it.
fn statement_image() -> ContentRec {
    ContentRec {
        vision: Some(VisionRec {
            document: false,
            faces: 0,
            text_hits: TextHitsRec {
                strong_terms: vec![CategoryRec::Financial],
                ..TextHitsRec::default()
            },
        }),
        readable: true,
        ..ContentRec::default()
    }
}

/// One file the test hands over: where, what Spotlight says, and what pass
/// 2 reads from it (`None`: not read).
struct Spec {
    rel: String,
    usage: UsageRec,
    meta: MetaRec,
    content: Option<ContentRec>,
}

fn shot(rel: &str, usage: UsageRec, content: Option<ContentRec>) -> Spec {
    Spec {
        rel: rel.into(),
        usage,
        meta: shot_meta(),
        content,
    }
}

/// 20 screenshots in `~/Documents` reopened 1…20 days after being added
/// 400 days ago: a window of 18 days, so anything unused for 36 days is
/// past it.
fn history() -> Vec<Spec> {
    (0..20)
        .map(|i| {
            shot(
                &format!("Documents/Screenshot h{i:02}.png"),
                opened(400, &[400 - (i + 1)]),
                Some(clean_image()),
            )
        })
        .collect()
}

/// A fixture home (the engine's home is its root) with a file for every
/// spec, its snapshot loaded.
struct World {
    f: Fixture,
    _data: tempfile::TempDir,
    data_path: std::path::PathBuf,
    engine: Arc<Engine>,
}

impl World {
    fn new(specs: &[Spec], extra: &[&str]) -> World {
        let mut f = Fixture::new_in(Path::new(env!("CARGO_TARGET_TMPDIR")));
        for s in specs {
            f.file(&s.rel, 4_096);
        }
        for e in extra {
            f.file(e, 4_096);
        }
        let data = tempfile::tempdir().unwrap();
        let result = grain_core::scan::scan(
            &grain_core::scan::ScanOptions::new(f.root()),
            &grain_core::scan::NoProgress,
            &grain_core::scan::CancelToken::new(),
        )
        .unwrap();
        grain_core::index::snapshot::save(
            &result.index,
            7,
            &data.path().join("snapshots/fixture.bin"),
        )
        .unwrap();
        let tools = data.path().join("no-tools");
        std::fs::create_dir_all(&tools).unwrap();
        let engine = Engine::new(EngineConfig {
            data_dir: Some(data.path().to_string_lossy().into_owned()),
            fixture_root: Some(f.root().to_string_lossy().into_owned()),
            tool_path: Some(tools.to_string_lossy().into_owned()),
            demo: false,
        })
        .unwrap();
        engine
            .debug_set_home(Some(f.root().to_string_lossy().into_owned()))
            .unwrap();
        engine.debug_assume_writable().unwrap();
        engine.load_snapshot().unwrap().expect("a snapshot");
        let data_path = data.path().to_path_buf();
        World {
            f,
            _data: data,
            data_path,
            engine,
        }
    }

    fn path(&self, rel: &str) -> String {
        format!("{}/{rel}", self.f.root().to_string_lossy())
    }

    fn key(&self, rel: &str) -> FileKeyRec {
        let m = std::fs::metadata(self.path(rel)).unwrap();
        FileKeyRec {
            dev: m.dev(),
            inode: m.ino(),
            mtime: m.mtime(),
            size: m.len(),
        }
    }

    fn rec(&self, s: &Spec) -> FileUsageRec {
        FileUsageRec {
            key: self.key(&s.rel),
            path: self.path(&s.rel),
            name: s.rel.rsplit('/').next().unwrap().to_string(),
            usage: s.usage.clone(),
            meta: s.meta.clone(),
        }
    }

    /// Pass 1 over `specs`, then pass 2's results for those with content:
    /// what `needs_content` asks for afterwards.
    fn ingest(&self, specs: &[Spec]) -> Vec<grain_ffi::ContentRequest> {
        let e = &self.engine;
        e.relevance_scope("~/Desktop".into(), vec!["~/Downloads".into()])
            .unwrap();
        let recs: Vec<FileUsageRec> = specs.iter().map(|s| self.rec(s)).collect();
        for batch in recs.chunks(7) {
            e.put_usage(batch.to_vec()).unwrap();
        }
        e.end_usage_pass().unwrap();
        for s in specs {
            if let Some(c) = &s.content {
                e.put_content(self.key(&s.rel), c.clone()).unwrap();
            }
        }
        e.needs_content(1_000).unwrap()
    }

    fn row(&self, rule: &str) -> Option<grain_ffi::SuggestionRow> {
        self.engine
            .suggestions()
            .unwrap()
            .rows
            .into_iter()
            .find(|r| r.id.starts_with(&format!("{rule}:")))
    }

    fn items(&self, rule: &str) -> Vec<grain_ffi::DetailItem> {
        match self.row(rule) {
            Some(r) => self.engine.suggestion_detail(r.id).unwrap().items,
            None => Vec::new(),
        }
    }

    fn documents(&self) -> String {
        self.path("Documents")
    }
}

#[test]
fn put_usage_drops_stale_paths() {
    let specs = vec![
        shot("Documents/a.png", opened(100, &[90]), None),
        shot("Documents/b.png", opened(100, &[90]), None),
    ];
    let w = World::new(&specs, &[]);
    let e = &w.engine;
    let good = w.rec(&specs[0]);
    // The same path, another inode: Spotlight's answer is about a file that
    // was replaced since the scan.
    let mut replaced = w.rec(&specs[1]);
    replaced.key.inode += 1_000_000;
    // A path the index doesn't have.
    let mut gone = w.rec(&specs[0]);
    gone.path = w.path("Documents/gone.png");
    gone.name = "gone.png".into();
    // A folder is never a file's record.
    let mut folder = w.rec(&specs[0]);
    folder.path = w.documents();
    folder.name = "Documents".into();
    e.put_usage(vec![good, replaced, gone, folder]).unwrap();
    e.end_usage_pass().unwrap();
    assert_eq!(e.debug_relevance_files().unwrap(), 1);
    // The store was saved once, 0600.
    let file = w.data_path.join("relevance.v1.bin");
    let mode = std::fs::metadata(&file).unwrap().mode() & 0o777;
    assert_eq!(mode, 0o600);
}

#[test]
fn needs_content_lists_only_candidates_newest_first() {
    let mut specs = history();
    specs.push(shot(
        "Documents/Screenshot c1.png",
        opened(300, &[290]),
        None,
    ));
    specs.push(shot(
        "Documents/Screenshot c2.png",
        opened(200, &[190]),
        None,
    ));
    specs.push(shot(
        "Documents/Screenshot c3.png",
        opened(100, &[90]),
        None,
    ));
    // Opened yesterday: not past its window, never read.
    specs.push(shot("Documents/Screenshot r.png", opened(10, &[1]), None));
    let w = World::new(&specs, &[]);
    let asked = w.ingest(&specs);
    let paths: Vec<&str> = asked.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(
        paths,
        vec![
            w.path("Documents/Screenshot c3.png"),
            w.path("Documents/Screenshot c2.png"),
            w.path("Documents/Screenshot c1.png"),
        ],
        "{asked:?}"
    );
    assert!(asked.iter().all(|r| r.kind == KindRec::Screenshots));
    assert_eq!(asked[0].key, w.key("Documents/Screenshot c3.png"));
    assert_eq!(w.engine.needs_content(2).unwrap().len(), 2, "the limit");
    // The page says how many images are still to read.
    assert_eq!(w.engine.suggestions().unwrap().pending_images, 3);
    // Read and clean: nothing more to ask, and nothing pending.
    for r in &asked {
        w.engine.put_content(r.key, clean_image()).unwrap();
    }
    assert!(w.engine.needs_content(10).unwrap().is_empty());
    assert_eq!(w.engine.suggestions().unwrap().pending_images, 0);
    // A result for a file that changed since it was asked for is ignored.
    let mut stale = asked[0].key;
    stale.mtime += 1;
    w.engine.put_content(stale, statement_image()).unwrap();
    assert!(w.engine.needs_content(10).unwrap().is_empty());
    assert_eq!(w.engine.suggestions().unwrap().protected_count, 0);
}

#[test]
fn text_hits_finds_a_luhn_card_and_keeps_no_text() {
    let specs = vec![shot("Documents/card.png", opened(100, &[90]), None)];
    let w = World::new(&specs, &[]);
    let e = &w.engine;
    let hits = e
        .text_hits("Card number 4111 1111 1111 1111, expires 12/29".into())
        .unwrap();
    assert!(hits.validated.contains(&CategoryRec::Financial), "{hits:?}");
    // A number that fails Luhn validates nothing.
    let none = e.text_hits("Order 4111 1111 1111 1112".into()).unwrap();
    assert!(none.validated.is_empty(), "{none:?}");
    // Only categories travel: the store holds no text.
    w.ingest(&specs);
    e.put_content(
        w.key("Documents/card.png"),
        ContentRec {
            text_hits: Some(hits),
            vision: Some(VisionRec::default()),
            readable: true,
            ..ContentRec::default()
        },
    )
    .unwrap();
    e.debug_flush_relevance().unwrap();
    let bytes = std::fs::read(w.data_path.join("relevance.v1.bin")).unwrap();
    for needle in [&b"4111"[..], b"Card number", b"expires"] {
        assert!(
            !bytes.windows(needle.len()).any(|x| x == needle),
            "{:?} in the store",
            String::from_utf8_lossy(needle)
        );
    }
}

#[test]
fn zip_member_names_are_never_stored() {
    // Final review I9: only what the names say is kept.
    let specs = vec![shot("Downloads/backup.zip", opened(100, &[90]), None)];
    let w = World::new(&specs, &[]);
    let e = &w.engine;
    w.ingest(&specs);
    e.put_content(
        w.key("Downloads/backup.zip"),
        ContentRec {
            archive_names: Some(vec![
                "Trip/Passport_scan_ZEBRA77.jpg".into(),
                "Trip/notes-QUOKKA11.txt".into(),
            ]),
            readable: true,
            ..ContentRec::default()
        },
    )
    .unwrap();
    e.debug_flush_relevance().unwrap();
    let raw = std::fs::read(w.data_path.join("relevance.v1.bin")).unwrap();
    // Magic, version, judging stamp, then the zstd body.
    let body = zstd::decode_all(&raw[14..]).unwrap();
    for bytes in [&raw, &body] {
        for needle in [&b"ZEBRA77"[..], b"QUOKKA11", b"Passport_scan", b"Trip/"] {
            assert!(
                !bytes.windows(needle.len()).any(|x| x == needle),
                "{:?} in the store",
                String::from_utf8_lossy(needle)
            );
        }
    }
    // The check can see strings: the zip's own path is in the body.
    assert!(body
        .windows(b"backup.zip".len())
        .any(|x| x == b"backup.zip"));
}

#[test]
fn smart_rows_join_suggestions_and_totals_once() {
    let mut specs = history();
    for i in 0..3 {
        specs.push(shot(
            &format!("Documents/Screenshot old{i}.png"),
            opened(200, &[150 + i]),
            Some(clean_image()),
        ));
    }
    let w = World::new(&specs, &[]);
    let before = w.engine.suggestions().unwrap();
    assert!(w.row(SMART_SHOTS).is_none(), "no features, no smart rows");
    assert!(w.ingest(&specs).is_empty());
    let after = w.engine.suggestions().unwrap();
    let row = w.row(SMART_SHOTS).expect("the smart row");
    assert_eq!(row.title, "Screenshots you don't go back to");
    assert_eq!(row.safety, grain_ffi::SafetyLevel::Review);
    assert_eq!(row.item_count, 23, "{row:?}");
    // Counted once in "You could free", and never in "Clean N safe items".
    assert_eq!(
        after.totals.reclaimable - before.totals.reclaimable,
        row.reclaimable
    );
    assert_eq!(after.safe_totals, before.safe_totals);
    let detail = w.engine.suggestion_detail(row.id.clone()).unwrap();
    // The row describes its group; each item has its own words (final
    // review I4).
    assert!(
        detail
            .row
            .reason
            .starts_with("You usually stop opening screenshots in Documents after "),
        "{}",
        detail.row.reason
    );
    assert!(
        detail
            .row
            .reason
            .ends_with("These 23 haven't been opened in that time."),
        "{}",
        detail.row.reason
    );
    assert!(detail.items.iter().all(|i| i
        .reason
        .as_deref()
        .is_some_and(|r| r.starts_with("You usually stop opening screenshots after "))));
    let mut paths: Vec<&str> = detail.items.iter().map(|i| i.path.as_str()).collect();
    paths.sort();
    paths.dedup();
    assert_eq!(paths.len(), 23, "each file once");
    assert!(detail.items.iter().all(|i| i.times_opened == Some(1)));
    assert!(detail.items.iter().all(|i| !i.ticked_by_default));
    // Junk files lists it once, under "Gone for good".
    let junk = w.engine.junk_findings().unwrap();
    let hits: Vec<_> = junk
        .iter()
        .flat_map(|g| g.rules.iter().map(move |r| (g.tier, r)))
        .filter(|(_, r)| r.rule_id == SMART_SHOTS)
        .collect();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].0, JunkTier::GoneForGood);
    assert_eq!(hits[0].1.items.len(), 23);
    // Settings › Cleanup counts it.
    let rules = w.engine.rules().unwrap();
    let info = rules.rules.iter().find(|r| r.id == SMART_SHOTS).unwrap();
    assert_eq!(info.item_count, 23);
    // Turned off, the row goes, and the switch still says what it finds.
    w.engine
        .set_rule_enabled(SMART_SHOTS.into(), false)
        .unwrap();
    assert!(w.row(SMART_SHOTS).is_none());
    let info = w
        .engine
        .rules()
        .unwrap()
        .rules
        .into_iter()
        .find(|r| r.id == SMART_SHOTS)
        .unwrap();
    assert_eq!(info.item_count, 23);
}

#[test]
fn last_opened_fallback_rows_are_at_most_medium() {
    let mut specs: Vec<Spec> = (0..20)
        .map(|i| {
            shot(
                &format!("Documents/Screenshot h{i:02}.png"),
                from_disk(400, 400 - (i + 1)),
                Some(clean_image()),
            )
        })
        .collect();
    for i in 0..3 {
        specs.push(shot(
            &format!("Documents/Screenshot old{i}.png"),
            from_disk(200, 150 + i),
            Some(clean_image()),
        ));
    }
    let w = World::new(&specs, &[]);
    assert!(w.ingest(&specs).is_empty());
    let row = w.row(SMART_SHOTS).expect("the smart row");
    assert_eq!(
        row.confidence,
        grain_ffi::ConfidenceLevel::Medium,
        "{row:?}"
    );
    let detail = w.engine.suggestion_detail(row.id.clone()).unwrap();
    assert!(detail
        .row
        .reason
        .starts_with("You usually stop opening screenshots in Documents after "));
    // No count from the fallback: unknown, never "never opened".
    assert!(detail.items.iter().all(|i| i.times_opened.is_none()));
    assert!(detail.items.iter().all(|i| i.last_used.is_some()));
}

#[test]
fn protected_files_are_paged_by_category_50_at_a_time() {
    let mut specs = history();
    for i in 0..120 {
        specs.push(shot(
            &format!("Documents/Screenshot p{i:03}.png"),
            opened(200, &[150]),
            Some(statement_image()),
        ));
    }
    let w = World::new(&specs, &[]);
    w.ingest(&specs);
    let e = &w.engine;
    let cats = e.protected_files().unwrap();
    assert_eq!(cats.len(), 1, "{cats:?}");
    assert_eq!(
        (cats[0].category.as_str(), cats[0].count),
        ("financial", 120)
    );
    assert_eq!(e.suggestions().unwrap().protected_count, 120);
    let first = e.protected_page("financial".into(), 0, 50).unwrap();
    assert_eq!(first.len(), 50);
    assert!(
        first[0].reason.starts_with("Looks like a financial record"),
        "{first:?}"
    );
    assert_eq!(first[0].path, w.path("Documents/Screenshot p000.png"));
    assert_eq!(first[0].name, "Screenshot p000.png");
    assert_eq!(
        e.protected_page("financial".into(), 100, 50).unwrap().len(),
        20
    );
    assert_eq!(
        e.protected_page("financial".into(), 0, 500).unwrap().len(),
        50
    );
    assert_eq!(
        e.protected_page("financial".into(), 0, 0).unwrap().len(),
        50
    );
    assert!(e
        .protected_page("medical".into(), 0, 50)
        .unwrap()
        .is_empty());
    assert!(matches!(
        e.protected_page("nonsense".into(), 0, 50),
        Err(FfiError::NotFound { .. })
    ));
    // None of them is suggested: only the 20 clean ones are.
    let items = w.items(SMART_SHOTS);
    assert_eq!(items.len(), 20);
    assert!(items.iter().all(|i| !i.path.contains("Screenshot p")));
}

#[test]
fn not_sensitive_unprotects_one_file_only() {
    let mut specs = history();
    specs.push(shot(
        "Documents/Screenshot p1.png",
        opened(200, &[150]),
        Some(statement_image()),
    ));
    specs.push(shot(
        "Documents/Screenshot p2.png",
        opened(200, &[150]),
        Some(statement_image()),
    ));
    let w = World::new(&specs, &[]);
    w.ingest(&specs);
    let e = &w.engine;
    let page = e.protected_page("financial".into(), 0, 50).unwrap();
    assert_eq!(page.len(), 2);
    let p1 = page
        .iter()
        .find(|p| p.name == "Screenshot p1.png")
        .unwrap()
        .clone();
    e.mark_not_sensitive(p1.key.clone()).unwrap();
    // It leaves the list at once.
    let page = e.protected_page("financial".into(), 0, 50).unwrap();
    assert_eq!(page.len(), 1);
    assert_eq!(page[0].name, "Screenshot p2.png");
    assert!(e.debug_wait_relevance().unwrap());
    // And is suggested once the background rebuild is in; p2 stays out.
    assert_eq!(e.suggestions().unwrap().protected_count, 1);
    let items = w.items(SMART_SHOTS);
    assert!(items.iter().any(|i| i.path == p1.path), "{items:?}");
    assert!(!items.iter().any(|i| i.path.ends_with("Screenshot p2.png")));
    // Settings lists it, and "Protect again" (or the toast's Undo) takes
    // the mark off: it is protected again (final review I5).
    let listed = e.rules().unwrap().not_sensitive;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].key, p1.key);
    assert_eq!(listed[0].name, "Screenshot p1.png");
    assert!(listed[0].current);
    e.unmark_not_sensitive(p1.key.clone()).unwrap();
    assert!(e.rules().unwrap().not_sensitive.is_empty());
    assert!(e.debug_wait_relevance().unwrap());
    assert_eq!(e.suggestions().unwrap().protected_count, 2);
    let items = w.items(SMART_SHOTS);
    assert!(!items.iter().any(|i| i.path == p1.path), "{items:?}");
    let page = e.protected_page("financial".into(), 0, 50).unwrap();
    assert_eq!(page.len(), 2);
    // Unmarking a file with no mark changes nothing.
    e.unmark_not_sensitive(p1.key.clone()).unwrap();
    // A file that is gone can't be marked.
    let mut gone = p1.key.clone();
    gone.inode += 1_000_000;
    assert!(matches!(
        e.mark_not_sensitive(gone),
        Err(FfiError::NotFound { .. })
    ));
}

#[test]
fn suggestions_stamp_moves_when_a_background_rebuild_installs_a_page() {
    let mut specs = history();
    specs.push(shot(
        "Documents/Screenshot s1.png",
        opened(200, &[150]),
        Some(statement_image()),
    ));
    let w = World::new(&specs, &[]);
    w.ingest(&specs);
    let e = &w.engine;
    assert!(e.debug_wait_relevance().unwrap());
    let s0 = e.suggestions_stamp().unwrap();
    // A page `suggestions()` builds itself (after a Keep) doesn't move it.
    let items = w.items(SMART_SHOTS);
    e.keep(items[0].key.clone()).unwrap();
    e.suggestions().unwrap();
    e.suggestions().unwrap();
    assert_eq!(e.suggestions_stamp().unwrap(), s0);
    // "Not sensitive" rebuilds in the background: the stamp moves once
    // the new page is in, and that page has the file.
    let p = e.protected_page("financial".into(), 0, 50).unwrap()[0].clone();
    e.mark_not_sensitive(p.key.clone()).unwrap();
    assert!(e.debug_wait_relevance().unwrap());
    let s1 = e.suggestions_stamp().unwrap();
    assert!(s1 > s0, "{s1} after {s0}");
    assert!(w.items(SMART_SHOTS).iter().any(|i| i.path == p.path));
    // Nothing new to install: it stays.
    e.suggestions().unwrap();
    assert_eq!(e.suggestions_stamp().unwrap(), s1);
}

#[test]
fn keep_three_times_hides_the_group() {
    let mut specs = history();
    for i in 0..3 {
        specs.push(shot(
            &format!("Documents/Screenshot k{i}.png"),
            opened(200, &[150]),
            Some(clean_image()),
        ));
    }
    let w = World::new(&specs, &[]);
    w.ingest(&specs);
    let e = &w.engine;
    let items = w.items(SMART_SHOTS);
    assert_eq!(items.len(), 23);
    // Three Keeps: 0.512, still shown (without the kept files).
    for it in &items[..3] {
        e.keep(it.key.clone()).unwrap();
    }
    let m = e
        .debug_multiplier(KindRec::Screenshots, w.documents())
        .unwrap();
    assert!((m - 0.512).abs() < 1e-6, "{m}");
    assert_eq!(w.items(SMART_SHOTS).len(), 20);
    // The fourth: 0.4096 < 0.5, the whole group is hidden.
    e.keep(items[3].key.clone()).unwrap();
    assert!(w.row(SMART_SHOTS).is_none());
    // Not now teaches too (× 0.94), and a Keep on a rule-pack item teaches
    // nothing.
    assert!(e.learning_enabled().unwrap());
    e.reset_learning().unwrap();
    assert_eq!(
        e.debug_multiplier(KindRec::Screenshots, w.documents())
            .unwrap(),
        1.0
    );
    let items = w.items(SMART_SHOTS);
    assert_eq!(items.len(), 19);
    e.not_now(items[0].key.clone()).unwrap();
    let m = e
        .debug_multiplier(KindRec::Screenshots, w.documents())
        .unwrap();
    assert!((m - 0.94).abs() < 1e-6, "{m}");
}

#[test]
fn put_back_records_a_put_back() {
    let mut specs = history();
    specs.push(shot(
        "Documents/Screenshot t.png",
        opened(200, &[150]),
        Some(clean_image()),
    ));
    let w = World::new(&specs, &[]);
    w.ingest(&specs);
    let e = &w.engine;
    let item = w
        .items(SMART_SHOTS)
        .into_iter()
        .find(|i| i.name == "Screenshot t.png")
        .unwrap();
    let node = item.node.unwrap();
    let plan = e.plan_trash(vec![node]).unwrap();
    assert!(plan.refused.is_empty(), "{plan:?}");
    let verified = e.verify_target(node).unwrap();
    let trash = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let to = trash.path().join("Screenshot t.png");
    std::fs::rename(&verified.path, &to).unwrap();
    let entries = e
        .record_trashed(vec![TrashedItem {
            node,
            original_path: verified.path.clone(),
            trash_path: to.to_string_lossy().into_owned(),
            bytes: plan.items[0].bytes,
            reclaimable: plan.items[0].reclaimable,
            dev: verified.dev,
            inode: verified.inode,
            source: "Suggestions".into(),
        }])
        .unwrap();
    let m = e
        .debug_multiplier(KindRec::Screenshots, w.documents())
        .unwrap();
    assert!((m - 1.1).abs() < 1e-6, "trash × 1.1: {m}");
    // Put back: it was a mistake (× 0.7).
    std::fs::rename(&to, &verified.path).unwrap();
    e.record_put_back(vec![entries[0].id.clone()]).unwrap();
    let m = e
        .debug_multiplier(KindRec::Screenshots, w.documents())
        .unwrap();
    assert!((m - 0.77).abs() < 1e-6, "put back × 0.7: {m}");
}

#[test]
fn a_batch_trash_and_its_undo_learn_once_per_group() {
    // Final review I7: trashing 3 screenshots and undoing it moves the
    // group's multiplier once each way (1.1, then 0.77), never ×1.1³ and
    // ×0.7³.
    let mut specs = history();
    for i in 0..3 {
        specs.push(shot(
            &format!("Documents/Screenshot b{i}.png"),
            opened(200, &[150]),
            Some(clean_image()),
        ));
    }
    let w = World::new(&specs, &[]);
    w.ingest(&specs);
    let e = &w.engine;
    let nodes: Vec<_> = w
        .items(SMART_SHOTS)
        .into_iter()
        .filter(|i| i.name.starts_with("Screenshot b"))
        .map(|i| i.node.unwrap())
        .collect();
    assert_eq!(nodes.len(), 3);
    let plan = e.plan_trash(nodes.clone()).unwrap();
    assert!(plan.refused.is_empty(), "{plan:?}");
    let trash = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let mut items = Vec::new();
    let mut moved = Vec::new();
    for (node, p) in nodes.iter().zip(&plan.items) {
        let verified = e.verify_target(*node).unwrap();
        let name = Path::new(&verified.path).file_name().unwrap().to_owned();
        let to = trash.path().join(name);
        std::fs::rename(&verified.path, &to).unwrap();
        moved.push((to.clone(), verified.path.clone()));
        items.push(TrashedItem {
            node: *node,
            original_path: verified.path.clone(),
            trash_path: to.to_string_lossy().into_owned(),
            bytes: p.bytes,
            reclaimable: p.reclaimable,
            dev: verified.dev,
            inode: verified.inode,
            source: "Suggestions".into(),
        });
    }
    let entries = e.record_trashed(items).unwrap();
    let m = e
        .debug_multiplier(KindRec::Screenshots, w.documents())
        .unwrap();
    assert!((m - 1.1).abs() < 1e-6, "one trash: {m}");
    for (to, from) in &moved {
        std::fs::rename(to, from).unwrap();
    }
    e.record_put_back(entries.iter().map(|x| x.id.clone()).collect())
        .unwrap();
    let m = e
        .debug_multiplier(KindRec::Screenshots, w.documents())
        .unwrap();
    assert!((m - 0.77).abs() < 1e-6, "one put back: {m}");
    assert!(w.row(SMART_SHOTS).is_some(), "the group stays shown");
}

#[test]
fn learning_off_is_neutral() {
    let mut specs = history();
    for i in 0..3 {
        specs.push(shot(
            &format!("Documents/Screenshot k{i}.png"),
            opened(200, &[150]),
            Some(clean_image()),
        ));
    }
    let w = World::new(&specs, &[]);
    w.ingest(&specs);
    let e = &w.engine;
    e.set_learning(false).unwrap();
    assert!(!e.learning_enabled().unwrap());
    let items = w.items(SMART_SHOTS);
    for it in &items[..5] {
        e.keep(it.key.clone()).unwrap();
    }
    // Nothing learned: the group stays, less the kept files.
    assert_eq!(
        e.debug_multiplier(KindRec::Screenshots, w.documents())
            .unwrap(),
        1.0
    );
    assert_eq!(w.items(SMART_SHOTS).len(), 18);
    // Saved: a new engine on the same data dir reads it off.
    let file = std::fs::read_to_string(w.data_path.join("learning.v1.json")).unwrap();
    assert!(file.contains("\"enabled\":false"), "{file}");
    e.set_learning(true).unwrap();
    assert!(e.learning_enabled().unwrap());
    assert_eq!(
        e.debug_multiplier(KindRec::Screenshots, w.documents())
            .unwrap(),
        1.0
    );
}

#[test]
fn smart_layer_is_computed_off_the_suggestions_path() {
    let mut specs = history();
    specs.push(shot(
        "Documents/Screenshot k.png",
        opened(200, &[150]),
        Some(clean_image()),
    ));
    let w = World::new(&specs, &[]);
    w.ingest(&specs);
    let e = &w.engine;
    let computes = e.debug_smart_computes().unwrap();
    let builds = e.debug_suggest_builds().unwrap();
    // Keep, Not now and app launches rebuild the page, never the layer.
    let items = w.items(SMART_SHOTS);
    e.keep(items[0].key.clone()).unwrap();
    e.set_running_apps(vec!["/Applications/Safari.app".into()])
        .unwrap();
    e.suggestions().unwrap();
    assert_eq!(e.debug_smart_computes().unwrap(), computes);
    assert!(e.debug_suggest_builds().unwrap() > builds);
    // A trash: the next page is built over the last layer (minus the file
    // trashed), and the layer is brought up to date in the background.
    let item = w.items(SMART_SHOTS).into_iter().next().unwrap();
    let node = item.node.unwrap();
    let plan = e.plan_trash(vec![node]).unwrap();
    let verified = e.verify_target(node).unwrap();
    let trash = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let to = trash.path().join(&item.name);
    std::fs::rename(&verified.path, &to).unwrap();
    e.record_trashed(vec![TrashedItem {
        node,
        original_path: verified.path.clone(),
        trash_path: to.to_string_lossy().into_owned(),
        bytes: plan.items[0].bytes,
        reclaimable: plan.items[0].reclaimable,
        dev: verified.dev,
        inode: verified.inode,
        source: "Suggestions".into(),
    }])
    .unwrap();
    let left = w.items(SMART_SHOTS);
    assert_eq!(left.len(), 19, "kept and trashed are gone");
    assert!(!left.iter().any(|i| i.path == item.path));
    assert!(e.debug_wait_relevance().unwrap());
    assert_eq!(e.debug_smart_computes().unwrap(), computes + 1);
    assert_eq!(w.items(SMART_SHOTS).len(), 19);
}

/// The row as the list shows it and the detail it opens agree: the reason's
/// count, the row's count and size against the detail's items and their
/// sum (hand check 2026-11-15: "These 6", 2 MB, over a detail of 108).
fn assert_row_matches_detail(w: &World, rule: &str) -> grain_ffi::SuggestionRow {
    let page = w.engine.suggestions().unwrap();
    let row = page
        .rows
        .iter()
        .find(|r| r.id.starts_with(&format!("{rule}:")))
        .cloned()
        .expect("the smart row");
    let detail = w.engine.suggestion_detail(row.id.clone()).unwrap();
    assert_eq!(detail.row, row, "the detail's row is the list's row");
    assert_eq!(row.item_count as usize, detail.items.len(), "{row:?}");
    let sum: u64 = detail.items.iter().map(|i| i.reclaimable).sum();
    assert_eq!(row.reclaimable, sum, "{row:?}");
    let on_disk: u64 = detail.items.iter().map(|i| i.on_disk).sum();
    assert_eq!(row.on_disk, on_disk, "{row:?}");
    let n = detail.items.len();
    assert!(
        row.reason.contains(&format!("These {n} ")),
        "the reason counts the detail's {n}: {}",
        row.reason
    );
    // Review: nothing ticked, yet the row shows the whole group (D4).
    assert!(detail.items.iter().all(|i| !i.ticked_by_default));
    row
}

#[test]
fn a_smart_row_and_its_detail_count_the_same_files() {
    let mut specs = history();
    for i in 0..100 {
        specs.push(shot(
            &format!("Documents/Screenshot old{i:03}.png"),
            opened(300, &[200 + i % 50]),
            Some(clean_image()),
        ));
    }
    let w = World::new(&specs, &[]);
    let e = &w.engine;
    e.relevance_scope("~/Desktop".into(), vec!["~/Downloads".into()])
        .unwrap();
    let recs: Vec<FileUsageRec> = specs.iter().map(|s| w.rec(s)).collect();
    e.put_usage(recs).unwrap();
    e.end_usage_pass().unwrap();
    // Pass 2 in batches, as the app reads them: the row and its detail
    // agree after every batch, and grow together.
    let mut seen = Vec::new();
    for batch in specs.chunks(30) {
        for s in batch {
            e.put_content(w.key(&s.rel), s.content.clone().unwrap())
                .unwrap();
        }
        e.needs_content(50).unwrap();
        let row = assert_row_matches_detail(&w, SMART_SHOTS);
        seen.push(row.item_count);
    }
    assert!(e.debug_wait_relevance().unwrap());
    let row = assert_row_matches_detail(&w, SMART_SHOTS);
    assert_eq!(row.item_count, 120, "{seen:?}");
    assert!(seen.windows(2).all(|p| p[0] <= p[1]), "{seen:?}");
}

#[test]
fn a_page_built_on_an_out_of_date_layer_says_a_newer_one_is_coming() {
    let mut specs = history();
    specs.push(shot(
        "Documents/Screenshot s1.png",
        opened(200, &[150]),
        Some(statement_image()),
    ));
    let w = World::new(&specs, &[]);
    w.ingest(&specs);
    let e = &w.engine;
    assert!(e.debug_wait_relevance().unwrap());
    assert!(!e.suggestions().unwrap().refreshing, "up to date");
    let before = assert_row_matches_detail(&w, SMART_SHOTS);
    // "Not sensitive" rebuilds in the background; held, the page served
    // meanwhile is the old one and says so.
    e.debug_hold_refresh(true).unwrap();
    let s0 = e.suggestions_stamp().unwrap();
    let p = e.protected_page("financial".into(), 0, 50).unwrap()[0].clone();
    e.mark_not_sensitive(p.key.clone()).unwrap();
    let page = e.suggestions().unwrap();
    assert!(page.refreshing, "a newer page is on its way");
    assert_eq!(page.stamp, s0, "the stamp it was read at");
    assert_eq!(assert_row_matches_detail(&w, SMART_SHOTS), before);
    e.debug_hold_refresh(false).unwrap();
    assert!(e.debug_wait_relevance().unwrap());
    assert!(e.suggestions_stamp().unwrap() > s0);
    let page = e.suggestions().unwrap();
    assert!(!page.refreshing);
    assert!(page.stamp > s0);
    let after = assert_row_matches_detail(&w, SMART_SHOTS);
    assert_eq!(after.item_count, before.item_count + 1);
}

/// An AI image in `~/Downloads` (design 2026-11-29, fixed-rule floor).
fn ai(rel: &str, usage: UsageRec) -> Spec {
    Spec {
        rel: rel.into(),
        usage,
        meta: MetaRec {
            content_type: "public.png".into(),
            ..MetaRec::default()
        },
        content: Some(clean_image()),
    }
}

/// Never opened, arrived `added` days ago, read by the fallback.
fn arrived(added: i64) -> UsageRec {
    UsageRec {
        date_added: Some(days_ago(added)),
        fallback: true,
        ..UsageRec::default()
    }
}

#[test]
fn cached_floor_items_drop_after_keep() {
    const SMART_AI: &str = "smart.ai_images";
    // Five opened recently: the kind records use, no window is learned.
    let mut specs: Vec<Spec> = (0..5)
        .map(|i| {
            ai(
                &format!("Downloads/ChatGPT Image r{i}.png"),
                from_disk(20, 10),
            )
        })
        .collect();
    for i in 0..3 {
        specs.push(ai(
            &format!("Downloads/ChatGPT Image k{i}.png"),
            arrived(80),
        ));
    }
    specs.push(ai("Downloads/ChatGPT Image mid.png", arrived(100)));
    specs.push(ai("Downloads/ChatGPT Image old.png", arrived(130)));
    let w = World::new(&specs, &[]);
    w.ingest(&specs);
    let e = &w.engine;
    let items = w.items(SMART_AI);
    assert_eq!(items.len(), 5, "{items:?}");
    // Three Keeps on its group: the floor stretches from 60 to 117 days.
    for it in items.iter().filter(|i| i.name.contains(" k")) {
        e.keep(it.key.clone()).unwrap();
    }
    let names: Vec<String> = w.items(SMART_AI).into_iter().map(|i| i.name).collect();
    assert_eq!(names, ["ChatGPT Image old.png"]);
    let row = w.row(SMART_AI).unwrap();
    assert!(row.reason.contains("in 117 days."), "{}", row.reason);
}
