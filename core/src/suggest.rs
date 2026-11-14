//! Suggestions: what rule evaluation found, explained, ranked and with a
//! confidence (spec §3.5).
//!
//! [`build`] turns each [`Finding`] and [`CommandFinding`] into one
//! [`Suggestion`]: one per rule, except app rules (`apps.unused`), which give
//! one per app. Each carries its rule's consequence, comes back, stays and
//! action, its items with their own [`Totals`], and:
//!
//! - **Confidence** ([`confidence`]): two or more independent reliable signals
//!   agree → High; exactly one → Medium; a signal the rule needs is missing or
//!   unreliable (no Spotlight date) → Low. A modification time is never
//!   reliable and adds nothing.
//! - **Safety:** the least safe of the rule's and its items' levels, and
//!   Review whenever confidence is Low: age or a missing signal never makes
//!   anything Safe.
//! - **Reason:** the rule's explanation cut to its first sentence; for an
//!   unused app "Not opened in N months", or "Couldn't tell when it was last
//!   opened" when Spotlight has no date (never "not opened"; the evidence
//!   line says "Last used: unknown"); for app extras "Keeps <App>; removes
//!   what it downloads again by itself".
//! - **Smart rows** (stage 3b, `relevance::smart`): confidence is the lowest
//!   of the items' own, each from its usage evidence only (Spotlight and
//!   [`USAGE_BASELINE`]; the content check says nothing about use), and the
//!   top evidence is the Spotlight baseline sentence (ruling F13).
//! - **Couldn't tell:** an unused-app suggestion with no Spotlight date is
//!   flagged [`Suggestion::couldnt_tell`], to be shown apart; it is Low, so
//!   Review and unticked.
//! - **Default ticks** ([`SuggestionItem::ticked`]): every item of a
//!   suggestion starts ticked, except when its confidence is Low or its rule
//!   is Review and what it removes doesn't come back (leftovers, unused
//!   apps and their data, old installers, videos): then none is (user
//!   decision D4).
//! - **Ranking:** Low-confidence suggestions always below Medium and High
//!   ones (user decision D1); within each band reclaimable × 1.6 when Safe,
//!   highest first; ties go to the higher confidence, then the larger size.
//!
//! Left out: managed and protected nodes, nodes taking nothing on disk,
//! items kept, put off or under a kept folder (except an all-or-nothing
//! command's: the command removes them anyway), rules turned off, and
//! suggestions left with no items. A node reached by two findings (the same
//! node, or one inside another's item) appears once, under the first
//! suggestion that lists it or its folder, so every byte is in at most one
//! suggestion; only rules that are on claim nodes. Specific beats broad
//! between an unused app and the tree rules: an app's folder holding
//! another rule's item (Claude's `vm_bundles`) is narrowed to its other
//! children, and that item is its own suggestion. [`combined`] counts
//! distinct files across any set of suggestions.

use crate::explain::{ComesBack, Confidence, Evidence, ExplainedFinding};
use crate::index::{flags, Index, NodeId};
use crate::junk::{item_key, CommandFinding, Finding, FindingItem};
use crate::lens::apps::InstalledApp;
use crate::overrides::{ItemKey, Overrides};
use crate::rules::{EvidenceKind, Rule, RuleAction, RuleSafety, RuleSet};
use crate::safety::{is_protected, Safety};
use crate::totals::{self, Totals};
use crate::usage::UsageLookup;
use std::collections::{HashMap, HashSet};

/// The rule whose findings are one per app.
const UNUSED_APPS: &str = "apps.unused";
/// The pack whose rules slim an app that stays.
const APP_EXTRAS: &str = "App extras";
const DAY: i64 = 86_400;
/// The evidence source of a smart item's learned window: reliable only for
/// a window learned from 20 or more files and a file with used dates.
pub const USAGE_BASELINE: &str = "Usage baseline";
/// The evidence source of a file's own last-opened date, read when
/// Spotlight indexing is off (user decision, 2026-11-14). It is the signal
/// Spotlight's `kMDItemLastUsedDate` imports, so it counts as Spotlight's
/// kind.
pub const LAST_OPENED: &str = "Last-opened date";

