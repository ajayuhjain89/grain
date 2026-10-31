//! Sorted, filtered child lists for the list view, read a page at a time.
//!
//! [`sorted`] builds the whole list once (the caller caches the `Arc`);
//! [`page`] copies out one window and fills in the strings. A list of
//! 200,000 entries holds no node names or paths: node entries carry an empty
//! name, and an entry of a virtual level carries `Some("")` as its context,
//! which [`page`] replaces with the shown path of the entry's folder (the
//! frontier folder, or for Other apps the folder the bundle is in).

use super::{
    list, matches, name_key, node_name, reclaimable, shown_path, Entry, Filter, LensCtx, Names,
    View,
};
use crate::index::NodeId;
use rayon::prelude::*;
use std::cmp::Ordering;
use std::sync::Arc;

/// What a list is sorted by. Ties are broken by name (raw bytes,
/// ascending), whatever the direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SortBy {
    /// The entry's bytes (in a scope, the scope's).
    Size,
    /// Raw name bytes.
    Name,
    /// A node's newest mtime at or below it; 0 for a virtual entry.
    Modified,
    /// A node's file count at or below it; 0 for a virtual entry.
    Items,
    /// A node's rolled-up private bytes (what removing it frees); 0 for a
    /// virtual entry.
    Reclaimable,
}

/// The entries of `view` that pass `f`, sorted by `by`: ascending, or
/// largest / newest / last first when `descending`. Node names are left
/// empty for [`page`] to fill.
pub fn sorted(
    ctx: &LensCtx,
    view: &View,
    by: SortBy,
    descending: bool,
    f: &Filter,
) -> Arc<Vec<Entry>> {
    let mut entries = list(ctx, view, Names::Unsorted).entries;
    if !f.is_any() {
        entries.retain(|e| matches(ctx, f, e));
    }
    let index = ctx.index;
    // Keys as `u64` in sort order: a signed mtime has its sign bit flipped.
    let key = |e: &Entry| -> u64 {
        let signed = |v: i64| (v as u64) ^ (1 << 63);
        match by {
            SortBy::Size => e.bytes,
            SortBy::Name => 0,
            SortBy::Modified => e
                .node
                .map_or(signed(0), |id| signed(ctx.derived.newest(id))),
            SortBy::Items => e.node.map_or(0, |id| ctx.derived.files(id)),
            SortBy::Reclaimable => e
                .node
                .and_then(|id| index.try_node(id))
                .map_or(0, reclaimable),
        }
    };
    // Keys and names are looked up once per entry, not once per comparison;
    // the first 8 name bytes decide most name comparisons without reaching
    // into the name table.
    let mut order: Vec<SortKey> = entries
        .par_iter()
        .enumerate()
        .map(|(i, e)| {
            let name = name_key(ctx, e);
            SortKey {
                key: key(e),
                prefix: name_prefix(name),
                name,
                at: i as u32,
            }
        })
        .collect();
    let direct = |o: Ordering| if descending { o.reverse() } else { o };
    let by_name =
        |a: &SortKey, b: &SortKey| a.prefix.cmp(&b.prefix).then_with(|| a.name.cmp(b.name));
    order.par_sort_unstable_by(|a, b| {
        let primary = match by {
            SortBy::Name => direct(by_name(a, b)),
            _ => direct(a.key.cmp(&b.key)),
        };
        primary.then_with(|| by_name(a, b)).then(a.at.cmp(&b.at))
    });
    // `dest[i]`: where entry `i` goes. Each swap puts one entry in place.
    let mut dest = vec![0u32; order.len()];
    for (k, o) in order.iter().enumerate() {
        dest[o.at as usize] = k as u32;
    }
    drop(order);
    for i in 0..entries.len() {
        while dest[i] as usize != i {
            let d = dest[i] as usize;
            entries.swap(i, d);
            dest.swap(i, d);
        }
    }
    Arc::new(entries)
}

/// One entry's sort keys, see [`sorted`].
struct SortKey<'a> {
    key: u64,
    /// The first 8 name bytes, big-endian, zero-padded. Unequal prefixes
    /// order as the names do (a file name holds no NUL byte, so the padding
    /// puts a shorter name first); equal ones fall back to `name`.
    prefix: u64,
    name: &'a [u8],
    at: u32,
}

