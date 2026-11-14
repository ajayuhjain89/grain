//! Smart suggestion groups: the user's own files they have stopped using,
//! as 3a-shaped findings (spec §6.4, §6.5, §6.7).
//!
//! [`evaluate`] takes the candidates past their window ([`candidates`]),
//! keeps those in a smart group whose rule is on, and judges each one
//! ([`judge`]):
//!
//! - **No** → an item of its group's finding, unless the group is hidden by
//!   learning ([`Learning::hidden`]), sorted by [`score`].
//! - **Maybe / Sensitive** → [`SmartOutput::protected`] ("Probably important
//!   to you"), unless the user marked that version of the file "Not
//!   sensitive".
//! - **Unknown** → [`SmartOutput::needs_content`], for pass 2 to read.
//!
//! The groups:
//!
//! | Group | Files |
//! |---|---|
//! | `InstallersUsed` | a `.dmg` or `.pkg` directly in a download folder |
//! | `Screenshots` | screenshots |
//! | `AiImages` | AI images |
//! | `VideosUnwatched` | videos unused for 365 days or more |
//! | `DownloadsUnopened` | anything else directly in a download folder, never opened |
//!
//! Screen recordings have no group (ruling F12): no frame of them is read.
//!
//! Only candidates in a group are judged, listed or read (ruling F11). A
//! candidate is skipped before judging when its group is hidden, its rule is
//! off, it is kept or put off, it is at or under a 3a item (`claimed`, one
//! rule per byte, ruling F20), or the index no longer has it at the path,
//! inode, mtime and size the features were collected with (ruling F24 and
//! Review Focus 1: a file renamed or edited since is judged again before it
//! is shown).
//!
//! [`protect_rule_findings`] applies the same protection to 3a findings
//! (§6.7), and [`annotate`] gives smart rows their per-file words after
//! `suggest::build`.

use super::baseline::{
    candidates, habit, times_opened, Baselines, Candidate, GroupKey, MIN_REOPENED,
};
use super::features::{FeatureStore, FileFeatures, FileKey, SensitiveCategory};
use super::kind::{has_default_name, kind_of, KindGroup, Scope};
use super::learn::{score, Learning};
use super::sensitive::{judge, Sensitivity};
use crate::explain::{Confidence, Evidence};
use crate::index::{flags, Index, NodeId};
use crate::junk::{Finding, FindingItem};
use crate::overrides::{ItemKey, Overrides};
use crate::rules::{Rule, RuleSet};
use crate::safety::Safety;
use crate::suggest::{Suggestion, LAST_OPENED, USAGE_BASELINE};
use std::collections::{HashMap, HashSet};
use std::path::Path;

pub use crate::rules::SmartGroup;

const DAY: i64 = 86_400;
/// "Videos you haven't watched in a year".
pub const VIDEO_IDLE_DAYS: i64 = 365;
/// The prefix of every smart rule's id.
pub const RULE_PREFIX: &str = "smart.";
/// The consequence a smart row adds when it holds an iCloud-synced file
/// (spec §3; ruling F23: the consequence line, never evidence).
pub const ICLOUD_CONSEQUENCE: &str =
    "Moving it to the Trash removes it from your other devices too";
/// The evidence source of the content check.
pub const CONTENT_SOURCE: &str = "Content check";

/// Everything [`evaluate`] reads.
pub struct SmartInput<'a> {
    pub store: &'a FeatureStore,
    pub index: &'a Index,
    pub scope: &'a Scope,
    pub baselines: &'a Baselines,
    pub learning: &'a Learning,
    pub rules: &'a RuleSet,
    pub overrides: &'a Overrides,
    /// Unix seconds.
    pub now: i64,
    /// The items of 3a findings whose rules are on ([`claimed_by`]): a
    /// candidate at or under one belongs to that rule (ruling F20).
    pub claimed: &'a HashSet<NodeId>,
}

/// A file kept out because it looks personal ("Probably important to
/// you").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Protected {
    pub node: NodeId,
    pub category: SensitiveCategory,
    /// Names the category and how Grain knows, never what matched.
    pub reason: String,
}