/// One row of Suggestions, with everything its detail view shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    /// Stable across rebuilds: `<rule id>:<root>`. The root is the app's
    /// bundle path for an unused app, the tool for a command rule, and
    /// otherwise the folder the rule's paths start from (the home folder
    /// for rules without a path).
    pub id: String,
    pub rule_id: String,
    pub title: String,
    /// One line on why it is suggested.
    pub reason: String,
    /// The strongest evidence line (see [`build`]).
    pub top_evidence: Evidence,
    /// Every distinct piece of evidence of its items.
    pub evidence: Vec<Evidence>,
    pub safety: Safety,
    pub confidence: Confidence,
    /// Over the distinct files of its items.
    pub totals: Totals,
    pub items: Vec<SuggestionItem>,
    /// What the content is (the rule's explanation).
    pub explanation: String,
    pub consequence: String,
    pub comes_back: ComesBack,
    /// What the rule never touches.
    pub stays: Option<String>,
    pub action: RuleAction,
    /// The command removes every item or none: no tick boxes, no Keep or
    /// Not now on its items, and every item the tool lists is shown.
    pub all_or_nothing: bool,
    /// An app Spotlight has no date for: Grain couldn't tell whether it is
    /// used. Shown apart ("Couldn't tell"), never ticked, never safe.
    pub couldnt_tell: bool,
}

/// One thing a suggestion would remove.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuggestionItem {
    pub target: ItemTarget,
    pub name: String,
    /// Display path; empty for a command item.
    pub path: String,
    /// Unix seconds, when Spotlight, git or the tool says; `None` is
    /// "unknown".
    pub last_used: Option<i64>,
    pub totals: Totals,
    /// `(bundle id, name)` of the installed app it belongs to, from the App
    /// lens.
    pub owner_app: Option<(String, String)>,
    /// The overrides key for Keep / Not now: path + inode for a node,
    /// [`item_key`] for a command item.
    pub key: ItemKey,
    /// Ticked when the detail view opens (see [`build`]).
    pub ticked: bool,
    /// Times opened, for a smart item (`Some(0)`: never opened); `None` for
    /// everything else. [`build`] leaves it `None`;
    /// `relevance::smart::annotate` fills it.
    pub times_opened: Option<u32>,
    /// A smart item's own reason ("You last opened it 4 months ago"), for
    /// the detail; `None` for everything else. Filled like `times_opened`.
    pub reason: Option<String>,
}

/// What an item is.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ItemTarget {
    Node(NodeId),
    /// A command item's id (an image id, a simulator's UDID).
    Command(String),
}

/// Everything [`build`] reads.
pub struct Input<'a> {
    pub rules: &'a RuleSet,
    pub findings: &'a [Finding],
    pub commands: &'a [CommandFinding],
    pub index: &'a Index,
    pub usage: &'a dyn UsageLookup,
    pub overrides: &'a Overrides,
    /// [`crate::lens::apps::installed`]: owners of items, and app names.
    pub apps: &'a [InstalledApp],
    /// The user's home folder as display paths show it (`~` in globs).
    pub home: &'a str,
    /// Unix seconds.
    pub now: i64,
}

impl Suggestion {
    /// The shared explanation type the detail view (and Storage Health)
    /// reads.
    pub fn explained(&self) -> ExplainedFinding {
        ExplainedFinding {
            title: self.title.clone(),
            what: self.explanation.clone(),
            evidence: self.evidence.clone(),
            confidence: self.confidence,
            consequence: self.consequence.clone(),
            comes_back: self.comes_back.clone(),
            stays: self.stays.clone(),
            action: self.action.clone(),
            dismissable: true,
        }
    }
}

/// The kind of signal `e` is, from its source: `"Spotlight"`, `"git"`,
/// `"Modification date"`, `"<pack> rule"`; anything else is a tool's answer
/// (`"docker"`, `"xcrun"`).
pub fn evidence_kind(e: &Evidence) -> EvidenceKind {
    match e.source.as_str() {
        "Spotlight" | LAST_OPENED => EvidenceKind::Spotlight,
        "git" => EvidenceKind::Git,
        "Modification date" => EvidenceKind::Mtime,
        s if s == "Rule" || s.ends_with(" rule") => EvidenceKind::Rule,
        _ => EvidenceKind::Tool,
    }
}

