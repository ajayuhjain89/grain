//! Which rules a node could match, without checking any of them (spec §3.3).
//!
//! A rule is compiled once per `path_glob` (once when it has none), and each
//! compiled entry keeps that glob's own specificity. Each entry is filed
//! under one key, the most selective it has: the literal
//! folder its `path_glob` starts with, else its `dir_name`s, else its
//! `file_ext`s, else the literal name or extension its glob ends with
//! (`**/models`, `**/*.ipsw`), else the folder its other matchers are
//! confined to (a toolchain's versions folder, `~/Downloads`, the app data
//! folders), else "always". Literal folders live in a trie of path
//! components walked alongside the tree, so a rule filed under a folder is a
//! candidate only at and below it; names and extensions are looked up in
//! hash maps, lowercased. A rule is still checked in full: the key only says
//! it could match.
//! Most nodes have no candidate at all.

use super::toolchains::versions_dir;
use crate::rules::{glob_specificity, Matcher, Rule};
use globset::{GlobBuilder, GlobMatcher};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

/// A fast hash for the short names the pass looks up once per node (the
/// default SipHash was a sixth of a pass). Keys are file names from the
/// user's own disk, so there is no one to mount a collision attack.
#[derive(Default)]
pub(crate) struct NameHasher(u64);

impl Hasher for NameHasher {
    fn write(&mut self, bytes: &[u8]) {
        const K: u64 = 0x51_7c_c1_b7_27_22_0a_95;
        let (words, rest) = bytes.as_chunks::<8>();
        for c in words {
            let word = u64::from_le_bytes(*c);
            self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(K);
        }
        for &b in rest {
            self.0 = (self.0.rotate_left(5) ^ u64::from(b)).wrapping_mul(K);
        }
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

/// A map keyed by names, with [`NameHasher`].
type NameMap<V> = HashMap<Vec<u8>, V, BuildHasherDefault<NameHasher>>;

/// A rule ready to evaluate, with one of its `path_glob`s.
pub(crate) struct Compiled<'r> {
    pub rule: &'r Rule,
    /// Which rule, in load order (several entries share it when the rule has
    /// several globs).
    pub rule_ix: u32,
    /// The specificity of this entry's glob (0 without one).
    pub spec: usize,
    /// This entry's `path_glob` with `~` expanded, `*` not crossing `/`.
    pub glob: Option<GlobMatcher>,
    /// Path components a match has, when the glob fixes it (no `**`).
    pub glob_depth: Option<usize>,
    /// The rule's matchers, cheapest first.
    pub matchers: Vec<&'r Matcher>,
}

#[derive(Default)]
struct TrieNode {
    kids: NameMap<u32>,
    rules: Vec<u32>,
}

/// The rules and the indexes that pick their candidates.
pub(crate) struct Prefilter<'r> {
    pub rules: Vec<Compiled<'r>>,
    trie: Vec<TrieNode>,
    by_name: NameMap<Vec<u32>>,
    by_ext: NameMap<Vec<u32>>,
    pub always: Vec<u32>,
    /// Bit `n` set when a name of `n` bytes (63: 63 or more) is filed in
    /// `by_name`: most names' lengths rule out a lookup.
    name_lens: u64,
    /// The highest specificity of any rule: below a match this specific, no
    /// rule can take anything.
    pub max_spec: usize,
}

fn len_bit(len: usize) -> u64 {
    1 << len.min(63)
}

/// The trie root, for the path `/`.
pub(crate) const TRIE_ROOT: u32 = 0;

/// Relative cost of checking a matcher; cheap ones run first.
fn cost(m: &Matcher) -> u8 {
    match m {
        Matcher::DirName(_)
        | Matcher::FileExt(_)
        | Matcher::InsideProject
        | Matcher::NotMacos
        | Matcher::ProjectPart(_) => 0,
        Matcher::PathGlob(_) | Matcher::InDownloads | Matcher::ToolchainNotDefault(_) => 1,
        Matcher::AppNotInstalled => 2,
        Matcher::ProjectUntouchedDays(_) | Matcher::UnusedDays(_) => 3,
        Matcher::OlderThanDays(_) => 4,
        // Never evaluated here (smart rules are skipped); cheapest anyway.
        Matcher::Smart(_) => 0,
    }
}

