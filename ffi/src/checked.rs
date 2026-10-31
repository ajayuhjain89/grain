//! The only module that reads index nodes. Every lookup goes through the
//! checked (`try_`) accessors, so a stale or foreign id is an error or an
//! empty answer, never a panic; `scripts/ffi-lint.sh` fails the build when
//! another `ffi` module calls the panicking `node`, `name`, `path` or
//! `display_path`.

#![deny(unsafe_code)]

use crate::{FfiError, NodeRef};
use grain_core::index::{Index, NodeId};

/// The node `r` names in `index`, the index of generation `generation`.
///
/// `Changed` (empty path) when `r` is from another generation; `NotFound`
/// when its id is out of range (empty path) or no longer in the tree (the
/// path it had).
#[allow(dead_code)] // Used by the map exports (Task 19).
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
#[allow(dead_code)] // The map (Task 19) hands refs out.
pub(crate) fn node_ref(generation: u64, id: NodeId) -> NodeRef {
    NodeRef {
        generation,
        id: id.0,
    }
}

/// `id`'s path as Finder shows it ("" when out of range). Unlike
/// [`Index::try_display_path`] this also answers for a removed node, whose
/// parent links are kept.
#[allow(dead_code)] // Used by the map exports (Task 19).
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
