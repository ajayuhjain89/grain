//! The rule types a pack loads into. See `rules/README.md` for the TOML.

use crate::classify::ProjectPart;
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
    /// What the rule never touches, in one sentence ("Homebrew and the
    /// packages you installed with it"). Required on built-in rules (checked
    /// by `tests/rule_packs.rs`), optional on user rules.
    pub stays: Option<String>,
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
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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
    /// Globs on the full path, `~` for the home folder; any one matching is
    /// a match. A pack gives one (`path_glob = "..."`) or a list.
    PathGlob(Vec<String>),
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
    /// Not macOS's or an Apple app's own data, by name: no `com.apple.*`,
    /// no system daemon's folder (`cloudd`, `familycircled`), no framework
    /// cache (`CloudKit`, `PassKit`, `GeoServices`). Their owners always run,
    /// so moving them gains nothing and risks their state.
    NotMacos,
    /// A version folder of `Toolchain` that isn't the tool's default. When
    /// the default can't be read, nothing matches.
    ToolchainNotDefault(Toolchain),
    /// The topmost node of a project's dependencies or build output, as
    /// classify decides it: a folder named in its lists directly in a project
    /// root (`node_modules` next to `package.json`, not `src/build`). Only
    /// [`ProjectPart::Dependencies`] and [`ProjectPart::BuildOutput`].
    ProjectPart(ProjectPart),
    /// A smart suggestion group (`relevance::smart`): files picked from the
    /// user's own usage, not by a pattern. Rule evaluation never matches it;
    /// only built-in packs may use it, alone, on a review rule whose
    /// content doesn't come back and goes to the Trash.
    Smart(SmartGroup),
}

/// A smart suggestion group (spec §6.5): which of the user's files a smart
/// rule lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SmartGroup {
    /// "Screenshots you don't go back to".
    Screenshots,
    /// "Downloads you never opened".
    DownloadsUnopened,
    /// "AI images you made once".
    AiImages,
    /// "Videos you haven't watched in a year".
    VideosUnwatched,
    /// "Installers you already used".
    InstallersUsed,
}

impl SmartGroup {
    pub const ALL: [SmartGroup; 5] = [
        SmartGroup::Screenshots,
        SmartGroup::DownloadsUnopened,
        SmartGroup::AiImages,
        SmartGroup::VideosUnwatched,
        SmartGroup::InstallersUsed,
    ];

    /// The name a pack uses (`match = { smart = "screenshots" }`).
    pub fn name(self) -> &'static str {
        match self {
            SmartGroup::Screenshots => "screenshots",
            SmartGroup::DownloadsUnopened => "downloads_unopened",
            SmartGroup::AiImages => "ai_images",
            SmartGroup::VideosUnwatched => "videos_unwatched",
            SmartGroup::InstallersUsed => "installers_used",
        }
    }

    pub fn from_name(s: &str) -> Option<SmartGroup> {
        SmartGroup::ALL.into_iter().find(|g| g.name() == s)
    }
}

/// A version manager whose old versions a rule can find
/// ([`Matcher::ToolchainNotDefault`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Toolchain {
    /// Node versions in `~/.nvm/versions/node`; default from
    /// `~/.nvm/alias/default`.
    Nvm,
    /// Toolchains in `~/.rustup/toolchains`; default from
    /// `~/.rustup/settings.toml`.
    Rustup,
    /// Python versions in `~/.pyenv/versions`; default from `~/.pyenv/version`.
    Pyenv,
}

impl Toolchain {
    /// The name a pack uses (`toolchain_not_default = "nvm"`).
    pub fn name(self) -> &'static str {
        match self {
            Toolchain::Nvm => "nvm",
            Toolchain::Rustup => "rustup",
            Toolchain::Pyenv => "pyenv",
        }
    }
}

impl Rule {
    /// The smart group this rule lists, when it is a smart rule.
    pub fn smart_group(&self) -> Option<SmartGroup> {
        self.matchers.iter().find_map(|m| match m {
            Matcher::Smart(g) => Some(*g),
            _ => None,
        })
    }

    /// A smart rule: its items come from `relevance::smart`.
    pub fn is_smart(&self) -> bool {
        self.smart_group().is_some()
    }

    /// How specific the rule is, for "specific beats broad" (spec §3.3): the
    /// highest [`glob_specificity`] of its `path_glob`s, 0 without one.
    /// Evaluation scores each glob on its own: a node takes the specificity
    /// of the glob that matched it.
    pub fn specificity(&self) -> usize {
        self.globs().map(glob_specificity).max().unwrap_or(0)
    }

    /// The rule's `path_glob`s, none when it has no such matcher.
    pub fn globs(&self) -> impl Iterator<Item = &str> {
        self.matchers
            .iter()
            .filter_map(|m| match m {
                Matcher::PathGlob(g) => Some(g),
                _ => None,
            })
            .flatten()
            .map(String::as_str)
    }
}

/// How specific one `path_glob` is: the number of literal components (no
/// `*`, `?`, `[` or `{`) in it. `~` counts as one.
///
/// Every literal component counts, not only those before the first
/// wildcard: `~/.cache/*/models` (3) must beat `~/.cache/*` (2), which
/// counting only up to the first wildcard would make a tie (2 and 2).
pub fn glob_specificity(glob: &str) -> usize {
    glob.split('/')
        .filter(|c| !c.is_empty() && !c.contains(['*', '?', '[', '{']))
        .count()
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
