//! The user's category rules (stage 3c, spec Part B): they change only the
//! category and group a node is **shown** in, never a decision.
//!
//! A rule is *Folder is* `<path>` (the folder and everything in it),
//! *Extension is* `<ext, ext…>` or *Name contains* `<text>` (any case), with
//! a target category and an optional sub-group name. Rules are kept in
//! `category-rules.json` in Grain's support folder (versioned, mode 0600,
//! written temp-then-rename); a file that can't be understood is set aside
//! as `category-rules.json.broken` and the rules start empty, with a notice.
//!
//! [`apply_overlay`] writes the shown values into `Node.category` /
//! `Node.group` and keeps the built-in ones in the index's side array
//! ([`Index::builtin_category`]), which safety, Junk, Suggestions, smart
//! suggestions, duplicates' keeper order and System Data read. A snapshot
//! stores the built-in values; the caller applies the overlay again after
//! every load and after every [`super::apply`] / [`super::apply_subtree`]
//! (and [`crate::safety::apply`], since protected nodes never move), then
//! clears the caches built from the shown values
//! ([`crate::lens::ProjectionCache::clear`]).
//!
//! Which rule decides a node, most specific first: *Folder is* (the deepest
//! folder first) → *Name contains* → *Extension is*; then list order. A rule
//! matching a folder covers everything inside it; *Extension is* matches
//! files and packages (a package moves whole), never a plain folder. Inside
//! packages and projects only a *Folder is* rule on the package or project
//! itself, or above it, applies. Nodes whose built-in category is macOS,
//! System internals, Other accounts or Unattributed, and protected nodes,
//! never move.
//!
//! [`preview`] tells what a rule being written would move, from the same
//! read-only pass, and [`other_report`] what is still shown in Other (spec
//! §B5).
//!
//! Folder paths are matched like APFS does by default: `~` is the home, a
//! trailing slash and doubled slashes don't matter, and names compare
//! without case. A folder that doesn't exist moves nothing (the rule stays).

use super::{Category, NodeId};
use crate::error::{io_error, Result};
use crate::index::{flags, Index};
use crate::safety::Safety;
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::{Mutex, RwLock};

/// The rules file in Grain's support folder.
pub const FILE: &str = "category-rules.json";
/// The version this build reads and writes.
pub const VERSION: u32 = 1;
/// At most this many distinct user sub-group names.
pub const MAX_SUBGROUPS: usize = 64;
const MODE: u32 = 0o600;

/// What a rule matches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum RuleMatch {
    /// The folder at this path and everything in it (`~` is the home).
    FolderIs(String),
    /// Files (and packages) with one of these extensions; a leading dot and
    /// case don't matter.
    ExtensionIs(Vec<String>),
    /// Names containing this text, any case; a matching folder covers
    /// everything in it.
    NameContains(String),
}

/// One rule: what it matches, where it shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserRule {
    pub id: String,
    pub matcher: RuleMatch,
    /// Never one [`allowed_target`] refuses.
    pub target: Category,
    /// A sub-group of `target` to show the bytes in.
    pub subgroup: Option<String>,
}

/// The user's rules, in list order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserRules {
    pub version: u32,
    pub rules: Vec<UserRule>,
}

impl Default for UserRules {
    fn default() -> UserRules {
        UserRules {
            version: VERSION,
            rules: Vec::new(),
        }
    }
}

/// Whether a rule may show bytes in `c`: every category except macOS, System
/// internals, Other accounts and Unattributed.
pub fn allowed_target(c: Category) -> bool {
    !is_fixed(c)
}

/// The categories whose nodes never move and that no rule can target.
fn is_fixed(c: Category) -> bool {
    matches!(
        c,
        Category::MacOS
            | Category::SystemInternals
            | Category::OtherAccounts
            | Category::Unattributed
    )
}

/// What [`apply_overlay`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OverlayStats {
    /// The user sub-group names; name `i` has group id
    /// [`super::groups::COUNT`] `+ i`.
    pub subgroups: Vec<String>,
    /// Per rule, in list order: the allocated bytes of the counted files it
    /// decides (0 for a rule that matches nothing, which stays listed).
    pub moves: Vec<u64>,
    /// Per rule, in list order: how many counted files it decides.
    pub files: Vec<u32>,
    /// The ids of the rules whose sub-group was left out: a name past the
    /// [`MAX_SUBGROUPS`]th distinct one. Their bytes still move.
    pub refused_subgroups: Vec<String>,
}

/// One rule as `category-rules.json` stores it.
#[derive(Serialize, Deserialize)]
struct FileRule {
    id: String,
    #[serde(flatten)]
    matcher: RuleMatch,
    /// A [`Category`] discriminant.
    target: u8,
    subgroup: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct FileFormat {
    version: u32,
    rules: Vec<FileRule>,
}

impl UserRules {
    /// Load `dir/category-rules.json`. A missing file gives no rules. A file
    /// that can't be read gives no rules and a notice; one that can't be
    /// understood (not JSON, another version, a target that isn't a
    /// category a rule may use) is first set aside as
    /// `category-rules.json.broken`.
    pub fn load(dir: &Path) -> (UserRules, Option<String>) {
        let path = dir.join(FILE);
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return (UserRules::default(), None)
            }
            Err(e) => {
                return (
                    UserRules::default(),
                    Some(format!(
                        "Grain couldn't read your category rules ({e}), so it shows the built-in categories."
                    )),
                )
            }
        };
        match parse(&bytes) {
            Some(rules) => (rules, None),
            None => {
                let broken = dir.join(format!("{FILE}.broken"));
                let notice = if std::fs::rename(&path, &broken).is_ok() {
                    format!(
                        "Your category rules were damaged, so Grain shows the built-in categories. The old file is at {}.",
                        broken.display()
                    )
                } else {
                    "Your category rules were damaged, so Grain shows the built-in categories."
                        .to_string()
                };
                (UserRules::default(), Some(notice))
            }
        }
    }

    /// Write `dir/category-rules.json` (the folder is made when missing): a
    /// temp file with mode 0600, synced, then renamed into place, so a crash
    /// leaves the old file or the new one. Call [`UserRules::cap_subgroups`]
    /// first to hear which rules lose their sub-group.
    pub fn save(&self, dir: &Path) -> Result<()> {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let path = dir.join(FILE);
        let tmp = dir.join(format!("{FILE}.tmp"));
        let f = FileFormat {
            version: self.version,
            rules: self
                .rules
                .iter()
                .map(|r| FileRule {
                    id: r.id.clone(),
                    matcher: r.matcher.clone(),
                    target: r.target as u8,
                    subgroup: r.subgroup.clone(),
                })
                .collect(),
        };
        let bytes =
            serde_json::to_vec_pretty(&f).map_err(|e| io_error(&path, std::io::Error::other(e)))?;
        std::fs::create_dir_all(dir).map_err(|e| io_error(dir, e))?;
        // A leftover temp from an interrupted save is ours to replace.
        let _ = std::fs::remove_file(&tmp);
        let result = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(MODE)
            .open(&tmp)
            .and_then(|mut file| {
                // `mode` is cut by the umask only; set it exactly anyway.
                file.set_permissions(std::fs::Permissions::from_mode(MODE))?;
                file.write_all(&bytes)?;
                file.sync_all()
            })
            .map_err(|e| io_error(&tmp, e))
            .and_then(|()| std::fs::rename(&tmp, &path).map_err(|e| io_error(&path, e)));
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result
    }

    /// Drop the sub-group of every rule whose name is past the
    /// [`MAX_SUBGROUPS`]th distinct one (a name already used is no new
    /// one); returns those rules' ids, in list order.
    pub fn cap_subgroups(&mut self) -> Vec<String> {
        let (_, ids, refused) = assign_subgroups(&self.rules);
        for (rule, id) in self.rules.iter_mut().zip(ids) {
            if id.is_none() && subgroup_of(rule).is_some() {
                rule.subgroup = None;
            }
        }
        refused
    }
}

