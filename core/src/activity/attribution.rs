//! Which folder (and owner) a change counts toward.

use crate::classify::{app_data_folders, readable_app_name};
use crate::index::{flags, Index, NodeId, NONE};
use crate::lens::{owner_scope, Owner};
use std::collections::HashSet;
use std::path::Path;

/// The deepest folder (below the home, or the volume root) a change rolls
/// up to when no owner holds it.
const MAX_DEPTH: usize = 4;

/// The owners that are tools with a data folder of their own. The other
/// owners of the App lens (Caches, You, ...) are categories, not places.
const PLACE_OWNERS: [Owner; 4] = [Owner::Docker, Owner::Xcode, Owner::AiModels, Owner::Photos];

fn parent_of(index: &Index, id: NodeId) -> Option<NodeId> {
    let p = index.node(id).parent;
    (p != NONE).then_some(NodeId(p))
}

/// Where `node`'s change is counted: the owner's data folder, with the
/// owner's key as the history samples name it (an app's bundle id, a tool's
/// label), when the path resolves to an owner; else the nearest ancestor
/// (or the node itself) at depth 4 or less under `home` (under the volume
/// root outside it) that is in `top_folders`, with no owner. When no
/// ancestor within that depth is in `top_folders`, the one at depth 4 (or
/// the node's own folder, when it's shallower).
pub fn attribution_folder(
    index: &Index,
    node: NodeId,
    home: Option<&Path>,
    top_folders: &HashSet<NodeId>,
) -> (NodeId, Option<String>) {
    if let Some(found) = owner_folder(index, node, home) {
        return found;
    }
    (depth_folder(index, node, home, top_folders), None)
}

/// An app bundle, a tool's folder or an app's data folder holding `node`.
fn owner_folder(
    index: &Index,
    node: NodeId,
    home: Option<&Path>,
) -> Option<(NodeId, Option<String>)> {
    // An installed app: the bundle itself.
    let mut cur = Some(node);
    while let Some(id) = cur {
        if let Some(b) = index.bundle(id) {
            if !b.id.is_empty() && index.node(id).has(flags::PACKAGE) {
                return Some((id, Some(b.id.clone())));
            }
        }
        cur = parent_of(index, id);
    }
    // A tool's data (Docker, Xcode, ...): the topmost folder of the same
    // classification.
    let n = index.node(node);
    for o in PLACE_OWNERS {
        let Some(scope) = owner_scope(&o) else {
            continue;
        };
        if !scope.matches(n, 0) {
            continue;
        }
        let mut top = node;
        while let Some(p) = parent_of(index, top) {
            let pn = index.node(p);
            if pn.category == n.category && pn.group == n.group {
                top = p;
            } else {
                break;
            }
        }
        return Some((top, Some(o.label().to_string())));
    }
    // App data: a child of an app data folder, owned by the app named like
    // it.
    let home = home.and_then(Path::to_str);
    let containers: HashSet<NodeId> = app_data_folders(home)
        .iter()
        .filter_map(|p| index.find(Path::new(p)))
        .collect();
    let mut cur = node;
    while let Some(p) = parent_of(index, cur) {
        if containers.contains(&p) {
            let raw = String::from_utf8_lossy(index.name(cur)).into_owned();
            return Some((cur, Some(app_key(index, &raw))));
        }
        cur = p;
    }
    None
}

fn normal(s: &str) -> String {
    s.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// The key of the app whose data folder is called `raw`: the installed app
/// with the longest bundle id that prefixes it, else the one named like it
/// (the bundle's file name, name or display name), else its readable name.
fn app_key(index: &Index, raw: &str) -> String {
    let name = readable_app_name(raw);
    let stem = {
        let mut s = raw;
        if let Some((first, rest)) = s.split_once('.') {
            if first == "group"
                || (first.len() == 10
                    && first
                        .bytes()
                        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()))
            {
                s = rest;
            }
        }
        s
    };
    let mut best: Option<&str> = None;
    for (_, b) in index.bundles() {
        if b.id.is_empty() || !stem.starts_with(b.id.as_str()) {
            continue;
        }
        let boundary = stem.len() == b.id.len() || stem.as_bytes()[b.id.len()] == b'.';
        if boundary && best.is_none_or(|x| b.id.len() > x.len()) {
            best = Some(&b.id);
        }
    }
    if let Some(id) = best {
        return id.to_string();
    }
    let want = normal(name);
    for (id, b) in index.bundles() {
        if b.id.is_empty() {
            continue;
        }
        let file = String::from_utf8_lossy(index.name(id)).into_owned();
        let file = file.trim_end_matches(".app");
        if [file, b.name.as_str(), b.display_name.as_str()]
            .iter()
            .any(|n| !n.is_empty() && normal(n) == want)
        {
            return b.id.clone();
        }
    }
    name.to_string()
}

fn depth_folder(
    index: &Index,
    node: NodeId,
    home: Option<&Path>,
    top_folders: &HashSet<NodeId>,
) -> NodeId {
    // The folder to start from: the node, or its folder when it is a file.
    let mut chain: Vec<NodeId> = Vec::new(); // node first, root last
    let mut cur = Some(node);
    while let Some(id) = cur {
        chain.push(id);
        cur = parent_of(index, id);
    }
    // The base: the home when the node is in it, else the volume root.
    let base = home
        .and_then(|h| index.find(h))
        .and_then(|h| chain.iter().position(|c| *c == h))
        .unwrap_or(chain.len() - 1);
    // A file counts in its folder.
    let start = if index.node(node).is_dir() {
        0
    } else {
        usize::from(chain.len() > 1)
    };
    // A change right in the home (or the root) counts there; anything
    // deeper counts in a folder below it, never in the home itself (on-screen
    // finding F2: the home is always among the top folders).
    if start >= base {
        return chain[base.min(chain.len() - 1)];
    }
    let within: Vec<NodeId> = chain[start..base]
        .iter()
        .copied()
        .filter(|id| {
            let depth = base - chain.iter().position(|c| c == id).unwrap_or(base);
            depth <= MAX_DEPTH
        })
        .collect();
    within
        .iter()
        .copied()
        .find(|id| top_folders.contains(id))
        .or_else(|| within.first().copied())
        .unwrap_or(chain[base])
}