/// What [`evaluate`] found.
#[derive(Debug, Clone, Default)]
pub struct SmartOutput {
    /// One per smart group with items, in [`SmartGroup::ALL`] order; items
    /// in score order, highest first.
    pub findings: Vec<Finding>,
    /// Candidates judged Maybe or Sensitive, in node order.
    pub protected: Vec<Protected>,
    /// Candidates Grain couldn't judge yet and should read (pass 2),
    /// newest-first is the reader's business.
    pub needs_content: Vec<FileKey>,
    /// Of `needs_content`, how many are images ("Still reading N images").
    pub pending_images: usize,
    /// Times opened per item (`0`: never opened) for the detail (ruling
    /// F15).
    pub use_counts: HashMap<NodeId, u32>,
    /// Each item's own reason: its group's habit and its age. A row's reason
    /// is its top item's ([`annotate`]).
    pub reasons: HashMap<NodeId, String>,
    /// Each item's learning group, for the Keep / Not now / trash hooks.
    pub groups: HashMap<NodeId, GroupKey>,
    /// Items in an iCloud-synced folder.
    pub icloud: HashSet<NodeId>,
    /// Each item's score ([`score`]) with the learned multiplier it was
    /// evaluated with, so a caller that evaluated with neutral learning can
    /// apply the real multiplier later (`score` is linear in it).
    pub scores: HashMap<NodeId, f64>,
}

/// The items of `findings` whose rules are on: what 3a owns.
pub fn claimed_by(findings: &[Finding], rules: &RuleSet, overrides: &Overrides) -> HashSet<NodeId> {
    let known: HashSet<&str> = rules.rules.iter().map(|r| r.id.as_str()).collect();
    findings
        .iter()
        .filter(|f| known.contains(f.rule_id.as_str()) && overrides.rule_on(&f.rule_id))
        .flat_map(|f| f.items.iter().map(|it| it.node))
        .collect()
}

fn extension(name: &str) -> Option<String> {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => Some(ext.to_ascii_lowercase()),
        _ => None,
    }
}

/// The smart group a candidate belongs to, if any.
pub fn group_of(scope: &Scope, f: &FileFeatures, c: &Candidate) -> Option<SmartGroup> {
    let in_downloads = scope.in_download_dir(&f.path);
    let kind = c.group.kind;
    if kind == KindGroup::Installers
        && in_downloads
        && matches!(extension(&f.name).as_deref(), Some("dmg" | "pkg"))
    {
        return Some(SmartGroup::InstallersUsed);
    }
    match kind {
        KindGroup::Screenshots => Some(SmartGroup::Screenshots),
        KindGroup::AiImages => Some(SmartGroup::AiImages),
        // Ruling F12: no frame of a screen recording is read.
        KindGroup::ScreenRecordings => None,
        KindGroup::Videos if c.idle >= VIDEO_IDLE_DAYS * DAY => Some(SmartGroup::VideosUnwatched),
        _ if in_downloads && c.never_opened => Some(SmartGroup::DownloadsUnopened),
        _ => None,
    }
}

/// The live index node holding exactly this version of `f`: at its path,
/// with its inode, mtime and size. `None` when it was renamed, moved,
/// edited or deleted since it was collected.
fn live_node(index: &Index, f: &FileFeatures) -> Option<NodeId> {
    let id = index.find(Path::new(&f.path))?;
    let n = index.node(id);
    let same = index.is_live(id)
        && n.is_file()
        && n.inode == f.key.inode
        && n.mtime == f.key.mtime
        && n.logical == f.key.size
        && index.name(id) == f.name.as_bytes();
    same.then_some(id)
}

fn at_or_under(index: &Index, id: NodeId, set: &HashSet<NodeId>) -> bool {
    if set.is_empty() {
        return false;
    }
    let mut cur = id.0;
    while cur != u32::MAX {
        if set.contains(&NodeId(cur)) {
            return true;
        }
        cur = index.node(NodeId(cur)).parent;
    }
    false
}

/// Protected or managed: never in any suggestion.
fn off_limits(index: &Index, id: NodeId) -> bool {
    let n = index.node(id);
    n.has(flags::PROTECTED)
        || matches!(
            Safety::from_u8(n.safety),
            Some(Safety::Protected | Safety::Managed)
        )
}

fn is_image(k: KindGroup) -> bool {
    matches!(
        k,
        KindGroup::Screenshots
            | KindGroup::ScreenRecordings
            | KindGroup::AiImages
            | KindGroup::CameraPhotos
            | KindGroup::OtherImages
    )
}