/// How sure Grain is, from the `evidence` it has and the signals the rule
/// `needs` (spec §3.5): Low when a needed signal that can be reliable has no
/// reliable evidence; otherwise High with two or more distinct reliable
/// kinds of signal, Medium with one, Low with none. A needed modification
/// time is never reliable, so it is neither required nor counted.
pub fn confidence(evidence: &[Evidence], needs: &[EvidenceKind]) -> Confidence {
    let reliable: HashSet<EvidenceKind> = evidence
        .iter()
        .filter(|e| e.reliable)
        .map(evidence_kind)
        .filter(|k| k.reliable())
        .collect();
    if needs.iter().any(|k| k.reliable() && !reliable.contains(k)) {
        return Confidence::Low;
    }
    match reliable.len() {
        0 => Confidence::Low,
        1 => Confidence::Medium,
        _ => Confidence::High,
    }
}

/// A smart item's confidence, from its usage evidence only: Spotlight (or
/// the [`LAST_OPENED`] fallback) and [`USAGE_BASELINE`] (ruling F13).
pub fn smart_item_confidence(evidence: &[Evidence], needs: &[EvidenceKind]) -> Confidence {
    let usage: Vec<Evidence> = evidence
        .iter()
        .filter(|e| evidence_kind(e) == EvidenceKind::Spotlight || e.source == USAGE_BASELINE)
        .cloned()
        .collect();
    confidence(&usage, needs)
}

/// [`Totals`] over the distinct files of every item of `suggestions`: a file
/// reached twice (nested items, hard links) counts once, and a command item
/// listed twice once.
pub fn combined(index: &Index, suggestions: &[&Suggestion]) -> Totals {
    let mut nodes = Vec::new();
    let mut commands: HashMap<&ItemKey, u64> = HashMap::new();
    for s in suggestions {
        for it in &s.items {
            match &it.target {
                ItemTarget::Node(id) => nodes.push(*id),
                ItemTarget::Command(_) => {
                    commands.insert(&it.key, it.totals.reclaimable);
                }
            }
        }
    }
    let t = totals::of(index, &nodes);
    let extra: u64 = commands.values().sum();
    plus(t, extra)
}

/// `t` with `bytes` more on disk and reclaimable (command items share
/// nothing Grain can see).
fn plus(t: Totals, bytes: u64) -> Totals {
    Totals {
        on_disk: t.on_disk.saturating_add(bytes),
        reclaimable: t.reclaimable.saturating_add(bytes),
        shared: t.shared,
    }
}

