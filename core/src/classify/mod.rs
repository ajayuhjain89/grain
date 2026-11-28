//! Classification: gives every node a [`Category`], a group and, inside
//! projects, a [`ProjectPart`].
//!
//! [`apply`] walks the index once, pre-order, and writes the result into
//! `Node.category`, `Node.group` (an index into the static group table, see
//! [`group_name`]; 0 = none) and `Node.part` (a [`ProjectPart`] discriminant;
//! 0 = none). Rules are in [`rules`].
//!
//! Precedence for one node, highest first:
//!
//! 1. Below another account's home (`/Users/<x>`, not the current user, not
//!    `Shared`) everything is [`Category::OtherAccounts`].
//! 2. A path rule matching the node's own path; the longest prefix wins. A
//!    hidden folder directly in a home (`~/.claude`) that no rule claims is
//!    Developer › Editors and tools.
//! 3. A project marker among the node's children (see [`apply`] for the
//!    conditions).
//! 4. A model file or package (`.onnx`, `.gguf`, `.safetensors`, ...):
//!    Developer › AI models, where nothing or only a weak rule is inherited.
//! 5. A package-type rule, where nothing or only a weak rule is inherited.
//! 6. The parent's classification, when the parent matched a folder rule;
//!    below a weak rule only for folders and for files whose extension is
//!    not a known one.
//! 7. The file extension ([`classify_ext`]).
//!
//! Path rules are absolute and more specific than any inheritance. Package and
//! marker rules never override an inherited folder rule: simulator devices
//! contain `.app` bundles, `~/.cargo/registry` is full of `Cargo.toml`.
//!
//! Weak rules (app data in `~/Library`, the rest of `~/.cache`, hidden home
//! folders, `/private/tmp`) are broad: they claim what used to be Other, and
//! leave a photo in a Telegram container a photo, a model in `~/.cache` an
//! AI model and a bundle the package it is (an `.app` in app data stays app
//! data, all of it).
//!
//! [`Category::MacOS`] and [`Category::Unattributed`] are not assigned here;
//! they come from disk accounting.

mod rules;
pub mod user_rules;

use crate::index::{flags, Index, NodeId};
use std::cmp::Reverse;
use std::collections::HashMap;

/// What a node is, as shown in the UI. The discriminant is stored in
/// `Node.category`; 0 means "not classified yet" (see [`Category::from_u8`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum Category {
    Videos = 1,
    Developer = 2,
    Photos = 3,
    SystemInternals = 4,
    Projects = 5,
    Apps = 6,
    Backups = 7,
    CachesTemp = 8,
    Archives = 9,
    MacOS = 10,
    Documents = 11,
    Audio = 12,
    Messages = 13,
    Cloud = 14,
    Other = 15,
    OtherAccounts = 16,
    Unattributed = 17,
}

/// Version of the classification rules a snapshot was classified with.
/// Bump it whenever `classify/rules.rs` or the decisions in
/// `safety::safety_for_in` change, so stored snapshots are classified again.
pub const RULES_VERSION: u32 = 3;

/// FNV-1a (64-bit) of `classify/rules.rs` as of [`RULES_VERSION`]. A test
/// fails when the file changes, as a reminder to bump the version.
#[cfg(test)]
const RULES_SOURCE_HASH: u64 = 8_943_792_107_333_847_905;

/// FNV-1a, 64-bit.
#[cfg(test)]
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

impl Category {
    /// Every category, in discriminant order; `ALL[c.index()] == c`.
    pub const ALL: [Category; 17] = [
        Category::Videos,
        Category::Developer,
        Category::Photos,
        Category::SystemInternals,
        Category::Projects,
        Category::Apps,
        Category::Backups,
        Category::CachesTemp,
        Category::Archives,
        Category::MacOS,
        Category::Documents,
        Category::Audio,
        Category::Messages,
        Category::Cloud,
        Category::Other,
        Category::OtherAccounts,
        Category::Unattributed,
    ];

    /// The name the UI shows.
    pub fn label(&self) -> &'static str {
        match self {
            Category::Videos => "Videos",
            Category::Developer => "Developer",
            Category::Photos => "Photos",
            Category::SystemInternals => "System internals",
            Category::Projects => "Projects",
            Category::Apps => "Apps",
            Category::Backups => "Backups",
            Category::CachesTemp => "Caches and temp",
            Category::Archives => "Archives",
            Category::MacOS => "macOS",
            Category::Documents => "Documents",
            Category::Audio => "Audio",
            Category::Messages => "Messages",
            Category::Cloud => "Cloud",
            Category::Other => "Other",
            Category::OtherAccounts => "Other accounts",
            Category::Unattributed => "Unattributed",
        }
    }

    /// The category stored in `Node.category`, or `None` for 0 (not
    /// classified yet) and for an unknown value.
    pub fn from_u8(v: u8) -> Option<Category> {
        match v {
            1..=17 => Category::ALL.get(usize::from(v) - 1).copied(),
            _ => None,
        }
    }

    /// Position in [`Category::ALL`] (0..17), for arrays indexed by category.
    pub fn index(self) -> usize {
        self as usize - 1
    }
}

/// Which part of a project a node belongs to. The discriminant is stored in
/// `Node.part`; 0 means "not in a project".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum ProjectPart {
    Source = 1,
    Dependencies = 2,
    BuildOutput = 3,
    GitHistory = 4,
}

impl ProjectPart {
    /// The part stored in `Node.part`, or `None` for 0 or an unknown value.
    pub fn from_u8(v: u8) -> Option<ProjectPart> {
        match v {
            1 => Some(ProjectPart::Source),
            2 => Some(ProjectPart::Dependencies),
            3 => Some(ProjectPart::BuildOutput),
            4 => Some(ProjectPart::GitHistory),
            _ => None,
        }
    }
}

/// The result of a path rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Classification<'a> {
    pub category: Category,
    /// Group label, see [`group_name`].
    pub group: Option<&'static str>,
    /// Who owns the bytes (`Docker`, `Xcode`, `Your projects`). For apps the
    /// owner is the app name, see [`app_name`]; for app data the app the
    /// path names, see [`app_data_owner`].
    pub owner: Option<&'a str>,
    pub project_part: Option<ProjectPart>,
}

/// Group ids as stored in `Node.group`, for code that names a group (the
/// lenses). [`group_name`] gives the label.
pub mod groups {
    use super::rules;

    /// Number of group ids, "no group" (0) included.
    pub const COUNT: usize = rules::GROUPS.len();
    /// No group.
    pub const NONE: u8 = rules::NONE;
    pub const DOCKER: u8 = rules::DOCKER;
    pub const XCODE: u8 = rules::XCODE;
    pub const SIMULATORS: u8 = rules::SIMULATORS;
    pub const AI_MODELS: u8 = rules::AI_MODELS;
    pub const PACKAGE_MANAGERS: u8 = rules::PACKAGE_MANAGERS;
    pub const TOOLCHAINS: u8 = rules::TOOLCHAINS;
    pub const EDITORS_AND_TOOLS: u8 = rules::EDITORS_AND_TOOLS;
    pub const SWAP: u8 = rules::SWAP;
    pub const APP_CACHES: u8 = rules::APP_CACHES;
    pub const APP_DATA: u8 = rules::APP_DATA;
    pub const SYSTEM_DATABASES: u8 = rules::SYSTEM_DATABASES;
    pub const ICLOUD_DRIVE: u8 = rules::ICLOUD_DRIVE;
    pub const PHOTOS_LIBRARY: u8 = rules::PHOTOS_LIBRARY;
}

/// The label of group id `g` as stored in `Node.group`; `None` for 0 and for
/// an unknown id. Ids from [`groups::COUNT`] on are the user's sub-groups
/// ([`user_rules`]), named by the overlay applied last.
/// Folder names that are build output when a direct child of a project
/// root (the duplicate finder reads them at any depth).
pub(crate) fn build_dirs() -> &'static [&'static str] {
    &rules::BUILD_DIRS
}

pub fn group_name(g: u8) -> Option<&'static str> {
    match g {
        rules::NONE => None,
        _ if usize::from(g) < rules::GROUPS.len() => rules::GROUPS.get(g as usize).copied(),
        _ => user_rules::subgroup_name(g),
    }
}

/// The home of the user whose disk this is, when known: `$HOME` (set and
/// valid UTF-8), except under `sudo` (see [`sudo_user`]), where it is the home
/// of `SUDO_USER` from the user database, so "your" files stay yours and
/// root's home is not mistaken for it.
pub fn home_from_env() -> Option<String> {
    select_home(sudo_user(), std::env::var("HOME").ok(), user_home_dir)
}

/// The user who ran `sudo`, when this process runs as root under `sudo`:
/// the effective uid is 0 and `SUDO_USER` names a user other than root.
pub fn sudo_user() -> Option<String> {
    sudo_user_from(
        nix::unistd::geteuid().is_root(),
        std::env::var("SUDO_USER").ok(),
    )
}

fn sudo_user_from(euid_is_root: bool, sudo_user: Option<String>) -> Option<String> {
    sudo_user.filter(|u| euid_is_root && !u.is_empty() && u != "root")
}

/// The home directory of `user` from the user database.
fn user_home_dir(user: &str) -> Option<String> {
    let user = nix::unistd::User::from_name(user).ok().flatten()?;
    user.dir.into_os_string().into_string().ok()
}

/// The home to classify with: the sudo user's (looked up with `home_of`;
/// `None` if that fails, never root's `$HOME`) when there is one, else `home`.
pub(crate) fn select_home(
    sudo_user: Option<String>,
    home: Option<String>,
    home_of: impl FnOnce(&str) -> Option<String>,
) -> Option<String> {
    match sudo_user {
        Some(user) => home_of(&user),
        None => home,
    }
}

/// `home` without trailing slashes; `None` when empty or the root.
pub(crate) fn normalize_home(home: Option<&str>) -> Option<&str> {
    home.map(|h| h.trim_end_matches('/'))
        .filter(|h| !h.is_empty())
}

/// `path` below `dir` (or equal to it): the remainder without the separator.
pub(crate) fn strip_dir<'a>(path: &'a [u8], dir: &[u8]) -> Option<&'a [u8]> {
    let rest = path.strip_prefix(dir)?;
    match rest.split_first() {
        None => Some(rest),
        Some((b'/', tail)) => Some(tail),
        Some(_) => None,
    }
}

/// `prefix` is `path` or one of its ancestors.
pub(crate) fn matches_prefix(path: &[u8], prefix: &[u8]) -> bool {
    strip_dir(path, prefix).is_some()
}

/// The user name of `/Users/<name>...` and the length of `/Users/<name>`;
/// `None` for dot-entries.
fn users_entry(path: &[u8]) -> Option<(&[u8], usize)> {
    let rest = path.strip_prefix(b"/Users/")?;
    let end = rest.iter().position(|&b| b == b'/').unwrap_or(rest.len());
    // Dot-entries (`/Users/.localized`) are not accounts.
    (!rest.starts_with(b".")).then(|| (&rest[..end], b"/Users/".len() + end))
}

/// The part of `path` below a home directory: below `home`, or below any
/// `/Users/<name>` other than `/Users/Shared`.
pub(crate) fn home_rest<'a>(path: &'a [u8], home: Option<&str>) -> Option<&'a [u8]> {
    if let Some(rest) = home.and_then(|h| strip_dir(path, h.as_bytes())) {
        return Some(rest);
    }
    let (user, end) = users_entry(path)?;
    if user.is_empty() || user == b"Shared" {
        return None;
    }
    strip_dir(path, &path[..end])
}

/// `path` is, or is below, another user's home directory.
fn is_other_account(path: &[u8], home: Option<&str>) -> bool {
    // Without a home there is no way to tell whose account it is.
    let Some(home) = home else { return false };
    match users_entry(path) {
        Some((user, end)) => {
            !user.is_empty() && user != b"Shared" && &path[..end] != home.as_bytes()
        }
        None => false,
    }
}

/// A directory that is never a project root: `/`, `/Users`, a home directory.
fn is_home_like(path: &[u8], home: Option<&str>) -> bool {
    path == b"/"
        || path == b"/Users"
        || home.is_some_and(|h| path == h.as_bytes())
        || users_entry(path).is_some_and(|(_, end)| end == path.len())
}

