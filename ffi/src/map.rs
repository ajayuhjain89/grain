//! The map, the list and the inspector: `root_view`, `layout`, `children`,
//! `index_in_level`, `inspect`, `inspect_node`, `more_contains`, `path_to`, and the
//! background prefetch after a layout.

#![deny(unsafe_code)]

use crate::checked;
use crate::engine::{
    lock, read, spawn_named, Content, DetailKey, Loaded, Shared, FIRST_VIEW, FREE_VIEW,
};
use crate::{
    guard_ffi, ChildPage, ChildRow, ChildrenRequest, Detail, Engine, FfiError, FilterSpec,
    LayoutRequest, Lens, MapBlock, MapBlockKind, MemoryReport, NodeRef, Part, RowIndexRequest,
    SortBy,
};
use grain_core::classify::Category;
use grain_core::index::NodeId;
use grain_core::layout::{self as treemap, BlockKind, Item, LayoutOptions};
use grain_core::lens::{
    self, age_bucket, inspect as core_inspect, owner_scope, pages, projected, safety_known,
    safety_of, Entry, Filter, LensCtx, Owner, Scope, Synthetic, View,
};
use grain_core::safety::Safety;
use grain_core::units::fmt_bytes;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;

/// The gap between blocks, in points (design §26).
const GUTTER: f32 = 8.0;
/// A file block's key: this plus its node id, apart from every view id.
pub(crate) const FILE_KEY: u64 = 1 << 40;
/// A Type root category block's key: this plus the category.
pub(crate) const CATEGORY_KEY: u64 = 1000;
/// How many of a layout's largest zoomable blocks are prefetched.
const PREFETCHED: usize = 6;

impl From<Lens> for lens::Lens {
    fn from(l: Lens) -> lens::Lens {
        match l {
            Lens::Type => lens::Lens::Type,
            Lens::App => lens::Lens::App,
            Lens::Age => lens::Lens::Age,
        }
    }
}

impl From<FilterSpec> for Filter {
    fn from(f: FilterSpec) -> Filter {
        Filter {
            min_bytes: f.min_bytes,
            not_modified_months: f.not_modified_months,
            safety_mask: f.safety_mask,
            category_mask: f.category_mask,
            hide_protected: f.hide_protected,
        }
    }
}

impl From<SortBy> for pages::SortBy {
    fn from(s: SortBy) -> pages::SortBy {
        match s {
            SortBy::Size => pages::SortBy::Size,
            SortBy::Name => pages::SortBy::Name,
            SortBy::Modified => pages::SortBy::Modified,
            SortBy::Items => pages::SortBy::Items,
            SortBy::Reclaimable => pages::SortBy::Reclaimable,
        }
    }
}

/// One call's view of a generation: the content (read-locked by the
/// caller) and the lens context over it.
pub(crate) struct Cx<'a> {
    pub(crate) shared: &'a Shared,
    pub(crate) loaded: &'a Loaded,
    pub(crate) content: &'a Content,
    pub(crate) ctx: LensCtx<'a>,
}

impl<'a> Cx<'a> {
    pub(crate) fn new(shared: &'a Shared, loaded: &'a Loaded, content: &'a Content) -> Self {
        Cx {
            shared,
            loaded,
            content,
            ctx: loaded.ctx(content, shared.home.as_deref()),
        }
    }

    pub(crate) fn node_ref(&self, id: NodeId) -> NodeRef {
        checked::node_ref(self.loaded.generation, id)
    }

    /// The node `r` names in this generation.
    pub(crate) fn resolve(&self, r: NodeRef) -> Result<NodeId, FfiError> {
        checked::resolve(self.loaded.generation, &self.content.index, r)
    }

    /// The level `id` names, `NotFound` when it is a folder that is gone
    /// (trashed, or replaced by a refresh).
    pub(crate) fn level(&self, id: u64) -> Result<View, FfiError> {
        let view = self.loaded.view(id)?;
        match &view {
            View::Folder { node, .. } | View::Owner(Owner::App(node)) | View::AppData(node)
                if !self.content.index.is_live(*node) =>
            {
                Err(FfiError::gone())
            }
            // An app that is no app now (its units trashed or changed).
            View::Owner(Owner::App(node)) | View::AppData(node)
                if !grain_core::lens::apps::is_app(&self.ctx, *node) =>
            {
                Err(FfiError::gone())
            }
            _ => Ok(view),
        }
    }

