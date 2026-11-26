//! The only module that reads index nodes. Every lookup goes through the
//! checked (`try_`) accessors, so a stale or foreign id is an error or an
//! empty answer, never a panic; `scripts/ffi-lint.sh` fails the build when
//! another `ffi` module calls the panicking `node`, `name`, `path` or
//! `display_path`.

#![deny(unsafe_code)]

use crate::{FfiError, NodeRef};
use grain_core::index::{flags, Index, NodeId};
use grain_core::safety::Safety;

/// The node `r` names in `index`, the index of generation `generation`.
///
/// `Changed` (empty path) when `r` is from another generation; `NotFound`
/// when its id is out of range (empty path) or no longer in the tree (the
/// path it had).
pub(crate) fn resolve(generation: u64, index: &Index, r: NodeRef) -> Result<NodeId, FfiError> {
    if r.generation != generation {
        return Err(FfiError::stale());
    }
    let id = NodeId(r.id);
    if index.is_live(id) {
        return Ok(id);
    }
    let path = match index.try_node(id) {
        Some(_) => display(index, id),
        None => String::new(),
    };
    Err(FfiError::NotFound { path })
}

/// The ref for `id` in generation `generation`.
pub(crate) fn node_ref(generation: u64, id: NodeId) -> NodeRef {
    NodeRef {
        generation,
        id: id.0,
    }
}

/// `id`'s path as Finder shows it ("" when out of range). Unlike
/// [`Index::try_display_path`] this also answers for a removed node, whose
/// parent links are kept.
pub(crate) fn display(index: &Index, id: NodeId) -> String {
    match index.try_node(id) {
        Some(_) => index.display_path(id),
        None => String::new(),
    }
}

/// `id`'s real path on disk, `None` unless it is live. Read from the index
/// alone: nothing on disk is checked.
pub(crate) fn real_path(index: &Index, id: NodeId) -> Option<std::path::PathBuf> {
    index.try_path(id)
}

/// The root's allocated bytes.
pub(crate) fn root_bytes(index: &Index) -> u64 {
    index.try_node(index.root()).map_or(0, |n| n.allocated)
}

/// What the map and the list read about one node.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Facts {
    pub(crate) is_dir: bool,
    pub(crate) category: u8,
    pub(crate) allocated: u64,
    /// Protected while its parent isn't (design §26: the lock shows on the
    /// topmost protected item only).
    pub(crate) locked: bool,
}

/// [`Facts`] of `id`, `None` unless it is live.
pub(crate) fn facts(index: &Index, id: NodeId) -> Option<Facts> {
    if !index.is_live(id) {
        return None;
    }
    let node = index.try_node(id)?;
    let protected = |n: &grain_core::index::Node| n.safety == Safety::Protected as u8;
    // A folder protected only as itself (the home folder) doesn't protect
    // what is inside: its children show their own locks.
    let parent = NodeId(node.parent);
    let parent_locks_inside = index
        .try_node(parent)
        .is_some_and(|p| protected(p) && !protects_only_itself(index, parent));
    Some(Facts {
        is_dir: node.is_dir(),
        category: node.category,
        allocated: node.allocated,
        locked: locks(
            protected(node),
            protected(node) && protects_only_itself(index, id),
            parent_locks_inside,
        ),
    })
}

/// The lock rule (design §26: the lock shows on the topmost protected item
/// only): protected, not protected only as itself, and not inside a folder
/// that already locks what it holds.
pub(crate) fn locks(protected: bool, only_itself: bool, parent_locks_inside: bool) -> bool {
    protected && !only_itself && !parent_locks_inside
}

/// Whether live folder `id` is protected only as itself (the home folder,
/// `~/Library`, iCloud's folder, `/`): Grain never moves it whole, while
/// what it holds is judged on its own. Not for a folder protected by its
/// category (another account, macOS), a package or the system flag.
pub(crate) fn protects_only_itself(index: &Index, id: NodeId) -> bool {
    let Some(node) = index.try_node(id) else {
        return false;
    };
    node.is_dir()
        && index.is_live(id)
        && node.safety == Safety::Protected as u8
        && node.flags & (flags::IN_PACKAGE | flags::PROTECTED) == 0
        && !matches!(
            // The built-in category: a category rule never changes a lock.
            grain_core::classify::Category::from_u8(index.builtin_category(id)),
            Some(
                grain_core::classify::Category::OtherAccounts
                    | grain_core::classify::Category::MacOS
            )
        )
        && grain_core::safety::protects_only_itself(&display(index, id))
}

