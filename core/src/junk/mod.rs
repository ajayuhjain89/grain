//! Evaluating rules over the index (spec §3.3).
//!
//! [`evaluate`] makes one pass over the live tree. A [`prefilter`] picks the
//! few rules each node could match, and only those are checked, matcher by
//! matcher ([`matchers`]). The result is a [`Finding`] per rule that found
//! something, each item a node with its own evidence.
//!
//! **Every byte is under at most one rule.** A node inside a matched folder
//! is not matched again (the outermost match wins), unless a *more
//! specific* rule ([`Rule::specificity`]) matches it: then that rule takes
//! the node, and the broader match is narrowed to what is left of its folder,
//! the other children of each folder on the way down. On the same node the
//! more specific rule wins, and ties go to the rule loaded first. The pass
//! does this as it goes: below a match of specificity `s` only rules more
//! specific than `s` are tried, so every match it records stands, and
//! [`evaluate`] then narrows each match around the matches and user
//! exclusions below it.
//!
//! Never matched: protected or managed nodes, anything inside a package
//! (except what safety already marked safe, the Final Cut media), user
//! exclusions, the sign-in files in [`HOME_CREDENTIALS`] and any file with a
//! sign-in name under `~/.cache` ([`is_credential_name`]), and everything
//! below them. Rules turned off in the overrides
//! are not run, and items the user kept or put off ("Not now") are left out
//! of the findings, though they still claim their bytes, so a broader rule
//! doesn't offer them again as part of a folder.
//!
//! Smart rules (`match = { smart = ... }`) find nothing here: their items
//! come from the user's own usage (`relevance::smart`).
//!
//! Command rules (`action = { command = ... }`) find nothing here: their items
//! come from the tool they run ([`evaluate_commands`]). App rules (those with
//! `unused_days`) find nothing here either: they are evaluated over the
//! installed apps ([`evaluate_unused_apps`]).

mod apps;
mod commands;
pub mod in_use;
pub mod matchers;
pub mod prefilter;
pub mod toolchains;
pub mod tools;

pub use apps::{evaluate_unused_apps, installed_names};
pub use commands::{evaluate_commands, item_key, CommandFinding, CommandItem};
pub use in_use::AppsInUse;

use crate::classify::{app_data_folders, push_component};
use crate::explain::Evidence;
use crate::index::{flags, Index, Node, NodeId};
use crate::overrides::{ItemKey, Overrides};
use crate::rules::{Matcher, Rule, RuleAction, RuleSet, Toolchain};
use crate::safety::{is_credential_name, Protection, Safety, HOME_CACHE, HOME_CREDENTIALS};
use crate::usage::UsageLookup;
use matchers::{Hit, InstalledSet, Memo, NodeRef};
use prefilter::{Prefilter, TRIE_ROOT};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

/// What one rule found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub rule_id: String,
    /// In the producer's order: node id order from [`evaluate`], score
    /// order from `relevance::smart` (ruling F21). Nothing relies on it.
    pub items: Vec<FindingItem>,
}

/// One matched node and why it matched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindingItem {
    pub node: NodeId,
    /// The rule's own claim first, then the usage signals an age matcher
    /// read.
    pub evidence: Vec<Evidence>,
}

/// Everything rule evaluation reads besides the rules.
pub struct Context<'a> {
    pub index: &'a Index,
    /// The user's home folder, as display paths show it (`~` in globs).
    pub home: &'a str,
    /// Unix seconds.
    pub now: i64,
    pub usage: &'a dyn UsageLookup,
    /// Names of the installed apps, any case (for `app_not_installed`):
    /// build it with [`installed_names`] from the App lens. Empty means
    /// unknown, and then `app_not_installed` matches nothing.
    pub installed_apps: &'a HashSet<String>,
    /// The user's exclusions: nothing at or below them matches.
    pub excluded: &'a [PathBuf],
    /// Each version manager's default ([`toolchains::read_defaults`]).
    pub toolchain_defaults: &'a HashMap<Toolchain, String>,
}

/// One node a rule matched in the pass.
struct Match {
    node: NodeId,
    /// Index into [`Prefilter::rules`].
    rule: u32,
    evidence: Vec<Evidence>,
}