/// An Unknown file worth reading in pass 2: never read, or read without
/// what its kind needs. A file that couldn't be read, an archive already
/// listed, or a file read as far as Grain reads (`partial`) isn't asked for
/// again until it changes.
fn worth_reading(f: &FileFeatures, kind: KindGroup) -> bool {
    let Some(c) = &f.content else { return true };
    if !c.readable || c.archive.is_some() || c.partial {
        return false;
    }
    match kind {
        k if is_image(k) => c.vision.is_none(),
        KindGroup::Documents => c.text_hits.is_none() && c.vision.is_none(),
        KindGroup::Spreadsheets | KindGroup::Presentations | KindGroup::Other => {
            c.text_hits.is_none()
        }
        KindGroup::Archives => true,
        _ => false,
    }
}

/// The verdict on `f`, with "Not sensitive" applied: the user's mark on
/// this exact version takes it out of protection (spec §6.3, ruling F22).
fn verdict(f: &FileFeatures, kind: KindGroup, overrides: &Overrides) -> (Sensitivity, String) {
    let (v, reason) = judge(f, kind);
    if v.protected().is_some() {
        let key = ItemKey {
            path: f.path.clone(),
            inode: f.key.inode,
        };
        if overrides.is_not_sensitive(&key, f.key.mtime, f.key.size) {
            return (Sensitivity::No, "You marked it not sensitive".to_string());
        }
    }
    (v, reason)
}

/// An item's evidence (ruling F14: every claim is the same for its whole
/// group, so a row lists each once): the group's habit (Spotlight), the
/// learned window when it is reliable, and the content check.
fn evidence(
    c: &Candidate,
    b: &Baselines,
    confidence: Confidence,
    checked: &str,
    now: i64,
) -> Vec<Evidence> {
    let w = b.window(&c.group);
    let mut ev = vec![Evidence {
        claim: habit(c.group.kind, w),
        source: if c.fallback { LAST_OPENED } else { "Spotlight" }.to_string(),
        reliable: true,
        observed_at: (!c.never_opened).then_some(now - c.idle),
    }];
    if confidence == Confidence::High {
        ev.push(Evidence {
            claim: format!(
                "Learned from {MIN_REOPENED} or more {} you reopened",
                c.group.kind.plural()
            ),
            source: USAGE_BASELINE.to_string(),
            reliable: true,
            observed_at: None,
        });
    }
    ev.push(Evidence {
        claim: checked.to_string(),
        source: CONTENT_SOURCE.to_string(),
        reliable: true,
        observed_at: None,
    });
    ev
}

/// Smart findings, protected files and files to read. See the module docs.
pub fn evaluate(i: &SmartInput) -> SmartOutput {
    let mut out = SmartOutput::default();
    let on: HashMap<SmartGroup, &Rule> = i
        .rules
        .rules
        .iter()
        .filter(|r| i.overrides.rule_on(&r.id))
        .filter_map(|r| r.smart_group().map(|g| (g, r)))
        .collect();
    if on.is_empty() {
        return out;
    }
    let files: Vec<&FileFeatures> = i.store.iter().collect();
    let mut items: HashMap<SmartGroup, Vec<(f64, FindingItem)>> = HashMap::new();
    for c in candidates(&files, i.baselines, i.scope, i.now) {
        let Some(f) = i.store.get(&c.key) else {
            continue;
        };
        let Some(group) = group_of(i.scope, f, &c) else {
            continue;
        };
        if !on.contains_key(&group) || i.learning.hidden(&c.group) {
            continue;
        }
        let Some(node) = live_node(i.index, f) else {
            continue;
        };
        if at_or_under(i.index, node, i.claimed) || off_limits(i.index, node) {
            continue;
        }
        let key = ItemKey {
            path: f.path.clone(),
            inode: f.key.inode,
        };
        if i.overrides.is_hidden(&key) {
            continue;
        }
        let kind = c.group.kind;
        let (v, reason) = verdict(f, kind, i.overrides);
        match v {
            Sensitivity::Maybe(category) | Sensitivity::Sensitive(category) => {
                out.protected.push(Protected {
                    node,
                    category,
                    reason,
                });
            }
            Sensitivity::Unknown => {
                if worth_reading(f, kind) {
                    out.needs_content.push(c.key);
                    if is_image(kind) {
                        out.pending_images += 1;
                    }
                }
            }
            Sensitivity::No => {
                // High needs the content read (spec §6.2); an installer
                // judged from its download source (F9) is at most Medium.
                let read = f.content.as_ref().is_some_and(|c| c.readable);
                let confidence = if read {
                    c.confidence
                } else {
                    c.confidence.min(Confidence::Medium)
                };
                let m = i.learning.multiplier(&c.group);
                let s = score(&c, f.key.size, has_default_name(f), m);
                let ev = evidence(&c, i.baselines, confidence, &reason, i.now);
                items
                    .entry(group)
                    .or_default()
                    .push((s, FindingItem { node, evidence: ev }));
                // The last-opened fallback has no count: unknown, never 0
                // (which reads "never opened").
                if c.never_opened {
                    out.use_counts.insert(node, 0);
                } else if !c.fallback {
                    out.use_counts.insert(node, times_opened(&f.usage, i.now));
                }
                out.reasons.insert(node, c.reason.clone());
                out.scores.insert(node, s);
                out.groups.insert(node, c.group.clone());
                if f.meta.icloud {
                    out.icloud.insert(node);
                }
            }
        }
    }
    for g in SmartGroup::ALL {
        let (Some(rule), Some(mut list)) = (on.get(&g), items.remove(&g)) else {
            continue;
        };
        list.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.node.cmp(&b.1.node)));
        out.findings.push(Finding {
            rule_id: rule.id.clone(),
            items: list.into_iter().map(|(_, it)| it).collect(),
        });
    }
    out.protected.sort_by_key(|p| p.node);
    out
}