/// Whether live `id` lies inside a package (an app bundle and the like).
pub(crate) fn in_package(index: &Index, id: NodeId) -> bool {
    index.is_live(id)
        && index
            .try_node(id)
            .is_some_and(|n| n.has(grain_core::index::flags::IN_PACKAGE))
}

/// Whether `id` is a live folder.
pub(crate) fn is_dir(index: &Index, id: NodeId) -> bool {
    facts(index, id).is_some_and(|f| f.is_dir)
}

/// `id`'s name, invalid UTF-8 replaced ("" when out of range).
pub(crate) fn name(index: &Index, id: NodeId) -> String {
    String::from_utf8_lossy(index.try_name(id).unwrap_or_default()).into_owned()
}

/// Whether `id` is a Photos library (its own name says so).
pub(crate) fn is_photos_library(index: &Index, id: NodeId) -> bool {
    index
        .try_name(id)
        .is_some_and(|n| n.to_ascii_lowercase().ends_with(b".photoslibrary"))
}

/// Whether `id` is a Photos library or inside one (an ancestor's name says
/// so).
pub(crate) fn in_photos_library(index: &Index, id: NodeId) -> bool {
    let mut at = id;
    // Paths are far shallower than this; it only bounds a corrupt chain.
    for _ in 0..4096 {
        if is_photos_library(index, at) {
            return true;
        }
        match index.try_node(at) {
            Some(n) if n.parent != u32::MAX && n.parent != at.0 => at = NodeId(n.parent),
            _ => return false,
        }
    }
    false
}

/// Whether live folder `id` has a live child folder holding bytes:
/// `bytes` gives a node's bytes in the level's scope (a projection), or
/// `None` for every byte.
pub(crate) fn has_subfolder_with_bytes(
    index: &Index,
    id: NodeId,
    bytes: Option<&grain_core::lens::Projection>,
) -> bool {
    if !is_dir(index, id) {
        return false;
    }
    index.children(id).any(|c| {
        let Some(node) = index.try_node(c) else {
            return false;
        };
        let held = match bytes {
            Some(proj) => proj.get(index, c),
            None => node.allocated,
        };
        node.is_dir() && held > 0
    })
}

/// Whether live folder `id` has any live child.
pub(crate) fn has_children(index: &Index, id: NodeId) -> bool {
    is_dir(index, id) && index.children(id).next().is_some()
}

/// Whether `id` is `ancestor` or below it.
pub(crate) fn is_within(index: &Index, id: NodeId, ancestor: NodeId) -> bool {
    let mut cur = id;
    // A valid index has no cycles; the bound keeps a corrupt one finite.
    for _ in 0..=index.len() {
        if cur == ancestor {
            return true;
        }
        match index.try_node(cur) {
            Some(n) if n.parent != u32::MAX => cur = NodeId(n.parent),
            _ => return false,
        }
    }
    false
}

/// What removing `id` frees ([`grain_core::lens::reclaimable`]); 0 unless
/// it is live.
pub(crate) fn reclaimable(index: &Index, id: NodeId) -> u64 {
    if !index.is_live(id) {
        return 0;
    }
    index.try_node(id).map_or(0, grain_core::lens::reclaimable)
}

/// What a trash plan reads about one live node.
#[derive(Debug, Clone)]
pub(crate) struct TrashFacts {
    /// The real path, `None` when it isn't valid UTF-8 (it couldn't be
    /// handed to Swift exactly).
    pub(crate) path: Option<String>,
    pub(crate) display_path: String,
    pub(crate) name: String,
    /// As `safety::plan_cleanup` counts them.
    pub(crate) bytes: u64,
    pub(crate) reclaimable: u64,
    pub(crate) managed: bool,
    /// Cloud-only: `safety::recheck` always refuses it.
    pub(crate) dataless: bool,
}