    /// The id of `view`, registered in this generation. An app level opened
    /// by a unit the app is no longer known by gets the id of the app's
    /// current level (`lens::canonical`), so one app has one view id.
    pub(crate) fn view_id(&self, view: &View) -> u64 {
        let view = grain_core::lens::canonical(&self.ctx, view);
        self.loaded.view_id(&view, &self.shared.next_view)
    }

    /// The files at or below `e`: a node's from the derived counts, a
    /// virtual level's (a category, a group, an owner, an age bucket) from
    /// the cached per-scope file counts (`inspect::items`: the count the
    /// inspector shows, without walking anything or running an inspect, so
    /// a list page of 500 apps stays cheap on the main thread).
    pub(crate) fn entry_items(&self, e: &Entry) -> u64 {
        match (e.node, &e.view) {
            (Some(id), _) => self.ctx.derived.files(id),
            (None, Some(view)) => core_inspect::items(&self.ctx, view),
            (None, None) => 0,
        }
    }

    /// The id of the level `e` opens; 0 for a file.
    pub(crate) fn entry_view_id(&self, e: &Entry) -> u64 {
        match zoom_view(&self.content.index, e) {
            Some(v) => self.view_id(v),
            None => 0,
        }
    }

    /// The category `e` is coloured by: a scoped folder's category, else a
    /// node's own, else its level's.
    pub(crate) fn category(&self, e: &Entry) -> u8 {
        if let Some(View::Folder { scope, .. }) = &e.view {
            if let Some(c) = single_category(scope) {
                return c as u8;
            }
        }
        match (e.node, &e.view) {
            (Some(id), _) => checked::facts(&self.content.index, id).map_or(0, |f| f.category),
            (None, Some(v)) => view_category(v),
            (None, None) => 0,
        }
    }

    /// `e`'s safety level as the safety filter reads it (0 for none).
    pub(crate) fn safety(&self, e: &Entry) -> u8 {
        safety_of(&self.ctx, e).map_or(0, |s| s as u8)
    }

    /// `e`'s age bucket: its scope's, a node's newest file's, an age level's.
    pub(crate) fn age(&self, e: &Entry) -> u8 {
        match (&e.view, e.node) {
            (Some(View::Folder { scope, .. }), _) if scope.age.is_some() => scope.age.unwrap_or(0),
            (_, Some(id)) => age_bucket(self.ctx.now, self.ctx.derived.newest(id)),
            (Some(View::AgeBucket(b) | View::AgeCategory(b, _)), None) => *b,
            _ => 0,
        }
    }

    fn locked(&self, e: &Entry) -> bool {
        e.node
            .and_then(|id| checked::facts(&self.content.index, id))
            .is_some_and(|f| f.locked)
    }

    /// Whether zooming into `e` shows only files: a folder with no subfolder
    /// holding bytes of its scope.
    fn opens_files(&self, e: &Entry) -> bool {
        let index = &self.content.index;
        match &e.view {
            Some(View::Folder { node, scope }) if checked::is_dir(index, *node) => {
                if scope.is_all() {
                    !checked::has_subfolder_with_bytes(index, *node, None)
                } else {
                    let proj = projected(&self.ctx, scope);
                    !checked::has_subfolder_with_bytes(index, *node, Some(&proj))
                }
            }
            // An app that is one unit opens as that folder's Apps bytes; an
            // app of several lists them (bundles and data).
            Some(View::Owner(Owner::App(_))) => match e.node {
                Some(node) if checked::is_dir(index, node) => {
                    let proj = projected(&self.ctx, &Scope::category(Category::Apps));
                    !checked::has_subfolder_with_bytes(index, node, Some(&proj))
                }
                _ => false,
            },
            _ => false,
        }
    }

    /// The detail of `view` (id `id`), cached per content version.
    pub(crate) fn detail(&self, id: u64, view: &View) -> Detail {
        let key = (self.content.version, DetailKey::View(id));
        if let Some(hit) = lock(&self.loaded.caches.details).get(&key) {
            return hit;
        }
        let root = matches!(view, View::Root(_));
        let d = self.to_detail(id, core_inspect::inspect(&self.ctx, view), root);
        lock(&self.loaded.caches.details).put(key, d.clone());
        d
    }

    /// The detail of node `id` seen whole, cached per content version.
    fn node_detail(&self, id: NodeId) -> Detail {
        let key = (self.content.version, DetailKey::Node(id.0));
        if let Some(hit) = lock(&self.loaded.caches.details).get(&key) {
            return hit;
        }
        let view = if checked::is_dir(&self.content.index, id) {
            self.view_id(&View::Folder {
                node: id,
                scope: Scope::all(),
            })
        } else {
            0
        };
        let d = self.to_detail(view, core_inspect::inspect_file(&self.ctx, id), false);
        lock(&self.loaded.caches.details).put(key, d.clone());
        d
    }