fn components(path: &str) -> impl Iterator<Item = &str> {
    path.split('/').filter(|c| !c.is_empty())
}

fn is_literal(component: &str) -> bool {
    !component.contains(['*', '?', '[', '{'])
}

impl<'r> Prefilter<'r> {
    /// Compile `rules` (already filtered to the ones to run), in load order,
    /// for a user whose home is `home` with app data folders
    /// `app_data_folders`.
    pub fn new(rules: &[&'r Rule], home: &str, app_data_folders: &[String]) -> Prefilter<'r> {
        let mut pf = Prefilter {
            rules: Vec::with_capacity(rules.len()),
            trie: vec![TrieNode::default()],
            by_name: NameMap::default(),
            by_ext: NameMap::default(),
            always: Vec::new(),
            name_lens: 0,
            max_spec: 0,
        };
        let home = home.trim_end_matches('/');
        let entries = rules.iter().enumerate().flat_map(|(ix, &rule)| {
            let globs: Vec<Option<&'r str>> = if rule.globs().next().is_some() {
                rule.globs().map(Some).collect()
            } else {
                vec![None]
            };
            globs.into_iter().map(move |g| (ix as u32, rule, g))
        });
        for (rule_ix, rule, raw_glob) in entries {
            let i = pf.rules.len() as u32;
            let expanded = raw_glob.map(|g| expand(g, home));
            let glob = expanded.as_deref().and_then(|g| {
                GlobBuilder::new(g)
                    .literal_separator(true)
                    .build()
                    .ok()
                    .map(|g| g.compile_matcher())
            });
            let glob_depth = expanded
                .as_deref()
                .filter(|g| g.starts_with('/') && !g.contains("**"))
                .map(|g| components(g).count());
            let mut matchers: Vec<&Matcher> = rule.matchers.iter().collect();
            matchers.sort_by_key(|m| cost(m));
            let spec = raw_glob.map_or(0, glob_specificity);
            pf.max_spec = pf.max_spec.max(spec);

            // The key the rule is filed under.
            let literal_prefix: Option<String> = expanded
                .as_deref()
                .filter(|g| g.starts_with('/'))
                .map(|g| {
                    let lits: Vec<&str> = components(g).take_while(|c| is_literal(c)).collect();
                    format!("/{}", lits.join("/"))
                })
                .filter(|p| p != "/");
            let names = rule.matchers.iter().find_map(|m| match m {
                Matcher::DirName(n) => Some(n),
                _ => None,
            });
            let exts = rule.matchers.iter().find_map(|m| match m {
                Matcher::FileExt(e) => Some(e),
                _ => None,
            });
            let confined: Vec<String> = rule
                .matchers
                .iter()
                .find_map(|m| match m {
                    Matcher::ToolchainNotDefault(t) => {
                        Some(vec![versions_dir(home, *t).display().to_string()])
                    }
                    _ => None,
                })
                .or_else(|| {
                    rule.matchers
                        .contains(&Matcher::InDownloads)
                        .then(|| vec![format!("{home}/Downloads")])
                })
                .or_else(|| {
                    rule.matchers
                        .contains(&Matcher::AppNotInstalled)
                        .then(|| app_data_folders.to_vec())
                })
                .unwrap_or_default();

            // A glob with no literal folder to start from may still end in
            // a literal name (`**/models`) or extension (`**/*.ipsw`).
            let tail = expanded
                .as_deref()
                .and_then(|g| components(g).last())
                .and_then(|last| {
                    if is_literal(last) {
                        Some((true, last.to_string()))
                    } else {
                        last.strip_prefix("*.")
                            .filter(|e| is_literal(e) && !e.is_empty())
                            .map(|e| (false, e.to_string()))
                    }
                });

            if let Some(prefix) = literal_prefix {
                pf.file_under_path(&prefix, i);
            } else if let Some(names) = names {
                pf.file_under_names(names.iter().map(String::as_str), i);
            } else if let Some(exts) = exts {
                pf.file_under_exts(exts.iter().map(String::as_str), i);
            } else if let Some((is_name, key)) = tail {
                if is_name {
                    pf.file_under_names([key.as_str()], i);
                } else {
                    pf.file_under_exts([key.as_str()], i);
                }
            } else if !confined.is_empty() {
                for dir in &confined {
                    pf.file_under_path(dir, i);
                }
            } else {
                pf.always.push(i);
            }

            pf.rules.push(Compiled {
                rule,
                rule_ix,
                spec,
                glob,
                glob_depth,
                matchers,
            });
        }
        pf
    }

    /// File `rule` under each name, lowercased. Any node with the name is a
    /// candidate; the matcher checks whether it must be a folder.
    fn file_under_names<'a>(&mut self, names: impl IntoIterator<Item = &'a str>, rule: u32) {
        for n in names {
            self.name_lens |= len_bit(n.len());
            let list = self
                .by_name
                .entry(n.to_ascii_lowercase().into_bytes())
                .or_default();
            if !list.contains(&rule) {
                list.push(rule);
            }
        }
    }

