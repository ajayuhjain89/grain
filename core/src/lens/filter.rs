//! Filters: which entries of a level match (the map dims the rest, the list
//! hides them).

use super::projection::contained_categories;
use super::{
    category_bit, list, owner_scope, Entry, LensCtx, Names, Owner, Synthetic, View, MONTH_SECS,
};
use crate::classify::Category;
use crate::index::NodeId;
use crate::safety::Safety;

/// What the filter popover asks for. Every field's zero value means "any".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Filter {
    /// At least this many bytes (the entry's, so a scope's bytes in a scope).
    pub min_bytes: u64,
    /// Nothing below modified in the last this many months
    /// ([`MONTH_SECS`] each).
    pub not_modified_months: u32,
    /// Allowed safety levels: bit `1 << level` (bit 1 Safe, 2 Review,
    /// 3 Managed, 4 Protected).
    pub safety_mask: u8,
    /// Allowed categories: bit [`Category::index`].
    pub category_mask: u32,
    /// Hide what Grain never removes: Protected, and Managed (design §23).
    pub hide_protected: bool,
}

impl Filter {
    /// Whether every entry matches.
    pub fn is_any(&self) -> bool {
        *self == Filter::default()
    }
}

/// Whether `e` passes every test of `f`:
///
/// - **size:** `e.bytes` is at least `min_bytes`;
/// - **age:** for a node, its newest mtime ([`crate::index::derived::Derived`])
///   is at least `not_modified_months` before `ctx.now`; a virtual entry
///   passes;
/// - **category:** a file's category; for a folder, the categories of the
///   files with bytes below it (in a scope, only the scope's); a virtual
///   entry's categories: one of them is in `category_mask`;
/// - **safety:** a node's `Node.safety`; a virtual entry takes its largest
///   child's, down to the first node (its largest frontier child). macOS
///   volumes are Protected, swap Managed; Unattributed has no level. An
///   entry without a level fails a set `safety_mask` and is not hidden by
///   `hide_protected`.
pub fn matches(ctx: &LensCtx, f: &Filter, e: &Entry) -> bool {
    if e.bytes < f.min_bytes {
        return false;
    }
    if f.not_modified_months > 0 {
        if let Some(id) = e.node {
            let span = i64::from(f.not_modified_months).saturating_mul(MONTH_SECS);
            if ctx.derived.newest(id) > ctx.now.saturating_sub(span) {
                return false;
            }
        }
    }
    if f.category_mask != 0 && entry_categories(ctx, e) & f.category_mask == 0 {
        return false;
    }
    if f.safety_mask != 0 || f.hide_protected {
        let level = entry_safety(ctx, e);
        if f.hide_protected && matches!(level, Some(Safety::Protected | Safety::Managed)) {
            return false;
        }
        if f.safety_mask != 0 && !level.is_some_and(|s| f.safety_mask & (1 << s as u8) != 0) {
            return false;
        }
    }
    true
}

/// Every category bit.
const ALL_CATEGORIES: u32 = (1 << 17) - 1;

/// The categories `e` holds, as a mask (bit [`Category::index`]): a file's
/// own; for a folder, those of the files with bytes below it
/// ([`contained_categories`]), within its scope's categories when it has
/// one, so a plain folder (category Other) holding PDFs passes a Documents
/// chip; for a virtual level, its view's.
pub(crate) fn entry_categories(ctx: &LensCtx, e: &Entry) -> u32 {
    let Some(id) = e.node else {
        return e.view.as_ref().map_or(0, view_categories);
    };
    let Some(node) = ctx.index.try_node(id) else {
        return 0;
    };
    if !node.is_dir() {
        return Category::from_u8(node.category).map_or(0, category_bit);
    }
    let below = contained_categories(ctx)
        .get(id.index())
        .copied()
        .unwrap_or(0);
    match &e.view {
        Some(View::Folder { scope, .. }) if !scope.is_all() => below & scope.category_mask(),
        _ => below,
    }
}