    fn to_detail(&self, view: u64, d: core_inspect::Detail, root: bool) -> Detail {
        let capacity = self.content.disk.capacity;
        let percent_of_disk = if capacity == 0 {
            0.0
        } else {
            d.bytes as f64 / capacity as f64 * 100.0
        };
        let inside = d
            .inside
            .iter()
            .enumerate()
            .map(|(i, e)| self.part(e, tone(root, i, self.category(e), false)))
            .collect();
        let biggest = d
            .biggest
            .iter()
            .map(|e| self.part(e, BIGGEST_TONE))
            .collect();
        let only_itself = d
            .node
            .is_some_and(|id| checked::protects_only_itself(&self.content.index, id));
        Detail {
            view,
            node: d.node.map(|id| self.node_ref(id)),
            safety_line: if d.category == Some(Category::Unattributed) {
                UNATTRIBUTED_LINE.into()
            } else {
                safety_line(d.safety, d.bytes, only_itself)
            },
            protects_only_itself: only_itself,
            title: d.title,
            path: d.path,
            bytes: d.bytes,
            reclaimable: d.reclaimable,
            percent_of_disk,
            items: d.items,
            category: d.category.map_or(0, |c| c as u8),
            safety: d.safety.map_or(0, |s| s as u8),
            inside,
            biggest,
            age_histogram: d.age_histogram.to_vec(),
            show_age: d.show_age,
            can_trash: d.can_trash,
            trash_block: d.trash_block.map(str::to_string),
        }
    }

    fn part(&self, e: &Entry, tone: u8) -> Part {
        Part {
            view: self.entry_view_id(e),
            node: e.node.map(|id| self.node_ref(id)),
            name: e.name.clone(),
            context: e.context.clone(),
            bytes: e.bytes,
            category: self.category(e),
            tone,
        }
    }
}

/// The tone of the inspector's "Biggest items" tiles (mockup: 2).
const BIGGEST_TONE: u8 = 2;

/// The level `e` opens, if any: a file (an entry whose node isn't a folder)
/// doesn't open.
pub(crate) fn zoom_view<'e>(index: &grain_core::index::Index, e: &'e Entry) -> Option<&'e View> {
    let view = e.view.as_ref()?;
    match e.node {
        Some(id) if !checked::is_dir(index, id) => None,
        _ => Some(view),
    }
}

/// Whether `e` has anything to show inside: a folder with a live child, or
/// a virtual level other than the synthetic leaves (the macOS volumes,
/// swap, Unattributed: a click selects those instead of opening an empty
/// level).
pub(crate) fn entry_has_children(index: &grain_core::index::Index, e: &Entry) -> bool {
    match (e.node, &e.view) {
        (Some(id), _) => checked::has_children(index, id),
        (None, Some(View::SyntheticLeaf(_))) => false,
        (None, Some(_)) => true,
        (None, None) => false,
    }
}

/// The scope's one category, if it has exactly one.
fn single_category(scope: &Scope) -> Option<Category> {
    let mut cats = scope.categories();
    match (cats.next(), cats.next()) {
        (Some(c), None) => Some(c),
        _ => None,
    }
}

/// The category a virtual level is coloured by (0 for none).
pub(crate) fn view_category(v: &View) -> u8 {
    let c = match v {
        View::Category(c) | View::Group(c, _) | View::AgeCategory(_, c) => Some(*c),
        View::MacOs | View::SyntheticLeaf(Synthetic::Volume(_)) => Some(Category::MacOS),
        View::SyntheticLeaf(Synthetic::Vm) => Some(Category::SystemInternals),
        View::SyntheticLeaf(Synthetic::Unattributed) => Some(Category::Unattributed),
        View::Owner(Owner::App(_) | Owner::OtherApps) | View::AppData(_) => Some(Category::Apps),
        View::Owner(Owner::MacosAndSystem) => Some(Category::MacOS),
        View::Owner(o) => owner_scope(o).and_then(|s| s.categories().next()),
        View::Folder { scope, .. } => single_category(scope),
        View::More(views) => return views.first().map_or(0, view_category),
        View::Root(_) | View::AgeBucket(_) => None,
    };
    c.map_or(0, |c| c as u8)
}

/// Which of a category's three tones a block takes (mockup `colorOf`): 2 for
/// a "N more" block and for the grey categories (Other, Other accounts,
/// Unattributed); 0 at a lens root; else the sibling index modulo 3.
pub(crate) fn tone(root: bool, sibling: usize, category: u8, more: bool) -> u8 {
    let grey = [
        Category::Other as u8,
        Category::OtherAccounts as u8,
        Category::Unattributed as u8,
    ];
    if more || grey.contains(&category) {
        2
    } else if root {
        0
    } else {
        (sibling % 3) as u8
    }
}