pub(crate) fn ends_with_ci(name: &[u8], suffix: &[u8]) -> bool {
    name.len() > suffix.len() && name[name.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

/// The best path rule for `path` and the length of the prefix it matched:
/// the longest prefix in [`rules::RULES`], else, for a hidden folder directly
/// in a home (`~/.<name>`, or anything below one) and `is_dir` saying whether
/// `path` itself is a folder, [`rules::HIDDEN_HOME`].
fn match_rule(
    path: &[u8],
    home: Option<&str>,
    is_dir: bool,
) -> Option<(&'static rules::Rule, usize)> {
    let rest = home_rest(path, home);
    table_rule(path, rest).or_else(|| {
        let rest = rest?;
        let top = rest.iter().position(|&b| b == b'/');
        let top_len = top.unwrap_or(rest.len());
        let hidden = rest.first() == Some(&b'.') && top_len > 1 && (top.is_some() || is_dir);
        hidden.then(|| (&rules::HIDDEN_HOME, path.len() - rest.len() + top_len))
    })
}

/// The longest prefix in [`rules::RULES`] matching `path`, whose part below a
/// home is `rest`, and its length.
fn table_rule(path: &[u8], rest: Option<&[u8]>) -> Option<(&'static rules::Rule, usize)> {
    let mut best: Option<(&'static rules::Rule, usize)> = None;
    for rule in rules::RULES {
        let len = if rule.is_home() {
            let Some(rest) = rest else { continue };
            if !matches_prefix(rest, rule.prefix.as_bytes()) {
                continue;
            }
            path.len() - rest.len() + rule.prefix.len()
        } else {
            if !matches_prefix(path, rule.prefix.as_bytes()) {
                continue;
            }
            rule.prefix.len()
        };
        if best.is_none_or(|(_, l)| len > l) {
            best = Some((rule, len));
        }
    }
    best
}

/// Length of the path up to and including the first component that is a
/// `*.photoslibrary` directory. `is_dir` says whether the last component is
/// one.
fn photos_library_len(path: &[u8], is_dir: bool) -> Option<usize> {
    let mut end = 0;
    for comp in path.split(|&b| b == b'/') {
        end += comp.len();
        if ends_with_ci(comp, b".photoslibrary") && (is_dir || end < path.len()) {
            return Some(end);
        }
        end += 1;
    }
    None
}

fn path_class(category: Category, group: u8, owner: Option<&str>) -> Classification<'_> {
    Classification {
        category,
        group: group_name(group),
        owner,
        project_part: None,
    }
}

fn project_class() -> Classification<'static> {
    path_class(Category::Projects, rules::NONE, Some(rules::PROJECT_OWNER))
}

/// Path rules only: which rule, if any, claims `display_path`. Home rules
/// (`~/...`) match below `$HOME` and below any `/Users/<name>` except
/// `/Users/Shared`. `has_project_marker` says that the directory contains a
/// project marker; it makes a directory a project unless a path rule matched
/// or it is `/`, `/Users` or a home directory.
///
/// Rules that need more than the path (package types, project parts,
/// inheritance, other accounts) are applied by [`apply`].
pub fn classify_path(
    display_path: &str,
    is_dir: bool,
    has_project_marker: bool,
) -> Option<Classification<'_>> {
    let home = home_from_env();
    classify_path_with_home(
        display_path,
        is_dir,
        has_project_marker,
        normalize_home(home.as_deref()),
    )
}

pub(crate) fn classify_path_with_home<'a>(
    display_path: &'a str,
    is_dir: bool,
    has_project_marker: bool,
    home: Option<&str>,
) -> Option<Classification<'a>> {
    let path = display_path.as_bytes();
    let table = match_rule(path, home, is_dir);
    let photos = photos_library_len(path, is_dir);
    if let Some(len) = photos {
        if table.is_none_or(|(_, l)| len >= l) {
            return Some(path_class(Category::Photos, rules::PHOTOS_LIBRARY, None));
        }
    }
    if let Some((rule, len)) = table {
        let owner = match rule.group {
            rules::APP_DATA => app_data_item(display_path, rule, len),
            _ => rule.owner,
        };
        return Some(path_class(rule.category, rule.group, owner));
    }
    (is_dir && has_project_marker && !is_home_like(path, home)).then(project_class)
}

/// The app that the app data at `display_path` belongs to: for
/// `~/Library/Application Support/<X>`, `/Library/Application Support/<X>`,
/// `~/Library/Containers/<X>`, `~/Library/Group Containers/<X>` and the other
/// app data folders, [`readable_app_name`] of `<X>`; for anything else in
/// `~/Library`, of the folder below its first folder
/// (`~/Library/<area>/<X>`). `None` for the folders above `<X>` and for a
/// path that is not app data (a more specific rule claims it, or none does).
pub fn app_data_owner(display_path: &str) -> Option<&str> {
    let home = home_from_env();
    app_data_owner_with_home(display_path, normalize_home(home.as_deref()))
}

pub(crate) fn app_data_owner_with_home<'a>(
    display_path: &'a str,
    home: Option<&str>,
) -> Option<&'a str> {
    let (rule, len) = match_rule(display_path.as_bytes(), home, false)?;
    (rule.group == rules::APP_DATA)
        .then(|| app_data_item(display_path, rule, len))
        .flatten()
}

/// The app data folders whose children each belong to one app:
/// `~/Library/Application Support`, `~/Library/Containers` and the other app
/// data rules' folders (those relative to the home below `home`, none
/// without one), and `/Library/Application Support`. `~/Library` itself,
/// whose children are areas (`~/Library/Safari`), is not one of them.
pub(crate) fn app_data_folders(home: Option<&str>) -> Vec<String> {
    let home = normalize_home(home);
    rules::RULES
        .iter()
        .filter(|r| r.group == rules::APP_DATA && r.prefix != rules::LIBRARY)
        .filter_map(|r| {
            if r.is_home() {
                home.map(|h| format!("{h}/{}", r.prefix))
            } else {
                Some(r.prefix.to_string())
            }
        })
        .collect()
}

/// The owner of app data at `display_path` that app data rule `rule`
/// matched with a prefix of `len` bytes; see [`app_data_owner`].
fn app_data_item<'a>(display_path: &'a str, rule: &rules::Rule, len: usize) -> Option<&'a str> {
    // `len` ends at a component boundary (a '/' or the end), so on a char
    // boundary.
    let below = display_path.get(len..)?.trim_start_matches('/');
    let mut comps = below.split('/').filter(|c| !c.is_empty());
    if rule.prefix == rules::LIBRARY {
        comps.next();
    }
    comps
        .next()
        .map(readable_app_name)
        .filter(|n| !n.is_empty())
}

/// File suffixes that app data names carry after the app's bundle id.
const APP_DATA_SUFFIXES: [&str; 3] = [".plist", ".savedState", ".binarycookies"];

/// Trailing bundle id components that name a part of an app, not the app
/// (`com.apple.Safari.WebApp`, `group.net.whatsapp.WhatsApp.shared`).
const BUNDLE_PART_SUFFIXES: [&str; 8] = [
    "WebApp",
    "shared",
    "helper",
    "extension",
    "agent",
    "xpc",
    "daemon",
    "launcher",
];

/// A readable app name for a folder or file name in an app data folder, a
/// part of `raw`: a name that is not a bundle id stays as it is (`Claude`,
/// `zoom.us`); a bundle id (`com.apple.Safari`) becomes its last component
/// (`Safari`), after dropping a team id or `group.` prefix
/// (`6N38VWS5BX.ru.keepcoder.Telegram` is `Telegram`), a file suffix
/// (`.plist`, `.savedState`, `.binarycookies`) and trailing part names
/// (`com.apple.Safari.WebApp` is `Safari`). A bundle id is three or more
/// dot-separated components whose first is 2 to 6 lower-case letters.
pub fn readable_app_name(raw: &str) -> &str {
    let mut name = raw;
    for suffix in APP_DATA_SUFFIXES {
        if let Some(stem) = name.strip_suffix(suffix).filter(|s| !s.is_empty()) {
            name = stem;
            break;
        }
    }
    if let Some((first, rest)) = name.split_once('.') {
        let team_id = first.len() == 10
            && first
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
        if (team_id || first == "group") && !rest.is_empty() {
            name = rest;
        }
    }
    let first = name.split('.').next().unwrap_or_default();
    let reverse_dns = name.split('.').count() >= 3
        && (2..=6).contains(&first.len())
        && first.bytes().all(|b| b.is_ascii_lowercase());
    if !reverse_dns {
        return name;
    }
    let mut comps: Vec<&str> = name.split('.').collect();
    while comps.len() > 3
        && comps.last().is_some_and(|c| {
            BUNDLE_PART_SUFFIXES
                .iter()
                .any(|s| c.eq_ignore_ascii_case(s))
        })
    {
        comps.pop();
    }
    comps.last().copied().unwrap_or(name)
}

/// The path rule claiming the folder at display path `dir`, for the live
/// per-category bytes of a scan: its category and whether it is weak (see
/// [`live_file_category`]). `None` when no rule does.
pub(crate) fn folder_rule_with_home(dir: &str, home: Option<&str>) -> Option<(Category, bool)> {
    let home = normalize_home(home);
    let path = dir.as_bytes();
    let photos = photos_library_len(path, true);
    let table = match_rule(path, home, true);
    if let Some(len) = photos {
        if table.is_none_or(|(_, l)| len >= l) {
            return Some((Category::Photos, false));
        }
    }
    table.map(|(rule, _)| (rule.category, rule.weak))
}

/// A listed file's live category, as [`apply`] decides it for a file
/// directly in a folder claimed by `rule` (see [`folder_rule_with_home`]):
/// a strong rule's category; else a model file is Developer, a known
/// extension its category, and anything else the weak rule's category or
/// Other.
pub(crate) fn live_file_category(rule: Option<(Category, bool)>, name: &[u8]) -> Category {
    match rule {
        Some((category, false)) => category,
        _ if is_model(name) => Category::Developer,
        weak => match classify_ext(name) {
            Category::Other => weak.map_or(Category::Other, |(c, _)| c),
            category => category,
        },
    }
}

/// `path` is claimed by a rule with [`rules::Rule::keep_review`]: its group's
/// usual Safe level does not apply.
pub(crate) fn keeps_review(path: &[u8], home: Option<&str>) -> bool {
    table_rule(path, home_rest(path, home)).is_some_and(|(rule, _)| rule.keep_review)
}

/// `name` has a model file or package extension ([`rules::MODEL_EXTENSIONS`]).
fn is_model(name: &[u8]) -> bool {
    rules::MODEL_EXTENSIONS
        .iter()
        .any(|e| ends_with_ci(name, e.as_bytes()))
}

/// The `<Name>` of the first `<Name>.app` below `/Applications` or
/// `~/Applications` (`$HOME` or any `/Users/<name>`), `None` for any other
/// path.
pub fn app_name(display_path: &str) -> Option<&str> {
    let home = home_from_env();
    app_name_with_home(display_path, normalize_home(home.as_deref()))
}

pub(crate) fn app_name_with_home<'a>(display_path: &'a str, home: Option<&str>) -> Option<&'a str> {
    let path = display_path.as_bytes();
    let below = strip_dir(path, b"/Applications").or_else(|| {
        let rest = home_rest(path, home)?;
        strip_dir(rest, b"Applications")
    })?;
    // `below` is a suffix of `display_path`, so it is on a char boundary.
    let below = display_path.get(display_path.len() - below.len()..)?;
    below
        .split('/')
        .find(|c| ends_with_ci(c.as_bytes(), b".app"))
        .map(|c| &c[..c.len() - ".app".len()])
}

/// The category for a file name by its last extension, case-insensitive.
/// `tar.gz` is `gz`; a name without an extension, or whose only dot is the
/// first character (`.zip`), is [`Category::Other`].
pub fn classify_ext(name: &[u8]) -> Category {
    let Some(dot) = name.iter().rposition(|&b| b == b'.') else {
        return Category::Other;
    };
    let ext = &name[dot + 1..];
    let mut lower = [0u8; 8];
    if dot == 0 || ext.is_empty() || ext.len() > lower.len() {
        return Category::Other;
    }
    let lower = &mut lower[..ext.len()];
    lower.copy_from_slice(ext);
    lower.make_ascii_lowercase();
    rules::EXTENSIONS
        .iter()
        .find(|(_, list)| list.iter().any(|e| e.as_bytes() == &*lower))
        .map_or(Category::Other, |(category, _)| *category)
}

/// How the children of a node are classified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flow {
    /// By their own rules or extension.
    Plain,
    /// The folder rule's classification passes down unchanged.
    Folder,
    /// A project root: children get a [`ProjectPart`] from their name.
    ProjectRoot,
    /// Inside a project: children keep the part.
    ProjectPart,
}

/// A node's classification plus what its children inherit.
#[derive(Debug, Clone, Copy)]
struct Ctx {
    category: Category,
    group: u8,
    part: u8,
    flow: Flow,
    /// Length of the display path of the enclosing `*.photoslibrary`, 0 if none.
    photos_len: usize,
    /// The folder rule passed down is [`rules::Rule::weak`].
    weak: bool,
}

impl Ctx {
    const ROOT: Ctx = Ctx {
        category: Category::Other,
        group: rules::NONE,
        part: 0,
        flow: Flow::Plain,
        photos_len: 0,
        weak: false,
    };

    fn folder(category: Category, group: u8, photos_len: usize) -> Ctx {
        Ctx {
            category,
            group,
            part: 0,
            flow: Flow::Folder,
            photos_len,
            weak: false,
        }
    }

    /// Nothing claims the children but their own rules, a weak folder rule
    /// at most: a model file, a known extension or a package type wins.
    fn open(&self) -> bool {
        self.flow == Flow::Plain || (self.flow == Flow::Folder && self.weak)
    }
}

/// What [`decide`] needs to know about a node.
struct NodeInfo<'a> {
    path: &'a [u8],
    name: &'a [u8],
    is_dir: bool,
    node_flags: u16,
}