/// Run every rule that is on over `cx.index`. See the module docs.
pub fn evaluate(rules: &RuleSet, cx: &Context, overrides: &Overrides) -> Vec<Finding> {
    let running: Vec<&Rule> = rules
        .rules
        .iter()
        .filter(|r| {
            overrides.rule_on(&r.id)
                && r.action == RuleAction::Trash
                && apps::app_rule_days(r).is_none()
                && !r.is_smart()
        })
        .collect();
    if running.is_empty() {
        return Vec::new();
    }
    let home = cx.home.trim_end_matches('/');
    let app_folders = app_data_folders(Some(home));
    let pf = Prefilter::new(&running, home, &app_folders);
    // Sign-in files among caches are cut out like user exclusions, so a
    // folder matched around them is narrowed instead of carrying them away.
    let credentials = HOME_CREDENTIALS
        .iter()
        .map(|c| PathBuf::from(format!("{home}/{c}")));
    let mut excluded: HashSet<NodeId> = cx
        .excluded
        .iter()
        .cloned()
        .chain(credentials)
        .filter_map(|p| cx.index.find(&p))
        .collect();
    excluded.extend(cache_credentials(cx.index, home));
    let installed = matchers::InstalledSet::new(cx.installed_apps);
    let matches = Pass::new(&pf, cx, home, &installed, &excluded, &app_folders).run();
    resolve(&pf, cx, overrides, &excluded, matches)
}

/// The nodes under `<home>/.cache` with a sign-in name
/// ([`is_credential_name`]), the outermost of each branch.
fn cache_credentials(index: &Index, home: &str) -> Vec<NodeId> {
    let Some(cache) = index.find(std::path::Path::new(&format!("{home}/{HOME_CACHE}"))) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    let mut stack: Vec<NodeId> = index.children(cache).collect();
    while let Some(id) = stack.pop() {
        if !index.is_live(id) {
            continue;
        }
        if is_credential_name(index.name(id)) {
            found.push(id);
        } else if index.node(id).is_dir() {
            stack.extend(index.children(id));
        }
    }
    found
}

/// Whether a rule may match `node` at display path `path` at all.
fn eligible(node: &Node, path: &[u8], protection: &Protection) -> bool {
    let safety = Safety::from_u8(node.safety);
    if matches!(safety, Some(Safety::Protected | Safety::Managed)) || node.has(flags::PROTECTED) {
        return false;
    }
    if node.has(flags::IN_PACKAGE) && safety != Some(Safety::Safe) {
        return false;
    }
    !protection.is_protected(path)
}

/// The pass over the tree.
struct Pass<'p, 'r, 'c> {
    pf: &'p Prefilter<'r>,
    cx: &'p Context<'c>,
    home: &'p str,
    installed: &'p InstalledSet,
    /// The excluded nodes, sorted: a binary search is cheaper than hashing
    /// every node of the tree.
    excluded: Vec<NodeId>,
    memo: Memo,
    /// The current node's display path.
    path: Vec<u8>,
    /// Rules filed under the folders on the current path.
    active: Vec<u32>,
    /// `seen[rule] == stamp` when the rule is already a candidate here.
    seen: Vec<u64>,
    stamp: u64,
    candidates: Vec<u32>,
    lower: Vec<u8>,
    matches: Vec<Match>,
    protection: Protection,
    /// The app data folders `app_not_installed` is filed under.
    app_folders: &'p [String],
}

enum Step {
    Enter {
        id: NodeId,
        /// The trie node of the parent's folder.
        trie: Option<u32>,
        /// The highest specificity matched above: only rules above it may
        /// match here. -1 when nothing matched above.
        floor: i64,
        depth: usize,
    },
    Exit {
        path_len: usize,
        active_len: usize,
    },
}