/// The inspector's line under the safety tag (mockup `detail`).
fn safety_line(level: Option<Safety>, bytes: u64, only_itself: bool) -> String {
    match level {
        Some(Safety::Safe) => format!("{} safe to remove", fmt_bytes(bytes)),
        Some(Safety::Protected) if only_itself => ONLY_INSIDE_LINE.into(),
        Some(Safety::Protected) => "Grain never touches this".into(),
        Some(Safety::Managed) => "Frees itself when needed".into(),
        Some(Safety::Review) => "Look before removing".into(),
        None => String::new(),
    }
}

/// The safety line of a folder protected only as itself (the home folder).
const ONLY_INSIDE_LINE: &str = "Only items inside can be removed";

/// The inspector's line for Unattributed, in place of a safety line: it has
/// no level (it isn't purgeable and doesn't free itself).
pub(crate) const UNATTRIBUTED_LINE: &str =
    "Space in use that the scan couldn't attribute to files \
     (local snapshots, folders macOS doesn't let apps read, changes since the last scan).";

/// Why Grain won't remove `id`: a Photos library or anything inside one,
/// anything else protected, and what macOS manages (the list's lock
/// tooltip, the gallery's one-line reason). `None` when it may be removed.
fn lock_reason(index: &grain_core::index::Index, id: NodeId) -> Option<String> {
    let node = index.try_node(id)?;
    match Safety::from_u8(node.safety) {
        Some(Safety::Protected) if checked::in_photos_library(index, id) => Some(
            "This is a Photos library. Manage it in Photos; Grain never removes items inside it.".into(),
        ),
        Some(Safety::Protected) if checked::protects_only_itself(index, id) => Some(
            "Grain never moves this folder itself; the items inside can be removed one by one.".into(),
        ),
        Some(Safety::Protected) => Some("Protected by macOS. Grain never touches it.".into()),
        Some(Safety::Managed) => Some(
            "macOS manages this and frees it on its own when it needs the space. Grain never removes it."
                .into(),
        ),
        _ => None,
    }
}

/// The key a Type root block keeps across rescans: `1000 + category` for
/// the levels that stand for a category.
fn root_key(v: &View) -> Option<u64> {
    let c = match v {
        View::Category(c) => *c,
        View::MacOs => Category::MacOS,
        View::SyntheticLeaf(Synthetic::Unattributed) => Category::Unattributed,
        _ => return None,
    };
    Some(CATEGORY_KEY + u64::from(c as u8))
}

/// Run `f` over the current generation, read-locked.
pub(crate) fn with_cx<T>(
    shared: &Shared,
    f: impl FnOnce(&Cx) -> Result<T, FfiError>,
) -> Result<T, FfiError> {
    let loaded = shared.current()?;
    let content = read(&loaded.content);
    let cx = Cx::new(shared, &loaded, &content);
    f(&cx)
}

fn layout(shared: &Arc<Shared>, req: LayoutRequest) -> Result<Vec<MapBlock>, FfiError> {
    let loaded = shared.current()?;
    let blocks = {
        let content = read(&loaded.content);
        let cx = Cx::new(shared, &loaded, &content);
        layout_in(&cx, &req)?
    };
    prefetch(shared, &loaded, req.view, &blocks);
    Ok(blocks)
}

