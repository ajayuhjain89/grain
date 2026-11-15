//! One function per matcher (spec §3.1). Each answers for one node and, for
//! the age matchers, says why: the usage evidence that fired.

use super::Context;
use crate::classify::{app_data_owner_with_home, Category, ProjectPart};
use crate::explain::Evidence;
use crate::index::{Index, Node, NodeId};
use crate::rules::Toolchain;
use crate::usage::UsageLookup;
use globset::GlobMatcher;
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

const DAY: i64 = 86_400;

/// A matcher's answer.
pub(crate) enum Hit {
    Miss,
    Match,
    /// A match, and the signal that decided it.
    Because(Evidence),
}

/// The node being checked.
pub(crate) struct NodeRef<'a> {
    pub id: NodeId,
    pub node: &'a Node,
    pub name: &'a [u8],
    /// Its display path.
    pub path: &'a [u8],
}

/// Answers that are the same for many nodes, kept for one evaluation.
#[derive(Default)]
pub(crate) struct Memo {
    /// Project root → last git activity.
    projects: HashMap<NodeId, Option<i64>>,
}

fn hit(b: bool) -> Hit {
    if b {
        Hit::Match
    } else {
        Hit::Miss
    }
}

pub(crate) fn path_glob(glob: &GlobMatcher, n: &NodeRef) -> Hit {
    hit(glob.is_match(Path::new(OsStr::from_bytes(n.path))))
}

/// A folder whose name is one of `names`, ignoring ASCII case.
pub(crate) fn dir_name(names: &[String], n: &NodeRef) -> Hit {
    hit(n.node.is_dir()
        && names
            .iter()
            .any(|x| x.as_bytes().eq_ignore_ascii_case(n.name)))
}

/// The extension of `name`: what follows its last `.`, unless the name
/// starts with that dot (`.zshrc` has none).
pub(crate) fn extension(name: &[u8]) -> Option<&[u8]> {
    let dot = name.iter().rposition(|&b| b == b'.')?;
    (dot > 0 && dot + 1 < name.len()).then(|| &name[dot + 1..])
}

/// Any node (a file, or a bundle such as `*.utm`) whose name ends in `.`
/// and one of `exts`, ignoring ASCII case, with something before the dot.
/// An extension may have dots of its own (`tar.gz`).
pub(crate) fn file_ext(exts: &[String], n: &NodeRef) -> Hit {
    hit(exts.iter().any(|x| {
        let x = x.as_bytes();
        let name = n.name;
        name.len() > x.len() + 1
            && name[name.len() - x.len() - 1] == b'.'
            && name[name.len() - x.len()..].eq_ignore_ascii_case(x)
    }))
}

/// Inside a project, below its root (classify gave it a project part).
pub(crate) fn inside_project(n: &NodeRef) -> Hit {
    hit(n.node.part != 0)
}

/// The topmost node of project part `part`: classify gave it that part and
/// its parent another (the parent is the project root, so `src/build` is
/// source, not build output).
pub(crate) fn project_part(index: &Index, part: ProjectPart, n: &NodeRef) -> Hit {
    let parent = n.node.parent;
    hit(n.node.part == part as u8
        && parent != u32::MAX
        && index.node(NodeId(parent)).part != part as u8)
}

/// The root of the project `id` is in: the nearest ancestor classify made a
/// project root (category Projects, no part).
fn project_root(index: &Index, id: NodeId) -> Option<NodeId> {
    if index.node(id).part == 0 {
        return None;
    }
    let mut cur = index.node(id).parent;
    while cur != u32::MAX {
        let node = index.node(NodeId(cur));
        if node.part == 0 {
            return (index.builtin_category(NodeId(cur)) == Category::Projects as u8)
                .then_some(NodeId(cur));
        }
        cur = node.parent;
    }
    None
}

/// The enclosing project's git untouched for `days`. No git date (no `.git`,
/// unreadable): no match, so an unknown project is never "idle".
pub(crate) fn project_untouched_days(cx: &Context, memo: &mut Memo, n: &NodeRef, days: u32) -> Hit {
    let Some(root) = project_root(cx.index, n.id) else {
        return Hit::Miss;
    };
    let last = *memo
        .projects
        .entry(root)
        .or_insert_with(|| cx.usage.project_last_active(&cx.index.display_path(root)));
    let Some(last) = last else {
        return Hit::Miss;
    };
    let idle = (cx.now - last) / DAY;
    if idle < i64::from(days) {
        return Hit::Miss;
    }
    Hit::Because(Evidence {
        claim: format!("Project untouched for {idle} days"),
        source: "git".into(),
        reliable: true,
        observed_at: Some(last),
    })
}