impl<'p, 'r, 'c> Pass<'p, 'r, 'c> {
    fn new(
        pf: &'p Prefilter<'r>,
        cx: &'p Context<'c>,
        home: &'p str,
        installed: &'p InstalledSet,
        excluded: &'p HashSet<NodeId>,
        app_folders: &'p [String],
    ) -> Self {
        Pass {
            pf,
            cx,
            home,
            installed,
            excluded: {
                let mut v: Vec<NodeId> = excluded.iter().copied().collect();
                v.sort_unstable();
                v
            },
            memo: Memo::default(),
            path: Vec::new(),
            active: Vec::new(),
            seen: vec![0; pf.rules.len()],
            stamp: 0,
            candidates: Vec::new(),
            lower: Vec::new(),
            matches: Vec::new(),
            protection: Protection::current(),
            app_folders,
        }
    }

    fn run(mut self) -> Vec<Match> {
        let index = self.cx.index;
        let root = index.root();
        if self.is_excluded(root) {
            return Vec::new();
        }
        // The root's own path may already be inside folders rules are filed
        // under (or be one).
        self.path = index.display_path(root).into_bytes();
        let mut trie = Some(TRIE_ROOT);
        self.active.extend_from_slice(self.pf.filed_at(TRIE_ROOT));
        let comps: Vec<Vec<u8>> = self
            .path
            .split(|&b| b == b'/')
            .filter(|c| !c.is_empty())
            .map(<[u8]>::to_vec)
            .collect();
        for comp in &comps {
            trie = trie.and_then(|t| self.pf.step(t, comp));
            if let Some(t) = trie {
                self.active.extend_from_slice(self.pf.filed_at(t));
            }
        }
        let max_spec = self.pf.max_spec as i64;
        let mut stack = Vec::new();
        let floor = self.visit(root, comps.len(), -1);
        if floor < max_spec {
            self.push_children(&mut stack, root, trie, floor, comps.len() + 1);
        }
        while let Some(step) = stack.pop() {
            match step {
                Step::Exit {
                    path_len,
                    active_len,
                } => {
                    self.path.truncate(path_len);
                    self.active.truncate(active_len);
                }
                Step::Enter {
                    id,
                    trie,
                    floor,
                    depth,
                } => {
                    if self.is_excluded(id) {
                        continue;
                    }
                    let (path_len, active_len) = (self.path.len(), self.active.len());
                    let name = index.name(id);
                    let here = trie.and_then(|t| self.pf.step(t, name));
                    if let Some(t) = here {
                        self.active.extend_from_slice(self.pf.filed_at(t));
                    }
                    // The path is built only where it is read: by this
                    // node's candidate rules, or by its children. Most nodes
                    // are files no rule could match.
                    let is_dir = index.node(id).is_dir();
                    let any = self.collect_candidates(name, depth, floor);
                    if any || is_dir {
                        push_component(&mut self.path, name);
                    }
                    let floor = if any { self.judge(id, floor) } else { floor };
                    if floor < max_spec && is_dir {
                        stack.push(Step::Exit {
                            path_len,
                            active_len,
                        });
                        self.push_children(&mut stack, id, here, floor, depth + 1);
                    } else {
                        self.path.truncate(path_len);
                        self.active.truncate(active_len);
                    }
                }
            }
        }
        self.matches
    }

    fn push_children(
        &self,
        stack: &mut Vec<Step>,
        id: NodeId,
        trie: Option<u32>,
        floor: i64,
        depth: usize,
    ) {
        for c in self.cx.index.children(id) {
            stack.push(Step::Enter {
                id: c,
                trie,
                floor,
                depth,
            });
        }
    }

    fn is_excluded(&self, id: NodeId) -> bool {
        !self.excluded.is_empty() && self.excluded.binary_search(&id).is_ok()
    }

    /// Check node `id` (at `depth` path components, its path in
    /// `self.path`) against its candidate rules more specific than `floor`.
    /// Returns the floor for its children.
    fn visit(&mut self, id: NodeId, depth: usize, floor: i64) -> i64 {
        let name = self.cx.index.name(id);
        if self.collect_candidates(name, depth, floor) {
            self.judge(id, floor)
        } else {
            floor
        }
    }