fn layout_in(cx: &Cx, req: &LayoutRequest) -> Result<Vec<MapBlock>, FfiError> {
    let view = cx.level(req.view)?;
    let level = cx.loaded.entries(&cx.ctx, cx.content.version, &view);
    let entries = &level.entries;
    let filter = Filter::from(req.filter);
    let root = matches!(view, View::Root(_));
    let type_root = view == View::Root(lens::Lens::Type);
    let disk = &cx.content.disk;
    let items: Vec<Item> = entries
        .iter()
        .enumerate()
        .map(|(i, e)| Item {
            key: i as u32,
            value: e.bytes,
        })
        .collect();
    let opts = LayoutOptions {
        w: req.w,
        h: req.h,
        free: (root && req.show_free).then_some(disk.free),
        total: disk.capacity,
        gutter: GUTTER,
    };
    warm_safety(cx, entries);
    let passes = |e: &Entry| filter.is_any() || lens::matches(&cx.ctx, &filter, e);
    let mut out = Vec::new();
    for b in treemap::layout(&items, &opts) {
        let rect = b.rect;
        let block = match b.kind {
            BlockKind::Item(k) => {
                let Some(e) = entries.get(k as usize) else {
                    continue;
                };
                let view = cx.entry_view_id(e);
                let category = cx.category(e);
                let key = match (&e.view, e.node) {
                    (Some(v), _) if type_root => root_key(v).unwrap_or(view),
                    (_, Some(id)) if view == 0 => FILE_KEY + u64::from(id.0),
                    _ => view,
                };
                MapBlock {
                    key,
                    view,
                    node: e.node.map(|id| cx.node_ref(id)),
                    kind: MapBlockKind::Item,
                    x: rect.x,
                    y: rect.y,
                    w: rect.w,
                    h: rect.h,
                    bytes: b.real_value,
                    name: e.name.clone(),
                    context: e.context.clone(),
                    category,
                    tone: tone(root, k as usize, category, false),
                    age_bucket: cx.age(e),
                    safety: cx.safety(e),
                    matches: passes(e),
                    locked: cx.locked(e),
                    opens_files: cx.opens_files(e),
                    has_children: entry_has_children(&cx.content.index, e),
                    fixed_path: e
                        .view
                        .as_ref()
                        .and_then(grain_core::lens::inspect::fixed_path)
                        .map(Into::into),
                }
            }
            BlockKind::More { keys, value } => {
                let merged: Vec<&Entry> = keys
                    .iter()
                    .filter_map(|&k| entries.get(k as usize))
                    .collect();
                let views: Vec<View> = merged.iter().filter_map(|e| as_view(e)).collect();
                let Some(first) = merged.first() else {
                    continue;
                };
                let more = View::More(views);
                let view = cx.view_id(&more);
                let category = cx.category(first);
                MapBlock {
                    key: view,
                    view,
                    node: None,
                    kind: MapBlockKind::More {
                        count: merged.len() as u32,
                    },
                    x: rect.x,
                    y: rect.y,
                    w: rect.w,
                    h: rect.h,
                    bytes: value,
                    name: format!("{} more", merged.len()),
                    context: None,
                    category,
                    tone: tone(root, 0, category, true),
                    age_bucket: cx.age(first),
                    safety: cx.safety(first),
                    matches: merged.iter().any(|e| passes(e)),
                    locked: false,
                    opens_files: false,
                    has_children: true,
                    fixed_path: grain_core::lens::inspect::fixed_path(&more).map(Into::into),
                }
            }
            BlockKind::Free => MapBlock {
                key: FREE_VIEW,
                view: FREE_VIEW,
                node: None,
                kind: MapBlockKind::Free,
                x: rect.x,
                y: rect.y,
                w: rect.w,
                h: rect.h,
                bytes: b.real_value,
                name: "Free".into(),
                context: None,
                category: 0,
                tone: 0,
                age_bucket: 0,
                safety: 0,
                matches: true,
                locked: false,
                opens_files: false,
                has_children: false,
                fixed_path: None,
            },
        };
        out.push(block);
    }
    Ok(out)
}

/// Compute the safety of `entries`' virtual levels. Each lists its level
/// for the largest child (a projection from the index's file table, a
/// fraction of a millisecond to a few on a whole disk) and is cached per
/// index, so this costs once per index. Not on rayon's pool: right after a
/// load the name index builds on every pool thread, and a layout waiting for
/// a free one took up to 30 ms with nothing to compute (bug 11). Many
/// levels (a category of many groups) are split over a few scoped threads,
/// run at this thread's QoS (the app's engine queue is user-initiated).
fn warm_safety(cx: &Cx, entries: &[Entry]) {
    let cold: Vec<&Entry> = entries
        .iter()
        .filter(|e| e.node.is_none() && !safety_known(&cx.ctx, e))
        .collect();
    if cold.len() <= WARM_ALONE {
        for e in cold {
            safety_of(&cx.ctx, e);
        }
        return;
    }
    let chunk = cold.len().div_ceil(WARM_THREADS);
    let qos = grain_core::qos::current();
    std::thread::scope(|scope| {
        let mut chunks = cold.chunks(chunk);
        let mine = chunks.next();
        for part in chunks {
            let ctx = &cx.ctx;
            scope.spawn(move || {
                qos.apply();
                for e in part {
                    safety_of(ctx, e);
                }
            });
        }
        for e in mine.into_iter().flatten() {
            safety_of(&cx.ctx, e);
        }
    });
}

/// Up to this many cold virtual levels are warmed on the calling thread.
const WARM_ALONE: usize = 4;
/// The threads [`warm_safety`] uses for more, the calling one included.
const WARM_THREADS: usize = 4;