/// Every suggestion, ranked. See the module docs.
pub fn build(input: &Input) -> Vec<Suggestion> {
    let index = input.index;
    let rules: HashMap<&str, &Rule> = input
        .rules
        .rules
        .iter()
        .map(|r| (r.id.as_str(), r))
        .collect();
    let owners = Owners::new(index, input.apps);
    let home = input.home.trim_end_matches('/');

    // Each node once: the first finding to list it or a folder above it.
    // Only rules that are on claim nodes, so turning a rule off never hides
    // another rule's items. Kept and put-off items still claim theirs, so a
    // broader finding never offers them again as part of a folder.
    let on = |rule_id: &str| rules.contains_key(rule_id) && input.overrides.rule_on(rule_id);
    let mut claimed: HashSet<NodeId> = HashSet::new();
    let mut all: HashSet<NodeId> = HashSet::new();
    for f in input.findings.iter().filter(|f| f.rule_id != UNUSED_APPS) {
        if on(&f.rule_id) {
            all.extend(f.items.iter().map(|it| it.node));
        }
    }
    // Specific beats broad: an unused app's folder that holds another
    // rule's item gives way to it, narrowed to its other children.
    let findings = narrow_apps(index, input.findings, &all, &on);
    for f in findings.iter().filter(|f| f.rule_id == UNUSED_APPS) {
        if on(&f.rule_id) {
            all.extend(f.items.iter().map(|it| it.node));
        }
    }
    let hides = !input.overrides.hides_nothing();

    let mut out = Vec::new();
    for f in &findings {
        let Some(rule) = rules.get(f.rule_id.as_str()).copied() else {
            continue;
        };
        if !input.overrides.rule_on(&rule.id) {
            continue;
        }
        let mut items = Vec::new();
        let mut evidence: Vec<Evidence> = Vec::new();
        let mut safety = rule_safety(rule.safety);
        let smart = rule.is_smart();
        let mut lowest: Option<Confidence> = None;
        for it in &f.items {
            let id = it.node;
            if !index.is_live(id)
                || !claimed.insert(id)
                || has_ancestor_in(index, id, &all)
                || !usable(index, id)
                || (hides && hidden_at_or_above(index, id, input.overrides))
            {
                continue;
            }
            let item_totals = totals::of(index, &[id]);
            // Nothing on disk frees nothing: not worth a line or a risk.
            if item_totals.on_disk == 0 {
                continue;
            }
            let node = index.node(id);
            safety = safety.max(Safety::from_u8(node.safety).unwrap_or(Safety::Review));
            if smart {
                let c = smart_item_confidence(&it.evidence, &rule.evidence);
                lowest = Some(lowest.map_or(c, |l| l.min(c)));
            }
            for e in &it.evidence {
                push_distinct(&mut evidence, e);
            }
            let path = index.display_path(id);
            let last_used = if index.bundle(id).is_some() {
                input.usage.app_last_used(&path)
            } else {
                it.evidence
                    .iter()
                    .filter(|e| {
                        matches!(
                            evidence_kind(e),
                            EvidenceKind::Spotlight | EvidenceKind::Git
                        )
                    })
                    .filter_map(|e| e.observed_at)
                    .max()
            };
            items.push(SuggestionItem {
                target: ItemTarget::Node(id),
                name: String::from_utf8_lossy(index.name(id)).into_owned(),
                key: ItemKey {
                    path: path.clone(),
                    inode: node.inode,
                },
                path,
                last_used,
                totals: item_totals,
                owner_app: owners.of(index, id),
                ticked: false,
                times_opened: None,
                reason: None,
            });
        }
        if items.is_empty() {
            continue;
        }
        let nodes: Vec<NodeId> = items
            .iter()
            .filter_map(|it| match it.target {
                ItemTarget::Node(id) => Some(id),
                ItemTarget::Command(_) => None,
            })
            .collect();
        let totals = totals::of(index, &nodes);
        let app = (rule.id == UNUSED_APPS).then(|| &items[0]);
        let (id, title) = match app {
            Some(bundle) => (
                format!("{}:{}", rule.id, bundle.path),
                bundle
                    .owner_app
                    .as_ref()
                    .map(|(_, name)| name.clone())
                    .unwrap_or_else(|| bundle.name.trim_end_matches(".app").to_string()),
            ),
            None => (
                format!("{}:{}", rule.id, glob_root(rule, home)),
                rule.title.clone(),
            ),
        };
        let reason = reason(rule, &evidence, input.now);
        out.push(finish(
            rule, id, title, reason, evidence, safety, totals, items, false, lowest,
        ));
    }

    for c in input.commands {
        let Some(rule) = rules.get(c.rule_id.as_str()).copied() else {
            continue;
        };
        if !input.overrides.rule_on(&rule.id) {
            continue;
        }
        let tool = match &rule.action {
            RuleAction::Command { tool, .. } => tool.clone(),
            RuleAction::Trash => continue,
        };
        let mut seen = HashSet::new();
        // An all-or-nothing command removes every item, kept or not.
        let items: Vec<SuggestionItem> = c
            .items
            .iter()
            .filter(|it| seen.insert(it.id.clone()))
            .map(|it| (it, item_key(&rule.id, &it.id)))
            .filter(|(_, key)| c.all_or_nothing || !input.overrides.is_hidden(key))
            .map(|(it, key)| SuggestionItem {
                target: ItemTarget::Command(it.id.clone()),
                name: it.name.clone(),
                path: String::new(),
                last_used: it.last_used,
                totals: plus(Totals::default(), it.bytes),
                owner_app: None,
                key,
                ticked: false,
                times_opened: None,
                reason: None,
            })
            .collect();
        if items.is_empty() {
            continue;
        }
        let mut evidence = vec![rule_evidence(rule)];
        if rule.evidence.contains(&EvidenceKind::Tool) {
            evidence.push(Evidence {
                claim: tool_claim(&rule.id, &tool),
                source: tool.clone(),
                reliable: true,
                observed_at: None,
            });
        }
        let bytes = items.iter().map(|it| it.totals.reclaimable).sum();
        let totals = plus(Totals::default(), bytes);
        let reason = reason(rule, &evidence, input.now);
        out.push(finish(
            rule,
            format!("{}:{tool}", rule.id),
            rule.title.clone(),
            reason,
            evidence,
            rule_safety(rule.safety),
            totals,
            items,
            c.all_or_nothing,
            None,
        ));
    }

    // Low confidence always below Medium and High (user decision D1).
    let sure = |s: &Suggestion| s.confidence != Confidence::Low;
    out.sort_by(|a, b| {
        sure(b)
            .cmp(&sure(a))
            .then(score(b).cmp(&score(a)))
            .then(b.confidence.cmp(&a.confidence))
            .then(b.totals.reclaimable.cmp(&a.totals.reclaimable))
            .then(b.totals.on_disk.cmp(&a.totals.on_disk))
            .then(a.id.cmp(&b.id))
    });
    out
}