fn parse(bytes: &[u8]) -> Option<UserRules> {
    let f: FileFormat = serde_json::from_slice(bytes).ok()?;
    if f.version != VERSION {
        return None;
    }
    let rules = f
        .rules
        .into_iter()
        .map(|r| {
            let target = Category::from_u8(r.target).filter(|&c| allowed_target(c))?;
            Some(UserRule {
                id: r.id,
                matcher: r.matcher,
                target,
                subgroup: r.subgroup,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some(UserRules {
        version: f.version,
        rules,
    })
}

/// A rule's sub-group name, trimmed; `None` when empty.
fn subgroup_of(rule: &UserRule) -> Option<&str> {
    rule.subgroup
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// The distinct sub-group names in list order (at most [`MAX_SUBGROUPS`]),
/// each rule's group id, and the ids of the rules refused one.
fn assign_subgroups(rules: &[UserRule]) -> (Vec<String>, Vec<Option<u8>>, Vec<String>) {
    let mut names: Vec<String> = Vec::new();
    let mut ids = Vec::with_capacity(rules.len());
    let mut refused = Vec::new();
    for rule in rules {
        let Some(name) = subgroup_of(rule) else {
            ids.push(None);
            continue;
        };
        let at = match names.iter().position(|n| n == name) {
            Some(at) => Some(at),
            None if names.len() < MAX_SUBGROUPS => {
                names.push(name.to_string());
                Some(names.len() - 1)
            }
            None => None,
        };
        if at.is_none() {
            refused.push(rule.id.clone());
        }
        // COUNT + 63 = 91 fits a u8.
        ids.push(at.map(|i| (super::groups::COUNT + i) as u8));
    }
    (names, ids, refused)
}

/// The user sub-group names of the overlay applied last, by id −
/// [`super::groups::COUNT`]. Process-wide: [`super::group_name`] has no
/// index to ask. The names are interned, so each distinct name is leaked
/// once however often rules are applied.
static SUBGROUP_NAMES: RwLock<Vec<&'static str>> = RwLock::new(Vec::new());
static INTERNED: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());

fn intern(name: &str) -> &'static str {
    let mut set = INTERNED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&known) = set.get(name) {
        return known;
    }
    let leaked: &'static str = Box::leak(name.to_owned().into_boxed_str());
    set.insert(leaked);
    leaked
}

fn publish_subgroups(names: &[String]) {
    let interned: Vec<&'static str> = names.iter().map(|n| intern(n)).collect();
    *SUBGROUP_NAMES.write().unwrap_or_else(|e| e.into_inner()) = interned;
}

/// The name of user sub-group id `g`, as the overlay applied last named it.
pub(crate) fn subgroup_name(g: u8) -> Option<&'static str> {
    let at = usize::from(g).checked_sub(super::groups::COUNT)?;
    SUBGROUP_NAMES
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(at)
        .copied()
}

const FOLDER: u8 = 0;
const NAME: u8 = 1;
const EXTENSION: u8 = 2;

/// A rule that covers a node, ordered most specific first: kind (folder,
/// name, extension), then the deeper folder, then list order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Cand {
    kind: u8,
    /// Components of the folder path, negated so deeper sorts first.
    depth: Reverse<usize>,
    /// The rule's place in list order (a previewed rule takes the place of
    /// the rule it edits).
    order: usize,
    /// The rule's index in the list being walked.
    rule: usize,
}

fn better(a: Option<Cand>, b: Option<Cand>) -> Option<Cand> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// A *Name contains* rule, ready to match.
struct NameRule {
    rule: usize,
    /// Lowercase.
    needle: String,
}

/// An *Extension is* rule, ready to match.
struct ExtRule {
    rule: usize,
    /// Lowercase, without the dot.
    exts: Vec<String>,
}

/// The components of a *Folder is* path, lowercase, as a display path:
/// `~` expanded with `home`, empty and `.` components dropped, a leading
/// `/System/Volumes/Data` removed. `None` for a path that can't name a
/// folder (relative, `~` without a home, `~user`, `..`).
fn folder_components(raw: &str, home: Option<&str>) -> Option<Vec<String>> {
    let t = raw.trim();
    let expanded = if t == "~" {
        home?.to_string()
    } else if let Some(rest) = t.strip_prefix("~/") {
        format!("{}/{rest}", home?)
    } else {
        t.to_string()
    };
    if !expanded.starts_with('/') {
        return None;
    }
    let comps: Vec<String> = expanded
        .split('/')
        .filter(|c| !c.is_empty() && *c != ".")
        .map(str::to_lowercase)
        .collect();
    if comps.iter().any(|c| c == "..") {
        return None;
    }
    let data = ["system", "volumes", "data"];
    let comps = if comps.len() >= 3 && comps[..3] == data {
        comps[3..].to_vec()
    } else {
        comps
    };
    Some(comps)
}

fn lower(name: &[u8]) -> String {
    String::from_utf8_lossy(name).to_lowercase()
}

/// The folders `comps` names in `index`, names compared without case (on a
/// case-sensitive volume several may match). A path above the scan root
/// names the root.
fn find_folders(index: &Index, comps: &[String]) -> Vec<NodeId> {
    let root = index.root();
    let root_display = index.display_path(root).to_lowercase();
    let root_comps: Vec<&str> = root_display.split('/').filter(|c| !c.is_empty()).collect();
    let common = comps.len().min(root_comps.len());
    if comps[..common]
        .iter()
        .zip(&root_comps[..common])
        .any(|(a, b)| a != b)
    {
        return Vec::new();
    }
    let mut found = vec![root];
    for comp in comps.iter().skip(root_comps.len()) {
        found = found
            .iter()
            .flat_map(|&f| index.children(f))
            .filter(|&c| index.node(c).is_dir() && lower(index.name(c)) == *comp)
            .collect();
        if found.is_empty() {
            break;
        }
    }
    found.retain(|&f| index.node(f).is_dir());
    found
}

/// Whether `name` contains `needle` (lowercase), any case.
fn name_contains(name: &[u8], needle: &str) -> bool {
    if needle.is_ascii() {
        let n = needle.as_bytes();
        n.len() <= name.len() && name.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
    } else {
        lower(name).contains(needle)
    }
}

/// The extension of `name`: after the last dot, when that dot is neither
/// first (`.mov` is a hidden file) nor last.
fn extension(name: &[u8]) -> Option<&[u8]> {
    let dot = name.iter().rposition(|&b| b == b'.')?;
    (dot > 0 && dot + 1 < name.len()).then(|| &name[dot + 1..])
}

fn has_extension(name: &[u8], exts: &[String]) -> bool {
    let Some(ext) = extension(name) else {
        return false;
    };
    if ext.is_ascii() {
        exts.iter().any(|e| e.as_bytes().eq_ignore_ascii_case(ext))
    } else {
        let ext = lower(ext);
        exts.contains(&ext)
    }
}

/// Whether a user rule may show `id` elsewhere: not when its built-in
/// category is fixed ([`is_fixed`]) or unknown, nor when it is protected.
/// Inside a package, safety calls everything protected only because it is
/// part of the package: there a node moves with its package (`parent_moved`),
/// unless its own category is fixed or the scan flagged it protected.
fn movable(index: &Index, id: NodeId, parent_moved: bool) -> bool {
    let node = index.node(id);
    let fixed = !Category::from_u8(index.builtin_category(id)).is_some_and(|c| !is_fixed(c));
    if fixed || node.has(flags::PROTECTED) {
        return false;
    }
    if node.has(flags::IN_PACKAGE) {
        parent_moved
    } else {
        Safety::from_u8(node.safety) != Some(Safety::Protected)
    }
}

/// The rules of one list, ready to match against the index.
#[derive(Default)]
struct Matchers {
    /// Per folder, every *Folder is* rule naming it.
    folders: HashMap<NodeId, Vec<Cand>>,
    names: Vec<NameRule>,
    exts: Vec<ExtRule>,
    /// Per rule: its place in list order.
    order: Vec<usize>,
}

impl Matchers {
    /// `rules[i]` with its place in list order `order[i]`; rules with a
    /// target [`allowed_target`] refuses are left out.
    fn new(index: &Index, rules: &[&UserRule], order: &[usize], home: Option<&str>) -> Matchers {
        let mut m = Matchers {
            order: order.to_vec(),
            ..Matchers::default()
        };
        for (i, rule) in rules.iter().enumerate() {
            if !allowed_target(rule.target) {
                continue;
            }
            match &rule.matcher {
                RuleMatch::FolderIs(path) => {
                    let Some(comps) = folder_components(path, home) else {
                        continue;
                    };
                    let cand = Cand {
                        kind: FOLDER,
                        depth: Reverse(comps.len()),
                        order: order[i],
                        rule: i,
                    };
                    for f in find_folders(index, &comps) {
                        m.folders.entry(f).or_default().push(cand);
                    }
                }
                RuleMatch::NameContains(text) => {
                    let needle = text.trim().to_lowercase();
                    if !needle.is_empty() {
                        m.names.push(NameRule { rule: i, needle });
                    }
                }
                RuleMatch::ExtensionIs(list) => {
                    let exts: Vec<String> = list
                        .iter()
                        .map(|e| e.trim().trim_start_matches('.').to_lowercase())
                        .filter(|e| !e.is_empty())
                        .collect();
                    if !exts.is_empty() {
                        m.exts.push(ExtRule { rule: i, exts });
                    }
                }
            }
        }
        m
    }

    fn is_empty(&self) -> bool {
        self.folders.is_empty() && self.names.is_empty() && self.exts.is_empty()
    }
}

/// One way of reading a [`Matchers`] list: the rules (by index in that
/// list) it leaves out.
type Skip = [Option<usize>; 2];

fn skipped(skip: &Skip, rule: usize) -> bool {
    skip.contains(&Some(rule))
}

