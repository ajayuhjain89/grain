//! The rule types a pack loads into. See `rules/README.md` for the TOML.

use crate::explain::ComesBack;

/// One cleanup rule from a pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    /// Unique across every pack, e.g. `xcode.derived_data`.
    pub id: String,
    pub title: String,
    /// The pack's name (the file's `pack = "..."`).
    pub pack: String,
    pub safety: RuleSafety,
    /// What the matched content is.
    pub explanation: String,
    /// What happens if it's removed.
    pub consequence: String,
    pub comes_back: ComesBack,
    /// The signals the rule reads.
    pub evidence: Vec<EvidenceKind>,
    pub action: RuleAction,
    /// All must match.
    pub matchers: Vec<Matcher>,
}

/// The most a rule can claim. Managed and protected content never matches a
/// rule, so they are not levels here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RuleSafety {
    Safe,
    Review,
}

/// How the matched content is removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleAction {
    /// Move to the Trash.
    Trash,
    /// Run `tool` with `args` (an array, never through a shell).
    Command { tool: String, args: Vec<String> },
}

/// A signal a rule reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EvidenceKind {
    /// The rule's own match (path, name, extension).
    Rule,
    /// Spotlight's last-used date.
    Spotlight,
    /// The last git commit or change in a project.
    Git,
    /// An external tool's answer (docker, xcrun).
    Tool,
    /// A modification time.
    Mtime,
}

impl EvidenceKind {
    /// Whether this source can be trusted on its own. A modification time
    /// can't: many things touch files without the user using them.
    pub fn reliable(self) -> bool {
        !matches!(self, EvidenceKind::Mtime)
    }
}

/// One condition on a node; a rule matches when all its matchers match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Matcher {
    /// A glob on the full path; `~` is the home folder.
    PathGlob(String),
    /// The node's name is one of these (exact, case-insensitive).
    DirName(Vec<String>),
    /// The file's extension is one of these (without the dot).
    FileExt(Vec<String>),
    /// The node is inside a project (a folder with a project marker).
    InsideProject,
    /// Not modified for this many days.
    OlderThanDays(u32),
    /// Not used (Spotlight last-used) for this many days.
    UnusedDays(u32),
    /// The enclosing project's git was untouched for this many days. Picks
    /// which projects to look in, never which files are safe.
    ProjectUntouchedDays(u32),
    /// Belongs to an app that is no longer installed.
    AppNotInstalled,
    /// In the Downloads folder.
    InDownloads,
}

/// Every rule that loaded, and every problem found.
#[derive(Debug, Clone, Default)]
pub struct RuleSet {
    pub rules: Vec<Rule>,
    pub errors: Vec<LoadError>,
}

/// A rule or file that didn't load, for Settings › Cleanup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadError {
    /// The pack's file name for a built-in pack, the full path for a user pack.
    pub file: String,
    /// 1-based line, when known.
    pub line: Option<usize>,
    pub reason: String,
}