/// `e` as a view a "N more" block can hold: its level, or for a file the
/// file seen whole (its bytes in any scope it is listed in are all of it).
fn as_view(e: &Entry) -> Option<View> {
    match (&e.view, e.node) {
        (Some(v), _) => Some(v.clone()),
        (None, Some(node)) => Some(View::Folder {
            node,
            scope: Scope::all(),
        }),
        (None, None) => None,
    }
}

/// After a layout, fill the detail cache for the level itself (the
/// inspector shows it when the pointer leaves the map), the entries and
/// detail caches for its largest zoomable blocks, and last the Type root's
/// entries and safety levels (so zooming out after a trash finds them), in
/// the background, so a zoom or a hover finds them. One thread per
/// generation at a time; a newer layout replaces the queue.
fn prefetch(shared: &Arc<Shared>, loaded: &Arc<Loaded>, level: u64, blocks: &[MapBlock]) {
    let largest = blocks
        .iter()
        .filter(|b| {
            b.view >= FIRST_VIEW && matches!(b.kind, MapBlockKind::Item | MapBlockKind::More { .. })
        })
        .take(PREFETCHED)
        .map(|b| b.view);
    let type_root = crate::engine::root_view_id(lens::Lens::Type);
    let views: Vec<u64> = std::iter::once(level)
        .chain(largest)
        .chain((level != type_root).then_some(type_root))
        .collect();
    let mut queue = lock(&loaded.prefetch);
    queue.pending = Some(views);
    if queue.running {
        return;
    }
    queue.running = true;
    drop(queue);
    let (shared, worker) = (Arc::clone(shared), Arc::clone(loaded));
    let started = spawn_named("grain-prefetch", move || prefetch_loop(&shared, &worker));
    if started.is_err() {
        lock(&loaded.prefetch).running = false;
    }
}

fn prefetch_loop(shared: &Shared, loaded: &Loaded) {
    loop {
        let views = {
            let mut queue = lock(&loaded.prefetch);
            match queue.pending.take() {
                Some(v) => v,
                None => {
                    queue.running = false;
                    return;
                }
            }
        };
        for id in views {
            if lock(&loaded.prefetch).pending.is_some() {
                break;
            }
            // Each item takes the read lock on its own, so a writer waits for
            // one item at most.
            let _ = guard_ffi(AssertUnwindSafe(|| {
                let content = read(&loaded.content);
                let cx = Cx::new(shared, loaded, &content);
                let view = loaded.view(id)?;
                let level = loaded.entries(&cx.ctx, content.version, &view);
                warm_safety(&cx, &level.entries);
                cx.detail(id, &view);
                Ok(())
            }));
        }
    }
}

/// Level `view` sorted and filtered, from the sorted-list cache when it is
/// there (the list's pages and `index_in_level` share it).
fn sorted_list(
    cx: &Cx,
    view: u64,
    sort: SortBy,
    descending: bool,
    filter: FilterSpec,
) -> Result<Arc<Vec<Entry>>, FfiError> {
    let level = cx.level(view)?;
    let filter = Filter::from(filter);
    let by = pages::SortBy::from(sort);
    let key = (cx.content.version, view, by, descending, filter);
    let cached = lock(&cx.loaded.caches.sorted).get(&key);
    Ok(match cached {
        Some(list) => list,
        None => {
            let mut list = pages::sorted(&cx.ctx, &level, by, descending, &filter);
            // The core sorts virtual rows' items as 0; order them by the
            // count the Items column shows. Stable, so ties keep the core's
            // name order.
            if by == pages::SortBy::Items && list.iter().any(|e| e.node.is_none()) {
                let mut keyed: Vec<(u64, Entry)> = list
                    .iter()
                    .map(|e| (cx.entry_items(e), e.clone()))
                    .collect();
                if descending {
                    keyed.sort_by_key(|a| std::cmp::Reverse(a.0));
                } else {
                    keyed.sort_by_key(|a| a.0);
                }
                list = Arc::new(keyed.into_iter().map(|(_, e)| e).collect());
            }
            lock(&cx.loaded.caches.sorted).put(key, Arc::clone(&list));
            list
        }
    })
}

fn children(shared: &Shared, req: ChildrenRequest) -> Result<ChildPage, FfiError> {
    with_cx(shared, |cx| {
        let list = sorted_list(cx, req.view, req.sort, req.descending, req.filter)?;
        let window = pages::page(&cx.ctx, &list, req.offset as usize, req.limit as usize);
        let rows = window.iter().map(|e| row(cx, e)).collect();
        Ok(ChildPage {
            total: u32::try_from(list.len()).unwrap_or(u32::MAX),
            rows,
            // Over the (filtered) list: cheap, and the same as the level's
            // own when no filter is set.
            opens_files: !list.is_empty() && list.iter().all(|e| e.view.is_none()),
        })
    })
}