/// The pass that decides every node, in pre-order, for `N` readings of one
/// rule list at once (each leaving out its [`Skip`] rules). `visit` gets
/// each node and, per reading, the rule that shows it elsewhere (`None`
/// when no rule covers it or it can't move): see the module docs for which
/// rule wins and what never moves. Reads only the index.
fn walk<const N: usize>(
    index: &Index,
    m: &Matchers,
    skip: [Skip; N],
    mut visit: impl FnMut(NodeId, [Option<Cand>; N]),
) {
    // The candidates of a node's own matches, reused between nodes.
    let mut own: Vec<Cand> = Vec::new();
    // Per reading: the best rule covering the parent, and whether the
    // parent was shown elsewhere.
    let mut stack: Vec<(NodeId, [Option<Cand>; N], [bool; N])> =
        vec![(index.root(), [None; N], [false; N])];
    while let Some((id, inherited, parent_moved)) = stack.pop() {
        let node = index.node(id);
        let inside = node.has(flags::IN_PACKAGE) || node.part != 0;
        let mut best = inherited;
        if !inside {
            let package = node.has(flags::PACKAGE);
            let project = node.is_dir()
                && node.part == 0
                && index.builtin_category(id) == Category::Projects as u8;
            own.clear();
            if let Some(f) = m.folders.get(&id) {
                own.extend_from_slice(f);
            }
            if !project {
                let name = index.name(id);
                for r in &m.names {
                    if name_contains(name, &r.needle) {
                        own.push(Cand {
                            kind: NAME,
                            depth: Reverse(0),
                            order: m.order[r.rule],
                            rule: r.rule,
                        });
                    }
                }
                if !node.is_dir() || package {
                    for r in &m.exts {
                        if has_extension(name, &r.exts) {
                            own.push(Cand {
                                kind: EXTENSION,
                                depth: Reverse(0),
                                order: m.order[r.rule],
                                rule: r.rule,
                            });
                        }
                    }
                }
            }
            for (v, slot) in best.iter_mut().enumerate() {
                if package || project {
                    *slot = slot.filter(|c| c.kind == FOLDER);
                }
                for c in own.iter().filter(|c| !skipped(&skip[v], c.rule)) {
                    *slot = better(*slot, Some(*c));
                }
            }
        }
        let mut moved = [false; N];
        let mut shown = [None; N];
        for v in 0..N {
            if best[v].is_some() && movable(index, id, parent_moved[v]) {
                moved[v] = true;
                shown[v] = best[v];
            }
        }
        visit(id, shown);
        stack.extend(index.children(id).map(|c| (c, best, moved)));
    }
}

/// Whether `node` is a file the totals count (not a folder, a hard-link
/// duplicate or a removed node).
fn counted(index: &Index, id: NodeId) -> bool {
    let node = index.node(id);
    !node.is_dir() && node.flags & (flags::HARDLINK_DUP | flags::REMOVED) == 0
}

/// Show `index` with `rules` over the built-in classification: every node
/// is first put back to its built-in category and group (the side array is
/// made on first use), then each node a rule covers is shown in the rule's
/// category and sub-group (see the module docs for which rule wins and
/// what never moves). `home` is the home `~` stands for. Run after
/// [`super::apply`] and [`crate::safety::apply`]; then clear the caches
/// built from the shown values. Empty rules show the built-in values.
pub fn apply_overlay(index: &mut Index, rules: &UserRules, home: Option<&str>) -> OverlayStats {
    index.restore_builtin();
    let (names, groups, refused) = assign_subgroups(&rules.rules);
    publish_subgroups(&names);
    let mut stats = OverlayStats {
        subgroups: names,
        moves: vec![0; rules.rules.len()],
        files: vec![0; rules.rules.len()],
        refused_subgroups: refused,
    };
    let list: Vec<&UserRule> = rules.rules.iter().collect();
    let order: Vec<usize> = (0..list.len()).collect();
    let m = Matchers::new(index, &list, &order, home);
    if m.is_empty() {
        return stats;
    }
    // The walk reads the index; the nodes it moves are written after.
    let mut shown: Vec<(NodeId, u32)> = Vec::new();
    walk(index, &m, [[None; 2]], |id, [c]| {
        let Some(c) = c else {
            return;
        };
        if counted(index, id) {
            let bytes = index.node(id).allocated;
            stats.moves[c.rule] = stats.moves[c.rule].saturating_add(bytes);
            stats.files[c.rule] = stats.files[c.rule].saturating_add(1);
        }
        shown.push((id, c.rule as u32));
    });
    for (id, rule) in shown {
        let rule = rule as usize;
        let group = groups[rule].unwrap_or(super::groups::NONE);
        index.set_shown(id, rules.rules[rule].target as u8, group);
    }
    stats
}

/// What a rule would move: [`preview`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Preview {
    /// The allocated bytes of the counted files the rule would decide (as
    /// [`OverlayStats::moves`] would report it).
    pub bytes: u64,
    /// How many counted files it would decide.
    pub files: u32,
    /// Where those bytes are shown without the rule, largest first (ties by
    /// category order); sums to `bytes`. A file already in the target
    /// category is listed under it.
    pub from: Vec<(Category, u64)>,
}

/// What `candidate` would move if it were saved into `rules`: in place of
/// the rule with its id (an edit), else last. Computed in one read-only
/// pass over the index (the index is not changed): equal to what
/// [`apply_overlay`] reports for it after saving. `from` is where each of
/// those files is shown with the other rules alone (the rule it edits left
/// out). `home` is the home `~` stands for.
pub fn preview(
    index: &Index,
    rules: &UserRules,
    candidate: &UserRule,
    home: Option<&str>,
) -> Preview {
    let mut out = Preview::default();
    if !allowed_target(candidate.target) {
        return out;
    }
    let edits = rules.rules.iter().position(|r| r.id == candidate.id);
    let n = rules.rules.len();
    let mut list: Vec<&UserRule> = rules.rules.iter().collect();
    list.push(candidate);
    let mut order: Vec<usize> = (0..=n).collect();
    order[n] = edits.unwrap_or(n);
    let m = Matchers::new(index, &list, &order, home);
    if m.is_empty() {
        return out;
    }
    let mut from = [0u64; Category::ALL.len()];
    // Reading 0: the list with the candidate; reading 1: without it.
    walk(
        index,
        &m,
        [[edits, None], [edits, Some(n)]],
        |id, [with, without]| {
            if with.is_none_or(|c| c.rule != n) || !counted(index, id) {
                return;
            }
            let bytes = index.node(id).allocated;
            out.bytes = out.bytes.saturating_add(bytes);
            out.files = out.files.saturating_add(1);
            let was = match without {
                Some(c) => Some(list[c.rule].target),
                None => Category::from_u8(index.builtin_category(id)),
            };
            if let Some(c) = was {
                from[c.index()] = from[c.index()].saturating_add(bytes);
            }
        },
    );
    out.from = Category::ALL
        .iter()
        .zip(from)
        .filter(|&(_, b)| b > 0)
        .map(|(&c, b)| (c, b))
        .collect();
    out.from.sort_by_key(|&(c, b)| (Reverse(b), c));
    out
}

/// What is still shown in Other: [`other_report`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OtherReport {
    /// The allocated bytes of the counted files shown in Other.
    pub other_bytes: u64,
    /// The allocated bytes of every counted file (what the scan saw used;
    /// the caller may put the disk's used space in its place).
    pub used_bytes: u64,
    /// Folders by the Other bytes inside them, largest first.
    pub folders: Vec<(NodeId, u64)>,
    /// Extensions (lowercase, without the dot) by Other bytes, largest
    /// first.
    pub extensions: Vec<(String, u64)>,
}

/// A folder holding at least this share (in tenths) of a listed folder's
/// Other bytes repeats it.
const REPEAT_TENTHS: u128 = 9;