/// Confidence, safety and top evidence, then the suggestion. `forced` is a
/// smart row's confidence, worked out from its items.
#[allow(clippy::too_many_arguments)]
fn finish(
    rule: &Rule,
    id: String,
    title: String,
    reason: String,
    evidence: Vec<Evidence>,
    safety: Safety,
    totals: Totals,
    items: Vec<SuggestionItem>,
    all_or_nothing: bool,
    forced: Option<Confidence>,
) -> Suggestion {
    let confidence = forced.unwrap_or_else(|| confidence(&evidence, &rule.evidence));
    let safety = if confidence == Confidence::Low {
        safety.max(Safety::Review)
    } else {
        safety
    };
    let couldnt_tell = rule.id == UNUSED_APPS && confidence == Confidence::Low;
    let reason = if couldnt_tell {
        "Couldn't tell when it was last opened".to_string()
    } else {
        reason
    };
    // Unticked when unsure, or when what it removes doesn't come back
    // (user decision D4).
    let ticked = confidence != Confidence::Low
        && !(rule.safety == RuleSafety::Review && rule.comes_back == ComesBack::No);
    let items = items
        .into_iter()
        .map(|it| SuggestionItem { ticked, ..it })
        .collect();
    Suggestion {
        id,
        rule_id: rule.id.clone(),
        title,
        reason,
        top_evidence: if rule.is_smart() {
            evidence
                .iter()
                .find(|e| evidence_kind(e) == EvidenceKind::Spotlight)
                .cloned()
                .unwrap_or_else(|| top_evidence(&evidence, &rule.evidence))
        } else {
            top_evidence(&evidence, &rule.evidence)
        },
        evidence,
        safety,
        confidence,
        totals,
        items,
        explanation: rule.explanation.clone(),
        consequence: rule.consequence.clone(),
        comes_back: rule.comes_back.clone(),
        stays: rule.stays.clone(),
        action: rule.action.clone(),
        all_or_nothing,
        couldnt_tell,
    }
}

/// The ranking score: reclaimable × 1.6 when Safe, in tenths so it stays an
/// integer.
fn score(s: &Suggestion) -> u128 {
    let weight = if s.safety == Safety::Safe { 16 } else { 10 };
    u128::from(s.totals.reclaimable) * weight
}

/// The strongest evidence line: a needed signal that is missing reliable
/// evidence explains a low confidence, so its unreliable evidence ("Last
/// used: unknown") comes first; otherwise the most specific reliable
/// evidence (tool > Spotlight > git > rule); otherwise the first.
fn top_evidence(evidence: &[Evidence], needs: &[EvidenceKind]) -> Evidence {
    let has_reliable =
        |k: EvidenceKind| evidence.iter().any(|e| e.reliable && evidence_kind(e) == k);
    for &k in needs {
        if k.reliable() && !has_reliable(k) {
            if let Some(e) = evidence.iter().find(|e| evidence_kind(e) == k) {
                return e.clone();
            }
        }
    }
    for k in [
        EvidenceKind::Tool,
        EvidenceKind::Spotlight,
        EvidenceKind::Git,
        EvidenceKind::Rule,
    ] {
        if let Some(e) = evidence
            .iter()
            .find(|e| e.reliable && evidence_kind(e) == k)
        {
            return e.clone();
        }
    }
    evidence.first().cloned().unwrap_or_else(|| Evidence {
        claim: String::new(),
        source: String::new(),
        reliable: false,
        observed_at: None,
    })
}

