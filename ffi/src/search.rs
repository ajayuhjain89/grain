//! ⌘K search, and the background build of each generation's name index.

#![deny(unsafe_code)]

use crate::checked;
use crate::engine::{read, spawn_named, write, Loaded, Shared};
use crate::map::{with_cx, Cx};
use crate::{guard_ffi, Engine, FfiError, HitGroup, SearchHit, SearchResults};
use grain_core::classify::Category;
use grain_core::index::NodeId;
use grain_core::lens::{shown_path, Scope, Synthetic, View};
use grain_core::search::{parse_query, SearchIndex};
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::time::Instant;

/// How many more hits a search within a folder asks for, before keeping the
/// ones below the folder.
const WITHIN_OVERFETCH: usize = 10;

/// Build `loaded`'s name index on a thread of its own, unless a newer
/// generation replaces it first; also after a folder refresh, to take in
/// its new nodes (the index in place keeps answering meanwhile). The build
/// holds the content's read lock (about 1–2 s on a whole disk).
pub(crate) fn start_build(shared: &Arc<Shared>, loaded: &Arc<Loaded>) {
    let (shared, loaded) = (Arc::clone(shared), Arc::clone(loaded));
    let _ = spawn_named("grain-search", move || {
        let _ = guard_ffi(AssertUnwindSafe(|| {
            #[cfg(feature = "test-hooks")]
            while shared
                .hold_search
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            let current = shared.loaded().map(|l| l.generation);
            if current != Some(loaded.generation) {
                return Ok(());
            }
            // Stored while the content is still read-locked, so the name
            // index in place always matches the content (a later change
            // waits, then builds again).
            let content = read(&loaded.content);
            let built = SearchIndex::build(&content.index);
            *write(&loaded.search) = Some(Arc::new(built));
            drop(content);
            Ok(())
        }));
    });
}

/// The level a category hit opens.
fn category_view(c: Category) -> View {
    match c {
        Category::MacOS => View::MacOs,
        Category::Unattributed => View::SyntheticLeaf(Synthetic::Unattributed),
        c => View::Category(c),
    }
}

fn search(
    shared: &Arc<Shared>,
    query: &str,
    limit: u32,
    within: Option<u64>,
) -> Result<SearchResults, FfiError> {
    let started = Instant::now();
    // Live changes the name index doesn't have, with no rebuild due (no
    // window was open): build it now; this search reads the one in place.
    if shared.live.take_search_stale() {
        if let Some(loaded) = shared.loaded() {
            start_build(shared, &loaded);
        }
    }
    with_cx(shared, |cx| {
        let q = parse_query(query);
        let mut hits = Vec::new();
        let within = within.map(|v| cx.level(v)).transpose()?;
        // An app's level covers all its units, not only the bundle it is
        // known by (`search_within`).
        let ancestor = within
            .as_ref()
            .and_then(|v| grain_core::lens::search_within(&cx.ctx, v));
        if within.is_none() && !q.text.is_empty() {
            let text = q.text.to_lowercase();
            for c in Category::ALL {
                let bytes = cx.content.info.category_bytes[c.index()];
                if bytes > 0 && c.label().to_lowercase().starts_with(&text) {
                    hits.push(SearchHit {
                        view: cx.view_id(&category_view(c)),
                        node: None,
                        group: HitGroup::Category,
                        name: c.label().into(),
                        path: String::new(),
                        bytes,
                        category: c as u8,
                    });
                }
            }
        }
        let names = read(&cx.loaded.search).clone();
        let ready = names.is_some();
        if let Some(names) = names {
            let limit = limit as usize;
            let fetch = match ancestor {
                Some(_) => limit.saturating_mul(WITHIN_OVERFETCH),
                None => limit,
            };
            let index = &cx.content.index;
            let found = names.search(index, &q, fetch);
            hits.extend(
                found
                    .into_iter()
                    .filter(|&id| {
                        ancestor.as_ref().is_none_or(|w| {
                            w.roots.iter().any(|&a| {
                                (w.roots_are_hits || a != id) && checked::is_within(index, id, a)
                            })
                        })
                    })
                    .take(limit)
                    .filter_map(|id| node_hit(cx, id)),
            );
        }
        Ok(SearchResults {
            ready,
            hits,
            elapsed_us: started.elapsed().as_micros() as u64,
        })
    })
}

fn node_hit(cx: &Cx, id: NodeId) -> Option<SearchHit> {
    let index = &cx.content.index;
    let facts = checked::facts(index, id)?;
    let view = if facts.is_dir {
        cx.view_id(&View::Folder {
            node: id,
            scope: Scope::all(),
        })
    } else {
        0
    };
    Some(SearchHit {
        view,
        node: Some(cx.node_ref(id)),
        group: if facts.is_dir {
            HitGroup::Folder
        } else {
            HitGroup::File
        },
        name: checked::name(index, id),
        path: shown_path(&cx.ctx, id),
        bytes: facts.allocated,
        category: facts.category,
    })
}

#[uniffi::export]
impl Engine {
    /// Search names (and categories) for `query`, which takes the tokens
    /// `>1gb`, `older:1y`, `kind:`, `ext:`. `within` keeps the hits below
    /// that level's folder. Folders come first, then larger first.
    pub fn search(
        &self,
        query: String,
        limit: u32,
        within: Option<u64>,
    ) -> Result<SearchResults, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            search(&self.shared, &query, limit, within)
        }))
    }
}