fn row(cx: &Cx, e: &Entry) -> ChildRow {
    let index = &cx.content.index;
    let facts = e.node.and_then(|id| checked::facts(index, id));
    let locked = facts.is_some_and(|f| f.locked);
    ChildRow {
        view: cx.entry_view_id(e),
        node: e.node.map(|id| cx.node_ref(id)),
        name: e.name.clone(),
        context: e.context.clone(),
        bytes: e.bytes,
        reclaimable: e.node.map_or(0, |id| checked::reclaimable(index, id)),
        items: cx.entry_items(e),
        modified: e.node.map_or(0, |id| cx.ctx.derived.newest(id)),
        category: cx.category(e),
        safety: cx.safety(e),
        is_dir: facts.map_or(e.node.is_none(), |f| f.is_dir),
        has_children: entry_has_children(index, e),
        locked,
        lock_reason: e.node.and_then(|id| lock_reason(index, id)),
    }
}

#[uniffi::export]
impl Engine {
    /// The fixed view id of a lens root: 10, 11, 12.
    pub fn root_view(&self, lens: Lens) -> Result<u64, FfiError> {
        guard_ffi(|| Ok(crate::engine::root_view_id(lens.into())))
    }

    /// Lay out level `req.view` in a `w × h` canvas, largest block first and
    /// the free strip (a lens root with `show_free`) last; then prefetch the
    /// largest blocks' levels and details in the background.
    pub fn layout(&self, req: LayoutRequest) -> Result<Vec<MapBlock>, FfiError> {
        guard_ffi(AssertUnwindSafe(|| layout(&self.shared, req)))
    }

    /// A page of level `req.view` as a sorted, filtered list. The sorted
    /// list is cached (four of them), so the next pages cost a copy.
    pub fn children(&self, req: ChildrenRequest) -> Result<ChildPage, FfiError> {
        guard_ffi(AssertUnwindSafe(|| children(&self.shared, req)))
    }