fn view_categories(v: &View) -> u32 {
    match v {
        View::Category(c) | View::Group(c, _) | View::AgeCategory(_, c) => category_bit(*c),
        View::Owner(Owner::App(_) | Owner::OtherApps) | View::AppData(_) => {
            category_bit(Category::Apps)
        }
        View::Owner(o) => owner_scope(o).map_or(0, |s| s.category_mask()),
        View::Root(_) | View::AgeBucket(_) => ALL_CATEGORIES,
        View::MacOs | View::SyntheticLeaf(Synthetic::Volume(_)) => category_bit(Category::MacOS),
        View::SyntheticLeaf(Synthetic::Vm) => category_bit(Category::SystemInternals),
        View::SyntheticLeaf(Synthetic::Unattributed) => category_bit(Category::Unattributed),
        View::Folder { scope, .. } => scope.category_mask(),
        View::More(views) => views.iter().fold(0, |m, v| m | view_categories(v)),
    }
}

/// `e`'s safety level, as the safety filter reads it: see [`matches`].
pub fn safety_of(ctx: &LensCtx, e: &Entry) -> Option<Safety> {
    entry_safety(ctx, e)
}

/// Whether [`safety_of`] `e` is known without listing a level: a node's,
/// a synthetic leaf's, a folder's, or a virtual level's already cached.
pub fn safety_known(ctx: &LensCtx, e: &Entry) -> bool {
    match (e.node, &e.view) {
        (Some(_), _) | (None, None) => true,
        (None, Some(v)) => match v {
            View::MacOs
            | View::SyntheticLeaf(_)
            | View::Folder { .. }
            | View::Owner(Owner::App(_)) => true,
            _ => ctx.cache.safety_of(v).is_some(),
        },
    }
}

/// `e`'s safety level: its node's, else its view's ([`view_safety`]).
pub(crate) fn entry_safety(ctx: &LensCtx, e: &Entry) -> Option<Safety> {
    match (e.node, &e.view) {
        (Some(id), _) => ctx
            .index
            .try_node(id)
            .and_then(|n| Safety::from_u8(n.safety)),
        (None, Some(v)) => view_safety(ctx, v, 0),
        (None, None) => None,
    }
}