/// The newest mtime of any live file at or below `id`, else `id`'s own (as
/// `index::derived::Derived::newest`). Folder mtimes don't count: adding or
/// removing anything changes them.
fn newest_mtime(index: &Index, id: NodeId) -> i64 {
    let node = index.node(id);
    if !node.is_dir() {
        return node.mtime;
    }
    let mut newest: Option<i64> = None;
    let mut stack = vec![id];
    while let Some(cur) = stack.pop() {
        for c in index.children(cur) {
            let child = index.node(c);
            if child.is_file() {
                newest = Some(newest.map_or(child.mtime, |t| t.max(child.mtime)));
            } else if child.is_dir() {
                stack.push(c);
            }
        }
    }
    newest.unwrap_or(node.mtime)
}

/// Not modified for `days` (the newest file in a folder). A modification
/// time is weak evidence: it is reported as unreliable.
pub(crate) fn older_than_days(cx: &Context, n: &NodeRef, days: u32) -> Hit {
    let newest = newest_mtime(cx.index, n.id);
    let age = (cx.now - newest) / DAY;
    if age < i64::from(days) {
        return Hit::Miss;
    }
    Hit::Because(Evidence {
        claim: format!("Not modified for {age} days"),
        source: "Modification date".into(),
        reliable: false,
        observed_at: Some(newest),
    })
}

/// Not opened for `days`, by Spotlight. No date is "unknown", never
/// "unused": no match.
pub(crate) fn unused_days(usage: &dyn UsageLookup, now: i64, n: &NodeRef, days: u32) -> Hit {
    let Some(last) = usage.app_last_used(&String::from_utf8_lossy(n.path)) else {
        return Hit::Miss;
    };
    let unused = (now - last) / DAY;
    if unused < i64::from(days) {
        return Hit::Miss;
    }
    Hit::Because(Evidence {
        claim: format!("Last opened {unused} days ago"),
        source: "Spotlight".into(),
        reliable: true,
        observed_at: Some(last),
    })
}

/// What `app_not_installed` compares app data with: the installed apps'
/// names and bundle ids (lowercased), and their vendors (the first two
/// components of each bundle id: `us.zoom`, `net.whatsapp`).
#[derive(Debug, Default)]
pub(crate) struct InstalledSet {
    names: HashSet<String>,
    vendors: HashSet<String>,
}

impl InstalledSet {
    /// From [`Context::installed_apps`] (any case).
    pub(crate) fn new(installed: &HashSet<String>) -> InstalledSet {
        let names: HashSet<String> = installed.iter().map(|a| a.to_lowercase()).collect();
        let vendors = names
            .iter()
            .filter(|n| is_reverse_dns(n))
            .filter_map(|n| vendor(n))
            .collect();
        InstalledSet { names, vendors }
    }

    fn is_empty(&self) -> bool {
        self.names.is_empty()
    }
}

/// `id`'s first two components (`us.zoom` of `us.zoom.updater`).
fn vendor(id: &str) -> Option<String> {
    let mut parts = id.splitn(3, '.');
    let (a, b) = (parts.next()?, parts.next()?);
    Some(format!("{a}.{b}"))
}