    /// Fill `self.candidates` with the rules that could match a node named
    /// `name` at `depth` path components (the rules filed on its path in
    /// `self.active`), more specific than `floor`. Whether there are any.
    fn collect_candidates(&mut self, name: &[u8], depth: usize, floor: i64) -> bool {
        self.stamp += 1;
        self.candidates.clear();
        let pf = self.pf;
        let (stamp, seen, candidates) = (self.stamp, &mut self.seen, &mut self.candidates);
        let mut add = |r: u32| {
            let i = r as usize;
            if seen[i] != stamp && pf.rules[i].spec as i64 > floor {
                seen[i] = stamp;
                candidates.push(r);
            }
        };
        for &r in &self.active {
            if pf.rules[r as usize].glob_depth.is_none_or(|d| d == depth) {
                add(r);
            }
        }
        if pf.may_have_name(name.len()) {
            self.lower.clear();
            self.lower.extend(name.iter().map(u8::to_ascii_lowercase));
            pf.by_name(&self.lower).iter().for_each(|&r| add(r));
        }
        if pf.has_exts() {
            if let Some(ext) = matchers::extension(name) {
                self.lower.clear();
                self.lower.extend(ext.iter().map(u8::to_ascii_lowercase));
                pf.by_ext(&self.lower).iter().for_each(|&r| add(r));
            }
        }
        pf.always.iter().for_each(|&r| add(r));
        !self.candidates.is_empty()
    }

    /// Check node `id` (its path in `self.path`) against `self.candidates`.
    /// Returns the floor for its children.
    fn judge(&mut self, id: NodeId, floor: i64) -> i64 {
        let index = self.cx.index;
        let node = index.node(id);
        let name = index.name(id);
        // Load order, so the first loaded wins a tie.
        self.candidates.sort_unstable();
        let n = NodeRef {
            id,
            node,
            name,
            path: &self.path,
        };
        let mut best: Option<(usize, u32, Vec<Evidence>)> = None;
        for &r in &self.candidates {
            let c = &self.pf.rules[r as usize];
            if best.as_ref().is_some_and(|(s, _, _)| *s >= c.spec) {
                continue;
            }
            let apps = (self.installed, self.app_folders);
            if let Some(ev) = check(c, self.cx, self.home, apps, &mut self.memo, &n) {
                best = Some((c.spec, r, ev));
            }
        }
        // Eligibility last: it reads the whole path, and most candidates
        // miss anyway. A node that isn't eligible matches nothing.
        if best.is_some() && !eligible(node, &self.path, &self.protection) {
            return floor;
        }
        match best {
            Some((spec, rule, evidence)) => {
                self.matches.push(Match {
                    node: id,
                    rule,
                    evidence,
                });
                spec as i64
            }
            None => floor,
        }
    }
}

/// Whether compiled rule `c` matches `n`, and if so the item's evidence.
fn check(
    c: &prefilter::Compiled,
    cx: &Context,
    home: &str,
    (installed, app_folders): (&InstalledSet, &[String]),
    memo: &mut Memo,
    n: &NodeRef,
) -> Option<Vec<Evidence>> {
    // The rule's own claim is made only once every matcher hit: most
    // candidates miss, and building it first cost an allocation each.
    let mut because = Vec::new();
    for m in &c.matchers {
        let hit = match m {
            Matcher::PathGlob(_) => match &c.glob {
                Some(g) => matchers::path_glob(g, n),
                None => Hit::Miss,
            },
            Matcher::DirName(names) => matchers::dir_name(names, n),
            Matcher::FileExt(exts) => matchers::file_ext(exts, n),
            Matcher::InsideProject => matchers::inside_project(n),
            Matcher::ProjectPart(part) => matchers::project_part(cx.index, *part, n),
            Matcher::OlderThanDays(d) => matchers::older_than_days(cx, n, *d),
            Matcher::UnusedDays(d) => matchers::unused_days(cx.usage, cx.now, n, *d),
            Matcher::ProjectUntouchedDays(d) => matchers::project_untouched_days(cx, memo, n, *d),
            Matcher::AppNotInstalled => {
                matchers::app_not_installed(home, installed, app_folders, n)
            }
            Matcher::InDownloads => matchers::in_downloads(home, n),
            Matcher::NotMacos => matchers::not_macos(n),
            Matcher::ToolchainNotDefault(t) => {
                matchers::toolchain_not_default(home, cx.toolchain_defaults, *t, n)
            }
            // Smart groups come from `relevance::smart`, never from here.
            Matcher::Smart(_) => Hit::Miss,
        };
        match hit {
            Hit::Miss => return None,
            Hit::Match => {}
            Hit::Because(e) => because.push(e),
        }
    }
    let mut evidence = Vec::with_capacity(1 + because.len());
    evidence.push(Evidence {
        claim: c.rule.title.clone(),
        source: format!("{} rule", c.rule.pack),
        reliable: true,
        observed_at: None,
    });
    evidence.extend(because);
    Some(evidence)
}

