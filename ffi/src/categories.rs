//! Settings › Categories (stage 3c, spec Part B): your rules, their live
//! preview and "What's still in Other".
//!
//! The rules live in `category-rules.json` in Grain's folder, loaded once
//! when the engine starts. They change only where bytes are *shown*
//! (`core::classify::user_rules`): every index is overlaid with them before
//! it is installed (a snapshot load, a scan), again after a folder refresh
//! (after classify and safety), and again in place when they are saved.
//!
//! Lock order: [`RulesShared::set`] (saves, one at a time) → a generation's
//! `content` lock → [`RulesShared::state`]. The state mutex is only held to
//! read or swap the rules, never while taking another lock, so an overlay
//! under the content's write lock always reads the newest rules.

#![deny(unsafe_code)]

use crate::engine::{lock, read, write, Content, Loaded, Shared};
use crate::{
    checked, guard_ffi, CategoryBytes, CategoryRuleRec, CategoryRulesPage, Engine, FfiError,
    OtherExt, OtherFolder, OtherReportRec, RuleKindRec, RulePreviewRec,
};
use grain_core::classify::user_rules::{self, RuleMatch, UserRule, UserRules};
use grain_core::classify::Category;
use std::collections::HashSet;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// How many folders and extensions "What's still in Other" lists.
const OTHER_LIMIT: u32 = 20;

/// The rules and who changes them, on [`Shared::rules`].
pub(crate) struct RulesShared {
    /// Held through a whole save, so saves apply in the order they are
    /// made.
    set: Mutex<()>,
    state: Mutex<RulesState>,
    /// For the ids of new rules.
    next_id: AtomicU64,
}

struct RulesState {
    rules: Arc<UserRules>,
    /// Bumped by every save; an index records the epoch it was overlaid
    /// with ([`Overlay::epoch`]).
    epoch: u64,
    /// The load's notice (a damaged file set aside), or the last save's
    /// (sub-groups left out).
    notice: Option<String>,
}

/// What a [`Content`]'s index was overlaid with.
#[derive(Debug, Clone, Default)]
pub(crate) struct Overlay {
    /// [`RulesState::epoch`] of the rules applied (0: none yet).
    pub(crate) epoch: u64,
    /// Per rule, the bytes it moves in this index.
    pub(crate) moves: Vec<u64>,
}

impl RulesShared {
    /// The rules in `dir` (none without a folder, or when the file is
    /// missing; a damaged file is set aside with a notice).
    pub(crate) fn new(dir: &Option<std::path::PathBuf>) -> RulesShared {
        let (rules, notice) = match dir {
            Some(d) => UserRules::load(d),
            None => (UserRules::default(), None),
        };
        RulesShared {
            set: Mutex::new(()),
            state: Mutex::new(RulesState {
                rules: Arc::new(rules),
                epoch: 1,
                notice,
            }),
            next_id: AtomicU64::new(0),
        }
    }

    fn current(&self) -> (Arc<UserRules>, u64) {
        let s = lock(&self.state);
        (Arc::clone(&s.rules), s.epoch)
    }

    pub(crate) fn epoch(&self) -> u64 {
        lock(&self.state).epoch
    }
}

/// Overlay `content`'s index with the current rules (it holds the built-in
/// classification and its safety levels already) and count the shown
/// category totals again. The caller holds the write lock, or the content
/// isn't shared yet; it clears the caches built from shown values. Returns
/// whether anything may show differently.
pub(crate) fn overlay(shared: &Shared, content: &mut Content) -> bool {
    let (rules, epoch) = shared.rules.current();
    if rules.rules.is_empty() && !content.index.has_overlay() {
        content.overlay = Overlay {
            epoch,
            moves: Vec::new(),
        };
        return false;
    }
    let home = shared.reclaim_home();
    let stats = user_rules::apply_overlay(content.index_mut(), &rules, Some(&home));
    content.overlay = Overlay {
        epoch,
        moves: stats.moves,
    };
    content.shown_changed();
    true
}

/// Overlay `loaded` again in place after a save: the content version moves
/// and every cache built from the index is dropped, so open screens (map,
/// sidebar, search, Suggestions, Duplicates' donut) read the new shown
/// values. The duplicate check reads only built-in values, so its results
/// stay: an idle check is not run again (the page arranges with the new
/// shown category at page time). A running one holds the index, so it is
/// stopped first (within milliseconds, so the index is changed in place,
/// not copied) and started again after; what it hashed so far stays in the
/// hash cache.
fn reapply(shared: &Arc<Shared>, loaded: &Arc<Loaded>) {
    let was_running = crate::dupes::stop(shared);
    let mut content = write(&loaded.content);
    if overlay(shared, &mut content) {
        content.version += 1;
        loaded.projections.clear();
        loaded.caches.clear();
        *lock(&loaded.reclaim_base) = None;
        *lock(&loaded.reclaim) = None;
        drop(content);
        let content = read(&loaded.content);
        crate::engine::warm(shared, &loaded.projections, &content);
        drop(content);
        crate::search::start_build(shared, loaded);
    } else {
        drop(content);
    }
    if was_running {
        crate::dupes::start(shared, loaded);
    }
}

