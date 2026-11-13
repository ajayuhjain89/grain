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
            return (node.category == Category::Projects as u8).then_some(NodeId(cur));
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

/// The folder (or file) an app keeps in an app data folder, such as
/// `~/Library/Application Support/<App>`, for an app not in `installed`
/// (lowercased names). Only the app's own top item matches, not what is
/// inside it, and never macOS's own data (`MobileSync`, `com.apple.*`). With
/// no installed apps known, nothing matches: an empty list means "unknown",
/// not "everything was deleted".
pub(crate) fn app_not_installed(
    home: &str,
    installed: &HashSet<String>,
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
    let Some(owner) = app_data_owner_with_home(&path, Some(home)) else {
        return Hit::Miss;
    };
    let parent = path.rsplit_once('/').map_or("", |(p, _)| p);
    if app_data_owner_with_home(parent, Some(home)).is_some() {
        return Hit::Miss;
    }
    // macOS's own data (`MobileSync`, `com.apple.*`) belongs to no app the
    // installed list would name.
    let raw = path.rsplit('/').next().unwrap_or_default();
    if crate::lens::apps::is_macos_data(raw) {
        return Hit::Miss;
    }
    hit(!installed.contains(&owner.to_lowercase()))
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