/// Turn the pass's matches into findings: each match narrowed around the
/// matches and exclusions below it, kept and put-off items left out.
fn resolve(
    pf: &Prefilter,
    cx: &Context,
    overrides: &Overrides,
    excluded: &HashSet<NodeId>,
    matches: Vec<Match>,
) -> Vec<Finding> {
    let index = cx.index;
    let protection = Protection::current();
    let at: HashMap<NodeId, usize> = matches
        .iter()
        .enumerate()
        .map(|(i, m)| (m.node, i))
        .collect();
    let nearest_match_above = |id: NodeId| {
        let mut cur = index.node(id).parent;
        while cur != u32::MAX {
            if let Some(&m) = at.get(&NodeId(cur)) {
                return Some(m);
            }
            cur = index.node(NodeId(cur)).parent;
        }
        None
    };
    let mut cuts: HashMap<usize, Vec<NodeId>> = HashMap::new();
    for id in matches
        .iter()
        .map(|m| m.node)
        .chain(excluded.iter().copied())
    {
        if let Some(m) = nearest_match_above(id) {
            cuts.entry(m).or_default().push(id);
        }
    }
    let hidden = |id: NodeId| {
        overrides.is_hidden(&ItemKey {
            path: index.display_path(id),
            inode: index.node(id).inode,
        })
    };

    // One list per rule: a rule with several globs has several entries.
    let rule_count = pf.rules.last().map_or(0, |c| c.rule_ix as usize + 1);
    let mut items: Vec<Vec<FindingItem>> = (0..rule_count).map(|_| Vec::new()).collect();
    let mut rules: Vec<Option<&Rule>> = vec![None; rule_count];
    for c in &pf.rules {
        rules[c.rule_ix as usize] = Some(c.rule);
    }
    for (i, m) in matches.into_iter().enumerate() {
        let out = &mut items[pf.rules[m.rule as usize].rule_ix as usize];
        match cuts.get(&i) {
            None => {
                if !hidden(m.node) {
                    out.push(FindingItem {
                        node: m.node,
                        evidence: m.evidence,
                    });
                }
            }
            Some(cut) => {
                for child in narrowed(index, m.node, cut) {
                    let node = index.node(child);
                    if eligible(node, index.display_path(child).as_bytes(), &protection)
                        && !hidden(child)
                    {
                        out.push(FindingItem {
                            node: child,
                            evidence: m.evidence.clone(),
                        });
                    }
                }
            }
        }
    }
    rules
        .into_iter()
        .zip(items)
        .filter_map(|(rule, items)| Some((rule?, items)))
        .filter(|(_, items)| !items.is_empty())
        .map(|(rule, mut items)| {
            items.sort_by_key(|it| it.node);
            Finding {
                rule_id: rule.id.clone(),
                items,
            }
        })
        .collect()
}

/// What is left of folder `top` when the nodes in `cut` (all below it) are
/// taken out: the children of `top` and of every folder between it and a cut
/// node, except the cut nodes and those folders themselves.
pub(crate) fn narrowed(index: &Index, top: NodeId, cut: &[NodeId]) -> Vec<NodeId> {
    let cut_set: HashSet<NodeId> = cut.iter().copied().collect();
    let mut between = HashSet::new();
    for &c in cut {
        let mut cur = index.node(c).parent;
        while cur != top.0 && cur != u32::MAX && between.insert(NodeId(cur)) {
            cur = index.node(NodeId(cur)).parent;
        }
    }
    let mut out = Vec::new();
    let mut stack = vec![top];
    while let Some(p) = stack.pop() {
        for child in index.children(p) {
            if cut_set.contains(&child) {
                continue;
            }
            if between.contains(&child) {
                stack.push(child);
            } else {
                out.push(child);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests;