/// The suggestion's one-line reason. See the module docs.
fn reason(rule: &Rule, evidence: &[Evidence], now: i64) -> String {
    if rule.id == UNUSED_APPS {
        let last = evidence
            .iter()
            .filter(|e| e.reliable && evidence_kind(e) == EvidenceKind::Spotlight)
            .filter_map(|e| e.observed_at)
            .max();
        return match last {
            Some(t) => {
                let months = (now - t).max(0) / DAY / 30;
                let unit = if months == 1 { "month" } else { "months" };
                format!("Not opened in {months} {unit}")
            }
            None => "Last used: unknown".to_string(),
        };
    }
    if rule.pack == APP_EXTRAS {
        if let Some(app) = rule.title.strip_prefix("Slim ") {
            return format!("Keeps {app}; removes what it downloads again by itself");
        }
    }
    first_sentence(&rule.explanation)
}

/// `text` up to and including its first full stop followed by a space (or
/// the end).
fn first_sentence(text: &str) -> String {
    let text = text.trim();
    match text.find(". ") {
        Some(i) => text[..=i].to_string(),
        None => text.to_string(),
    }
}

/// The evidence a rule's own match gives, as rule evaluation writes it.
fn rule_evidence(rule: &Rule) -> Evidence {
    Evidence {
        claim: rule.title.clone(),
        source: format!("{} rule", rule.pack),
        reliable: true,
        observed_at: None,
    }
}

/// What a command rule's tool vouches for by listing an item.
fn tool_claim(rule_id: &str, tool: &str) -> String {
    match rule_id {
        "docker.unused_images" => "No container uses them".to_string(),
        "docker.build_cache" => "Docker reports it as reclaimable".to_string(),
        "simulators.unavailable" => "Their runtime is no longer installed".to_string(),
        _ => format!("Listed by {tool}"),
    }
}

fn rule_safety(s: RuleSafety) -> Safety {
    match s {
        RuleSafety::Safe => Safety::Safe,
        RuleSafety::Review => Safety::Review,
    }
}

fn push_distinct(list: &mut Vec<Evidence>, e: &Evidence) {
    if !list
        .iter()
        .any(|x| x.claim == e.claim && x.source == e.source)
    {
        list.push(e.clone());
    }
}

/// A node no suggestion may hold: protected or managed (by its stored level,
/// its flag or its path).
fn usable(index: &Index, id: NodeId) -> bool {
    let node = index.node(id);
    if node.has(flags::PROTECTED)
        || matches!(
            Safety::from_u8(node.safety),
            Some(Safety::Protected | Safety::Managed)
        )
    {
        return false;
    }
    !is_protected(&index.display_path(id))
}

/// `findings` with each unused app's items (rule on) that hold a node of
/// `tree` (the other rules' items) narrowed around those nodes: such a
/// folder is replaced by its other children along the way (as
/// `junk::evaluate` narrows a broad rule), so `~/Library/Application
/// Support/Claude` gives way to Claude's `vm_bundles` row and stays as its
/// sessions and settings.
fn narrow_apps<'f>(
    index: &Index,
    findings: &'f [Finding],
    tree: &HashSet<NodeId>,
    on: &dyn Fn(&str) -> bool,
) -> Vec<std::borrow::Cow<'f, Finding>> {
    use std::borrow::Cow;
    let app_items: HashSet<NodeId> = findings
        .iter()
        .filter(|f| f.rule_id == UNUSED_APPS && on(&f.rule_id))
        .flat_map(|f| f.items.iter().map(|it| it.node))
        .collect();
    let mut cuts: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
    if !app_items.is_empty() {
        for &t in tree {
            let mut cur = index.node(t).parent;
            while cur != u32::MAX {
                if app_items.contains(&NodeId(cur)) {
                    cuts.entry(NodeId(cur)).or_default().push(t);
                }
                cur = index.node(NodeId(cur)).parent;
            }
        }
    }
    findings
        .iter()
        .map(|f| {
            if f.rule_id != UNUSED_APPS || !f.items.iter().any(|it| cuts.contains_key(&it.node)) {
                return Cow::Borrowed(f);
            }
            let mut items = Vec::new();
            for it in &f.items {
                match cuts.get(&it.node) {
                    None => items.push(it.clone()),
                    Some(cut) => items.extend(
                        crate::junk::narrowed(index, it.node, cut)
                            .into_iter()
                            .filter(|&c| index.is_live(c))
                            .map(|node| FindingItem {
                                node,
                                evidence: it.evidence.clone(),
                            }),
                    ),
                }
            }
            Cow::Owned(Finding {
                rule_id: f.rule_id.clone(),
                items,
            })
        })
        .collect()
}