/// The categories a rule may target, in category order.
fn targets() -> Vec<u8> {
    Category::ALL
        .iter()
        .filter(|&&c| user_rules::allowed_target(c))
        .map(|&c| c as u8)
        .collect()
}

fn target_of(t: u8) -> Result<Category, FfiError> {
    Category::from_u8(t)
        .filter(|&c| user_rules::allowed_target(c))
        .ok_or_else(|| FfiError::invalid(format!("A rule can't show bytes in category {t}")))
}

/// The extensions in `value`: comma-separated, trimmed, without leading
/// dots, lowercase; empty entries dropped.
fn extensions(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(|e| e.trim().trim_start_matches('.').trim().to_lowercase())
        .filter(|e| !e.is_empty())
        .collect()
}

/// What `rec` matches; `None` when its value is empty.
fn matcher(rec: &CategoryRuleRec) -> Option<RuleMatch> {
    let value = rec.value.trim();
    match rec.kind {
        RuleKindRec::FolderIs => (!value.is_empty()).then(|| RuleMatch::FolderIs(value.into())),
        RuleKindRec::NameContains => {
            (!value.is_empty()).then(|| RuleMatch::NameContains(value.into()))
        }
        RuleKindRec::ExtensionIs => {
            let list = extensions(value);
            (!list.is_empty()).then_some(RuleMatch::ExtensionIs(list))
        }
    }
}