fn name_prefix(name: &[u8]) -> u64 {
    let mut b = [0u8; 8];
    let n = name.len().min(8);
    b[..n].copy_from_slice(&name[..n]);
    u64::from_be_bytes(b)
}

/// Entries `offset..offset + limit` of `list` (fewer at the end, none past
/// it), with names and contexts filled in.
pub fn page(ctx: &LensCtx, list: &[Entry], offset: usize, limit: usize) -> Vec<Entry> {
    let end = offset.saturating_add(limit).min(list.len());
    let Some(window) = list.get(offset..end) else {
        return Vec::new();
    };
    // Entries of one level mostly share a folder: build its path once.
    let mut last: Option<(NodeId, String)> = None;
    window
        .iter()
        .map(|e| {
            let mut e = e.clone();
            if let Some(id) = e.node {
                if e.name.is_empty() {
                    e.name = node_name(ctx.index, id);
                }
                if e.context.as_deref() == Some("") {
                    let parent = ctx.index.try_node(id).map(|n| NodeId(n.parent));
                    if let Some(parent) = parent {
                        let path = match &last {
                            Some((p, path)) if *p == parent => path.clone(),
                            _ => {
                                let path = shown_path(ctx, parent);
                                last = Some((parent, path.clone()));
                                path
                            }
                        };
                        e.context = Some(path);
                    }
                }
            }
            e
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classify::{groups, Category};
    use crate::index::IndexBuilder;
    use crate::lens::testing::*;
    use crate::lens::{children, Lens, Scope, View};
    use crate::scan::attrs::ObjType;
    use std::time::Instant;

    const BY: [SortBy; 5] = [
        SortBy::Size,
        SortBy::Name,
        SortBy::Modified,
        SortBy::Items,
        SortBy::Reclaimable,
    ];

    /// 300 children of `~/Big` with repeating sizes, ages and clone shares,
    /// some of them folders with files inside; and one video elsewhere.
    fn big() -> World {
        let mut t = Tree::new();
        for i in 0..300u64 {
            let size = (1 + i % 7) * MB;
            let mtime = NOW - (i % 5) as i64 * 1_000_000;
            if i % 9 == 0 {
                for k in 0..=i % 4 {
                    t.file_at(&format!("Users/me/Big/dir{i:03}/f{k}.mov"), size, mtime);
                }
            } else {
                let ext = if i % 2 == 0 { "mov" } else { "pdf" };
                let mut e = entry(b"", ObjType::File, size, mtime);
                e.private_size = Some(size / (1 + i % 3));
                t.add_raw(&format!("Users/me/Big/n{:03}.{ext}", (i * 37) % 300), e, 0);
            }
        }
        t.file("Users/me/Movies/m.mov", MB);
        World::new(t.finish())
    }

    /// The reference order: `key` (reversed when `descending`), then name.
    fn reference(
        ctx: &LensCtx,
        view: &View,
        by: SortBy,
        descending: bool,
        f: &Filter,
    ) -> Vec<Entry> {
        let mut want: Vec<Entry> = children(ctx, view)
            .entries
            .into_iter()
            .filter(|e| matches(ctx, f, e))
            .collect();
        let key = |e: &Entry| -> i128 {
            let n = e.node.map(|id| ctx.index.node(id));
            match by {
                SortBy::Size => e.bytes as i128,
                SortBy::Name => 0,
                SortBy::Modified => e.node.map_or(0, |id| ctx.derived.newest(id) as i128),
                SortBy::Items => e.node.map_or(0, |id| ctx.derived.files(id) as i128),
                SortBy::Reclaimable => n.map_or(0, |n| crate::lens::reclaimable(n) as i128),
            }
        };
        let name = |e: &Entry| ctx.index.name(e.node.unwrap()).to_vec();
        want.sort_by(|a, b| {
            let primary = match by {
                SortBy::Name => name(a).cmp(&name(b)),
                _ => key(a).cmp(&key(b)),
            };
            let primary = if descending {
                primary.reverse()
            } else {
                primary
            };
            primary.then_with(|| name(a).cmp(&name(b)))
        });
        want
    }

    #[test]
    fn page_matches_the_full_sort() {
        let w = big();
        let ctx = w.ctx();
        let views = [
            w.folder("/Users/me/Big", Scope::all()),
            w.folder(
                "/Users/me/Big",
                Scope::group(Category::Videos, groups::NONE),
            ),
            View::Category(Category::Documents),
        ];
        let filters = [
            Filter::default(),
            Filter {
                min_bytes: 3 * MB,
                ..Filter::default()
            },
        ];
        for view in &views {
            for f in &filters {
                for by in BY {
                    for descending in [false, true] {
                        let list = sorted(&ctx, view, by, descending, f);
                        let want = reference(&ctx, view, by, descending, f);
                        assert_eq!(list.len(), want.len());
                        assert!(list.len() >= 62, "{view:?}: {}", list.len());
                        // No strings until a page asks for them.
                        assert!(list.iter().all(|e| e.name.is_empty()));
                        for (offset, limit) in [(0, 25), (37, 25), (list.len() - 1, 25), (0, 1000)]
                        {
                            let got = page(&ctx, &list, offset, limit);
                            let start = offset.min(want.len());
                            let end = (offset + limit).clamp(start, want.len());
                            assert_eq!(got, want[start..end], "{view:?} {by:?} {descending}");
                        }
                        assert!(page(&ctx, &list, list.len(), 25).is_empty());
                        assert!(page(&ctx, &list, usize::MAX, 25).is_empty());
                    }
                }
            }
        }
        // A frontier level: its context comes back with the page.
        let docs = sorted(
            &ctx,
            &View::Category(Category::Documents),
            SortBy::Name,
            false,
            &Filter::default(),
        );
        let first = &page(&ctx, &docs, 0, 1)[0];
        assert_eq!(first.context.as_deref(), Some("~/Big"));
    }

    #[test]
    fn virtual_levels_sort_too() {
        let w = big();
        let ctx = w.ctx();
        let root = View::Root(Lens::Type);
        let list = sorted(&ctx, &root, SortBy::Name, false, &Filter::default());
        let names: Vec<String> = page(&ctx, &list, 0, 100)
            .into_iter()
            .map(|e| e.name)
            .collect();
        let mut want = names.clone();
        want.sort();
        assert_eq!(names, want);
        let by_size = sorted(&ctx, &root, SortBy::Size, true, &Filter::default());
        assert_eq!(page(&ctx, &by_size, 0, 100), children(&ctx, &root).entries);
    }

    #[test]
    #[ignore = "release timing: cargo test --release -p grain-core lens -- --ignored"]
    fn sorted_page_of_200k_folder_is_fast() {
        const N: u32 = 200_000;
        let mut b = IndexBuilder::new(std::path::Path::new("/System/Volumes/Data"));
        let dir = b.add(b.root(), &entry(b"huge", ObjType::Dir, 0, 0), 0);
        let mut state: u64 = 7;
        for i in 0..N {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let name = format!("{:016x}.bin", state ^ u64::from(i));
            let size = 4_096 * (1 + (state >> 40) % 1_000);
            let mtime = 1_700_000_000 - ((state >> 20) % 50_000_000) as i64;
            b.add(dir, &entry(name.as_bytes(), ObjType::File, size, mtime), 0);
        }
        let w = World::new(b.finish());
        let ctx = w.ctx();
        let view = View::Folder {
            node: dir,
            scope: Scope::all(),
        };
        for by in BY {
            let mut best = f64::MAX;
            let mut list = sorted(&ctx, &view, by, true, &Filter::default());
            for _ in 0..5 {
                let t = Instant::now();
                list = sorted(&ctx, &view, by, true, &Filter::default());
                best = best.min(t.elapsed().as_secs_f64() * 1e3);
            }
            assert_eq!(list.len(), N as usize);
            let mut page_worst = 0f64;
            for offset in [0, 100_000, 199_500] {
                let t = Instant::now();
                let rows = page(&ctx, &list, offset, 500);
                page_worst = page_worst.max(t.elapsed().as_secs_f64() * 1e3);
                assert_eq!(rows.len(), 500);
            }
            eprintln!(
                "{by:?}: sorted() best of 5 {best:.1} ms, page(500) worst {page_worst:.3} ms"
            );
            assert!(best < 60.0, "{by:?}: sorted() took {best:.1} ms");
            assert!(page_worst < 2.0, "{by:?}: page() took {page_worst:.3} ms");
        }
    }
}