/// The project part of a direct child of a project root.
fn part_for_child(name: &[u8], is_dir: bool) -> ProjectPart {
    let named = |list: &[&str]| list.iter().any(|n| n.as_bytes() == name);
    // `.git` is a file in worktrees and submodules.
    if name == b".git" {
        ProjectPart::GitHistory
    } else if !is_dir {
        ProjectPart::Source
    } else if named(&rules::DEPENDENCY_DIRS) {
        ProjectPart::Dependencies
    } else if named(&rules::BUILD_DIRS) {
        ProjectPart::BuildOutput
    } else {
        ProjectPart::Source
    }
}

/// Whether `name` is a project marker (a child that makes its folder a
/// project root).
pub(crate) fn is_marker(name: &[u8]) -> bool {
    rules::PROJECT_MARKERS.iter().any(|m| m.as_bytes() == name) || ends_with_ci(name, b".xcodeproj")
}

/// A project may start below a folder rule only in temporary files and cloud
/// storage; below any other folder rule (package caches, apps, backups) the
/// markers belong to the folder.
fn inherits_no_blocking_rule(parent: &Ctx) -> bool {
    match parent.flow {
        Flow::Plain => true,
        Flow::Folder => parent.category == Category::Cloud || parent.group == rules::TEMPORARY,
        Flow::ProjectRoot | Flow::ProjectPart => false,
    }
}

/// Where a project root may start: user space. That is below a home
/// directory (not in a hidden top-level folder such as `~/.oh-my-zsh`, and
/// not in `~/Library` unless the inherited rule is Cloud), below
/// `/Users/Shared`, below `/tmp` and `/private/tmp`, and in temporary files.
/// System and tool trees (`/opt/homebrew`, `/usr/local/lib/node_modules`) are
/// never projects.
fn in_project_zone(path: &[u8], parent: &Ctx, home: Option<&str>) -> bool {
    if parent.flow == Flow::Folder && parent.group == rules::TEMPORARY {
        return true;
    }
    if [&b"/tmp/"[..], b"/private/tmp/", b"/Users/Shared/"]
        .iter()
        .any(|p| path.starts_with(p))
    {
        return true;
    }
    let Some(rest) = home_rest(path, home) else {
        return false;
    };
    let top = rest.split(|&b| b == b'/').next().unwrap_or_default();
    match top {
        b"Library" => parent.flow == Flow::Folder && parent.category == Category::Cloud,
        _ => !top.starts_with(b"."),
    }
}

/// Package-type rule for a package directory called `name`.
fn package_ctx(name: &[u8], photos_len: usize) -> Option<Ctx> {
    if ends_with_ci(name, b".app") {
        return Some(Ctx::folder(Category::Apps, rules::NONE, photos_len));
    }
    if ends_with_ci(name, b".fcpbundle") {
        return Some(Ctx::folder(Category::Videos, rules::FINAL_CUT, photos_len));
    }
    match classify_ext(name) {
        Category::Other => None,
        category => Some(Ctx::folder(category, rules::NONE, photos_len)),
    }
}

/// Classify one node given its parent's context. `has_marker` is only called
/// when the answer depends on it.
fn decide(
    info: &NodeInfo,
    parent: &Ctx,
    home: Option<&str>,
    has_marker: impl FnOnce() -> bool,
) -> Ctx {
    let photos_len = if parent.photos_len > 0 {
        parent.photos_len
    } else if info.is_dir && ends_with_ci(info.name, b".photoslibrary") {
        info.path.len()
    } else {
        0
    };
    if is_other_account(info.path, home) {
        return Ctx::folder(Category::OtherAccounts, rules::OTHER_ACCOUNTS, photos_len);
    }
    // A rule that matched an ancestor is already in `parent` (and a project
    // may deliberately sit on top of it), so only a rule that starts at this
    // node counts, or any rule when nothing is inherited (the scan root).
    let table = match_rule(info.path, home, info.is_dir)
        .filter(|&(_, len)| len == info.path.len() || parent.flow == Flow::Plain);
    if photos_len > 0 && table.is_none_or(|(_, l)| photos_len >= l) {
        return Ctx::folder(Category::Photos, rules::PHOTOS_LIBRARY, photos_len);
    }
    if let Some((rule, _)) = table {
        return Ctx {
            weak: rule.weak,
            ..Ctx::folder(rule.category, rule.group, photos_len)
        };
    }
    if info.is_dir
        && info.node_flags & flags::IN_PACKAGE == 0
        && inherits_no_blocking_rule(parent)
        && in_project_zone(info.path, parent, home)
        && !is_home_like(info.path, home)
        && has_marker()
    {
        return Ctx {
            category: Category::Projects,
            group: rules::NONE,
            part: 0,
            flow: Flow::ProjectRoot,
            photos_len,
            weak: false,
        };
    }
    if parent.open() && is_model(info.name) {
        return Ctx::folder(Category::Developer, rules::AI_MODELS, photos_len);
    }
    if parent.open() && info.is_dir && info.node_flags & flags::PACKAGE != 0 {
        if let Some(ctx) = package_ctx(info.name, photos_len) {
            // A bundle in app data stays app data, but all of it.
            return if parent.weak && ctx.category == parent.category {
                Ctx::folder(parent.category, parent.group, photos_len)
            } else {
                ctx
            };
        }
    }
    match parent.flow {
        Flow::Folder if parent.weak && !info.is_dir => match classify_ext(info.name) {
            Category::Other => Ctx {
                photos_len,
                ..*parent
            },
            category => Ctx {
                category,
                group: rules::NONE,
                part: 0,
                flow: Flow::Plain,
                photos_len,
                weak: false,
            },
        },
        Flow::Folder => Ctx {
            photos_len,
            ..*parent
        },
        Flow::ProjectRoot | Flow::ProjectPart => {
            let part = if parent.flow == Flow::ProjectRoot {
                part_for_child(info.name, info.is_dir) as u8
            } else {
                parent.part
            };
            Ctx {
                part,
                flow: Flow::ProjectPart,
                photos_len,
                ..*parent
            }
        }
        Flow::Plain => Ctx {
            category: if info.is_dir {
                Category::Other
            } else {
                classify_ext(info.name)
            },
            group: rules::NONE,
            part: 0,
            flow: Flow::Plain,
            photos_len,
            weak: false,
        },
    }
}

/// Classify every node of `index`: one pre-order pass that writes
/// `Node.category`, `Node.group` and `Node.part`.
///
/// A directory is a project root when one of its children is a project marker
/// (`.git`, `Cargo.toml`, `package.json`, `go.mod`, `pyproject.toml`,
/// `requirements.txt`, `Gemfile`, `pom.xml`, `build.gradle`, `Package.swift`,
/// `CMakeLists.txt`, `*.xcodeproj`) and
///
/// - it is not `/`, `/Users`, a home directory or `$HOME` (dotfile repos),
/// - it is not inside a package, and
/// - nothing is inherited from a folder rule, except from temporary files and
///   cloud storage (projects in temp dirs and in iCloud Drive).
///
/// Inside a project no new project starts. The root is [`Category::Projects`]
/// with no part; its direct children named in the dependency, build output or
/// git lists get that part, everything else in the project is source.
///
/// "Other accounts" is decided from the current user's home (`$HOME`, read
/// once); when `$HOME` is unset no account is "other".
pub fn apply(index: &mut Index) {
    let home = home_from_env();
    apply_with_home(index, normalize_home(home.as_deref()));
}

struct Frame {
    id: NodeId,
    depth: usize,
    parent: Ctx,
}

/// Append `name` to the display path `path`, as a new last component.
pub(crate) fn push_component(path: &mut Vec<u8>, name: &[u8]) {
    if path.last() != Some(&b'/') {
        path.push(b'/');
    }
    path.extend_from_slice(name);
}

/// The display path of `id` as the passes build it: the root's display path,
/// then the raw names down to `id` (so non-UTF-8 names stay exact).
pub(crate) fn pass_path(index: &Index, id: NodeId) -> Vec<u8> {
    let mut path = index.display_path(index.root()).into_bytes();
    for &a in &index.lineage(id)[1..] {
        push_component(&mut path, index.name(a));
    }
    path
}

/// [`apply`] as the user whose home is `home` instead of `$HOME`: an index
/// built in memory for another user (the app's DEBUG demo disk).
pub fn apply_as(index: &mut Index, home: &str) {
    apply_with_home(index, normalize_home(Some(home)));
}

pub(crate) fn apply_with_home(index: &mut Index, home: Option<&str>) {
    let root_display = index.display_path(index.root()).into_bytes();
    run_pass(index, index.root(), root_display, Ctx::ROOT, home);
}

/// [`apply`] for the subtree of `id` only, after
/// [`Index::replace_children`]: the context `id` inherits is rebuilt by
/// classifying root → `id`'s parent (without writing them), then the normal
/// pass runs on `id` and everything below it. The result equals a full
/// [`apply`] wherever nothing outside the subtree changed. Does nothing for
/// an id that is not [`Index::is_live`].
pub fn apply_subtree(index: &mut Index, id: NodeId) {
    let home = home_from_env();
    apply_subtree_with_home(index, id, normalize_home(home.as_deref()));
}

pub(crate) fn apply_subtree_with_home(index: &mut Index, id: NodeId, home: Option<&str>) {
    if !index.is_live(id) {
        return;
    }
    let lineage = index.lineage(id);
    let mut path = index.display_path(index.root()).into_bytes();
    let mut ctx = Ctx::ROOT;
    for (i, &a) in lineage[..lineage.len() - 1].iter().enumerate() {
        if i > 0 {
            push_component(&mut path, index.name(a));
        }
        let node = index.node(a);
        let info = NodeInfo {
            path: &path,
            name: index.name(a),
            is_dir: node.is_dir(),
            node_flags: node.flags,
        };
        ctx = decide(&info, &ctx, home, || {
            index.children(a).any(|c| is_marker(index.name(c)))
        });
    }
    if id != index.root() {
        push_component(&mut path, index.name(id));
    }
    run_pass(index, id, path, ctx, home);
}

/// The pre-order pass over `start`'s subtree; `start_path` is `start`'s
/// display path and `parent` the context it inherits.
fn run_pass(
    index: &mut Index,
    start: NodeId,
    start_path: Vec<u8>,
    parent: Ctx,
    home: Option<&str>,
) {
    // Display path of the node being visited, built from its parent's.
    let mut path: Vec<u8> = Vec::new();
    // `lens[d]` is the length of `path` for the ancestor at depth `d`.
    let mut lens: Vec<usize> = Vec::new();
    let mut stack = vec![Frame {
        id: start,
        depth: 0,
        parent,
    }];
    while let Some(Frame { id, depth, parent }) = stack.pop() {
        match depth.checked_sub(1) {
            None => {
                path.clear();
                path.extend_from_slice(&start_path);
            }
            Some(up) => {
                path.truncate(lens.get(up).copied().unwrap_or(0));
                push_component(&mut path, index.name(id));
            }
        }
        lens.truncate(depth);
        lens.push(path.len());

        let node = index.node(id);
        let info = NodeInfo {
            path: &path,
            name: index.name(id),
            is_dir: node.is_dir(),
            node_flags: node.flags,
        };
        let ctx = decide(&info, &parent, home, || {
            index.children(id).any(|c| is_marker(index.name(c)))
        });
        index.set_builtin(id, ctx.category as u8, ctx.group, ctx.part);
        stack.extend(index.children(id).map(|id| Frame {
            id,
            depth: depth + 1,
            parent: ctx,
        }));
    }
}

/// Whether a node's bytes count in the totals: every non-directory node
/// (files, symlinks, others) except second sightings of a hard link and
/// removed nodes. This is exactly what the index rolls up into the root.
fn counts_in_totals(index: &Index, id: NodeId) -> bool {
    let node = index.node(id);
    !node.is_dir() && node.flags & (flags::HARDLINK_DUP | flags::REMOVED) == 0
}

/// Allocated bytes per category over all non-directory nodes (hard-link
/// duplicates excluded), largest first, ties by category order. Categories
/// with no bytes are left out, and so are nodes not classified yet. After
/// [`apply`] the sum equals the root's `allocated`.
///
/// These are the *shown* categories (user rules included); decisions use
/// [`builtin_category_totals`].
pub fn category_totals(index: &Index) -> Vec<(Category, u64)> {
    category_totals_by(index, |id| index.node(id).category)
}

/// [`category_totals`] by built-in category ([`Index::builtin_category`]):
/// what System Data and the System Settings mapping read.
pub fn builtin_category_totals(index: &Index) -> Vec<(Category, u64)> {
    category_totals_by(index, |id| index.builtin_category(id))
}

fn category_totals_by(index: &Index, category_of: impl Fn(NodeId) -> u8) -> Vec<(Category, u64)> {
    let mut sums = [0u64; Category::ALL.len()];
    for id in index.ids().filter(|&id| counts_in_totals(index, id)) {
        if let Some(c) = Category::from_u8(category_of(id)) {
            sums[c.index()] = sums[c.index()].saturating_add(index.node(id).allocated);
        }
    }
    let mut totals: Vec<(Category, u64)> = Category::ALL
        .iter()
        .zip(sums)
        .filter(|&(_, bytes)| bytes > 0)
        .map(|(&category, bytes)| (category, bytes))
        .collect();
    totals.sort_by_key(|&(category, bytes)| (Reverse(bytes), category));
    totals
}