#[cfg(test)]
thread_local! {
    /// How many times [`view_safety`] listed a level to find its largest
    /// child, on this thread.
    pub(crate) static SAFETY_PASSES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How deep [`view_safety`] looks for a node: Category › Group › frontier is
/// three levels.
const SAFETY_DEPTH: usize = 6;

/// A virtual view's safety: that of its largest child, recursively, until a
/// node; the synthetic leaves have fixed levels. Each level's answer is
/// cached in `ctx.cache` (finding the largest child lists the level, one
/// projection), so a filter at the root costs one list per category once
/// per index, not per call.
pub(crate) fn view_safety(ctx: &LensCtx, v: &View, depth: usize) -> Option<Safety> {
    match v {
        View::MacOs | View::SyntheticLeaf(Synthetic::Volume(_)) => Some(Safety::Protected),
        View::SyntheticLeaf(Synthetic::Vm) => Some(Safety::Managed),
        // Space no file accounts for (snapshots, unreadable folders):
        // neither something macOS manages nor something to remove, so it
        // has no level (neutral in the Safety colours, no tag in the list).
        View::SyntheticLeaf(Synthetic::Unattributed) => None,
        View::Folder { node, .. } => ctx
            .index
            .try_node(*node)
            .and_then(|n| Safety::from_u8(n.safety)),
        View::Owner(Owner::App(id)) => {
            // Every unit counts, not only the bundle the app is known by:
            // its largest unit's level, as other virtual levels take their
            // largest child's (the app set is cached, so this stays known
            // without listing a level).
            let set = super::apps::app_set(&super::Sums::new(ctx));
            let unit = set.group(*id).map_or(*id, |g| {
                g.members()
                    .fold(None, |best: Option<(NodeId, u64)>, (m, b)| match best {
                        Some((_, bb)) if bb >= b => best,
                        _ => Some((m, b)),
                    })
                    .map_or(*id, |(m, _)| m)
            });
            ctx.index
                .try_node(unit)
                .and_then(|n| Safety::from_u8(n.safety))
        }
        _ if depth >= SAFETY_DEPTH => None,
        _ => {
            if let Some(hit) = ctx.cache.safety_of(v) {
                return hit;
            }
            #[cfg(test)]
            SAFETY_PASSES.with(|c| c.set(c.get() + 1));
            let largest = list(ctx, v, Names::Defer).entries.into_iter().next();
            let level = largest.and_then(|largest| match (largest.node, &largest.view) {
                (Some(_), _) => entry_safety(ctx, &largest),
                (None, Some(inner)) => view_safety(ctx, inner, depth + 1),
                (None, None) => None,
            });
            ctx.cache.put_safety(v.clone(), level);
            level
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lens::testing::*;
    use crate::lens::{children, Entry, Lens, View};

    const MONTH: i64 = crate::lens::MONTH_SECS;

    /// Files of each safety level and several ages.
    fn world() -> World {
        let mut t = Tree::new();
        t.file_at("Users/me/Stuff/big.mov", 5 * MB, NOW - 24 * MONTH);
        t.file_at("Users/me/Stuff/small.pdf", MB, NOW);
        t.file_at("Users/me/.npm/_cacache/cache.bin", 3 * MB, NOW - 4 * MONTH);
        t.package("Users/me/Pictures/Lib.photoslibrary");
        t.file("Users/me/Pictures/Lib.photoslibrary/x.heic", 2 * MB);
        t.file("private/var/vm/sleepimage", 4 * MB);
        World::new(t.finish())
    }

    fn file(w: &World, path: &str) -> Entry {
        let id = w.id(path);
        Entry {
            view: None,
            node: Some(id),
            bytes: w.index.node(id).allocated,
            name: path.rsplit('/').next().unwrap().into(),
            context: None,
        }
    }

    fn root_entry(w: &World, view: View) -> Entry {
        children(&w.ctx(), &View::Root(Lens::Type))
            .entries
            .into_iter()
            .find(|e| e.view.as_ref() == Some(&view))
            .unwrap_or_else(|| panic!("no {view:?} at the root"))
    }

    const SAFE: u8 = 1 << 1;
    const REVIEW: u8 = 1 << 2;
    const MANAGED: u8 = 1 << 3;
    const PROTECTED: u8 = 1 << 4;

    #[test]
    fn filter_truth_table() {
        let w = world();
        let ctx = w.ctx();
        let big = file(&w, "/Users/me/Stuff/big.mov");
        let small = file(&w, "/Users/me/Stuff/small.pdf");
        let cache = file(&w, "/Users/me/.npm/_cacache/cache.bin");
        let heic = file(&w, "/Users/me/Pictures/Lib.photoslibrary/x.heic");
        let swap = file(&w, "/private/var/vm/sleepimage");
        let videos = root_entry(&w, View::Category(Category::Videos));
        let documents = root_entry(&w, View::Category(Category::Documents));
        let all = [&big, &small, &cache, &heic, &swap, &videos, &documents];
        let pass = |f: &Filter| -> Vec<bool> { all.iter().map(|e| matches(&ctx, f, e)).collect() };
        let t = true;
        let f = false;

        // Nothing set: everything passes.
        assert_eq!(pass(&Filter::default()), [t, t, t, t, t, t, t]);
        // Size alone: the entry's bytes.
        let size = |min_bytes| Filter {
            min_bytes,
            ..Filter::default()
        };
        assert_eq!(pass(&size(2 * MB)), [t, f, t, t, t, t, f]);
        assert_eq!(pass(&size(6 * MB)), [f, f, f, f, f, f, f]);
        // Age alone: the newest mtime; virtual entries always pass.
        let age = |not_modified_months| Filter {
            not_modified_months,
            ..Filter::default()
        };
        assert_eq!(pass(&age(12)), [t, f, f, f, f, t, t]);
        assert_eq!(pass(&age(3)), [t, f, t, f, f, t, t]);
        assert_eq!(pass(&age(24)), [t, f, f, f, f, t, t]);
        assert_eq!(pass(&age(25)), [f, f, f, f, f, t, t]);
        // Safety alone; a category takes its largest frontier child's level.
        let safety = |safety_mask| Filter {
            safety_mask,
            ..Filter::default()
        };
        assert_eq!(pass(&safety(SAFE)), [f, f, t, f, f, f, f]);
        assert_eq!(pass(&safety(REVIEW)), [t, t, f, f, f, t, t]);
        assert_eq!(pass(&safety(MANAGED)), [f, f, f, f, t, f, f]);
        assert_eq!(pass(&safety(PROTECTED)), [f, f, f, t, f, f, f]);
        assert_eq!(pass(&safety(SAFE | PROTECTED)), [f, f, t, t, f, f, f]);
        // Category alone.
        let category = |category_mask| Filter {
            category_mask,
            ..Filter::default()
        };
        let bit = |c: Category| 1u32 << c.index();
        assert_eq!(
            pass(&category(bit(Category::Videos))),
            [t, f, f, f, f, t, f]
        );
        assert_eq!(
            pass(&category(
                bit(Category::Documents) | bit(Category::Developer)
            )),
            [f, t, t, f, f, f, t]
        );
        // Combined: every test must pass.
        let combined = Filter {
            min_bytes: 2 * MB,
            not_modified_months: 12,
            safety_mask: REVIEW,
            category_mask: bit(Category::Videos) | bit(Category::Documents),
            hide_protected: false,
        };
        assert_eq!(pass(&combined), [t, f, f, f, f, t, f]);
        let combined = Filter {
            safety_mask: SAFE | REVIEW,
            category_mask: bit(Category::Developer) | bit(Category::Documents),
            ..combined
        };
        assert_eq!(pass(&combined), [f, f, f, f, f, f, f]);
        assert_eq!(
            pass(&Filter {
                not_modified_months: 3,
                ..combined
            }),
            [f, f, t, f, f, f, f]
        );
    }

    #[test]
    fn category_chip_keeps_folders_that_hold_the_category() {
        let mut t = Tree::new();
        t.file("Users/me/Documents/report.pdf", MB);
        t.file("Users/me/Documents/deep/more.pdf", MB);
        t.file("Users/me/Clips/a.mov", 2 * MB);
        t.file("Users/me/Mixed/b.pdf", MB);
        t.file("Users/me/Mixed/c.mov", MB);
        t.file("Users/me/Empty/zero.pdf", 0);
        t.file("Users/me/Empty/d.mov", MB);
        t.file("Users/me/loose.pdf", MB);
        let w = World::new(t.finish());
        let ctx = w.ctx();
        let bit = |c: Category| 1u32 << c.index();
        // The folders themselves are plain folders, not Documents.
        let docs = w.id("/Users/me/Documents");
        assert_ne!(
            Category::from_u8(w.index.node(docs).category),
            Some(Category::Documents)
        );
        let me = w.folder("/Users/me", crate::lens::Scope::all());
        let entries = children(&ctx, &me).entries;
        let passing = |mask: u32| -> Vec<String> {
            let f = Filter {
                category_mask: mask,
                ..Filter::default()
            };
            let mut names: Vec<String> = entries
                .iter()
                .filter(|e| matches(&ctx, &f, e))
                .map(|e| e.name.clone())
                .collect();
            names.sort();
            names
        };
        // A folder passes when it holds bytes of the category; a zero-byte
        // file holds none. A file passes by its own category.
        assert_eq!(
            passing(bit(Category::Documents)),
            ["Documents", "Mixed", "loose.pdf"]
        );
        assert_eq!(passing(bit(Category::Videos)), ["Clips", "Empty", "Mixed"]);
        assert!(passing(bit(Category::Audio)).is_empty());
        // In a scope, only the scope's categories count.
        let videos = w.folder("/Users/me", crate::lens::Scope::category(Category::Videos));
        let scoped = children(&ctx, &videos).entries;
        let mixed = scoped.iter().find(|e| e.name == "Mixed").unwrap();
        let only = |c: Category| Filter {
            category_mask: bit(c),
            ..Filter::default()
        };
        assert!(matches(&ctx, &only(Category::Videos), mixed));
        assert!(!matches(&ctx, &only(Category::Documents), mixed));
    }

    #[test]
    fn virtual_safety_is_computed_once_per_cache() {
        let w = world();
        let ctx = w.ctx();
        let videos = root_entry(&w, View::Category(Category::Videos));
        let review = Filter {
            safety_mask: REVIEW,
            ..Filter::default()
        };
        let before = SAFETY_PASSES.with(|c| c.get());
        assert!(matches(&ctx, &review, &videos));
        let first = SAFETY_PASSES.with(|c| c.get()) - before;
        assert!(first > 0);
        for _ in 0..3 {
            assert!(matches(&ctx, &review, &videos));
        }
        assert_eq!(SAFETY_PASSES.with(|c| c.get()) - before, first);
        // Clearing the cache (the index changed) computes it again.
        w.cache.clear();
        assert!(matches(&ctx, &review, &videos));
        assert_eq!(SAFETY_PASSES.with(|c| c.get()) - before, 2 * first);
    }

    #[test]
    fn alternating_root_categories_never_recompute_safety() {
        // More categories than the projection cache keeps (2): before the
        // per-level cache, going back and forth recomputed each one.
        let w = world();
        let ctx = w.ctx();
        let roots: Vec<Entry> = children(&ctx, &View::Root(Lens::Type))
            .entries
            .into_iter()
            .filter(|e| matches!(e.view, Some(View::Category(_))))
            .collect();
        assert!(roots.len() > 2, "{} categories", roots.len());
        let safe = Filter {
            safety_mask: SAFE,
            ..Filter::default()
        };
        let before = SAFETY_PASSES.with(|c| c.get());
        let first: Vec<bool> = roots.iter().map(|e| matches(&ctx, &safe, e)).collect();
        let computed = SAFETY_PASSES.with(|c| c.get()) - before;
        for _ in 0..3 {
            for e in roots.iter().rev().chain(roots.iter()) {
                matches(&ctx, &safe, e);
            }
        }
        let again: Vec<bool> = roots.iter().map(|e| matches(&ctx, &safe, e)).collect();
        assert_eq!(first, again);
        assert_eq!(SAFETY_PASSES.with(|c| c.get()) - before, computed);
    }

    #[test]
    fn hide_protected_also_hides_managed() {
        let w = world();
        let ctx = w.ctx();
        let hide = Filter {
            hide_protected: true,
            ..Filter::default()
        };
        for (path, shown) in [
            ("/Users/me/Stuff/big.mov", true),
            ("/Users/me/.npm/_cacache/cache.bin", true),
            ("/Users/me/Pictures/Lib.photoslibrary/x.heic", false),
            ("/private/var/vm/sleepimage", false),
        ] {
            assert_eq!(matches(&ctx, &hide, &file(&w, path)), shown, "{path}");
        }
        // Virtual entries: their largest frontier child decides; the space
        // macOS owns is never shown. Unattributed has no level: macOS
        // neither protects nor manages it, so it stays.
        for (view, shown) in [
            (View::Category(Category::Videos), true),
            (View::Category(Category::Photos), false),
            (View::MacOs, false),
            (
                View::SyntheticLeaf(crate::lens::Synthetic::Unattributed),
                true,
            ),
        ] {
            let e = root_entry(&w, view.clone());
            assert_eq!(matches(&ctx, &hide, &e), shown, "{view:?}");
        }
    }
}