    /// File `rule` under each extension's last part, lowercased (`tar.gz`
    /// under `gz`, the extension a node's name gives).
    fn file_under_exts<'a>(&mut self, exts: impl IntoIterator<Item = &'a str>, rule: u32) {
        for e in exts {
            let last = e.rsplit('.').next().unwrap_or(e);
            let list = self
                .by_ext
                .entry(last.to_ascii_lowercase().into_bytes())
                .or_default();
            if !list.contains(&rule) {
                list.push(rule);
            }
        }
    }

    fn file_under_path(&mut self, path: &str, rule: u32) {
        let mut at = TRIE_ROOT;
        for comp in components(path) {
            at = match self.trie[at as usize].kids.get(comp.as_bytes()) {
                Some(&next) => next,
                None => {
                    let next = self.trie.len() as u32;
                    self.trie.push(TrieNode::default());
                    self.trie[at as usize]
                        .kids
                        .insert(comp.as_bytes().to_vec(), next);
                    next
                }
            };
        }
        let rules = &mut self.trie[at as usize].rules;
        if !rules.contains(&rule) {
            rules.push(rule);
        }
    }

    /// The trie node below `at` for the component `name`, if any.
    pub fn step(&self, at: u32, name: &[u8]) -> Option<u32> {
        self.trie[at as usize].kids.get(name).copied()
    }

    /// The rules filed under trie node `at`'s folder.
    pub fn filed_at(&self, at: u32) -> &[u32] {
        &self.trie[at as usize].rules
    }

    /// Rules filed under the lowercased name `lower`.
    pub fn by_name(&self, lower: &[u8]) -> &[u32] {
        self.by_name.get(lower).map_or(&[], Vec::as_slice)
    }

    /// Rules filed under the lowercased extension `lower`.
    pub fn by_ext(&self, lower: &[u8]) -> &[u32] {
        self.by_ext.get(lower).map_or(&[], Vec::as_slice)
    }

    /// Whether a name of `len` bytes could be filed in `by_name`. Exact:
    /// names are filed and looked up ASCII-lowercased, which keeps their
    /// length in bytes.
    pub fn may_have_name(&self, len: usize) -> bool {
        self.name_lens & len_bit(len) != 0
    }

    pub fn has_exts(&self) -> bool {
        !self.by_ext.is_empty()
    }
}

/// `glob` with a leading `~` replaced by `home`, glob characters in `home`
/// escaped.
fn expand(glob: &str, home: &str) -> String {
    match glob.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            format!("{}{rest}", globset::escape(home))
        }
        _ => glob.to_string(),
    }
}