/// What is still shown in Other (spec §B5): its bytes and the scan's used
/// bytes; up to `limit` folders a *Folder is* rule could name, by the Other
/// bytes inside them; up to `limit` extensions an *Extension is* rule could
/// match, by Other bytes.
///
/// Folders: the scan root, the home and the folders above it are never
/// listed, nor packages or anything inside a package or project. Taken
/// biggest first; a folder holding ≥ 90 % of a listed ancestor's Other
/// bytes repeats it and takes its place (the deeper folder says more), and
/// a smaller folder inside a listed one is listed as well.
///
/// Extensions: files outside packages and projects by their own extension,
/// and packages by theirs with the Other bytes inside them (an extension
/// rule moves a package whole); a name without an extension is left out.
pub fn other_report(index: &Index, limit: u32, home: Option<&str>) -> OtherReport {
    let other = Category::Other as u8;
    let mut report = OtherReport::default();
    // Every folder, in pre-order, with the slot of its parent folder and
    // the Other bytes inside it.
    let mut dirs: Vec<NodeId> = Vec::new();
    let mut parent: Vec<u32> = Vec::new();
    let mut sums: Vec<u64> = Vec::new();
    let mut exts: HashMap<Vec<u8>, u64> = HashMap::new();
    let mut stack: Vec<(NodeId, u32)> = vec![(index.root(), u32::MAX)];
    while let Some((id, up)) = stack.pop() {
        let node = index.node(id);
        if node.is_dir() {
            let slot = dirs.len() as u32;
            dirs.push(id);
            parent.push(up);
            sums.push(0);
            stack.extend(index.children(id).map(|c| (c, slot)));
            continue;
        }
        if !counted(index, id) {
            continue;
        }
        report.used_bytes = report.used_bytes.saturating_add(node.allocated);
        if node.category != other {
            continue;
        }
        report.other_bytes = report.other_bytes.saturating_add(node.allocated);
        if let Some(sum) = sums.get_mut(up as usize) {
            *sum = sum.saturating_add(node.allocated);
        }
        if !node.has(flags::IN_PACKAGE) && node.part == 0 {
            if let Some(ext) = extension(index.name(id)) {
                let e = exts.entry(ext.to_ascii_lowercase()).or_default();
                *e = e.saturating_add(node.allocated);
            }
        }
    }
    // Children come after their parent in pre-order: add up backwards.
    for slot in (0..dirs.len()).rev() {
        if let Some(up) = parent.get(slot).map(|&p| p as usize) {
            if up < slot {
                sums[up] = sums[up].saturating_add(sums[slot]);
            }
        }
    }

    // Packages, by their extension.
    for (slot, &id) in dirs.iter().enumerate() {
        let node = index.node(id);
        if sums[slot] > 0
            && node.has(flags::PACKAGE)
            && !node.has(flags::IN_PACKAGE)
            && node.part == 0
        {
            if let Some(ext) = extension(index.name(id)) {
                let e = exts.entry(ext.to_ascii_lowercase()).or_default();
                *e = e.saturating_add(sums[slot]);
            }
        }
    }
    let mut ext_list: Vec<(String, u64)> = exts.into_iter().map(|(e, b)| (lower(&e), b)).collect();
    // Two spellings may lowercase alike only outside ASCII: merge them.
    ext_list.sort_by(|a, b| a.0.cmp(&b.0));
    ext_list.dedup_by(|a, b| {
        let same = a.0 == b.0;
        if same {
            b.1 = b.1.saturating_add(a.1);
        }
        same
    });
    ext_list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ext_list.truncate(limit as usize);
    report.extensions = ext_list;

    // Folders.
    let home_comps = home.and_then(|h| folder_components(h, None));
    let above_home: BTreeSet<NodeId> = home_comps
        .map(|comps| {
            let mut set = BTreeSet::new();
            for f in find_folders(index, &comps) {
                let mut at = f.0;
                while at != u32::MAX {
                    set.insert(NodeId(at));
                    at = index.node(NodeId(at)).parent;
                }
            }
            set
        })
        .unwrap_or_default();
    let mut cands: Vec<(u64, usize, usize)> = Vec::new(); // (bytes, depth, slot)
    for (slot, &id) in dirs.iter().enumerate() {
        let node = index.node(id);
        if sums[slot] == 0
            || id == index.root()
            || above_home.contains(&id)
            || node.has(flags::PACKAGE)
            || node.has(flags::IN_PACKAGE)
            || node.part != 0
        {
            continue;
        }
        let mut depth = 0;
        let mut up = parent[slot];
        while up != u32::MAX {
            depth += 1;
            up = parent[up as usize];
        }
        cands.push((sums[slot], depth, slot));
    }
    // Biggest first; at equal bytes the outer folder first, so the inner
    // one (which then holds all of it) takes its place.
    cands.sort_by_key(|&(b, d, slot)| (Reverse(b), d, slot));
    let limit = limit as usize;
    let mut listed: BTreeSet<usize> = BTreeSet::new();
    for (bytes, _, slot) in cands {
        let full = listed.len() >= limit;
        if full {
            let smallest = listed.iter().map(|&s| sums[s]).min().unwrap_or(0);
            if u128::from(bytes) * 10 < u128::from(smallest) * REPEAT_TENTHS {
                break;
            }
        }
        // The nearest listed folder above.
        let mut up = parent[slot];
        while up != u32::MAX && !listed.contains(&(up as usize)) {
            up = parent[up as usize];
        }
        if up != u32::MAX && u128::from(bytes) * 10 >= u128::from(sums[up as usize]) * REPEAT_TENTHS
        {
            listed.remove(&(up as usize));
            listed.insert(slot);
        } else if !full {
            listed.insert(slot);
        }
    }
    let mut folders: Vec<(NodeId, u64)> = listed.iter().map(|&s| (dirs[s], sums[s])).collect();
    folders.sort_by_key(|&(id, b)| (Reverse(b), id));
    report.folders = folders;
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classify::groups;
    use crate::testkit::{VirtualTree, VIRTUAL_HOME};
    use std::path::Path;
    use std::sync::Mutex;

    const HOME: Option<&str> = Some(VIRTUAL_HOME);
    const NOW: i64 = 1_800_000_000;
    const DAY: i64 = 86_400;
    const MB: u64 = 1_000_000;

    /// Every test that applies an overlay holds this: sub-group names
    /// belong to the overlay applied last, process-wide, and two tests read
    /// them back through `group_name`.
    static NAMES: Mutex<()> = Mutex::new(());

    fn names_lock() -> std::sync::MutexGuard<'static, ()> {
        NAMES.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn rule(id: &str, matcher: RuleMatch, target: Category) -> UserRule {
        UserRule {
            id: id.into(),
            matcher,
            target,
            subgroup: None,
        }
    }

    fn folder(id: &str, path: &str, target: Category) -> UserRule {
        rule(id, RuleMatch::FolderIs(path.into()), target)
    }

    fn name(id: &str, text: &str, target: Category) -> UserRule {
        rule(id, RuleMatch::NameContains(text.into()), target)
    }

    fn ext(id: &str, exts: &[&str], target: Category) -> UserRule {
        rule(
            id,
            RuleMatch::ExtensionIs(exts.iter().map(|e| e.to_string()).collect()),
            target,
        )
    }

    fn rules(list: Vec<UserRule>) -> UserRules {
        UserRules {
            version: VERSION,
            rules: list,
        }
    }

    fn id(index: &Index, path: &str) -> NodeId {
        let full = path.replacen('~', VIRTUAL_HOME, 1);
        index
            .find(Path::new(&full))
            .unwrap_or_else(|| panic!("no {full}"))
    }

    fn shown(index: &Index, path: &str) -> Category {
        Category::from_u8(index.node(id(index, path)).category).unwrap()
    }

    fn builtin(index: &Index, path: &str) -> Category {
        Category::from_u8(index.builtin_category(id(index, path))).unwrap()
    }

    /// Every node's (category, group), as stored.
    fn classes(index: &Index) -> Vec<(u8, u8)> {
        index
            .ids()
            .map(|i| (index.node(i).category, index.node(i).group))
            .collect()
    }

    fn work_tree() -> Index {
        let mut t = VirtualTree::new(NOW);
        t.file("~/Work/Renders/a.mov", 3 * MB, 10)
            .file("~/Work/notes.txt", MB, 10)
            .file("~/Work/x.bin", 2 * MB, 10)
            .file("~/Else/y.bin", 5 * MB, 10);
        t.finish()
    }

    #[test]
    fn folder_rule_moves_the_subtree() {
        let _names = names_lock();
        let mut index = work_tree();
        assert_eq!(shown(&index, "~/Work/x.bin"), Category::Other);
        let r = rules(vec![folder("r1", "~/Work", Category::Documents)]);
        let stats = apply_overlay(&mut index, &r, HOME);
        for p in [
            "~/Work",
            "~/Work/Renders",
            "~/Work/Renders/a.mov",
            "~/Work/notes.txt",
            "~/Work/x.bin",
        ] {
            assert_eq!(shown(&index, p), Category::Documents, "{p}");
        }
        assert_eq!(shown(&index, "~/Else/y.bin"), Category::Other);
        // The built-in values stay readable.
        assert_eq!(builtin(&index, "~/Work/x.bin"), Category::Other);
        assert_eq!(builtin(&index, "~/Work/Renders/a.mov"), Category::Videos);
        assert_eq!(stats.moves, vec![6 * MB]);
        assert_eq!(stats.files, vec![3]);
        // The shown totals move; the built-in ones don't.
        let shown_docs = crate::classify::category_totals(&index)
            .into_iter()
            .find(|&(c, _)| c == Category::Documents)
            .map(|(_, b)| b);
        assert_eq!(shown_docs, Some(6 * MB));
        let builtin_docs = crate::classify::builtin_category_totals(&index)
            .into_iter()
            .find(|&(c, _)| c == Category::Documents)
            .map(|(_, b)| b);
        assert_eq!(builtin_docs, Some(MB));
        // Applying again (or other rules) starts from the built-in values.
        let stats = apply_overlay(&mut index, &rules(vec![]), HOME);
        assert_eq!(shown(&index, "~/Work/x.bin"), Category::Other);
        assert!(stats.moves.is_empty());
    }

    #[test]
    fn name_contains_folder_moves_its_files() {
        let _names = names_lock();
        let mut t = VirtualTree::new(NOW);
        t.file("~/Downloads/Python Course 2024/lecture1.mp4", 4 * MB, 10)
            .file("~/Downloads/Python Course 2024/deep/notes.bin", MB, 10)
            .file("~/Desktop/my-COURSE.bin", MB, 10)
            .file("~/Desktop/other.bin", MB, 10);
        let mut index = t.finish();
        let mut r = name("r1", "course", Category::Documents);
        r.subgroup = Some("Courses".into());
        let stats = apply_overlay(&mut index, &rules(vec![r]), HOME);
        assert_eq!(stats.subgroups, vec!["Courses".to_string()]);
        let user = groups::COUNT as u8;
        for p in [
            "~/Downloads/Python Course 2024",
            "~/Downloads/Python Course 2024/lecture1.mp4",
            "~/Downloads/Python Course 2024/deep/notes.bin",
            "~/Desktop/my-COURSE.bin",
        ] {
            assert_eq!(shown(&index, p), Category::Documents, "{p}");
            assert_eq!(index.node(id(&index, p)).group, user, "{p}");
        }
        assert_eq!(crate::classify::group_name(user), Some("Courses"));
        assert_eq!(shown(&index, "~/Desktop/other.bin"), Category::Other);
        assert_eq!(stats.moves, vec![6 * MB]);
        assert!(crate::classify::group_totals(&index).contains(&(
            Category::Documents,
            "Courses",
            6 * MB
        )));
    }

    #[test]
    fn extension_rule_on_a_package_moves_it_whole() {
        let _names = names_lock();
        let mut t = VirtualTree::new(NOW);
        t.package("~/Music/Song.logicx")
            .file("~/Music/Song.logicx/Alternatives/000/x.wav", 2 * MB, 10)
            .file("~/Music/Song.logicx/ProjectData", MB, 10)
            .file("~/Music/loose.wav", MB, 10)
            .dir("~/Music/folder.logicx");
        let mut index = t.finish();
        let r = rules(vec![
            ext("wav", &["wav"], Category::Videos),
            ext("logic", &["logicx"], Category::Archives),
        ]);
        let stats = apply_overlay(&mut index, &r, HOME);
        for p in [
            "~/Music/Song.logicx",
            "~/Music/Song.logicx/Alternatives/000/x.wav",
            "~/Music/Song.logicx/ProjectData",
        ] {
            assert_eq!(shown(&index, p), Category::Archives, "{p}");
        }
        // Outside the package the wav rule applies; a plain folder named
        // like a package is no package.
        assert_eq!(shown(&index, "~/Music/loose.wav"), Category::Videos);
        assert_ne!(shown(&index, "~/Music/folder.logicx"), Category::Archives);
        assert_eq!(stats.moves, vec![MB, 3 * MB]);
    }

    #[test]
    fn specificity_order() {
        let _names = names_lock();
        let mut t = VirtualTree::new(NOW);
        t.file("~/Work/Renders/a.bin", MB, 10)
            .file("~/Work/b.bin", MB, 10)
            .file("~/Work/draft.bin", MB, 10)
            .file("~/Else/draft.bin", MB, 10)
            .file("~/Else/z.bin", MB, 10);
        let base = t.finish();

        // A deeper folder beats a shallower one, whatever the list order.
        let mut index = base.clone();
        apply_overlay(
            &mut index,
            &rules(vec![
                folder("shallow", "~/Work", Category::Documents),
                folder("deep", "~/Work/Renders", Category::Videos),
            ]),
            HOME,
        );
        assert_eq!(shown(&index, "~/Work/Renders/a.bin"), Category::Videos);
        assert_eq!(shown(&index, "~/Work/b.bin"), Category::Documents);

        // A folder beats a name, a name beats an extension.
        let mut index = base.clone();
        apply_overlay(
            &mut index,
            &rules(vec![
                ext("bin", &["bin"], Category::Audio),
                name("draft", "draft", Category::Photos),
                folder("work", "~/Work", Category::Documents),
            ]),
            HOME,
        );
        assert_eq!(shown(&index, "~/Work/draft.bin"), Category::Documents);
        assert_eq!(shown(&index, "~/Else/draft.bin"), Category::Photos);
        assert_eq!(shown(&index, "~/Else/z.bin"), Category::Audio);

        // List order breaks ties.
        let mut index = base;
        apply_overlay(
            &mut index,
            &rules(vec![
                ext("first", &["bin"], Category::Audio),
                ext("second", &["bin"], Category::Archives),
                name("n1", "draft", Category::Photos),
                name("n2", "DRAFT", Category::Videos),
            ]),
            HOME,
        );
        assert_eq!(shown(&index, "~/Else/z.bin"), Category::Audio);
        assert_eq!(shown(&index, "~/Else/draft.bin"), Category::Photos);
    }

    #[test]
    fn unmovable_categories_and_protected_stay() {
        let _names = names_lock();
        let mut t = VirtualTree::new(NOW);
        t.file("~/Library/Logs/app.log", MB, 10)
            .file("/Users/bob/secret.bin", MB, 10)
            .file("~/.claude/projects/p/chat.jsonl", MB, 10)
            .file("~/Work/x.bin", MB, 10)
            .file("~/Work/mac.bin", MB, 10)
            .file("~/Work/gone.bin", MB, 10);
        let mut index = t.finish();
        // macOS and Unattributed come from accounting, not classify.
        let mac = id(&index, "~/Work/mac.bin");
        index.node_mut(mac).category = Category::MacOS as u8;
        let gone = id(&index, "~/Work/gone.bin");
        index.node_mut(gone).category = Category::Unattributed as u8;
        assert_eq!(
            builtin(&index, "~/Library/Logs/app.log"),
            Category::SystemInternals
        );
        assert_eq!(
            builtin(&index, "/Users/bob/secret.bin"),
            Category::OtherAccounts
        );
        let chat = id(&index, "~/.claude/projects/p/chat.jsonl");
        assert_eq!(
            Safety::from_u8(index.node(chat).safety),
            Some(Safety::Protected)
        );
        let before_chat = shown(&index, "~/.claude/projects/p/chat.jsonl");

        let r = rules(vec![
            folder("all", "/", Category::Documents),
            ext("ext", &["log", "bin", "jsonl"], Category::Videos),
        ]);
        apply_overlay(&mut index, &r, HOME);
        assert_eq!(
            shown(&index, "~/Library/Logs/app.log"),
            Category::SystemInternals
        );
        assert_eq!(
            shown(&index, "/Users/bob/secret.bin"),
            Category::OtherAccounts
        );
        assert_eq!(shown(&index, "~/Work/mac.bin"), Category::MacOS);
        assert_eq!(shown(&index, "~/Work/gone.bin"), Category::Unattributed);
        assert_eq!(
            shown(&index, "~/.claude/projects/p/chat.jsonl"),
            before_chat
        );
        assert_eq!(shown(&index, "~/Work/x.bin"), Category::Documents);
    }

    #[test]
    fn allowed_targets() {
        for c in Category::ALL {
            let refused = matches!(
                c,
                Category::MacOS
                    | Category::SystemInternals
                    | Category::OtherAccounts
                    | Category::Unattributed
            );
            assert_eq!(allowed_target(c), !refused, "{c:?}");
        }
    }

    #[test]
    fn inside_projects_only_folder_rules_on_the_root() {
        let _names = names_lock();
        let mut t = VirtualTree::new(NOW);
        t.file("~/Code/app/Cargo.toml", MB, 10)
            .file("~/Code/app/src/main.rs", MB, 10)
            .file("~/Code/app/target/debug/big.bin", 4 * MB, 10);
        let base = t.finish();
        assert_eq!(builtin(&base, "~/Code/app"), Category::Projects);
        let paths = [
            "~/Code/app",
            "~/Code/app/Cargo.toml",
            "~/Code/app/src/main.rs",
            "~/Code/app/target/debug/big.bin",
        ];

        let mut index = base.clone();
        let stats = apply_overlay(
            &mut index,
            &rules(vec![
                ext("rs", &["rs", "toml"], Category::Documents),
                name("big", "big", Category::Videos),
                name("app", "app", Category::Videos),
                folder("src", "~/Code/app/src", Category::Photos),
            ]),
            HOME,
        );
        assert_eq!(classes(&index), classes(&base));
        assert_eq!(stats.moves, vec![0, 0, 0, 0]);

        // On the root, or above it, a folder rule moves the project whole.
        for root in ["~/Code/app", "~/Code", "~/code/APP/"] {
            let mut index = base.clone();
            apply_overlay(
                &mut index,
                &rules(vec![folder("root", root, Category::Archives)]),
                HOME,
            );
            for p in paths {
                assert_eq!(shown(&index, p), Category::Archives, "{root} {p}");
            }
            // Parts stay: decisions read them.
            let main = id(&index, "~/Code/app/target/debug/big.bin");
            assert_eq!(index.node(main).part, base.node(main).part);
        }
    }

    // ------------------------------------------------------- decisions

    /// Everything a decision produced over `index`, recomputed from scratch:
    /// safety levels, junk findings, smart findings over the 3b synthetic
    /// fixture, and System Data (item list and the System Settings figure).
    #[derive(Debug, PartialEq)]
    struct Decisions {
        safety: Vec<u8>,
        junk: Vec<crate::junk::Finding>,
        smart: Vec<crate::junk::Finding>,
        protected: Vec<crate::relevance::smart::Protected>,
        needs_content: Vec<crate::relevance::features::FileKey>,
        /// The project roots smart suggestions stay out of.
        smart_excluded: Vec<String>,
        system_data: crate::accounting::system_data::SystemData,
        settings: crate::accounting::SettingsView,
    }

    /// No app use known; every project last touched 400 days ago, so the
    /// idle-project rules (which find the project root by category) fire.
    struct OldProjects;
    impl crate::usage::UsageLookup for OldProjects {
        fn app_last_used(&self, _: &str) -> Option<i64> {
            None
        }
        fn app_use_count(&self, _: &str) -> Option<u32> {
            None
        }
        fn project_last_active(&self, _: &str) -> Option<i64> {
            Some(NOW - 400 * DAY)
        }
    }

    struct FixedClock;
    impl crate::overrides::Clock for FixedClock {
        fn now(&self) -> i64 {
            NOW
        }
    }

    /// The synthetic study texts and personal documents, as files in
    /// `~/Downloads` added 400 days ago and never opened, beside a caches
    /// folder, app data, logs, Xcode's DerivedData and a project.
    fn decision_tree() -> (Index, Vec<crate::relevance::features::FileFeatures>) {
        let cases = crate::relevance::synthetic::cases();
        let mut t = VirtualTree::new(NOW);
        for (file, _, _) in &cases {
            t.file(&format!("~/Downloads/{file}"), 20_000, 400);
        }
        // Documents opened lately: this Mac records use of documents.
        for i in 0..6 {
            t.file(&format!("~/Downloads/opened{i}.pdf"), 20_000, 400);
        }
        t.file("~/Downloads/installer.dmg", 80 * MB, 400)
            .file("~/Library/Caches/com.example.app/blob.bin", 50 * MB, 3)
            .file("~/Library/Caches/com.example.app/Cache.db", 5 * MB, 3)
            .file("~/Library/Application Support/Example/data.db", 7 * MB, 3)
            .file("~/Library/Logs/old.log", 2 * MB, 100)
            .file(
                "~/Library/Developer/Xcode/DerivedData/App-abc/Build/x.o",
                9 * MB,
                100,
            )
            .file("~/Code/app/Cargo.toml", MB, 10)
            .file("~/Code/app/target/debug/app", 12 * MB, 10)
            .file("~/.claude/projects/p/chat.jsonl", MB, 10);
        let index = t.finish();
        let feature = |file: &str, text: &str| {
            let mut f = crate::relevance::synthetic::read(file, text);
            let n = index.node(id(&index, &format!("~/Downloads/{file}")));
            f.key.inode = n.inode;
            f.key.mtime = n.mtime;
            f.key.size = n.logical;
            f.usage.date_added = Some(NOW - 400 * DAY);
            f
        };
        let mut features: Vec<_> = cases
            .iter()
            .map(|(file, text, _)| feature(file, text))
            .collect();
        for i in 0..6 {
            let mut f = feature(&format!("opened{i}.pdf"), "Meeting notes.");
            f.usage.last_used = Some(NOW - (i + 2) * DAY);
            f.usage.use_count = Some(3);
            f.usage.used_dates = vec![NOW - 300 * DAY, NOW - 100 * DAY, NOW - (i + 2) * DAY];
            features.push(f);
        }
        (index, features)
    }

    fn decisions(
        index: &mut Index,
        features: &[crate::relevance::features::FileFeatures],
    ) -> Decisions {
        use crate::accounting::{Container, Volume};
        use crate::relevance::{
            baseline::Baselines, features::FeatureStore, kind::Scope, learn::Learning, smart,
        };
        use std::collections::{HashMap, HashSet};
        use std::sync::Arc;

        crate::safety::apply_with_home(index, HOME);
        let index: &Index = index;
        let safety = index.ids().map(|i| index.node(i).safety).collect();

        let dir = tempfile::tempdir().unwrap();
        let clock: Arc<dyn crate::overrides::Clock> = Arc::new(FixedClock);
        let overrides = crate::overrides::Overrides::empty(Arc::clone(&clock));
        let rules = crate::rules::load(crate::rules::builtin(), None);
        let installed = HashSet::new();
        let defaults = HashMap::new();
        let cx = crate::junk::Context {
            index,
            home: VIRTUAL_HOME,
            now: NOW,
            usage: &OldProjects,
            installed_apps: &installed,
            excluded: &[],
            toolchain_defaults: &defaults,
        };
        let junk = crate::junk::evaluate(&rules, &cx, &overrides);

        let mut store = FeatureStore::empty(dir.path());
        for f in features {
            store.put(f.clone());
        }
        let scope = Scope::new(VIRTUAL_HOME, "~/Desktop", &["~/Downloads".into()], index);
        let refs: Vec<_> = store.iter().collect();
        let baselines = Baselines::build(&refs, &scope, NOW);
        let learning = Learning::empty(dir.path(), Arc::clone(&clock));
        let claimed = smart::claimed_by(&junk, &rules, &overrides);
        let out = smart::evaluate(&smart::SmartInput {
            store: &store,
            index,
            scope: &scope,
            baselines: &baselines,
            learning: &learning,
            rules: &rules,
            overrides: &overrides,
            now: NOW,
            claimed: &claimed,
        });

        let vol = |name: &str, role: &str, in_use: u64| Volume {
            name: name.into(),
            uuid: String::new(),
            roles: vec![role.into()],
            in_use,
        };
        let container = Container {
            capacity: 500_000 * MB,
            free: 100_000 * MB,
            volumes: vec![
                vol("Macintosh HD", "System", 12_000 * MB),
                vol("Data", "Data", 300_000 * MB),
                vol("VM", "VM", 2_000 * MB),
            ],
            ..Default::default()
        };
        let acc = crate::accounting::account(index, container, None, Vec::new());
        let system_data = crate::accounting::system_data::system_data(index, &acc);
        Decisions {
            safety,
            junk,
            smart: out.findings,
            protected: out.protected,
            needs_content: out.needs_content,
            smart_excluded: scope.excluded_roots(),
            system_data,
            settings: acc.settings,
        }
    }

    #[test]
    fn rules_change_no_decision() {
        let _names = names_lock();
        let (mut index, features) = decision_tree();
        let before = decisions(&mut index, &features);
        // The fixture decides something in every area, so equal means equal.
        assert!(
            before.junk.iter().any(|f| !f.items.is_empty()),
            "{:?}",
            before.junk
        );
        let project_build = id(&index, "~/Code/app/target");
        assert!(
            before
                .junk
                .iter()
                .any(|f| f.items.iter().any(|i| i.node == project_build)),
            "no idle-project finding: {:?}",
            before.junk
        );
        assert!(!before.smart.is_empty(), "no smart finding");
        assert!(!before.protected.is_empty(), "nothing protected");
        assert!(before.system_data.total > 0);
        assert!(before
            .smart_excluded
            .iter()
            .any(|p| p.ends_with("/Code/app")));

        let mut caches = folder("caches", "~/Library/Caches", Category::Documents);
        caches.subgroup = Some("Mine".into());
        let r = rules(vec![
            caches,
            folder("downloads", "~/Downloads", Category::Videos),
            folder("support", "~/Library/Application Support", Category::Photos),
            folder("derived", "~/Library/Developer", Category::Documents),
            folder("code", "~/Code", Category::Documents),
            name("log", "log", Category::Audio),
            ext("txt", &["txt", "pdf", "dmg"], Category::Archives),
        ]);
        let stats = apply_overlay(&mut index, &r, HOME);
        assert!(stats.moves[0] > 0);
        assert_eq!(
            shown(&index, "~/Library/Caches/com.example.app/blob.bin"),
            Category::Documents
        );
        assert_eq!(
            builtin(&index, "~/Library/Caches/com.example.app/blob.bin"),
            Category::CachesTemp
        );
        let after = decisions(&mut index, &features);
        assert_eq!(before.safety, after.safety);
        assert_eq!(before.junk, after.junk);
        assert_eq!(before.smart, after.smart);
        assert_eq!(before.protected, after.protected);
        assert_eq!(before.needs_content, after.needs_content);
        assert_eq!(before.smart_excluded, after.smart_excluded);
        assert_eq!(before.system_data, after.system_data);
        assert_eq!(before.settings, after.settings);
        // And the overlay is still shown after safety ran again.
        assert_eq!(
            shown(&index, "~/Library/Caches/com.example.app/blob.bin"),
            Category::Documents
        );
    }

    #[test]
    fn classify_again_keeps_the_side_array_built_in() {
        let _names = names_lock();
        let mut index = work_tree();
        let r = rules(vec![folder("r1", "~/Work", Category::Documents)]);
        apply_overlay(&mut index, &r, HOME);
        let x = id(&index, "~/Work/x.bin");
        crate::classify::apply_subtree_with_home(&mut index, x, HOME);
        // Classify wrote the built-in value; the side array agrees.
        assert_eq!(index.builtin_category(x), Category::Other as u8);
        apply_overlay(&mut index, &r, HOME);
        assert_eq!(shown(&index, "~/Work/x.bin"), Category::Documents);
        assert_eq!(builtin(&index, "~/Work/x.bin"), Category::Other);
    }

    #[test]
    fn snapshot_round_trip_stores_builtin_values() {
        let _names = names_lock();
        let mut index = work_tree();
        let plain = classes(&index);
        let r = rules(vec![folder("r1", "~/Work", Category::Documents)]);
        apply_overlay(&mut index, &r, HOME);
        let shown_classes = classes(&index);
        assert_ne!(plain, shown_classes);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("snap.bin");
        crate::index::snapshot::save(&index, 7, &path).unwrap();
        // Saving changed nothing in memory.
        assert_eq!(classes(&index), shown_classes);
        let (mut loaded, _) = crate::index::snapshot::load(&path).unwrap();
        assert!(!loaded.has_overlay());
        assert_eq!(classes(&loaded), plain);
        apply_overlay(&mut loaded, &r, HOME);
        assert_eq!(classes(&loaded), shown_classes);
    }

    #[test]
    fn rule_paths_normalise_tilde_slash_and_case() {
        let _names = names_lock();
        let base = work_tree();
        for p in [
            "~/Work",
            "~/Work/",
            "~/work//",
            " /USERS/me/WORK ",
            "/Users//me/Work/",
            "/System/Volumes/Data/Users/me/Work",
        ] {
            let mut index = base.clone();
            let stats = apply_overlay(
                &mut index,
                &rules(vec![folder("r", p, Category::Documents)]),
                HOME,
            );
            assert_eq!(shown(&index, "~/Work/x.bin"), Category::Documents, "{p:?}");
            assert_eq!(stats.moves, vec![6 * MB], "{p:?}");
        }
        // Without a home, `~` names nothing.
        let mut index = base.clone();
        let stats = apply_overlay(
            &mut index,
            &rules(vec![folder("r", "~/Work", Category::Documents)]),
            None,
        );
        assert_eq!(stats.moves, vec![0]);
        // A file is no folder.
        let mut index = base;
        let stats = apply_overlay(
            &mut index,
            &rules(vec![folder("r", "~/Work/x.bin", Category::Documents)]),
            HOME,
        );
        assert_eq!(stats.moves, vec![0]);
    }

    #[test]
    fn extension_rules_ignore_dot_and_case() {
        let _names = names_lock();
        let mut t = VirtualTree::new(NOW);
        t.file("~/Clips/a.mov", MB, 10)
            .file("~/Clips/B.MOV", MB, 10)
            .file("~/Clips/c.Mp4", MB, 10)
            .file("~/Clips/.mov", MB, 10)
            .file("~/Clips/movie.txt", MB, 10)
            .file("~/Clips/x.mov.bin", MB, 10)
            .file("~/Clips/y.bin", MB, 10);
        let mut index = t.finish();
        let stats = apply_overlay(
            &mut index,
            &rules(vec![ext(
                "v",
                &[".MOV", " mp4 ", "", "."],
                Category::Archives,
            )]),
            HOME,
        );
        for p in ["~/Clips/a.mov", "~/Clips/B.MOV", "~/Clips/c.Mp4"] {
            assert_eq!(shown(&index, p), Category::Archives, "{p}");
        }
        for p in [
            "~/Clips/.mov",
            "~/Clips/movie.txt",
            "~/Clips/x.mov.bin",
            "~/Clips/y.bin",
        ] {
            assert_ne!(shown(&index, p), Category::Archives, "{p}");
        }
        assert_eq!(stats.files, vec![3]);
    }

    #[test]
    fn a_missing_folder_rule_moves_nothing() {
        let _names = names_lock();
        let mut index = work_tree();
        let before = classes(&index);
        let r = rules(vec![
            folder("gone", "~/Nope", Category::Documents),
            folder("gone2", "~/Work/Nope/deeper", Category::Documents),
            folder("elsewhere", "/Volumes/Other/Work", Category::Documents),
            name("empty", "", Category::Documents),
        ]);
        let stats = apply_overlay(&mut index, &r, HOME);
        assert_eq!(classes(&index), before);
        assert_eq!(stats.moves, vec![0, 0, 0, 0]);
        assert_eq!(stats.files, vec![0, 0, 0, 0]);
    }

    #[test]
    fn sixty_fifth_subgroup_is_refused() {
        let _names = names_lock();
        let mut t = VirtualTree::new(NOW);
        for i in 0..66 {
            t.file(&format!("~/F/n{i:02}x.bin"), MB, 10);
        }
        let mut index = t.finish();
        let mut list: Vec<UserRule> = (0..65)
            .map(|i| {
                let mut r = name(&format!("r{i}"), &format!("n{i:02}x"), Category::Documents);
                r.subgroup = Some(format!("S{i}"));
                r
            })
            .collect();
        // A name already used takes no new id.
        let mut again = name("again", "n65x", Category::Documents);
        again.subgroup = Some("S3".into());
        list.push(again);
        let mut r = rules(list);
        let stats = apply_overlay(&mut index, &r, HOME);
        assert_eq!(stats.subgroups.len(), MAX_SUBGROUPS);
        assert_eq!(stats.refused_subgroups, vec!["r64".to_string()]);
        let last = id(&index, "~/F/n64x.bin");
        assert_eq!(index.node(last).category, Category::Documents as u8);
        assert_eq!(index.node(last).group, groups::NONE);
        let top = (groups::COUNT + MAX_SUBGROUPS - 1) as u8;
        assert_eq!(index.node(id(&index, "~/F/n63x.bin")).group, top);
        assert_eq!(crate::classify::group_name(top), Some("S63"));
        assert_eq!(crate::classify::group_name(top + 1), None);
        assert_eq!(
            index.node(id(&index, "~/F/n65x.bin")).group,
            groups::COUNT as u8 + 3
        );

        // Saving: that rule loses its sub-group, and the caller hears of it.
        assert_eq!(r.cap_subgroups(), vec!["r64".to_string()]);
        assert_eq!(r.rules[64].subgroup, None);
        assert_eq!(r.rules[65].subgroup.as_deref(), Some("S3"));
        assert!(r.cap_subgroups().is_empty());
        let dir = tempfile::tempdir().unwrap();
        r.save(dir.path()).unwrap();
        let (loaded, notice) = UserRules::load(dir.path());
        assert_eq!(notice, None);
        assert_eq!(loaded, r);
    }

    #[test]
    fn save_and_load_round_trip_with_mode_0600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (empty, notice) = UserRules::load(dir.path());
        assert_eq!((empty, notice), (UserRules::default(), None));
        let mut renders = folder("a", "~/Work/Renders", Category::Videos);
        renders.subgroup = Some("Renders".into());
        let r = rules(vec![
            renders,
            ext("b", &["logicx", "wav"], Category::Audio),
            name("c", "Course", Category::Documents),
        ]);
        let sub = dir.path().join("support");
        r.save(&sub).unwrap();
        let mode = std::fs::metadata(sub.join(FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        let (loaded, notice) = UserRules::load(&sub);
        assert_eq!(notice, None);
        assert_eq!(loaded, r);
        let names: Vec<_> = std::fs::read_dir(&sub)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names, vec![FILE.to_string()]);
    }

    #[test]
    fn a_broken_rules_file_is_set_aside() {
        let bad_target = format!(
            r#"{{"version":{VERSION},"rules":[{{"id":"x","kind":"folder_is","value":"~/A","target":{},"subgroup":null}}]}}"#,
            Category::MacOS as u8
        );
        for text in [
            "not json".to_string(),
            r#"{"version":99,"rules":[]}"#.to_string(),
            bad_target,
        ] {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join(FILE), &text).unwrap();
            let (r, notice) = UserRules::load(dir.path());
            assert_eq!(r, UserRules::default(), "{text}");
            let notice = notice.expect("a notice");
            assert!(notice.contains(".broken"), "{notice}");
            assert!(!dir.path().join(FILE).exists());
            let broken = dir.path().join(format!("{FILE}.broken"));
            assert_eq!(std::fs::read_to_string(broken).unwrap(), text);
        }
    }

    // ---- Task 8: preview, the Other report, the lens ----

    /// Other files in folders, a project, a package, Documents and Videos.
    fn preview_tree() -> Index {
        let mut t = VirtualTree::new(NOW);
        t.file("~/Work/Renders/a.mov", 3 * MB, 10)
            .file("~/Work/Renders/keep-b.bin", 2 * MB, 10)
            .file("~/Work/notes.pdf", MB, 10)
            .file("~/Work/x.bin", 4 * MB, 10)
            .file("~/Work/draft.bin", MB, 10)
            .file("~/Else/y.bin", 5 * MB, 10)
            .file("~/Else/draft.dat", 2 * MB, 10)
            .file("~/Code/app/Cargo.toml", MB, 10)
            .file("~/Code/app/src/main.rs", MB, 10)
            .package("~/Music/Song.logicx")
            .file("~/Music/Song.logicx/x.wav", 2 * MB, 10);
        t.finish()
    }

    #[test]
    fn preview_equals_apply() {
        let _names = names_lock();
        let base = preview_tree();
        let existing = rules(vec![
            folder("deep", "~/Work/Renders", Category::Videos),
            name("draft", "draft", Category::Photos),
            ext("bin", &["bin"], Category::Audio),
        ]);
        let candidates = [
            // New rules go last.
            folder("work", "~/Work", Category::Documents),
            folder("code", "~/Code", Category::Documents),
            name("keep", "keep", Category::Archives),
            ext("dat", &["DAT", ".bin"], Category::Archives),
            ext("logic", &["logicx"], Category::Archives),
            folder("missing", "~/Nope", Category::Archives),
            folder("home", "~", Category::Cloud),
            // An edit takes the place of the rule it edits.
            name("draft", "dr", Category::Archives),
            folder("deep", "~/Work", Category::Archives),
            ext("bin", &["pdf"], Category::Archives),
        ];
        for overlaid in [false, true] {
            let mut index = base.clone();
            if overlaid {
                apply_overlay(&mut index, &existing, HOME);
            }
            let before = classes(&index);
            for cand in &candidates {
                let p = preview(&index, &existing, cand, HOME);
                assert_eq!(classes(&index), before, "the index is unchanged");
                let mut saved = existing.clone();
                let at = match saved.rules.iter().position(|r| r.id == cand.id) {
                    Some(i) => {
                        saved.rules[i] = cand.clone();
                        i
                    }
                    None => {
                        saved.rules.push(cand.clone());
                        saved.rules.len() - 1
                    }
                };
                let mut applied = base.clone();
                let stats = apply_overlay(&mut applied, &saved, HOME);
                assert_eq!(p.bytes, stats.moves[at], "{}", cand.id);
                assert_eq!(p.files, stats.files[at], "{}", cand.id);
                assert_eq!(p.from.iter().map(|&(_, b)| b).sum::<u64>(), p.bytes);
                // From: where the other rules alone show those bytes.
                let mut without = existing.clone();
                without.rules.retain(|r| r.id != cand.id);
                let mut shown_without = base.clone();
                apply_overlay(&mut shown_without, &without, HOME);
                let mut lost = std::collections::BTreeMap::new();
                for i in applied.ids().filter(|&i| counted(&applied, i)) {
                    let (now, was) = (applied.node(i).category, shown_without.node(i).category);
                    if now == cand.target as u8 {
                        let c = Category::from_u8(was).unwrap();
                        *lost.entry(c).or_insert(0u64) += applied.node(i).allocated;
                    }
                }
                // Every source the preview names lost at least that much
                // into the target.
                for &(c, b) in &p.from {
                    assert!(lost.get(&c).copied().unwrap_or(0) >= b, "{} {c:?}", cand.id);
                }
            }
        }
        // Concrete figures.
        let p = preview(
            &base,
            &existing,
            &folder("work", "~/Work", Category::Documents),
            HOME,
        );
        // x.bin 4 + notes.pdf 1; Renders stays deeper, draft.bin is a
        // folder rule's now.
        assert_eq!((p.bytes, p.files), (6 * MB, 3));
        let p = preview(
            &base,
            &existing,
            &folder("code", "~/Code", Category::Documents),
            HOME,
        );
        assert_eq!((p.bytes, p.files), (2 * MB, 2));
        let p = preview(
            &base,
            &existing,
            &folder("missing", "~/Nope", Category::Documents),
            HOME,
        );
        assert_eq!(p, Preview::default());
        // A refused target moves nothing.
        let p = preview(
            &base,
            &existing,
            &folder("mac", "~/Work", Category::MacOS),
            HOME,
        );
        assert_eq!(p, Preview::default());
    }

    #[test]
    fn preview_lists_sources_largest_first() {
        let _names = names_lock();
        let mut t = VirtualTree::new(NOW);
        t.file("~/Mix/a.bin", 5 * MB, 10)
            .file("~/Mix/b.bin", 4 * MB, 10)
            .file("~/Mix/tax.pdf", 2 * MB, 10)
            .file("~/Mix/trip.mov", 3 * MB, 10)
            .file("~/Mix/keep.bin", MB, 10)
            .file("~/Mix/sub/c.bin", 6 * MB, 10)
            .file("~/Elsewhere/keep.bin", 7 * MB, 10);
        let mut index = t.finish();
        let existing = rules(vec![
            name("keep", "keep", Category::Audio),
            folder("sub", "~/Mix/sub", Category::Archives),
        ]);
        apply_overlay(&mut index, &existing, HOME);
        let p = preview(
            &index,
            &existing,
            &folder("mix", "~/Mix", Category::Photos),
            HOME,
        );
        // The folder rule beats the name rule on keep.bin (shown in Audio
        // now); the deeper sub folder stays with its own rule.
        assert_eq!(p.bytes, 15 * MB);
        assert_eq!(p.files, 5);
        assert_eq!(
            p.from,
            vec![
                (Category::Other, 9 * MB),
                (Category::Videos, 3 * MB),
                (Category::Documents, 2 * MB),
                (Category::Audio, MB),
            ]
        );
        // Editing a rule: its own bytes count from where they'd be without it.
        let p = preview(
            &index,
            &existing,
            &folder("sub", "~/Mix/sub", Category::Videos),
            HOME,
        );
        assert_eq!(p.from, vec![(Category::Other, 6 * MB)]);
    }

    fn folder_names(index: &Index, r: &OtherReport) -> Vec<(String, u64)> {
        r.folders
            .iter()
            .map(|&(f, b)| (index.display_path(f).replacen(VIRTUAL_HOME, "~", 1), b))
            .collect()
    }

    #[test]
    fn other_report_lists_folders_without_nesting_repeats() {
        let _names = names_lock();
        let mut t = VirtualTree::new(NOW);
        t.file("~/Big/Inner/Deep/a.bin", 95 * MB, 10)
            .file("~/Big/b.bin", 5 * MB, 10)
            .file("~/Mix/A/x.bin", 30 * MB, 10)
            .file("~/Mix/B/y.bin", 20 * MB, 10)
            .file("~/Mix/B/tax.pdf", 500 * MB, 10)
            .file("~/loose.bin", 3 * MB, 10)
            .file("~/Code/app/Cargo.toml", MB, 10)
            .file("~/Code/app/blob/z.bin", 8 * MB, 10)
            .package("~/Kit.bundlex")
            .file("~/Kit.bundlex/inside/k.bin", 9 * MB, 10);
        let index = t.finish();
        let r = other_report(&index, 20, HOME);
        let names = folder_names(&index, &r);
        // Big/Inner/Deep holds 95 % of Big: it is listed in Big's place (and
        // Inner, holding the same, isn't). Mix is listed, and so are its
        // smaller folders. Documents' bytes don't count; the home, the
        // root and the package are never listed.
        assert_eq!(
            names,
            vec![
                ("~/Big/Inner/Deep".to_string(), 95 * MB),
                ("~/Mix".to_string(), 50 * MB),
                ("~/Mix/A".to_string(), 30 * MB),
                ("~/Mix/B".to_string(), 20 * MB),
            ],
            "{r:?}"
        );
        // No folder is listed with an ancestor it repeats.
        for (a, ab) in &names {
            for (d, db) in &names {
                if d.starts_with(&format!("{a}/")) {
                    assert!(db * 10 < ab * 9, "{d} repeats {a}");
                }
            }
        }
        // The project's files are shown in Projects.
        let other: u64 = 95 + 5 + 30 + 20 + 3 + 9;
        assert_eq!(r.other_bytes, other * MB, "{r:?}");
        assert_eq!(r.used_bytes, (other + 500 + 1 + 8) * MB);
        // The limit keeps the biggest.
        let r = other_report(&index, 2, HOME);
        assert_eq!(
            folder_names(&index, &r),
            vec![
                ("~/Big/Inner/Deep".to_string(), 95 * MB),
                ("~/Mix".to_string(), 50 * MB)
            ]
        );
        // Shown values count: a rule moving Big leaves Mix first.
        let mut index = index;
        apply_overlay(
            &mut index,
            &rules(vec![folder("big", "~/Big", Category::Documents)]),
            HOME,
        );
        let r = other_report(&index, 1, HOME);
        assert_eq!(
            folder_names(&index, &r),
            vec![("~/Mix".to_string(), 50 * MB)]
        );
        assert_eq!(r.other_bytes, (other - 100) * MB);
    }

    #[test]
    fn other_report_extensions() {
        let _names = names_lock();
        let mut t = VirtualTree::new(NOW);
        t.file("~/A/one.bin", 6 * MB, 10)
            .file("~/A/TWO.BIN", 4 * MB, 10)
            .file("~/B/x.dat", 3 * MB, 10)
            .file("~/B/noext", 20 * MB, 10)
            .file("~/B/.hidden", 20 * MB, 10)
            .file("~/B/tax.pdf", 50 * MB, 10)
            .file("~/Code/app/Cargo.toml", MB, 10)
            .file("~/Code/app/blob/z.zzz", 8 * MB, 10)
            .package("~/Kit.bundlex")
            .file("~/Kit.bundlex/inside/k.qqq", 5 * MB, 10);
        let mut index = t.finish();
        let r = other_report(&index, 20, HOME);
        // Packages count by their own extension; files inside packages and
        // projects, and names without an extension, don't.
        assert_eq!(
            r.extensions,
            vec![
                ("bin".to_string(), 10 * MB),
                ("bundlex".to_string(), 5 * MB),
                ("dat".to_string(), 3 * MB),
            ],
            "{r:?}"
        );
        let r = other_report(&index, 1, HOME);
        assert_eq!(r.extensions, vec![("bin".to_string(), 10 * MB)]);
        // After "Put in…" on bin the extension leaves the report.
        apply_overlay(
            &mut index,
            &rules(vec![ext("bin", &["bin"], Category::Documents)]),
            HOME,
        );
        let r = other_report(&index, 20, HOME);
        assert_eq!(
            r.extensions,
            vec![("bundlex".to_string(), 5 * MB), ("dat".to_string(), 3 * MB)]
        );
    }

    #[test]
    fn all_user_subgroups_show_in_the_lens() {
        use crate::lens::{children, testing::World, View};
        let _names = names_lock();
        let mut t = VirtualTree::new(NOW);
        for i in 0..MAX_SUBGROUPS {
            t.file(&format!("~/Sorted/g{i:02}/f.bin"), (i as u64 + 1) * MB, 10);
        }
        let mut index = t.finish();
        let list = (0..MAX_SUBGROUPS)
            .map(|i| {
                let target = if i % 2 == 0 {
                    Category::Documents
                } else {
                    Category::Videos
                };
                let mut r = folder(&format!("r{i}"), &format!("~/Sorted/g{i:02}"), target);
                r.subgroup = Some(format!("Sub {i:02}"));
                r
            })
            .collect();
        let stats = apply_overlay(&mut index, &rules(list), HOME);
        assert_eq!(stats.subgroups.len(), MAX_SUBGROUPS);
        assert!(stats.refused_subgroups.is_empty());
        let w = World::new(index);
        let ctx = w.ctx();
        for (c, parity) in [(Category::Documents, 0), (Category::Videos, 1)] {
            let level = children(&ctx, &View::Category(c));
            let mut want: Vec<(View, String, u64)> = (0..MAX_SUBGROUPS)
                .filter(|i| i % 2 == parity)
                .map(|i| {
                    let g = (groups::COUNT + i) as u8;
                    (
                        View::Group(c, g),
                        format!("Sub {i:02}"),
                        (i as u64 + 1) * MB,
                    )
                })
                .collect();
            want.sort_by_key(|w| Reverse(w.2));
            let got: Vec<(View, String, u64)> = level
                .entries
                .iter()
                .filter(|e| e.bytes > 0)
                .map(|e| (e.view.clone().unwrap(), e.name.clone(), e.bytes))
                .collect();
            assert_eq!(got, want, "{c:?}");
            // Each block opens on its own folder.
            for (view, name, _) in &want {
                let inner = children(&ctx, view);
                assert_eq!(inner.entries.len(), 1, "{name}");
            }
        }
    }
}