/// Protection over 3a findings (spec §6.7): an item that is one of the
/// user's files in scope, with features for exactly its version, is judged
/// (by its name now, Review Focus 1) and dropped unless it is No. Returns
/// the dropped items judged Maybe or Sensitive, for "Probably important to
/// you". Folders, and files Grain has no features for, are left as they
/// are.
pub fn protect_rule_findings(
    findings: &mut [Finding],
    store: &FeatureStore,
    scope: &Scope,
    index: &Index,
) -> Vec<Protected> {
    protect_rule_findings_with(findings, store, scope, index, None)
}

/// [`protect_rule_findings`] honouring the user's "Not sensitive" marks.
pub fn protect_rule_findings_with(
    findings: &mut [Finding],
    store: &FeatureStore,
    scope: &Scope,
    index: &Index,
    overrides: Option<&Overrides>,
) -> Vec<Protected> {
    let mut protected = Vec::new();
    if store.is_empty() {
        return protected;
    }
    for f in findings.iter_mut() {
        f.items.retain(|it| {
            let id = it.node;
            let n = index.node(id);
            if !n.is_file() || !index.is_live(id) {
                return true;
            }
            let Some(feat) = store.find_live(n.inode, n.mtime, n.logical) else {
                return true;
            };
            let path = index.display_path(id);
            if !scope.contains(&path) {
                return true;
            }
            // Judged under the name it has now.
            let mut now = feat.clone();
            now.name = String::from_utf8_lossy(index.name(id)).into_owned();
            now.path = path;
            let kind = kind_of(&now);
            let (v, reason) = match overrides {
                Some(o) => verdict(&now, kind, o),
                None => judge(&now, kind),
            };
            match v {
                Sensitivity::No => true,
                Sensitivity::Unknown => false,
                Sensitivity::Maybe(category) | Sensitivity::Sensitive(category) => {
                    protected.push(Protected {
                        node: id,
                        category,
                        reason,
                    });
                    false
                }
            }
        });
    }
    protected.sort_by_key(|p| p.node);
    protected
}

/// Give smart rows their per-file words after `suggest::build`: the reason
/// is the top item's (spec §6.2's "This one is 4 months old…"), each item
/// gets its times opened, and a row holding an iCloud-synced file says
/// [`ICLOUD_CONSEQUENCE`] in its consequence.
pub fn annotate(suggestions: &mut [Suggestion], out: &SmartOutput) {
    for s in suggestions
        .iter_mut()
        .filter(|s| s.rule_id.starts_with(RULE_PREFIX))
    {
        let nodes: Vec<NodeId> = s
            .items
            .iter()
            .filter_map(|it| match it.target {
                crate::suggest::ItemTarget::Node(id) => Some(id),
                crate::suggest::ItemTarget::Command(_) => None,
            })
            .collect();
        if let Some(r) = nodes.first().and_then(|n| out.reasons.get(n)) {
            s.reason = r.clone();
        }
        for it in &mut s.items {
            if let crate::suggest::ItemTarget::Node(id) = it.target {
                it.times_opened = out.use_counts.get(&id).copied();
            }
        }
        if nodes.iter().any(|n| out.icloud.contains(n))
            && !s.consequence.contains(ICLOUD_CONSEQUENCE)
        {
            s.consequence = format!("{} {ICLOUD_CONSEQUENCE}.", s.consequence.trim_end());
        }
    }
}