fn has_ancestor_in(index: &Index, id: NodeId, set: &HashSet<NodeId>) -> bool {
    let mut cur = index.node(id).parent;
    while cur != u32::MAX {
        if set.contains(&NodeId(cur)) {
            return true;
        }
        cur = index.node(NodeId(cur)).parent;
    }
    false
}

/// The node, or a folder above it, is kept or put off.
fn hidden_at_or_above(index: &Index, id: NodeId, overrides: &Overrides) -> bool {
    let mut cur = id;
    loop {
        let key = ItemKey {
            path: index.display_path(cur),
            inode: index.node(cur).inode,
        };
        if overrides.is_hidden(&key) {
            return true;
        }
        let parent = index.node(cur).parent;
        if parent == u32::MAX {
            return false;
        }
        cur = NodeId(parent);
    }
}

/// The folder a rule's globs start from: the longest common run of literal
/// components before the first wildcard of every glob, `~` made `home`. The
/// home folder when the rule has no glob.
fn glob_root(rule: &Rule, home: &str) -> String {
    let mut common: Option<Vec<String>> = None;
    for g in rule.globs() {
        let lit: Vec<String> = g
            .split('/')
            .take_while(|c| !c.contains(['*', '?', '[', '{']))
            .map(|c| {
                if c == "~" {
                    home.to_string()
                } else {
                    c.to_string()
                }
            })
            .collect();
        common = Some(match common {
            None => lit,
            Some(prev) => prev
                .into_iter()
                .zip(lit)
                .take_while(|(a, b)| a == b)
                .map(|(a, _)| a)
                .collect(),
        });
    }
    match common {
        Some(parts) if parts.iter().any(|p| !p.is_empty()) => {
            let joined = parts.join("/");
            if joined.is_empty() {
                "/".to_string()
            } else {
                joined
            }
        }
        _ => home.to_string(),
    }
}

/// Which installed app owns a node: its bundle or one of its data units, at
/// or above the node.
struct Owners {
    by_node: HashMap<NodeId, (String, String)>,
}

impl Owners {
    fn new(index: &Index, apps: &[InstalledApp]) -> Owners {
        let mut by_node = HashMap::new();
        for app in apps {
            let Some(bundle_id) = app
                .bundles
                .iter()
                .find_map(|&b| index.bundle(b).map(|info| info.id.clone()))
            else {
                continue;
            };
            let owner = (bundle_id, app.name.clone());
            for &n in app.bundles.iter().chain(&app.data) {
                by_node.entry(n).or_insert_with(|| owner.clone());
            }
        }
        Owners { by_node }
    }

    fn of(&self, index: &Index, id: NodeId) -> Option<(String, String)> {
        let mut cur = id;
        loop {
            if let Some(o) = self.by_node.get(&cur) {
                return Some(o.clone());
            }
            let parent = index.node(cur).parent;
            if parent == u32::MAX {
                return None;
            }
            cur = NodeId(parent);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_sentence_stops_at_the_first_full_stop() {
        assert_eq!(first_sentence("One. Two."), "One.");
        assert_eq!(first_sentence("No stop"), "No stop");
        assert_eq!(first_sentence("v1.2 files. More"), "v1.2 files.");
    }
}