    /// The row index of `req.node` in level `req.view` sorted and filtered
    /// the way the list shows it; `None` when the level doesn't list it
    /// (another level's item, or filtered out). `Changed` for a ref of
    /// another generation.
    pub fn index_in_level(&self, req: RowIndexRequest) -> Result<Option<u32>, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            with_cx(&self.shared, |cx| {
                let id = cx.resolve(req.node)?;
                let list = sorted_list(cx, req.view, req.sort, req.descending, req.filter)?;
                Ok(list
                    .iter()
                    .position(|e| e.node == Some(id))
                    .map(|i| u32::try_from(i).unwrap_or(u32::MAX)))
            })
        }))
    }

    /// The inspector's detail of level `view`.
    pub fn inspect(&self, view: u64) -> Result<Detail, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            with_cx(&self.shared, |cx| {
                let v = cx.level(view)?;
                Ok(cx.detail(view, &v))
            })
        }))
    }

    /// The inspector's detail of an item (a file, or a folder seen whole).
    pub fn inspect_node(&self, node: NodeRef) -> Result<Detail, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            with_cx(&self.shared, |cx| {
                let id = cx.resolve(node)?;
                Ok(cx.node_detail(id))
            })
        }))
    }

    /// The real path of `node` (Reveal in Finder). Read-only: it reads the
    /// index, not the disk. `Changed` for a ref of another generation,
    /// `NotFound` when the node is gone, `Io` when the path isn't UTF-8 (a
    /// lossy path could name another item).
    pub fn node_path(&self, node: NodeRef) -> Result<String, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            with_cx(&self.shared, |cx| {
                let id = cx.resolve(node)?;
                let path = checked::real_path(&cx.content.index, id).ok_or_else(FfiError::gone)?;
                path.into_os_string()
                    .into_string()
                    .map_err(|p| FfiError::Io {
                        path: p.to_string_lossy().into_owned(),
                        message: "the path is not valid UTF-8".into(),
                    })
            })
        }))
    }

    /// Whether the "N more" level `more` holds level `view`.
    pub fn more_contains(&self, more: u64, view: u64) -> Result<bool, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            let loaded = self.shared.current()?;
            let (more, view) = (loaded.view(more)?, loaded.view(view)?);
            Ok(matches!(more, View::More(views) if views.contains(&view)))
        }))
    }

    /// Whether the "N more" level `more` holds item `node` (a file, or a
    /// folder, merged into it): fly-to's last step, when the level that
    /// lists the item folded it into its "N more" block. `Changed` for a
    /// ref of another generation.
    pub fn more_contains_node(&self, more: u64, node: NodeRef) -> Result<bool, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            with_cx(&self.shared, |cx| {
                let id = cx.resolve(node)?;
                Ok(match cx.loaded.view(more)? {
                    // An app matches by the node it is known by: only a
                    // one-unit app is an item (its block's node is that
                    // unit, which is also its key). A multi-part app is no
                    // item, so never the target here; fly-to passes it as a
                    // level of the chain (`apps::chain_below`), which
                    // `more_contains` finds by view (final review 2, M10).
                    View::More(views) => views.iter().any(|v| {
                        matches!(v, View::Folder { node, .. } | View::Owner(Owner::App(node)) if *node == id)
                    }),
                    _ => false,
                })
            })
        }))
    }

    /// The levels from the Type root down to the one that lists `node`
    /// (fly-to), as view ids.
    pub fn path_to(&self, node: NodeRef) -> Result<Vec<u64>, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            with_cx(&self.shared, |cx| {
                let id = cx.resolve(node)?;
                let chain = core_inspect::path_to(&cx.ctx, id);
                Ok(chain.iter().map(|v| cx.view_id(v)).collect())
            })
        }))
    }

    /// Heap bytes the current generation holds; zeros before the first load.
    pub fn memory_report(&self) -> Result<MemoryReport, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            let Some(loaded) = self.shared.loaded() else {
                return Ok(MemoryReport {
                    index_bytes: 0,
                    search_bytes: 0,
                    derived_bytes: 0,
                    projection_bytes: 0,
                });
            };
            let search = read(&loaded.search).as_ref().map_or(0, |s| s.heap_bytes());
            let content = read(&loaded.content);
            Ok(MemoryReport {
                index_bytes: content.index.heap_bytes() as u64,
                search_bytes: search as u64,
                derived_bytes: content.derived.heap_bytes() as u64,
                projection_bytes: (loaded.projections.heap_bytes() + loaded.caches.heap_bytes())
                    as u64,
            })
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tones_follow_the_mockup() {
        let videos = Category::Videos as u8;
        assert_eq!(tone(true, 5, videos, false), 0);
        assert_eq!(tone(false, 0, videos, false), 0);
        assert_eq!(tone(false, 4, videos, false), 1);
        assert_eq!(tone(false, 5, videos, false), 2);
        assert_eq!(tone(true, 0, videos, true), 2);
        for grey in [
            Category::Other,
            Category::OtherAccounts,
            Category::Unattributed,
        ] {
            assert_eq!(tone(true, 0, grey as u8, false), 2);
            assert_eq!(tone(false, 1, grey as u8, false), 2);
        }
    }

    #[test]
    fn safety_lines_are_the_mockups() {
        assert_eq!(
            safety_line(Some(Safety::Safe), 4_800_000_000, false),
            "4.8 GB safe to remove"
        );
        assert_eq!(
            safety_line(Some(Safety::Protected), 1, false),
            "Grain never touches this"
        );
        // Hand check bug 9: the home folder is protected only as itself.
        assert_eq!(
            safety_line(Some(Safety::Protected), 1, true),
            "Only items inside can be removed"
        );
        assert_eq!(
            safety_line(Some(Safety::Managed), 1, false),
            "Frees itself when needed"
        );
        assert_eq!(
            safety_line(Some(Safety::Review), 1, true),
            "Look before removing"
        );
        assert_eq!(safety_line(None, 1, false), "");
    }

    /// Hand check bug 9: no lock on a folder protected only as itself (the
    /// home folder), and its protected children show their own.
    #[test]
    fn locks_skip_folders_protected_only_as_themselves() {
        use crate::checked::locks;
        // The topmost protected item locks (/System under /).
        assert!(locks(true, false, false));
        // The home folder: protected, but only as itself.
        assert!(!locks(true, true, false));
        // Inside a folder that locks what it holds: no second lock.
        assert!(!locks(true, false, true));
        assert!(!locks(false, false, false));
    }

    #[test]
    fn root_keys_stand_for_categories() {
        assert_eq!(root_key(&View::Category(Category::Videos)), Some(1001));
        assert_eq!(root_key(&View::MacOs), Some(1010));
        assert_eq!(
            root_key(&View::SyntheticLeaf(Synthetic::Unattributed)),
            Some(1017)
        );
        assert_eq!(root_key(&View::Root(lens::Lens::Type)), None);
    }
}
