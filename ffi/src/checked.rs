//! The only module that reads index nodes. Every lookup goes through the
//! checked (`try_`) accessors, so a stale or foreign id is an error or an
//! empty answer, never a panic; `scripts/ffi-lint.sh` fails the build when
//! another `ffi` module calls the panicking `node`, `name`, `path` or
//! `display_path`.

#![deny(unsafe_code)]

use crate::{FfiError, NodeRef};
use grain_core::index::{Index, NodeId};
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
    let parent_protected = index.try_node(NodeId(node.parent)).is_some_and(protected);
    Some(Facts {
        is_dir: node.is_dir(),
        category: node.category,
        allocated: node.allocated,
        locked: protected(node) && !parent_protected,
    })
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

/// Whether live folder `id` has a live child folder holding bytes:
/// `bytes` gives a node's bytes in the level's scope (a projection), or
/// `None` for every byte.
pub(crate) fn has_subfolder_with_bytes(index: &Index, id: NodeId, bytes: Option<&[u64]>) -> bool {
    if !is_dir(index, id) {
        return false;
    }
    index.children(id).any(|c| {
        let Some(node) = index.try_node(c) else {
            return false;
        };
        let held = match bytes {
            Some(proj) => proj.get(c.index()).copied().unwrap_or(0),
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