/// [`TrashFacts`] of `id`, `None` unless it is live.
pub(crate) fn trash_facts(index: &Index, id: NodeId) -> Option<TrashFacts> {
    if !index.is_live(id) {
        return None;
    }
    let node = index.try_node(id)?;
    let path = index.try_path(id)?;
    let (bytes, reclaimable) = if node.has(flags::HARDLINK_DUP) {
        (0, 0)
    } else if node.has(flags::HARDLINKED) {
        (node.allocated, 0)
    } else {
        (node.allocated, node.private)
    };
    Some(TrashFacts {
        path: path.to_str().map(str::to_string),
        display_path: index.try_display_path(id).unwrap_or_default(),
        name: name(index, id),
        bytes,
        reclaimable,
        managed: node.safety == Safety::Managed as u8,
        dataless: node.has(flags::DATALESS),
    })
}

/// The live node at `path` (the real path or the shown one) whose inode is
/// `inode`.
pub(crate) fn find_live(index: &Index, path: &std::path::Path, inode: u64) -> Option<NodeId> {
    let id = index.find(path)?;
    let node = index.try_node(id)?;
    (index.is_live(id) && node.inode == inode).then_some(id)
}

/// The nearest live folder at or above `path`, and its real path.
pub(crate) fn nearest_live_folder(
    index: &Index,
    path: &std::path::Path,
) -> Option<(NodeId, std::path::PathBuf)> {
    path.ancestors().find_map(|p| {
        let id = index.find(p)?;
        is_dir(index, id)
            .then(|| index.try_path(id))
            .flatten()
            .map(|real| (id, real))
    })
}

/// How many nodes of the arena are removed.
pub(crate) fn removed_count(index: &Index) -> usize {
    index
        .ids()
        .filter(|&id| index.try_node(id).is_some_and(|n| n.has(flags::REMOVED)))
        .count()
}

/// `id`'s folder, `None` for the root or an id out of range.
pub(crate) fn parent(index: &Index, id: NodeId) -> Option<NodeId> {
    index
        .try_node(id)
        .map(|n| n.parent)
        .filter(|&p| p != u32::MAX)
        .map(NodeId)
}

/// `id`'s allocated bytes (with everything below it), 0 when it isn't live.
pub(crate) fn allocated(index: &Index, id: NodeId) -> u64 {
    if !index.is_live(id) {
        return 0;
    }
    index.try_node(id).map_or(0, |n| n.allocated)
}

/// One version of a live regular file as the index has it: inode, mtime
/// and logical size (the index keeps no device).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp {
    pub(crate) inode: u64,
    pub(crate) mtime: i64,
    pub(crate) size: u64,
}

/// [`Stamp`] of `id`, `None` unless it is a live regular file.
pub(crate) fn file_stamp(index: &Index, id: NodeId) -> Option<Stamp> {
    let n = index.try_node(id)?;
    (index.is_live(id) && n.is_file()).then_some(Stamp {
        inode: n.inode,
        mtime: n.mtime,
        size: n.logical,
    })
}

/// The live children of live folder `dir`, by name.
pub(crate) fn children_by_name(
    index: &Index,
    dir: NodeId,
) -> std::collections::HashMap<Vec<u8>, NodeId> {
    if !is_dir(index, dir) {
        return std::collections::HashMap::new();
    }
    index
        .children(dir)
        .filter(|&c| index.is_live(c))
        .filter_map(|c| index.try_name(c).map(|n| (n.to_vec(), c)))
        .collect()
}

/// The live folders directly in `home` that pass 1 queries: not hidden and
/// not `Library`, as Finder shows them, sorted.
pub(crate) fn home_folders(index: &Index, home: &str) -> Vec<String> {
    let Some(h) = index.find(std::path::Path::new(home)) else {
        return Vec::new();
    };
    let mut v: Vec<String> = children_by_name(index, h)
        .into_iter()
        .filter(|(name, id)| !name.starts_with(b".") && name != b"Library" && is_dir(index, *id))
        .map(|(_, id)| display(index, id))
        .collect();
    v.sort();
    v
}