fn subgroup(s: &Option<String>) -> Option<String> {
    s.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// `recs` as rules, in order: every target allowed, every value non-empty,
/// ids distinct (an empty id gets a new one).
fn rules_of(shared: &Shared, recs: &[CategoryRuleRec]) -> Result<UserRules, FfiError> {
    let mut seen: HashSet<String> = recs
        .iter()
        .map(|r| r.id.trim().to_string())
        .filter(|id| !id.is_empty())
        .collect();
    let mut given = HashSet::new();
    let mut rules = Vec::with_capacity(recs.len());
    for rec in recs {
        let target = target_of(rec.target)?;
        let matcher = matcher(rec).ok_or_else(|| FfiError::invalid("A rule needs a value"))?;
        let mut id = rec.id.trim().to_string();
        if id.is_empty() {
            id = new_id(shared, &seen);
            seen.insert(id.clone());
        } else if !given.insert(id.clone()) {
            return Err(FfiError::invalid(format!("Two rules have the id {id}")));
        }
        rules.push(UserRule {
            id,
            matcher,
            target,
            subgroup: subgroup(&rec.subgroup),
        });
    }
    Ok(UserRules {
        version: user_rules::VERSION,
        rules,
    })
}

/// An id no rule in `taken` has.
fn new_id(shared: &Shared, taken: &HashSet<String>) -> String {
    let base = crate::engine::now_secs();
    loop {
        let n = shared.rules.next_id.fetch_add(1, Ordering::Relaxed);
        let id = format!("rule-{base:x}-{n}");
        if !taken.contains(&id) {
            return id;
        }
    }
}

fn rec_of(rule: &UserRule, moves: u64) -> CategoryRuleRec {
    let (kind, value) = match &rule.matcher {
        RuleMatch::FolderIs(p) => (RuleKindRec::FolderIs, p.clone()),
        RuleMatch::ExtensionIs(list) => (RuleKindRec::ExtensionIs, list.join(", ")),
        RuleMatch::NameContains(t) => (RuleKindRec::NameContains, t.clone()),
    };
    CategoryRuleRec {
        id: rule.id.clone(),
        kind,
        value,
        target: rule.target as u8,
        subgroup: rule.subgroup.clone(),
        moves,
    }
}

/// The page: the rules with what each moves in the current index (0 when
/// nothing is loaded or it isn't overlaid with these rules yet).
fn page(shared: &Shared) -> CategoryRulesPage {
    let (rules, epoch, notice) = {
        let s = lock(&shared.rules.state);
        (Arc::clone(&s.rules), s.epoch, s.notice.clone())
    };
    let moves = shared
        .loaded()
        .map(|l| read(&l.content).overlay.clone())
        .filter(|o| o.epoch == epoch)
        .map(|o| o.moves)
        .unwrap_or_default();
    CategoryRulesPage {
        rules: rules
            .rules
            .iter()
            .enumerate()
            .map(|(i, r)| rec_of(r, moves.get(i).copied().unwrap_or(0)))
            .collect(),
        notice,
        targets: targets(),
    }
}

fn set_rules(
    shared: &Arc<Shared>,
    recs: Vec<CategoryRuleRec>,
) -> Result<CategoryRulesPage, FfiError> {
    let _one = lock(&shared.rules.set);
    let mut rules = rules_of(shared, &recs)?;
    let dropped = rules.cap_subgroups();
    let dir = shared
        .config
        .support_dir()
        .ok_or_else(|| FfiError::other("Grain has no folder to save your rules in"))?;
    rules.save(&dir)?;
    {
        let mut s = lock(&shared.rules.state);
        s.rules = Arc::new(rules);
        s.epoch += 1;
        s.notice = (!dropped.is_empty()).then(|| {
            format!(
                "At most {} sub-groups: {} left out of {}.",
                user_rules::MAX_SUBGROUPS,
                if dropped.len() == 1 {
                    "a sub-group was".to_string()
                } else {
                    format!("{} sub-groups were", dropped.len())
                },
                dropped.join(", ")
            )
        });
    }
    if let Some(loaded) = shared.loaded() {
        reapply(shared, &loaded);
    }
    Ok(page(shared))
}

fn preview(shared: &Shared, rec: &CategoryRuleRec) -> Result<RulePreviewRec, FfiError> {
    let target = target_of(rec.target)?;
    let loaded = shared.current()?;
    let Some(matcher) = matcher(rec) else {
        return Ok(RulePreviewRec::default());
    };
    let candidate = UserRule {
        id: rec.id.trim().to_string(),
        matcher,
        target,
        subgroup: subgroup(&rec.subgroup),
    };
    let (rules, _) = shared.rules.current();
    let home = shared.reclaim_home();
    let content = read(&loaded.content);
    let p = user_rules::preview(&content.index, &rules, &candidate, Some(&home));
    Ok(RulePreviewRec {
        bytes: p.bytes,
        files: p.files,
        from: p
            .from
            .into_iter()
            .map(|(c, bytes)| CategoryBytes {
                category: c as u8,
                bytes,
            })
            .collect(),
    })
}

fn other_report(shared: &Shared) -> Result<OtherReportRec, FfiError> {
    let loaded = shared.current()?;
    let home = shared.reclaim_home();
    let content = read(&loaded.content);
    let index = &content.index;
    let r = user_rules::other_report(index, OTHER_LIMIT, Some(&home));
    // P is Other's share of the disk's used space, as the sidebar shows
    // it; the scan's own count only when the disk reports none.
    let used = match content.info.used {
        0 => r.used_bytes,
        used => used,
    };
    Ok(OtherReportRec {
        other_bytes: r.other_bytes,
        used_bytes: used,
        folders: r
            .folders
            .into_iter()
            .map(|(id, bytes)| OtherFolder {
                node: checked::node_ref(loaded.generation, id),
                path: checked::display(index, id),
                bytes,
            })
            .collect(),
        extensions: r
            .extensions
            .into_iter()
            .map(|(ext, bytes)| OtherExt { ext, bytes })
            .collect(),
    })
}

#[uniffi::export]
impl Engine {
    /// "Your rules", in list order, with the bytes each moves now.
    /// Interactive queue.
    pub fn category_rules(&self) -> Result<CategoryRulesPage, FfiError> {
        guard_ffi(AssertUnwindSafe(|| Ok(page(&self.shared))))
    }

    /// Save `rules` (the whole list, in order) and show the index with
    /// them: `Invalid` for a target no rule may use, an empty value or two
    /// rules with one id (nothing is saved then). A new rule (empty id) is
    /// given an id. Past 64 sub-group names, the later rules lose their
    /// sub-group (the page's notice names them). The content version moves:
    /// reload the map, sidebar, search and Suggestions. Interactive queue
    /// (about 120 ms at 2.8M nodes).
    pub fn set_category_rules(
        &self,
        rules: Vec<CategoryRuleRec>,
    ) -> Result<CategoryRulesPage, FfiError> {
        guard_ffi(AssertUnwindSafe(|| set_rules(&self.shared, rules)))
    }

    /// What saving `rule` would move ("Moves X · N files — A from Other, …"):
    /// in place of the rule with its id, else last. Nothing while its value
    /// is empty; `Invalid` for a target no rule may use. About 140 ms at
    /// 2.8M nodes: debounce typing, off the main thread.
    pub fn preview_rule(&self, rule: CategoryRuleRec) -> Result<RulePreviewRec, FfiError> {
        guard_ffi(AssertUnwindSafe(|| preview(&self.shared, &rule)))
    }

    /// "What's still in Other": its bytes against the disk's used space,
    /// the 20 biggest folders and the top 20 extensions.
    pub fn other_report(&self) -> Result<OtherReportRec, FfiError> {
        guard_ffi(AssertUnwindSafe(|| other_report(&self.shared)))
    }
}