/// Allocated bytes per (category, group) over the same nodes as
/// [`category_totals`], largest first. Nodes without a group are left out.
/// Shown groups, like [`category_totals`]; decisions use
/// [`builtin_group_totals`].
pub fn group_totals(index: &Index) -> Vec<(Category, &'static str, u64)> {
    group_totals_by(index, |id| {
        let n = index.node(id);
        (n.category, n.group)
    })
}

/// [`group_totals`] by built-in category and group.
pub fn builtin_group_totals(index: &Index) -> Vec<(Category, &'static str, u64)> {
    group_totals_by(index, |id| {
        (index.builtin_category(id), index.builtin_group(id))
    })
}

fn group_totals_by(
    index: &Index,
    class_of: impl Fn(NodeId) -> (u8, u8),
) -> Vec<(Category, &'static str, u64)> {
    let mut sums: HashMap<(u8, u8), u64> = HashMap::new();
    for id in index.ids().filter(|&id| counts_in_totals(index, id)) {
        let (category, group) = class_of(id);
        if group != rules::NONE {
            let sum = sums.entry((category, group)).or_default();
            *sum = sum.saturating_add(index.node(id).allocated);
        }
    }
    let mut totals: Vec<(Category, &'static str, u64)> = sums
        .into_iter()
        .filter_map(|((category, group), bytes)| {
            Some((Category::from_u8(category)?, group_name(group)?, bytes))
        })
        .filter(|&(_, _, bytes)| bytes > 0)
        .collect();
    totals.sort_by_key(|&(category, group, bytes)| (Reverse(bytes), category, group));
    totals
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::IndexBuilder;
    use crate::scan::attrs::{ObjType, RawEntry};
    use crate::scan::{scan, CancelToken, NoProgress, ScanOptions};
    use crate::testkit::Fixture;
    use std::path::Path;

    const ME: &str = "/Users/me";

    fn entry(name: &[u8], kind: ObjType, allocated: u64) -> RawEntry {
        RawEntry {
            name: name.to_vec(),
            kind,
            dev: 1,
            inode: 1,
            link_count: 1,
            logical: allocated,
            allocated,
            private_size: None,
            clone_id: None,
            mtime: 0,
            flags: 0,
            mount_point: false,
        }
    }

    /// An in-memory index rooted at the Data volume, so display paths are
    /// absolute macOS paths (`/Users/me/...`) on any host.
    struct Tree {
        builder: IndexBuilder,
        ids: HashMap<String, NodeId>,
    }

    impl Tree {
        fn new() -> Tree {
            let builder = IndexBuilder::new(Path::new("/System/Volumes/Data"));
            let mut ids = HashMap::new();
            ids.insert(String::new(), builder.root());
            Tree { builder, ids }
        }

        /// Add `path` (relative to `/`), creating missing parent folders.
        fn add(&mut self, path: &str, kind: ObjType, size: u64, node_flags: u16) -> NodeId {
            let (parent, name) = match path.rsplit_once('/') {
                Some((p, n)) => (p, n),
                None => ("", path),
            };
            let parent_id = match self.ids.get(parent) {
                Some(&id) => id,
                None => self.add(parent, ObjType::Dir, 0, 0),
            };
            let id = self
                .builder
                .add(parent_id, &entry(name.as_bytes(), kind, size), node_flags);
            self.ids.insert(path.to_string(), id);
            id
        }

        fn file(&mut self, path: &str, size: u64) -> &mut Self {
            self.add(path, ObjType::File, size, 0);
            self
        }

        fn dir(&mut self, path: &str) -> &mut Self {
            self.add(path, ObjType::Dir, 0, 0);
            self
        }

        fn package(&mut self, path: &str) -> &mut Self {
            self.add(path, ObjType::Dir, 0, flags::PACKAGE);
            self
        }

        /// Classify as the user `/Users/me`.
        fn classified(self) -> Index {
            let mut index = self.builder.finish();
            apply_with_home(&mut index, Some(ME));
            index
        }
    }

    /// (category, group, part) of the node at display path `path`.
    fn class(index: &Index, path: &str) -> (Category, Option<&'static str>, Option<ProjectPart>) {
        let id = index
            .find(Path::new(path))
            .unwrap_or_else(|| panic!("no node {path}"));
        let node = index.node(id);
        (
            Category::from_u8(node.category).expect("valid category"),
            group_name(node.group),
            ProjectPart::from_u8(node.part),
        )
    }

    fn cat(index: &Index, path: &str) -> Category {
        class(index, path).0
    }

    #[test]
    fn path_rules() {
        for (path, category, group) in [
            (
                "/Users/me/Library/Containers/com.docker.docker/Data/vms/0/Docker.raw",
                Category::Developer,
                Some("Docker"),
            ),
            (
                "/Users/me/Library/Developer/Xcode/DerivedData/App-abc",
                Category::Developer,
                Some("Xcode"),
            ),
            (
                "/private/var/vm/sleepimage",
                Category::SystemInternals,
                Some("Swap and sleep image"),
            ),
            (
                "/private/var/folders/zz/abc",
                Category::CachesTemp,
                Some("Temporary files"),
            ),
            (
                "/Users/me/Library/Application Support/MobileSync/Backup/0001",
                Category::Backups,
                Some("iPhone and iPad backups"),
            ),
            (
                "/Users/me/.ollama/models/blobs/sha256-1",
                Category::Developer,
                Some("AI models"),
            ),
        ] {
            let c = classify_path(path, false, false).expect(path);
            assert_eq!((c.category, c.group), (category, group), "{path}");
        }
    }

    #[test]
    fn every_table_rule_matches_with_its_group_and_owner() {
        let home = Some("/Users/me");
        for (path, category, group, owner) in [
            (
                "/Users/me/Library/Developer/Xcode",
                Category::Developer,
                Some("Xcode"),
                Some("Xcode"),
            ),
            (
                "/Users/me/Library/Developer/CoreSimulator/Devices",
                Category::Developer,
                Some("Simulators"),
                Some("Xcode"),
            ),
            (
                "/Users/me/Library/Containers/com.docker.docker",
                Category::Developer,
                Some("Docker"),
                Some("Docker"),
            ),
            (
                "/Users/me/.cache/huggingface/hub",
                Category::Developer,
                Some("AI models"),
                None,
            ),
            (
                "/Users/me/.lmstudio/models",
                Category::Developer,
                Some("AI models"),
                None,
            ),
            (
                "/Users/me/.npm/_cacache",
                Category::Developer,
                Some("Package managers"),
                None,
            ),
            (
                "/Users/me/.cargo/registry/src",
                Category::Developer,
                Some("Package managers"),
                None,
            ),
            (
                "/Users/me/Library/Caches/Homebrew/x",
                Category::Developer,
                Some("Package managers"),
                None,
            ),
            (
                "/Users/me/Library/Caches/pip",
                Category::Developer,
                Some("Package managers"),
                None,
            ),
            (
                "/Users/me/.pnpm-store/v3",
                Category::Developer,
                Some("Package managers"),
                None,
            ),
            (
                "/Users/me/go/pkg/mod/x",
                Category::Developer,
                Some("Package managers"),
                None,
            ),
            (
                "/Users/me/Library/Caches/CocoaPods",
                Category::Developer,
                Some("Package managers"),
                None,
            ),
            (
                "/Users/me/.gradle/caches/x",
                Category::Developer,
                Some("Package managers"),
                None,
            ),
            (
                "/Users/me/.rustup/toolchains",
                Category::Developer,
                Some("Toolchains"),
                None,
            ),
            (
                "/Users/me/.nvm/versions",
                Category::Developer,
                Some("Toolchains"),
                None,
            ),
            (
                "/Users/me/.pyenv/versions",
                Category::Developer,
                Some("Toolchains"),
                None,
            ),
            (
                "/Users/me/Library/Java/JavaVirtualMachines/jdk",
                Category::Developer,
                Some("Toolchains"),
                None,
            ),
            (
                "/Users/me/.vscode/extensions/a",
                Category::Developer,
                Some("Editors and tools"),
                None,
            ),
            (
                "/Users/me/Library/Caches/JetBrains/x",
                Category::Developer,
                Some("Editors and tools"),
                None,
            ),
            (
                "/.Spotlight-V100/Store",
                Category::SystemInternals,
                Some("Spotlight index"),
                None,
            ),
            (
                "/.fseventsd/0000",
                Category::SystemInternals,
                Some("FSEvents history"),
                None,
            ),
            (
                "/System/Library/AssetsV2/x",
                Category::SystemInternals,
                Some("Apple Intelligence and speech"),
                None,
            ),
            (
                "/private/var/log/system.log",
                Category::SystemInternals,
                Some("Logs and diagnostics"),
                None,
            ),
            (
                "/Users/me/Library/Logs/x.log",
                Category::SystemInternals,
                Some("Logs and diagnostics"),
                None,
            ),
            (
                "/Users/me/Library/Caches/com.app",
                Category::CachesTemp,
                Some("App caches"),
                None,
            ),
            (
                "/Library/Caches/com.apple",
                Category::CachesTemp,
                Some("System caches"),
                None,
            ),
            (
                "/Users/me/.Trash/old",
                Category::CachesTemp,
                Some("Trash"),
                None,
            ),
            (
                "/Users/me/Library/iTunes/iPhone Software Updates/x.ipsw",
                Category::Backups,
                Some("iOS software updates"),
                None,
            ),
            (
                "/Users/me/Library/Messages/Attachments/ab",
                Category::Messages,
                Some("Messages attachments"),
                None,
            ),
            (
                "/Users/me/Library/Mail/V10",
                Category::Messages,
                Some("Mail"),
                None,
            ),
            (
                "/Users/me/Library/Containers/net.whatsapp.WhatsApp/Data",
                Category::Messages,
                Some("WhatsApp"),
                None,
            ),
            (
                "/Users/me/Library/Mobile Documents/com~apple~CloudDocs",
                Category::Cloud,
                Some("iCloud Drive"),
                None,
            ),
            (
                "/Users/me/Library/CloudStorage/Dropbox",
                Category::Cloud,
                None,
                None,
            ),
            (
                "/Applications/Safari.app/Contents",
                Category::Apps,
                None,
                None,
            ),
            ("/Users/me/Applications/Foo.app", Category::Apps, None, None),
            (
                "/Users/me/Pictures/Photos Library.photoslibrary/originals/a.heic",
                Category::Photos,
                Some("Photos Library"),
                None,
            ),
        ] {
            let c = classify_path_with_home(path, false, false, home).expect(path);
            assert_eq!(
                (c.category, c.group, c.owner),
                (category, group, owner),
                "{path}"
            );
            assert_eq!(c.project_part, None);
        }
    }

    #[test]
    fn photos_library_matches_at_any_depth_but_only_as_a_directory() {
        let rule = |p: &str, is_dir| {
            classify_path_with_home(p, is_dir, false, None).map(|c| (c.category, c.group))
        };
        let photos = Some((Category::Photos, Some("Photos Library")));
        assert_eq!(rule("/Volumes/Ext/Old.PhotosLibrary", true), photos);
        assert_eq!(
            rule("/Volumes/Ext/Old.PhotosLibrary/originals/a.heic", false),
            photos
        );
        assert_eq!(rule("/Volumes/Ext/Old.PhotosLibrary", false), None);
        assert_eq!(rule("/Volumes/Ext/.photoslibrary", true), None);
    }

    #[test]
    fn path_rules_respect_component_boundaries_and_none_matches() {
        let home = Some("/Users/me");
        for path in [
            "/Users/me/Libraryx/Caches/y",
            "/Users/me/.ollamaX",
            "/private/varx/vm",
            "/Applicationsx/a",
            "/Users/me/Documents/report.pdf",
            "/Users/me",
            "/",
        ] {
            assert_eq!(
                classify_path_with_home(path, false, false, home),
                None,
                "{path}"
            );
        }
        // A name that only starts like a rule's falls to the broader rule.
        let group = |p| classify_path_with_home(p, false, false, home).and_then(|c| c.group);
        assert_eq!(group("/Users/me/Library/Cachesx/y"), Some("App data"));
        assert_eq!(group("/private/var/vmx"), Some("System databases"));
    }

    #[test]
    fn longest_prefix_wins() {
        let home = Some("/Users/me");
        let brew =
            classify_path_with_home("/Users/me/Library/Caches/Homebrew/dl", false, false, home);
        assert_eq!(
            brew.map(|c| (c.category, c.group)),
            Some((Category::Developer, Some("Package managers")))
        );
        let other = classify_path_with_home("/Users/me/Library/Caches/com.app", false, false, home);
        assert_eq!(
            other.map(|c| (c.category, c.group)),
            Some((Category::CachesTemp, Some("App caches")))
        );
    }

    #[test]
    fn home_is_the_sudo_users_under_sudo() {
        let lookup = |u: &str| (u == "me").then(|| "/Users/me".to_owned());
        let root_home = Some("/var/root".to_owned());
        // Under sudo: the invoking user's home, not root's.
        let sudo = sudo_user_from(true, Some("me".into()));
        assert_eq!(sudo.as_deref(), Some("me"));
        assert_eq!(
            select_home(sudo, root_home.clone(), lookup).as_deref(),
            Some("/Users/me")
        );
        // An unknown sudo user: no home rather than root's.
        assert_eq!(
            select_home(
                sudo_user_from(true, Some("ghost".into())),
                root_home.clone(),
                lookup
            ),
            None
        );
        // Not root, no SUDO_USER, or SUDO_USER=root: `$HOME` as it is.
        for (euid_is_root, var) in [
            (false, Some("me".to_owned())),
            (true, None),
            (true, Some("root".to_owned())),
            (true, Some(String::new())),
        ] {
            let sudo = sudo_user_from(euid_is_root, var);
            assert_eq!(sudo, None);
            assert_eq!(select_home(sudo, root_home.clone(), lookup), root_home);
        }
    }

    #[test]
    fn real_user_home_lookup_works() {
        // The user database knows root.
        assert!(user_home_dir("root").is_some_and(|h| h.starts_with('/')));
        assert_eq!(user_home_dir("no-such-user-grain"), None);
    }

    #[test]
    fn home_rules_match_the_given_home_and_users_but_not_shared() {
        let rule =
            |p: &str, home| classify_path_with_home(p, false, false, home).map(|c| c.category);
        // The home directory itself, wherever it is.
        assert_eq!(
            rule("/home/ana/.ollama/m", Some("/home/ana")),
            Some(Category::Developer)
        );
        assert_eq!(
            rule("/home/ana/.ollama/m", normalize_home(Some("/home/ana/"))),
            Some(Category::Developer)
        );
        assert_eq!(rule("/home/ana/.ollama/m", None), None);
        // Any /Users/<name>.
        assert_eq!(
            rule("/Users/zed/.ollama/m", Some("/Users/me")),
            Some(Category::Developer)
        );
        // /Users/Shared is a shared folder, not a home.
        assert_eq!(rule("/Users/Shared/.ollama/m", Some("/Users/me")), None);
        assert_eq!(rule("/Users/Shared/Library/Caches/x", None), None);
        // Absolute rules do not need a home.
        assert_eq!(rule("/Applications/Foo.app", None), Some(Category::Apps));
    }

    #[test]
    fn classify_path_project_marker() {
        let home = Some("/Users/me");
        let p = classify_path_with_home("/Users/me/code/app", true, true, home).expect("project");
        assert_eq!(
            (p.category, p.owner, p.group, p.project_part),
            (Category::Projects, Some("Your projects"), None, None)
        );
        assert_eq!(
            classify_path_with_home("/Users/me/code/app", true, false, home),
            None
        );
        // Files, homes and the roots are never projects.
        assert_eq!(
            classify_path_with_home("/Users/me/code/app", false, true, home),
            None
        );
        assert_eq!(classify_path_with_home("/Users/me", true, true, home), None);
        assert_eq!(
            classify_path_with_home("/Users/ana", true, true, home),
            None
        );
        assert_eq!(classify_path_with_home("/Users", true, true, home), None);
        assert_eq!(classify_path_with_home("/", true, true, home), None);
        // A path rule beats the marker.
        let c = classify_path_with_home("/Users/me/.cargo/registry/src/x", true, true, home)
            .expect("rule");
        assert_eq!(c.category, Category::Developer);
    }

    #[test]
    fn extensions() {
        assert_eq!(classify_ext(b"Clip.MOV"), Category::Videos);
        assert_eq!(classify_ext(b"x.unknown"), Category::Other);
        for (name, category) in [
            ("a.mp4", Category::Videos),
            ("a.braw", Category::Videos),
            ("a.HEIC", Category::Photos),
            ("a.afphoto", Category::Photos),
            ("a.flac", Category::Audio),
            ("a.logicx", Category::Audio),
            ("a.PDF", Category::Documents),
            ("a.epub", Category::Documents),
            ("a.dmg", Category::Archives),
            ("a.xip", Category::Archives),
            ("backup.tar.gz", Category::Archives),
            ("a.tar", Category::Archives),
            ("noext", Category::Other),
            (".zip", Category::Other),
            ("trailing.", Category::Other),
            ("", Category::Other),
            ("a.averyveryverylongextension", Category::Other),
        ] {
            assert_eq!(classify_ext(name.as_bytes()), category, "{name}");
        }
        assert_eq!(
            classify_ext(&[0xff, b'.', b'm', b'o', b'v']),
            Category::Videos
        );
        assert_eq!(classify_ext(&[b'a', b'.', 0xff]), Category::Other);
    }

    #[test]
    fn every_listed_extension_maps_to_its_category() {
        for (category, list) in rules::EXTENSIONS {
            for ext in list {
                assert_eq!(
                    classify_ext(format!("f.{ext}").as_bytes()),
                    category,
                    "{ext}"
                );
            }
        }
    }

    #[test]
    fn category_basics() {
        assert_eq!(Category::ALL.len(), 17);
        for (i, c) in Category::ALL.iter().enumerate() {
            assert_eq!(*c as usize, i + 1);
            assert_eq!(Category::from_u8(i as u8 + 1), Some(*c));
        }
        assert_eq!(Category::from_u8(18), None);
        assert_eq!(Category::from_u8(255), None);
        let labels: Vec<&str> = Category::ALL.iter().map(Category::label).collect();
        assert_eq!(
            labels,
            [
                "Videos",
                "Developer",
                "Photos",
                "System internals",
                "Projects",
                "Apps",
                "Backups",
                "Caches and temp",
                "Archives",
                "macOS",
                "Documents",
                "Audio",
                "Messages",
                "Cloud",
                "Other",
                "Other accounts",
                "Unattributed",
            ]
        );
        assert_eq!(ProjectPart::from_u8(0), None);
        assert_eq!(ProjectPart::from_u8(5), None);
        for part in [
            ProjectPart::Source,
            ProjectPart::Dependencies,
            ProjectPart::BuildOutput,
            ProjectPart::GitHistory,
        ] {
            assert_eq!(ProjectPart::from_u8(part as u8), Some(part));
        }
        assert_eq!(ProjectPart::Source as u8, 1);
        assert_eq!(ProjectPart::GitHistory as u8, 4);
    }

    #[test]
    fn rules_version_is_pinned_to_rule_sources() {
        // The published FNV-1a 64 test vectors.
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(
            fnv1a(include_str!("rules.rs").as_bytes()),
            RULES_SOURCE_HASH,
            "rules.rs changed: bump RULES_VERSION and update RULES_SOURCE_HASH"
        );
    }

    #[test]
    fn category_zero_is_unclassified() {
        assert_eq!(Category::from_u8(0), None);
        assert_eq!(Category::Videos as u8, 1);
        assert_eq!(Category::Unattributed as u8, 17);
        for (i, c) in Category::ALL.iter().enumerate() {
            assert_eq!(Category::from_u8(*c as u8), Some(*c));
            assert_eq!(c.index(), i);
        }
    }

    #[test]
    fn unclassified_nodes_read_as_none_until_apply() {
        let mut t = Tree::new();
        t.file("Users/me/Movies/a.mov", 5)
            .file("Users/me/notes.txt", 1)
            .dir("Users/me/empty");
        let mut index = t.builder.finish();
        assert!(index
            .ids()
            .all(|id| Category::from_u8(index.node(id).category).is_none()));
        // Unclassified bytes are in no category (they used to land in Videos).
        assert!(category_totals(&index).is_empty());
        apply_with_home(&mut index, Some(ME));
        assert!(index
            .ids()
            .all(|id| Category::from_u8(index.node(id).category).is_some()));
    }

    #[test]
    fn group_table_is_exact_and_consistent() {
        assert_eq!(group_name(0), None);
        assert_eq!(group_name(255), None);
        let expected = [
            "Docker",
            "Xcode",
            "Simulators",
            "AI models",
            "Package managers",
            "Toolchains",
            "Editors and tools",
            "Swap and sleep image",
            "Spotlight index",
            "FSEvents history",
            "Apple Intelligence and speech",
            "Logs and diagnostics",
            "App caches",
            "System caches",
            "Temporary files",
            "Trash",
            "iPhone and iPad backups",
            "iOS software updates",
            "iCloud Drive",
            "Photos Library",
            "Other accounts",
            "Final Cut libraries",
            "Messages attachments",
            "Mail",
            "WhatsApp",
            "App data",
            "System databases",
        ];
        // Ids 1..=len are exactly these names in order, and the next id is unknown.
        let names: Vec<&str> = (1..=expected.len() as u8)
            .map(|g| group_name(g).expect("group"))
            .collect();
        assert_eq!(names, expected);
        assert_eq!(group_name(expected.len() as u8 + 1), None);
        let mut unique = names.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), names.len(), "group names are unique");
        // Constants are aligned with the table.
        assert_eq!(group_name(rules::DOCKER), Some("Docker"));
        assert_eq!(group_name(rules::TEMPORARY), Some("Temporary files"));
        assert_eq!(group_name(rules::OTHER_ACCOUNTS), Some("Other accounts"));
        assert_eq!(group_name(rules::FINAL_CUT), Some("Final Cut libraries"));
        assert_eq!(group_name(rules::WHATSAPP), Some("WhatsApp"));
        // Every rule's group is in the table.
        for rule in rules::RULES {
            assert_eq!(
                rule.group == rules::NONE,
                group_name(rule.group).is_none(),
                "{}",
                rule.prefix
            );
        }
    }

    #[test]
    fn folder_rule_wins_over_extension() {
        let mut t = Tree::new();
        t.file(
            "Users/me/Library/Containers/com.docker.docker/Data/vms/0/disk.mov",
            100,
        )
        .file("Users/me/Movies/holiday.mov", 50)
        .file("Users/me/Library/Caches/com.app/thumb.jpg", 5);
        let index = t.classified();
        assert_eq!(
            class(
                &index,
                "/Users/me/Library/Containers/com.docker.docker/Data/vms/0/disk.mov"
            ),
            (Category::Developer, Some("Docker"), None)
        );
        assert_eq!(
            class(&index, "/Users/me/Movies/holiday.mov"),
            (Category::Videos, None, None)
        );
        assert_eq!(
            class(&index, "/Users/me/Library/Caches/com.app/thumb.jpg"),
            (Category::CachesTemp, Some("App caches"), None)
        );
        // Plain folders are Other; the folder rule node itself is classified.
        assert_eq!(cat(&index, "/Users/me/Movies"), Category::Other);
        assert_eq!(
            cat(&index, "/Users/me/Library/Caches"),
            Category::CachesTemp
        );
    }

    #[test]
    fn deeper_rule_beats_inherited_folder_rule() {
        let mut t = Tree::new();
        t.file("Users/me/Library/Caches/Homebrew/downloads/a.zip", 1)
            .file("Users/me/Library/Caches/other/b.zip", 1);
        let index = t.classified();
        assert_eq!(
            class(&index, "/Users/me/Library/Caches/Homebrew/downloads/a.zip"),
            (Category::Developer, Some("Package managers"), None)
        );
        assert_eq!(
            class(&index, "/Users/me/Library/Caches/other/b.zip"),
            (Category::CachesTemp, Some("App caches"), None)
        );
    }

    #[test]
    fn other_accounts_override_everything() {
        let mut t = Tree::new();
        t.file("Users/ana/Documents/x.pdf", 10)
            .file("Users/ana/Library/Caches/Homebrew/y", 20)
            .file("Users/ana/code/app/Cargo.toml", 1)
            .file("Users/ana/Pictures/Lib.photoslibrary/a.heic", 5)
            .file("Users/me/Documents/x.pdf", 7)
            .file("Users/Shared/clip.mov", 3)
            .file("Users/Shared/Library/Caches/z", 4)
            .file("Users/Guest/a.txt", 2);
        let index = t.classified();
        let other = (Category::OtherAccounts, Some("Other accounts"), None);
        for p in [
            "/Users/ana",
            "/Users/ana/Documents/x.pdf",
            "/Users/ana/Library/Caches/Homebrew/y",
            "/Users/ana/code/app",
            "/Users/ana/code/app/Cargo.toml",
            "/Users/ana/Pictures/Lib.photoslibrary/a.heic",
            "/Users/Guest/a.txt",
        ] {
            assert_eq!(class(&index, p), other, "{p}");
        }
        assert_eq!(
            cat(&index, "/Users/me/Documents/x.pdf"),
            Category::Documents
        );
        // Shared is neither another account nor a home.
        assert_eq!(cat(&index, "/Users/Shared/clip.mov"), Category::Videos);
        assert_eq!(
            cat(&index, "/Users/Shared/Library/Caches/z"),
            Category::Other
        );
        assert_eq!(cat(&index, "/Users"), Category::Other);

        let totals = group_totals(&index);
        assert!(totals.contains(&(
            Category::OtherAccounts,
            "Other accounts",
            10 + 20 + 1 + 5 + 2
        )));
    }

    #[test]
    fn no_account_is_other_without_a_home() {
        let mut t = Tree::new();
        t.file("Users/ana/a.pdf", 10);
        let mut index = t.builder.finish();
        apply_with_home(&mut index, None);
        assert_eq!(cat(&index, "/Users/ana/a.pdf"), Category::Documents);
        // A home outside /Users (root, CI): every /Users/<name> is another account.
        apply_with_home(&mut index, Some("/root"));
        assert_eq!(cat(&index, "/Users/ana/a.pdf"), Category::OtherAccounts);
    }

    #[test]
    fn project_parts() {
        // The system temp dir is itself classified (/private/var/folders is
        // Caches and temp on macOS), so build the fixture under target/ instead.
        let mut f =
            Fixture::new_in(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/test-fixtures"));
        f.file("proj/Cargo.toml", 100)
            .file("proj/README.md", 100)
            .file("proj/src/main.rs", 100)
            .file("proj/src/deep/mod.rs", 100)
            .file("proj/target/debug/app", 5000)
            .file("proj/node_modules/dep/index.js", 300)
            .file("proj/.git/objects/pack/p", 4000)
            .file("proj/.git/HEAD", 10)
            .file("elsewhere/notes.txt", 100);
        let mut index = scan(
            &ScanOptions::new(f.root()),
            &NoProgress,
            &CancelToken::new(),
        )
        .expect("scan")
        .index;
        apply(&mut index);
        let at = |rel: &str| {
            let id = index.find(&index.root_path().join(rel)).expect(rel);
            let n = index.node(id);
            (
                Category::from_u8(n.category).expect("category"),
                ProjectPart::from_u8(n.part),
            )
        };
        use ProjectPart::*;
        assert_eq!(at("proj"), (Category::Projects, None));
        assert_eq!(at("proj/Cargo.toml"), (Category::Projects, Some(Source)));
        assert_eq!(at("proj/README.md"), (Category::Projects, Some(Source)));
        assert_eq!(at("proj/src"), (Category::Projects, Some(Source)));
        assert_eq!(
            at("proj/src/deep/mod.rs"),
            (Category::Projects, Some(Source))
        );
        assert_eq!(at("proj/target"), (Category::Projects, Some(BuildOutput)));
        assert_eq!(
            at("proj/target/debug/app"),
            (Category::Projects, Some(BuildOutput))
        );
        assert_eq!(
            at("proj/node_modules/dep/index.js"),
            (Category::Projects, Some(Dependencies))
        );
        assert_eq!(at("proj/.git"), (Category::Projects, Some(GitHistory)));
        assert_eq!(
            at("proj/.git/objects/pack/p"),
            (Category::Projects, Some(GitHistory))
        );
        assert_eq!(at("elsewhere/notes.txt"), (Category::Documents, None));
        assert_eq!(at("elsewhere"), (Category::Other, None));
    }

    #[test]
    fn project_rules_in_memory() {
        let mut t = Tree::new();
        t.file("Users/me/code/app/Cargo.toml", 1)
            .file("Users/me/code/app/src/lib.rs", 1)
            // A workspace member and a package are parts of the outer project.
            .file("Users/me/code/app/crates/inner/Cargo.toml", 1)
            .file("Users/me/code/app/node_modules/left-pad/package.json", 1)
            .file("Users/me/code/app/build", 1) // a file called build
            .dir("Users/me/code/app/dist")
            .dir("Users/me/code/app/.venv")
            .dir("Users/me/code/app/Pods")
            .dir("Users/me/code/app/vendor")
            .dir("Users/me/code/app/.next")
            .dir("Users/me/code/app/DerivedData")
            .dir("Users/me/code/app/__pycache__")
            .dir("Users/me/code/app/.gradle")
            .dir("Users/me/code/app/venv")
            // An .xcodeproj next to sources is a marker.
            .package("Users/me/code/ios/App.xcodeproj")
            .file("Users/me/code/ios/main.swift", 1)
            // Dotfile repo in the home directory: home is not a project.
            .dir("Users/me/.git")
            .file("Users/me/notes.txt", 1);
        let index = t.classified();
        use ProjectPart::*;
        assert_eq!(
            class(&index, "/Users/me/code/app"),
            (Category::Projects, None, None)
        );
        assert_eq!(
            class(&index, "/Users/me/code/app/crates/inner").2,
            Some(Source)
        );
        assert_eq!(
            class(&index, "/Users/me/code/app/crates/inner/Cargo.toml").2,
            Some(Source)
        );
        assert_eq!(
            class(&index, "/Users/me/code/app/node_modules/left-pad").2,
            Some(Dependencies)
        );
        assert_eq!(class(&index, "/Users/me/code/app/build").2, Some(Source));
        for (name, part) in [
            ("dist", BuildOutput),
            (".venv", Dependencies),
            ("Pods", Dependencies),
            ("vendor", Dependencies),
            (".next", BuildOutput),
            ("DerivedData", BuildOutput),
            ("__pycache__", BuildOutput),
            (".gradle", BuildOutput),
            ("venv", Dependencies),
        ] {
            assert_eq!(
                class(&index, &format!("/Users/me/code/app/{name}")).2,
                Some(part),
                "{name}"
            );
        }
        assert_eq!(
            class(&index, "/Users/me/code/ios"),
            (Category::Projects, None, None)
        );
        assert_eq!(
            class(&index, "/Users/me/code/ios/main.swift").2,
            Some(Source)
        );
        for p in [
            "/Users/me",
            "/Users/me/.git",
            "/Users/me/notes.txt",
            "/Users/me/code",
            "/Users",
        ] {
            assert_eq!(class(&index, p).2, None, "{p}");
            assert_ne!(cat(&index, p), Category::Projects, "{p}");
        }
    }

    #[test]
    fn project_markers_are_suppressed_inside_folder_rules() {
        let mut t = Tree::new();
        t.file("Users/me/.cargo/registry/src/serde-1.0/Cargo.toml", 1)
            .file("Users/me/.cargo/registry/src/serde-1.0/src/lib.rs", 1)
            .file(
                "Users/me/Library/Developer/CoreSimulator/Devices/D1/package.json",
                1,
            )
            .file("Users/me/Library/Caches/com.electron/package.json", 1)
            .file("Users/me/.Trash/old-project/.git/HEAD", 1)
            .file("Applications/Tools/proj/Cargo.toml", 1);
        let index = t.classified();
        assert_eq!(
            class(&index, "/Users/me/.cargo/registry/src/serde-1.0/Cargo.toml"),
            (Category::Developer, Some("Package managers"), None)
        );
        assert_eq!(
            cat(&index, "/Users/me/.cargo/registry/src/serde-1.0"),
            Category::Developer
        );
        assert_eq!(
            cat(
                &index,
                "/Users/me/Library/Developer/CoreSimulator/Devices/D1"
            ),
            Category::Developer
        );
        assert_eq!(
            cat(&index, "/Users/me/Library/Caches/com.electron"),
            Category::CachesTemp
        );
        assert_eq!(
            class(&index, "/Users/me/.Trash/old-project/.git/HEAD").1,
            Some("Trash")
        );
        assert_eq!(cat(&index, "/Applications/Tools/proj"), Category::Apps);
    }

    #[test]
    fn projects_start_in_temp_and_cloud_folders() {
        let mut t = Tree::new();
        t.file("private/var/folders/zz/T/tmpAB/proj/Cargo.toml", 1)
            .file("private/var/folders/zz/T/tmpAB/proj/target/x", 1)
            .file("private/var/folders/zz/T/other.txt", 1)
            .file(
                "Users/me/Library/Mobile Documents/com~apple~CloudDocs/proj/package.json",
                1,
            )
            .file(
                "Users/me/Library/Mobile Documents/com~apple~CloudDocs/proj/node_modules/a",
                1,
            )
            .file(
                "Users/me/Library/Mobile Documents/com~apple~CloudDocs/readme.md",
                1,
            );
        let index = t.classified();
        let temp = "/private/var/folders/zz/T/tmpAB/proj";
        assert_eq!(class(&index, temp), (Category::Projects, None, None));
        assert_eq!(
            class(&index, &format!("{temp}/target/x")),
            (Category::Projects, None, Some(ProjectPart::BuildOutput))
        );
        assert_eq!(
            class(&index, "/private/var/folders/zz/T/other.txt").1,
            Some("Temporary files")
        );
        let cloud = "/Users/me/Library/Mobile Documents/com~apple~CloudDocs";
        assert_eq!(cat(&index, &format!("{cloud}/proj")), Category::Projects);
        assert_eq!(
            class(&index, &format!("{cloud}/proj/node_modules/a")).2,
            Some(ProjectPart::Dependencies)
        );
        assert_eq!(
            class(&index, &format!("{cloud}/readme.md")),
            (Category::Cloud, Some("iCloud Drive"), None)
        );
    }

    #[test]
    fn projects_start_only_in_user_space() {
        let mut t = Tree::new();
        t.file("opt/homebrew/.git/HEAD", 1)
            .file("opt/homebrew/Cellar/foo/1.0/bin/foo", 1)
            .file("opt/src/foo/Cargo.toml", 1)
            .file("usr/local/lib/node_modules/x/package.json", 1)
            .file("usr/local/lib/node_modules/x/node_modules/y/index.js", 1)
            .file("Library/Foo/proj/Cargo.toml", 1)
            .file("Users/me/.oh-my-zsh/.git/HEAD", 1)
            .file("Users/me/.oh-my-zsh/plugins/a.zsh", 1)
            .file(
                "Users/me/Library/Application Support/Foo/ext/package.json",
                1,
            )
            .file("Users/me/code/app/Cargo.toml", 1)
            .file("Users/me/code/app/node_modules/z/index.js", 1)
            .file("tmp/x/app/Cargo.toml", 1)
            .file("private/tmp/x/app/go.mod", 1)
            .file("Users/Shared/proj/.git/HEAD", 1)
            .file(
                "Users/me/Library/Mobile Documents/com~apple~CloudDocs/proj/package.json",
                1,
            );
        let index = t.classified();
        for p in [
            "/opt/homebrew",
            "/opt/homebrew/Cellar/foo/1.0/bin/foo",
            "/opt/src/foo",
            "/usr/local/lib/node_modules/x",
            "/usr/local/lib/node_modules/x/node_modules/y/index.js",
            "/Library/Foo/proj",
            "/Users/me/.oh-my-zsh",
            "/Users/me/.oh-my-zsh/plugins/a.zsh",
            "/Users/me/Library/Application Support/Foo/ext",
        ] {
            let (category, _, part) = class(&index, p);
            assert_ne!(category, Category::Projects, "{p}");
            assert_eq!(part, None, "{p}");
        }
        for p in [
            "/Users/me/code/app",
            "/tmp/x/app",
            "/private/tmp/x/app",
            "/Users/Shared/proj",
            "/Users/me/Library/Mobile Documents/com~apple~CloudDocs/proj",
        ] {
            assert_eq!(class(&index, p), (Category::Projects, None, None), "{p}");
        }
        assert_eq!(
            class(&index, "/Users/me/code/app/node_modules/z/index.js").2,
            Some(ProjectPart::Dependencies)
        );
    }

    #[test]
    fn markers_inside_unknown_packages_do_not_start_projects() {
        let mut t = Tree::new();
        t.package("Users/me/code/Plug.component");
        t.add(
            "Users/me/code/Plug.component/Contents",
            ObjType::Dir,
            0,
            flags::IN_PACKAGE,
        );
        t.add(
            "Users/me/code/Plug.component/Contents/package.json",
            ObjType::File,
            1,
            flags::IN_PACKAGE,
        );
        // Control: the same layout without the package flag is a project.
        t.file("Users/me/code/plain/Contents/package.json", 1);
        let index = t.classified();
        assert_ne!(
            cat(&index, "/Users/me/code/Plug.component/Contents"),
            Category::Projects
        );
        assert_eq!(
            class(
                &index,
                "/Users/me/code/Plug.component/Contents/package.json"
            )
            .2,
            None
        );
        assert_eq!(
            cat(&index, "/Users/me/code/plain/Contents"),
            Category::Projects
        );
    }

    #[test]
    fn git_file_at_a_project_root_is_git_history() {
        let mut t = Tree::new();
        t.file("Users/me/code/wt/.git", 1)
            .file("Users/me/code/wt/main.rs", 1);
        let index = t.classified();
        assert_eq!(
            class(&index, "/Users/me/code/wt/.git").2,
            Some(ProjectPart::GitHistory)
        );
        assert_eq!(
            class(&index, "/Users/me/code/wt/main.rs").2,
            Some(ProjectPart::Source)
        );
    }

    #[test]
    fn dot_entries_under_users_are_not_accounts_or_homes() {
        let mut t = Tree::new();
        t.file("Users/.localized", 1)
            .file("Users/.hidden/.ollama/m", 2)
            .file("Users/ana/a", 3);
        let index = t.classified();
        assert_eq!(
            class(&index, "/Users/.localized"),
            (Category::Other, None, None)
        );
        assert_eq!(cat(&index, "/Users/.hidden/.ollama/m"), Category::Other);
        assert_eq!(cat(&index, "/Users/ana/a"), Category::OtherAccounts);
        assert_eq!(
            classify_path_with_home("/Users/.hidden/.ollama/m", false, false, None),
            None
        );
    }

    #[test]
    fn package_rules() {
        let mut t = Tree::new();
        t.package("Users/me/Stuff/Foo.app")
            .file("Users/me/Stuff/Foo.app/Contents/MacOS/foo", 10)
            .file("Users/me/Stuff/Foo.app/Contents/Resources/package.json", 1)
            .package("Users/me/Stuff/Lib.fcpbundle")
            .file("Users/me/Stuff/Lib.fcpbundle/Event/media.mov", 10)
            .package("Users/me/Stuff/Song.logicx")
            .file("Users/me/Stuff/Song.logicx/Alternatives/data", 10)
            .package("Users/me/Stuff/Deck.key")
            .file("Users/me/Stuff/Deck.key/Data/img.png", 10)
            .package("Users/me/Stuff/Plug.component")
            .file("Users/me/Stuff/Plug.component/x.mov", 10)
            .package("Users/me/Pictures/Old.photoslibrary")
            .file("Users/me/Pictures/Old.photoslibrary/originals/a.heic", 10)
            .package("Users/me/Library/Developer/CoreSimulator/Devices/D/Inner.app")
            .file(
                "Users/me/Library/Developer/CoreSimulator/Devices/D/Inner.app/bin",
                10,
            )
            .package("Users/me/Library/Caches/Cached.photoslibrary")
            .file("Users/me/Library/Caches/Cached.photoslibrary/a.jpg", 10)
            .file("Users/me/Stuff/NotPackage.app/x", 10);
        let index = t.classified();
        for p in [
            "Foo.app",
            "Foo.app/Contents/MacOS/foo",
            "Foo.app/Contents/Resources/package.json",
        ] {
            assert_eq!(
                class(&index, &format!("/Users/me/Stuff/{p}")),
                (Category::Apps, None, None),
                "{p}"
            );
        }
        assert_eq!(
            class(&index, "/Users/me/Stuff/Lib.fcpbundle/Event/media.mov"),
            (Category::Videos, Some("Final Cut libraries"), None)
        );
        assert_eq!(
            cat(&index, "/Users/me/Stuff/Song.logicx/Alternatives/data"),
            Category::Audio
        );
        assert_eq!(
            cat(&index, "/Users/me/Stuff/Deck.key/Data/img.png"),
            Category::Documents
        );
        // Unknown package types fall through to their contents' extensions.
        assert_eq!(
            cat(&index, "/Users/me/Stuff/Plug.component/x.mov"),
            Category::Videos
        );
        assert_eq!(
            class(
                &index,
                "/Users/me/Pictures/Old.photoslibrary/originals/a.heic"
            ),
            (Category::Photos, Some("Photos Library"), None)
        );
        assert_eq!(
            cat(
                &index,
                "/Users/me/Library/Developer/CoreSimulator/Devices/D/Inner.app/bin"
            ),
            Category::Developer
        );
        // The Photos rule is longer than the Caches rule it sits in.
        assert_eq!(
            class(
                &index,
                "/Users/me/Library/Caches/Cached.photoslibrary/a.jpg"
            )
            .0,
            Category::Photos
        );
        // A directory that is not flagged as a package is not a package.
        assert_eq!(
            cat(&index, "/Users/me/Stuff/NotPackage.app/x"),
            Category::Other
        );
    }

    #[test]
    fn app_names() {
        let home = Some("/Users/me");
        for (path, name) in [
            ("/Applications/Safari.app", Some("Safari")),
            (
                "/Applications/Safari.app/Contents/MacOS/Safari",
                Some("Safari"),
            ),
            ("/Applications/Utilities/Terminal.app/x", Some("Terminal")),
            (
                "/Applications/Final Cut Pro.app/Contents",
                Some("Final Cut Pro"),
            ),
            ("/Users/me/Applications/Foo.app/Contents", Some("Foo")),
            ("/Users/ana/Applications/Bar.app", Some("Bar")),
            ("/Applications", None),
            ("/Applications/Utilities", None),
            ("/Applications/.app", None),
            ("/Users/me/Documents/Foo.app", None),
            ("/Library/Foo.app", None),
            ("/System/Applications/Mail.app", None),
        ] {
            assert_eq!(app_name_with_home(path, home), name, "{path}");
        }
        assert_eq!(
            app_name_with_home("/home/ana/Applications/Foo.app", Some("/home/ana")),
            Some("Foo")
        );
        assert_eq!(
            app_name("/Applications/Safari.app/Contents"),
            Some("Safari")
        );
    }

    #[test]
    fn totals_sum_to_root() {
        let mut t = Tree::new();
        t.file("Users/me/Movies/a.mov", 100)
            .file("Users/me/Documents/b.pdf", 40)
            .file("Users/me/code/app/Cargo.toml", 10)
            .file("Users/me/code/app/target/bin", 700)
            .file("Users/ana/c.txt", 30)
            .file("Users/me/Library/Caches/x", 5);
        t.add("Users/me/Movies/a-link.mov", ObjType::Symlink, 4096, 0);
        t.add(
            "Users/me/Movies/a-dup.mov",
            ObjType::File,
            100,
            flags::HARDLINK_DUP,
        );
        let index = t.classified();
        let totals = category_totals(&index);
        let sum: u64 = totals.iter().map(|&(_, b)| b).sum();
        assert_eq!(sum, index.node(index.root()).allocated);
        assert_eq!(sum, 100 + 40 + 10 + 700 + 30 + 5 + 4096);
        assert_eq!(totals[0], (Category::Videos, 100 + 4096));
        assert_eq!(totals[1], (Category::Projects, 710));
        assert!(
            totals.windows(2).all(|w| w[0].1 >= w[1].1),
            "sorted descending"
        );
        assert!(totals.iter().all(|&(_, b)| b > 0));
        // The duplicate is classified but not counted.
        assert!(!totals.contains(&(Category::Videos, 100 + 4096 + 100)));
    }

    #[test]
    fn group_totals_sum_by_category_and_group() {
        let mut t = Tree::new();
        t.file("Users/me/.ollama/a", 300)
            .file("Users/me/.ollama/b", 200)
            .file("Users/me/.npm/c", 50)
            .file("Users/me/.Trash/d", 70)
            .file("Users/me/Library/Caches/e", 20)
            .file("Users/me/Movies/f.mov", 999)
            .file("Users/me/.Trash/dup", 1000);
        t.add(
            "Users/me/.Trash/dup2",
            ObjType::File,
            1000,
            flags::HARDLINK_DUP,
        );
        let index = t.classified();
        assert_eq!(
            group_totals(&index),
            vec![
                (Category::CachesTemp, "Trash", 1070),
                (Category::Developer, "AI models", 500),
                (Category::Developer, "Package managers", 50),
                (Category::CachesTemp, "App caches", 20),
            ]
        );
    }

    #[test]
    fn empty_and_unclassified_indexes_do_not_panic() {
        let index = IndexBuilder::new(Path::new("/")).finish();
        assert!(category_totals(&index).is_empty());
        assert!(group_totals(&index).is_empty());
        let mut index = index;
        apply(&mut index);
        assert_eq!(cat(&index, "/"), Category::Other);
    }

    #[test]
    fn non_utf8_names_are_classified_by_bytes() {
        let mut b = IndexBuilder::new(Path::new("/System/Volumes/Data"));
        let root = b.root();
        let users = b.add(root, &entry(b"Users", ObjType::Dir, 0), 0);
        let me = b.add(users, &entry(b"me", ObjType::Dir, 0), 0);
        let bad = b.add(
            me,
            &entry(&[0xff, 0xfe, b'.', b'm', b'o', b'v'], ObjType::File, 9),
            0,
        );
        let caches = b.add(me, &entry(b"Library", ObjType::Dir, 0), 0);
        let c = b.add(caches, &entry(b"Caches", ObjType::Dir, 0), 0);
        let inner = b.add(c, &entry(&[b'x', 0xc3], ObjType::File, 3), 0);
        let mut index = b.finish();
        apply_with_home(&mut index, Some(ME));
        assert_eq!(
            Category::from_u8(index.node(bad).category),
            Some(Category::Videos)
        );
        assert_eq!(
            Category::from_u8(index.node(inner).category),
            Some(Category::CachesTemp)
        );
    }

    #[test]
    fn apply_is_idempotent() {
        let mut t = Tree::new();
        t.file("Users/me/code/app/Cargo.toml", 1)
            .file("Users/me/code/app/target/x", 1)
            .file("Users/ana/a", 1)
            .file("Users/me/.ollama/m", 1);
        let mut index = t.builder.finish();
        apply_with_home(&mut index, Some(ME));
        let first: Vec<(u8, u8, u8)> = index
            .ids()
            .map(|i| {
                let n = index.node(i);
                (n.category, n.group, n.part)
            })
            .collect();
        apply_with_home(&mut index, Some(ME));
        let second: Vec<(u8, u8, u8)> = index
            .ids()
            .map(|i| {
                let n = index.node(i);
                (n.category, n.group, n.part)
            })
            .collect();
        assert_eq!(first, second);
    }

    // ---- Rules version 2: app data, developer tools, system folders. ----

    type RuleOf<'a> = Option<(Category, Option<&'static str>, Option<&'a str>)>;

    /// (category, group, owner) of the path rule for `path`, as `/Users/me`.
    fn rule_of(path: &str, is_dir: bool) -> RuleOf<'_> {
        classify_path_with_home(path, is_dir, false, Some(ME))
            .map(|c| (c.category, c.group, c.owner))
    }

    /// (category, group) of the path rule for the file `path`.
    fn group_of(path: &str) -> Option<(Category, Option<&'static str>)> {
        rule_of(path, false).map(|(c, g, _)| (c, g))
    }

    #[test]
    fn app_data_folders_are_apps_owned_by_the_app() {
        let app = |owner| Some((Category::Apps, Some("App data"), Some(owner)));
        for (path, want) in [
            (
                "/Users/me/Library/Application Support/Claude/vm/rootfs.img",
                app("Claude"),
            ),
            (
                "/Users/me/Library/Application Support/Claude",
                app("Claude"),
            ),
            (
                "/Users/me/Library/Application Support/zoom.us/data",
                app("zoom.us"),
            ),
            (
                "/Users/me/Library/Application Support/net.imput.helium/x",
                app("helium"),
            ),
            (
                "/Users/me/Library/Containers/com.apple.Safari/Data/x",
                app("Safari"),
            ),
            (
                "/Users/me/Library/Containers/com.apple.Safari.WebApp/Data",
                app("Safari"),
            ),
            (
                "/Users/me/Library/Group Containers/6N38VWS5BX.ru.keepcoder.Telegram/x",
                app("Telegram"),
            ),
            (
                "/Users/me/Library/Group Containers/group.com.apple.SiriTTS/x",
                app("SiriTTS"),
            ),
            (
                "/Users/me/Library/Saved Application State/com.google.Chrome.savedState/w",
                app("Chrome"),
            ),
            ("/Users/me/Library/WebKit/com.apple.Safari/x", app("Safari")),
            (
                "/Users/me/Library/HTTPStorages/com.spotify.client",
                app("client"),
            ),
            (
                "/Users/me/Library/Preferences/com.apple.Safari.plist",
                app("Safari"),
            ),
            ("/Library/Application Support/Google/x", app("Google")),
            // Anything else in ~/Library: the first folder below its area.
            ("/Users/me/Library/Foo/Bar/baz", app("Bar")),
            // Other accounts' homes are matched like any home.
            ("/Users/ana/Library/Application Support/Zed/x", app("Zed")),
        ] {
            assert_eq!(rule_of(path, false), want, "{path}");
        }
        // The area folders themselves have no owner.
        let area = Some((Category::Apps, Some("App data"), None));
        assert_eq!(rule_of("/Users/me/Library/Application Support", true), area);
        assert_eq!(rule_of("/Users/me/Library/Foo", true), area);
        assert_eq!(rule_of("/Users/me/Library", true), area);
        let owner = |p| app_data_owner_with_home(p, Some(ME));
        assert_eq!(
            owner("/Users/me/Library/Containers/com.apple.geod/x"),
            Some("geod")
        );
        assert_eq!(owner("/Users/me/Library/Caches/com.apple.geod"), None);
        assert_eq!(owner("/Users/me/Documents/x"), None);
        assert_eq!(owner("/Users/me/Library/Containers"), None);
    }

    #[test]
    fn readable_app_names_from_folder_names_and_bundle_ids() {
        for (raw, want) in [
            ("Claude", "Claude"),
            ("Google", "Google"),
            ("zoom.us", "zoom.us"),
            ("com.apple.Safari", "Safari"),
            ("com.apple.Safari.WebApp", "Safari"),
            ("6N38VWS5BX.ru.keepcoder.Telegram", "Telegram"),
            ("JQ525L2MZD.com.adobe.GrowthSDK", "GrowthSDK"),
            ("group.net.whatsapp.WhatsApp.shared", "WhatsApp"),
            ("group.com.apple.notes", "notes"),
            ("UBF8T346G9.Office", "Office"),
            ("com.apple.mediaanalysisd", "mediaanalysisd"),
            ("net.imput.helium", "helium"),
            ("com.google.Chrome.savedState", "Chrome"),
            ("com.apple.Safari.plist", "Safari"),
            ("com.apple.Safari.binarycookies", "Safari"),
            ("Some App 2.0.1", "Some App 2.0.1"),
            ("", ""),
        ] {
            assert_eq!(readable_app_name(raw), want, "{raw}");
        }
    }

    #[test]
    fn specific_rules_beat_app_data() {
        let sys_db = (Category::SystemInternals, Some("System databases"));
        for (path, want) in [
            (
                "/Users/me/Library/Containers/com.docker.docker/Data/Docker.raw",
                (Category::Developer, Some("Docker")),
            ),
            (
                "/Users/me/Library/Containers/net.whatsapp.WhatsApp/Data/x",
                (Category::Messages, Some("WhatsApp")),
            ),
            (
                "/Users/me/Library/Group Containers/group.net.whatsapp.WhatsApp.shared/Message/x",
                (Category::Messages, Some("WhatsApp")),
            ),
            (
                "/Users/me/Library/Application Support/MobileSync/Backup/1/x",
                (Category::Backups, Some("iPhone and iPad backups")),
            ),
            (
                "/Users/me/Library/Caches/com.app/x",
                (Category::CachesTemp, Some("App caches")),
            ),
            (
                "/Users/me/Library/Logs/x.log",
                (Category::SystemInternals, Some("Logs and diagnostics")),
            ),
            (
                "/Users/me/Library/Mail/V10/x",
                (Category::Messages, Some("Mail")),
            ),
            (
                "/Users/me/Library/Messages/chat.db",
                (Category::Messages, None),
            ),
            (
                "/Users/me/Library/Mobile Documents/com~apple~CloudDocs/a",
                (Category::Cloud, Some("iCloud Drive")),
            ),
            (
                "/Users/me/Library/Developer/Xcode/DerivedData/a",
                (Category::Developer, Some("Xcode")),
            ),
            (
                "/Users/me/Library/Developer/Toolchains/swift.xctoolchain",
                (Category::Developer, Some("Xcode")),
            ),
            (
                "/Users/me/Library/Application Support/Logic/Samples/a",
                (Category::Audio, None),
            ),
            (
                "/Library/Application Support/Logic/EXS Factory Samples/a",
                (Category::Audio, None),
            ),
            (
                "/Library/Application Support/GarageBand/a",
                (Category::Audio, None),
            ),
            ("/Library/Audio/Apple Loops/a", (Category::Audio, None)),
            ("/Users/me/Library/Audio/Sounds/a", (Category::Audio, None)),
            ("/Users/me/Library/Metadata/CoreSpotlight/index", sys_db),
            ("/Users/me/Library/Biome/streams/x", sys_db),
            ("/Users/me/Library/DuetExpertCenter/streams/x", sys_db),
        ] {
            assert_eq!(group_of(path), Some(want), "{path}");
        }
    }

    #[test]
    fn developer_tool_folders() {
        let dev = |g| Some((Category::Developer, Some(g)));
        for (path, want) in [
            ("/opt/homebrew/Caskroom/miniconda/base/x", dev("Toolchains")),
            ("/opt/homebrew/Cellar/openjdk/1/x", dev("Toolchains")),
            ("/usr/local/Homebrew/Library/x", dev("Toolchains")),
            ("/usr/local/Cellar/x", dev("Toolchains")),
            ("/usr/local/Caskroom/x", dev("Toolchains")),
            (
                "/Library/Developer/CommandLineTools/usr/lib/x",
                dev("Toolchains"),
            ),
            (
                "/Library/Frameworks/Python.framework/Versions/3.13/x",
                dev("Toolchains"),
            ),
            (
                "/Library/Java/JavaVirtualMachines/temurin-21.jdk/x",
                dev("Toolchains"),
            ),
            ("/Users/me/Library/pnpm/store/v3/x", dev("Package managers")),
            ("/Users/me/.cache/uv/archive-v0/x", dev("Package managers")),
            ("/Users/me/.cache/pip/http/x", dev("Package managers")),
            ("/Users/me/.cache/huggingface/hub/x", dev("AI models")),
            ("/Users/me/.npm/x", dev("Package managers")),
            ("/Users/me/.rustup/x", dev("Toolchains")),
            // Hidden folders directly in a home.
            (
                "/Users/me/.claude/projects/x.jsonl",
                dev("Editors and tools"),
            ),
            ("/Users/me/.gemini/antigravity/x", dev("Editors and tools")),
            ("/Users/me/.local/share/claude/x", dev("Editors and tools")),
            ("/Users/me/.cargo/bin/cargo", dev("Editors and tools")),
            // Existing rules keep winning over the hidden folder fallback.
            (
                "/Users/me/.Trash/a",
                Some((Category::CachesTemp, Some("Trash"))),
            ),
            // Anything else in ~/.cache is an app cache.
            (
                "/Users/me/.cache/codex-runtimes/x",
                Some((Category::CachesTemp, Some("App caches"))),
            ),
            // Hidden files in a home, hidden folders deeper down and outside
            // homes are not claimed.
            ("/Users/me/.zshrc", None),
            ("/Users/me/code/.venv/x", None),
            ("/Users/Shared/.x/y", None),
            ("/.x/y", None),
        ] {
            assert_eq!(group_of(path), want, "{path}");
        }
        let dir = |p| rule_of(p, true).map(|(c, g, _)| (c, g));
        assert_eq!(dir("/Users/me/.claude"), dev("Editors and tools"));
        assert_eq!(
            dir("/Users/me/.Trash"),
            Some((Category::CachesTemp, Some("Trash")))
        );
    }

    #[test]
    fn system_folders_and_temp() {
        let sys = |g| Some((Category::SystemInternals, Some(g)));
        let temp = Some((Category::CachesTemp, Some("Temporary files")));
        for (path, want) in [
            (
                "/private/var/db/diagnostics/Persist/x.tracev3",
                sys("Logs and diagnostics"),
            ),
            (
                "/private/var/db/uuidtext/dsc/x",
                sys("Logs and diagnostics"),
            ),
            ("/private/var/db/foo/x", sys("System databases")),
            ("/private/var/protected/x", sys("System databases")),
            ("/private/var/vm/sleepimage", sys("Swap and sleep image")),
            ("/private/var/log/system.log", sys("Logs and diagnostics")),
            ("/private/var/folders/zz/x", temp),
            ("/private/tmp/claude-501/x", temp),
            ("/Library/Logs/CrashReporter/x", sys("Logs and diagnostics")),
        ] {
            assert_eq!(group_of(path), want, "{path}");
        }
    }

    #[test]
    fn broad_new_rules_yield_to_known_extensions() {
        const TG: &str = "Users/me/Library/Group Containers/6N38VWS5BX.ru.keepcoder.Telegram";
        const FOO: &str = "Users/me/Library/Application Support/Foo";
        let mut t = Tree::new();
        t.file(
            "Users/me/Library/Application Support/Claude/vm/rootfs.img",
            10,
        )
        .file(&format!("{TG}/media/a.jpg"), 5)
        .file(&format!("{TG}/media/b.mp4"), 5)
        .file("Users/me/.claude/projects/notes.md", 1)
        .file("Users/me/.claude/projects/x.jsonl", 1)
        .file("Users/me/.cache/foo/thumb.png", 1)
        .file("Users/me/.cache/foo/blob", 1)
        .file("private/tmp/clip.mov", 1)
        .file("private/tmp/x.bin", 1)
        // Strong rules keep everything below them.
        .file("opt/homebrew/share/doc/readme.md", 1)
        .file("Users/me/Library/Caches/com.app/thumb.jpg", 1)
        .file("Library/Application Support/Logic/a.png", 1)
        .package(&format!("{FOO}/Helper.app"))
        .file(&format!("{FOO}/Helper.app/Contents/icon.png"), 1)
        .package(&format!("{FOO}/Deck.key"))
        .file(&format!("{FOO}/Deck.key/Data/a.png"), 1);
        let index = t.classified();
        let at = |p: &str| class(&index, &format!("/{p}"));
        let app_data = (Category::Apps, Some("App data"), None);
        assert_eq!(
            at("Users/me/Library/Application Support/Claude/vm/rootfs.img"),
            app_data
        );
        assert_eq!(at(&format!("{TG}/media/a.jpg")).0, Category::Photos);
        assert_eq!(at(&format!("{TG}/media/b.mp4")).0, Category::Videos);
        assert_eq!(
            at("Users/me/.claude/projects/notes.md").0,
            Category::Documents
        );
        assert_eq!(
            at("Users/me/.claude/projects/x.jsonl"),
            (Category::Developer, Some("Editors and tools"), None)
        );
        assert_eq!(at("Users/me/.cache/foo/thumb.png").0, Category::Photos);
        assert_eq!(
            at("Users/me/.cache/foo/blob"),
            (Category::CachesTemp, Some("App caches"), None)
        );
        assert_eq!(at("private/tmp/clip.mov").0, Category::Videos);
        assert_eq!(
            at("private/tmp/x.bin"),
            (Category::CachesTemp, Some("Temporary files"), None)
        );
        assert_eq!(
            at("opt/homebrew/share/doc/readme.md"),
            (Category::Developer, Some("Toolchains"), None)
        );
        assert_eq!(
            at("Users/me/Library/Caches/com.app/thumb.jpg").0,
            Category::CachesTemp
        );
        assert_eq!(
            at("Library/Application Support/Logic/a.png").0,
            Category::Audio
        );
        // A bundle in app data stays app data, all of it; another package
        // type is what it is.
        assert_eq!(at(&format!("{FOO}/Helper.app/Contents/icon.png")), app_data);
        assert_eq!(
            at(&format!("{FOO}/Deck.key/Data/a.png")).0,
            Category::Documents
        );
    }

    #[test]
    fn model_files_are_ai_models_unless_a_stronger_rule_claims_them() {
        let mut t = Tree::new();
        t.file("Users/me/.cache/lattice/models/m.onnx", 10)
            .file("Users/me/.cache/lattice/models/m.onnx_data", 10)
            .file("Users/me/.cache/lattice/models/tokenizer.json", 1)
            .file("Users/me/Downloads/llama.GGUF", 10)
            .file("Users/me/.claude/x.safetensors", 1)
            .file("Users/me/Library/Application Support/Foo/m.mlmodel", 1)
            .file("Users/me/Library/Caches/com.app/m.onnx", 1)
            .file("opt/homebrew/share/m.onnx", 1)
            .file("Users/me/code/app/Cargo.toml", 1)
            .file("Users/me/code/app/models/m.onnx", 1)
            .package("Users/me/Downloads/Net.mlpackage")
            .file("Users/me/Downloads/Net.mlpackage/Data/weights.bin", 5);
        let index = t.classified();
        let ai = (Category::Developer, Some("AI models"), None);
        for p in [
            "/Users/me/.cache/lattice/models/m.onnx",
            "/Users/me/.cache/lattice/models/m.onnx_data",
            "/Users/me/Downloads/llama.GGUF",
            "/Users/me/.claude/x.safetensors",
            "/Users/me/Library/Application Support/Foo/m.mlmodel",
            "/Users/me/Downloads/Net.mlpackage/Data/weights.bin",
        ] {
            assert_eq!(class(&index, p), ai, "{p}");
        }
        assert_eq!(
            cat(&index, "/Users/me/.cache/lattice/models/tokenizer.json"),
            Category::CachesTemp
        );
        assert_eq!(
            cat(&index, "/Users/me/Library/Caches/com.app/m.onnx"),
            Category::CachesTemp
        );
        assert_eq!(
            class(&index, "/opt/homebrew/share/m.onnx"),
            (Category::Developer, Some("Toolchains"), None)
        );
        assert_eq!(
            cat(&index, "/Users/me/code/app/models/m.onnx"),
            Category::Projects
        );
    }

    #[test]
    fn projects_still_start_in_private_tmp() {
        let mut t = Tree::new();
        t.file("private/tmp/work/app/Cargo.toml", 1)
            .file("private/tmp/work/app/target/x", 1);
        let index = t.classified();
        assert_eq!(cat(&index, "/private/tmp/work/app"), Category::Projects);
        assert_eq!(
            class(&index, "/private/tmp/work/app/target/x").2,
            Some(ProjectPart::BuildOutput)
        );
        assert_eq!(cat(&index, "/private/tmp/work"), Category::CachesTemp);
    }

    #[test]
    fn live_rules_follow_weak_rules_like_apply() {
        let me = Some(ME);
        let claude = folder_rule_with_home("/Users/me/Library/Application Support/Claude/vm", me);
        assert_eq!(live_file_category(claude, b"rootfs.img"), Category::Apps);
        assert_eq!(live_file_category(claude, b"a.jpg"), Category::Photos);
        assert_eq!(live_file_category(claude, b"m.onnx"), Category::Developer);
        let caches = folder_rule_with_home("/Users/me/Library/Caches/x", me);
        assert_eq!(live_file_category(caches, b"a.jpg"), Category::CachesTemp);
        assert_eq!(live_file_category(caches, b"m.onnx"), Category::CachesTemp);
        assert_eq!(live_file_category(None, b"m.gguf"), Category::Developer);
        assert_eq!(live_file_category(None, b"notes"), Category::Other);
    }

    #[test]
    fn keep_review_marks_the_new_rules_in_safe_groups() {
        let me = Some(ME);
        for p in [
            "/Users/me/.cache/foo/x",
            "/Users/me/.cache/uv/x",
            "/Users/me/.cache/pip/x",
            "/Users/me/Library/pnpm/store/x",
            "/Library/Logs/x",
        ] {
            assert!(keeps_review(p.as_bytes(), me), "{p}");
        }
        for p in [
            "/Users/me/Library/Caches/x",
            "/Users/me/Library/Caches/pip/x",
            "/Users/me/.npm/x",
            "/Users/me/Library/Logs/x",
            "/private/var/log/x",
            "/Users/me/.cache/huggingface/x",
            "/Users/me/Documents/x",
        ] {
            assert!(!keeps_review(p.as_bytes(), me), "{p}");
        }
    }
}