/// Every live regular file below `home`, with its path as Finder shows it,
/// leaving out hidden folders and `~/Library` (a test hook's walk: the
/// paths are built on the way down, not one by one).
#[cfg(feature = "test-hooks")]
pub(crate) fn user_files(index: &Index, home: &str) -> Vec<(NodeId, String)> {
    let mut out = Vec::new();
    let Some(h) = index.find(std::path::Path::new(home)) else {
        return out;
    };
    let mut stack: Vec<(NodeId, String)> = vec![(h, display(index, h))];
    while let Some((dir, path)) = stack.pop() {
        for (name, id) in children_by_name(index, dir) {
            if name.starts_with(b".") || (dir == h && name == b"Library") {
                continue;
            }
            let p = format!("{path}/{}", String::from_utf8_lossy(&name));
            if is_dir(index, id) {
                stack.push((id, p));
            } else if file_stamp(index, id).is_some() {
                out.push((id, p));
            }
        }
    }
    out
}

/// What the Duplicates screen reads about one live copy.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CopyFacts {
    pub(crate) inode: u64,
    pub(crate) mtime: i64,
    pub(crate) logical: u64,
    pub(crate) allocated: u64,
    /// The shown category (a user rule's when one applies).
    pub(crate) category: u8,
    pub(crate) protected: bool,
}

/// [`CopyFacts`] of `id`, `None` unless it is live.
pub(crate) fn copy_facts(index: &Index, id: NodeId) -> Option<CopyFacts> {
    if !index.is_live(id) {
        return None;
    }
    let n = index.try_node(id)?;
    Some(CopyFacts {
        inode: n.inode,
        mtime: n.mtime,
        logical: n.logical,
        allocated: n.allocated,
        category: n.category,
        protected: n.safety == Safety::Protected as u8,
    })
}

/// Every live regular file below live folder `dir`, with its path relative
/// to `dir` (`/`-separated bytes); `None` when there are more than `max`.
pub(crate) fn files_below(
    index: &Index,
    dir: NodeId,
    max: usize,
) -> Option<Vec<(Vec<u8>, NodeId)>> {
    let mut out = Vec::new();
    if !is_dir(index, dir) {
        return Some(out);
    }
    let mut stack: Vec<(NodeId, Vec<u8>)> = vec![(dir, Vec::new())];
    while let Some((d, rel)) = stack.pop() {
        for c in index.children(d) {
            if !index.is_live(c) {
                continue;
            }
            let Some(n) = index.try_node(c) else { continue };
            let mut path = rel.clone();
            if !path.is_empty() {
                path.push(b'/');
            }
            path.extend_from_slice(index.try_name(c).unwrap_or_default());
            if n.is_dir() {
                stack.push((c, path));
            } else if n.is_file() {
                if out.len() == max {
                    return None;
                }
                out.push((path, c));
            }
        }
    }
    Some(out)
}

/// The topmost build-output and dependency folders (a project's `target`,
/// `node_modules`, ...): live folders whose project part is one of those
/// and whose parent's isn't.
pub(crate) fn build_roots(index: &Index) -> Vec<NodeId> {
    const DEPENDENCIES: u8 = grain_core::classify::ProjectPart::Dependencies as u8;
    const BUILD_OUTPUT: u8 = grain_core::classify::ProjectPart::BuildOutput as u8;
    let build = |part: u8| part == DEPENDENCIES || part == BUILD_OUTPUT;
    index
        .ids()
        .filter(|&id| {
            let Some(n) = index.try_node(id) else {
                return false;
            };
            if !n.is_dir() || n.has(flags::REMOVED) || !build(n.part) {
                return false;
            }
            parent(index, id)
                .and_then(|p| index.try_node(p))
                .is_none_or(|p| !build(p.part))
        })
        .collect()
}

/// Every app bundle with an id: `(bundle id, the name it shows, its node)`.
/// The name is the bundle's display name, else its name, else its file
/// name without ".app".
pub(crate) fn bundle_names(index: &Index) -> Vec<(String, String, NodeId)> {
    index
        .bundles()
        .filter(|(id, b)| !b.id.is_empty() && index.is_live(*id))
        .map(|(id, b)| {
            let shown = if !b.display_name.is_empty() {
                b.display_name.clone()
            } else if !b.name.is_empty() {
                b.name.clone()
            } else {
                name(index, id).trim_end_matches(".app").to_string()
            };
            (b.id.clone(), shown, id)
        })
        .collect()
}