/// Three or more non-empty dot-separated components of letters, digits,
/// `-` and `_`, the first 2 to 6 lower-case letters (`com.example.app`).
fn is_reverse_dns(name: &str) -> bool {
    let comps: Vec<&str> = name.split('.').collect();
    comps.len() >= 3
        && (2..=6).contains(&comps[0].len())
        && comps[0].bytes().all(|b| b.is_ascii_lowercase())
        && comps.iter().all(|c| {
            !c.is_empty()
                && c.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
}

/// Words that mark sign-in data: never offered as a leftover, whoever's it
/// is (`UBF8T346G9.com.microsoft.oneauth`, `docker-secrets-engine`).
const SIGN_IN_WORDS: [&str; 7] = [
    "auth",
    "secret",
    "keychain",
    "credential",
    "token",
    "password",
    "login",
];

/// Bundle id prefixes never offered as leftovers, whatever the installed
/// list says: macOS and Apple's own apps and services (`is.workflow` is
/// Shortcuts, `developer.apple` the Developer app, `org.cups` printing),
/// Grain itself, and ids many apps share (`com.electron.*`, Sparkle's
/// updater), whose owner can't be told.
const NEVER_LEFTOVER_PREFIXES: [&str; 7] = [
    "com.apple.",
    "is.workflow.",
    "developer.apple.",
    "org.cups.",
    "dev.grain.",
    "com.electron.",
    "org.sparkle-project.",
];

/// The bundle id a direct child `raw` of an app data folder is named by,
/// lowercased, when it can be a deleted app's leftover at all: a reverse-DNS
/// name (after dropping a `.plist`, `.savedState` or `.binarycookies`
/// suffix, then a team id or `group.` prefix) that isn't macOS's or Apple's
/// and has no sign-in word. Anything else is `None`: a dotfile, `ByHost`,
/// `.GlobalPreferences.plist`, `loginwindow.plist`, a daemon's folder
/// (`identityservicesd`), a plain name (`Caches`, `iCloud`, `Telegram
/// Desktop`), `systemgroup.*`, `group.com.apple.*`, `group.is.workflow.*`.
/// When unsure, Grain doesn't offer it.
pub(crate) fn leftover_id(raw: &str) -> Option<String> {
    if raw.starts_with('.') {
        return None;
    }
    let mut name = raw;
    for suffix in [".plist", ".savedState", ".binarycookies"] {
        if let Some(stem) = name.strip_suffix(suffix).filter(|s| !s.is_empty()) {
            name = stem;
            break;
        }
    }
    if name.starts_with("systemgroup.") {
        return None;
    }
    if let Some((first, rest)) = name.split_once('.') {
        let team_id = first.len() == 10
            && first
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
        if team_id {
            name = rest;
        }
    }
    let name = name.strip_prefix("group.").unwrap_or(name);
    if !is_reverse_dns(name) {
        return None;
    }
    let lower = name.to_lowercase();
    if NEVER_LEFTOVER_PREFIXES.iter().any(|p| lower.starts_with(p))
        || SIGN_IN_WORDS.iter().any(|w| lower.contains(w))
    {
        return None;
    }
    Some(lower)
}

/// The folder (or file) an app keeps in an app data folder, such as
/// `~/Library/Containers/<bundle id>`, for an app not in `installed`. Only
/// the app's own top item can match, not what is inside it, and only when
/// it is named by a bundle id ([`leftover_id`]) that is neither an installed
/// app's id or name nor of an installed app's vendor (`us.zoom.updater`
/// while zoom.us, `us.zoom.xos`, is installed). With no installed apps
/// known, nothing matches: an empty list means "unknown", not "everything
/// was deleted".
pub(crate) fn app_not_installed(
    home: &str,
    installed: &InstalledSet,
    app_folders: &[String],
    n: &NodeRef,
) -> Hit {
    if installed.is_empty() {
        return Hit::Miss;
    }
    // Only an app's own folder can match: a direct child of an app data
    // folder (anything deeper has an owner above it). Checked first, as
    // the rule is a candidate for every node below those folders.
    let parent = n
        .path
        .iter()
        .rposition(|&b| b == b'/')
        .map_or(&[][..], |at| &n.path[..at]);
    if !app_folders.iter().any(|f| f.as_bytes() == parent) {
        return Hit::Miss;
    }
    let path = String::from_utf8_lossy(n.path);
    let raw = path.rsplit('/').next().unwrap_or_default();
    let Some(id) = leftover_id(raw) else {
        return Hit::Miss;
    };
    let Some(owner) = app_data_owner_with_home(&path, Some(home)) else {
        return Hit::Miss;
    };
    let parent = path.rsplit_once('/').map_or("", |(p, _)| p);
    if app_data_owner_with_home(parent, Some(home)).is_some() {
        return Hit::Miss;
    }
    // macOS's own data belongs to no app the installed list would name.
    if crate::lens::apps::is_macos_data(raw) {
        return Hit::Miss;
    }
    let installed_here = installed.names.contains(&id)
        || installed.names.contains(&owner.to_lowercase())
        || vendor(&id).is_some_and(|v| installed.vendors.contains(&v));
    hit(!installed_here)
}

/// Caches of macOS's frameworks and services, by lowercased name or
/// prefix, that carry no `com.apple.` and no daemon's shape.
const MACOS_CACHE_NAMES: [&str; 9] = [
    "geoservices",
    "familycircle",
    "siri",
    "arfilecache",
    "lsmimagecache",
    "tvapp_bag",
    "amsdatamigratortool",
    "aaprofilepicture",
    "animoji",
];

/// Whether `raw`, a folder or file in an app data folder such as
/// `~/Library/Caches`, is macOS's or an Apple app's own: `com.apple.*` (any
/// team id or `group.` prefix), what the App lens knows as macOS's or an
/// Apple app's, a framework's cache (`CloudKit`, `PassKit`: a name ending in
/// `Kit`), a daemon's or agent's folder (all lower-case letters ending in
/// `d` or `agent`: `familycircled`, `icloudmailagent`), or one of
/// [`MACOS_CACHE_NAMES`]. When unsure, it is macOS's.
pub fn is_macos_cache(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    let bare = match lower.split_once('.') {
        Some((first, rest))
            if first == "group"
                || (first.len() == 10
                    && raw[..10]
                        .bytes()
                        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())) =>
        {
            rest
        }
        _ => lower.as_str(),
    };
    let bare = bare.strip_prefix("group.").unwrap_or(bare);
    bare.starts_with("com.apple.")
        || crate::lens::apps::is_macos_data(raw)
        || (raw.ends_with("Kit") && raw.len() > 3)
        || (!bare.is_empty()
            && bare.bytes().all(|b| b.is_ascii_lowercase())
            && (bare.ends_with('d') || bare.ends_with("agent")))
        || MACOS_CACHE_NAMES.iter().any(|n| bare.starts_with(n))
}

/// `n` is not macOS's own ([`is_macos_cache`]).
pub(crate) fn not_macos(n: &NodeRef) -> Hit {
    hit(!is_macos_cache(&String::from_utf8_lossy(n.name)))
}

/// Strictly below `~/Downloads`.
pub(crate) fn in_downloads(home: &str, n: &NodeRef) -> Hit {
    let downloads = format!("{}/Downloads/", home.trim_end_matches('/'));
    hit(n.path.len() > downloads.len() && n.path.starts_with(downloads.as_bytes()))
}

/// A folder directly in `tool`'s versions folder whose name isn't the tool's
/// default. No default known: no match.
pub(crate) fn toolchain_not_default(
    home: &str,
    defaults: &HashMap<Toolchain, String>,
    tool: Toolchain,
    n: &NodeRef,
) -> Hit {
    let Some(default) = defaults.get(&tool) else {
        return Hit::Miss;
    };
    if !n.node.is_dir() || n.name == default.as_bytes() {
        return Hit::Miss;
    }
    let dir = super::toolchains::versions_dir(home, tool);
    let parent = n.path.len().saturating_sub(n.name.len() + 1);
    hit(&n.path[..parent] == dir.as_os_str().as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_caches_by_name() {
        for name in [
            "com.apple.akd",
            "group.com.apple.notes",
            "ABCDE12345.com.apple.x",
            "CloudKit",
            "GeoServices",
            "cloudd",
            "familycircled",
            "icloudmailagent",
            "AAProfilePicture_FEA7.png",
            "SiriEntityCache",
            "CrashReporter",
        ] {
            assert!(is_macos_cache(name), "{name}");
        }
        for name in [
            "com.example.app",
            "Homebrew",
            "pnpm",
            "us.zoom.xos",
            "node-gyp",
            "go-build",
            "Kit",
            "Mozilla",
        ] {
            assert!(!is_macos_cache(name), "{name}");
        }
    }

    #[test]
    fn leftover_ids() {
        for (raw, id) in [
            ("com.old.app", "com.old.app"),
            ("com.Old.App.plist", "com.old.app"),
            ("ABCDE12345.group.com.old.shared", "com.old.shared"),
            ("group.net.whatsapp.family", "net.whatsapp.family"),
            ("us.zoom.updater.binarycookies", "us.zoom.updater"),
        ] {
            assert_eq!(leftover_id(raw).as_deref(), Some(id), "{raw}");
        }
        for raw in [
            ".GlobalPreferences.plist",
            "loginwindow.plist",
            "ByHost",
            "systemgroup.com.apple.icloud.searchpartyd.sharedsettings.plist",
            "group.com.apple.notes",
            "group.is.workflow.shortcuts",
            "BJ4HAAB9B3.ZoomClient3rd",
            "UBF8T346G9.com.microsoft.oneauth",
            "com.example.passwords",
            "org.cups.PrintingPrefs.plist",
            "dev.grain.Grain.plist",
            "com.electron.dockerdesktop.plist",
            "org.sparkle-project.Sparkle.Autoupdate.plist",
            "identityservicesd",
            "Telegram Desktop",
            "io.branch",
        ] {
            assert_eq!(leftover_id(raw), None, "{raw}");
        }
    }
}
