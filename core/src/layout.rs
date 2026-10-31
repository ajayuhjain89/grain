//! Readable treemap layout for the disk map.
//!
//! [`layout`] turns sizes into rectangles that can each carry a label. It is
//! pure, uses only `std` and is deterministic: the same input always gives
//! bit-identical output, and ties are broken by key, never by hash order.
//!
//! The steps, in order:
//!
//! 1. Sort items by value, largest first (ties by key).
//! 2. Reserve a right-hand strip for free space ([`BlockKind::Free`]).
//! 3. Merge small items beyond the largest three into one
//!    [`BlockKind::More`] block.
//! 4. Floor every layout value so no block is smaller than about 7,000 pt².
//! 5. Compute a squarified layout and a balanced binary-split layout.
//! 6. Score both for readability and keep the lower score.
//! 7. Up to 8 fitting passes enlarge the blocks that still fail and redo 5-6;
//!    the best-scoring pass is kept.
//! 8. Inset every rect by half the gutter.
//!
//! A label needs 90 x 56 pt after the gutter (design plan §26). Scoring and
//! fitting run on the rects before the gutter, so a block passes there with
//! 90 x 56 pt plus the gutter: 98 x 64 pt with the app's 8 pt gutter. Items
//! with a zero value get no block.

use std::cmp::Reverse;

/// Narrowest free-space strip, in points.
const MIN_FREE_WIDTH: f64 = 112.0;
/// Items after the largest `KEEP_ITEMS` merge when their natural area is
/// below this many square points, and every block is floored to it.
const MIN_BLOCK_AREA: f64 = 7000.0;
/// The largest items are never merged.
const KEEP_ITEMS: usize = 3;
/// A `More` block is only made from at least this many items.
const MIN_MERGE_COUNT: usize = 3;
/// A block narrower than this after the gutter fails the readability test.
const MIN_LABEL_W: f64 = 90.0;
/// A block shorter than this after the gutter fails the readability test.
const MIN_LABEL_H: f64 = 56.0;
/// A block with a longer aspect ratio than this fails the fitting test.
const MAX_FIT_ASPECT: f64 = 3.6;
/// Aspect ratios up to this cost nothing in the score.
const FREE_SCORE_ASPECT: f64 = 2.5;
/// Score added for a block below the minimum size.
const SMALL_PENALTY: f64 = 10.0;
/// Upper bound on one block's aspect cost, so a score never overflows.
const MAX_ASPECT_COST: f64 = 1.0e6;
/// Most fitting passes.
const FIT_PASSES: usize = 8;
/// Factor a failing block's layout value grows by in each fitting pass.
const FIT_GROWTH: f64 = 1.4;

/// One thing to draw: a caller-chosen `key` and its size in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Item {
    pub key: u32,
    pub value: u64,
}

/// A rectangle in points, origin top-left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// What a [`Block`] stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockKind {
    /// One input item, by its key.
    Item(u32),
    /// Several small items merged into one block, largest first.
    More { keys: Vec<u32>, value: u64 },
    /// The free-space strip on the right edge.
    Free,
}

/// One placed rectangle.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub kind: BlockKind,
    pub rect: Rect,
    /// The true size, even when the block is drawn larger than it deserves:
    /// an item's own value, a `More` block's sum, or the free bytes.
    pub real_value: u64,
}

/// Canvas and free-space parameters for [`layout`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutOptions {
    /// Canvas width in points.
    pub w: f32,
    /// Canvas height in points.
    pub h: f32,
    /// Free bytes on the disk; `Some` reserves the free strip.
    pub free: Option<u64>,
    /// Disk capacity in bytes. Only sizes the strip; zero skips the strip.
    pub total: u64,
    /// Gap between neighbouring blocks in points (8 in the app).
    pub gutter: f32,
}

/// An `f64` rectangle, used until the final conversion.
#[derive(Debug, Clone, Copy)]
struct R {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

impl R {
    const ZERO: R = R {
        x: 0.0,
        y: 0.0,
        w: 0.0,
        h: 0.0,
    };

    /// Longer side over shorter side, capped; degenerate rects get the cap.
    fn aspect(&self) -> f64 {
        if self.w > 0.0 && self.h > 0.0 {
            (self.w / self.h).max(self.h / self.w).min(MAX_ASPECT_COST)
        } else {
            MAX_ASPECT_COST
        }
    }

    /// Too small to carry a label once inset by the gutter.
    fn is_small(&self, min: MinSize) -> bool {
        self.w < min.w || self.h < min.h
    }

    /// Fails the fitting test and so gets enlarged.
    fn fails_fit(&self, min: MinSize) -> bool {
        self.is_small(min) || self.aspect() > MAX_FIT_ASPECT
    }
}

/// The smallest readable rect before the gutter.
#[derive(Debug, Clone, Copy)]
struct MinSize {
    w: f64,
    h: f64,
}

impl MinSize {
    /// [`MIN_LABEL_W`] x [`MIN_LABEL_H`] plus `gutter` (the full gap: half
    /// of it comes off each side).
    fn with_gutter(gutter: f64) -> MinSize {
        MinSize {
            w: MIN_LABEL_W + gutter,
            h: MIN_LABEL_H + gutter,
        }
    }
}

/// What is laid out: an item, or the merged tail.
struct Entry {
    kind: BlockKind,
    value: u64,
}

/// Lay `items` out in the canvas of `o`.
///
/// Blocks come back largest first (a `More` block sits at its value-sorted
/// position, after kept items of equal value), the free strip (if any) last.
/// Items with a zero value get no block, and no item gets a block when the
/// free strip takes the whole width (a canvas at most 112 pt wide, or `free`
/// at least `total`). Empty input, or a canvas that is zero, negative
/// or not finite, gives no item blocks (and a zero-sized free block when
/// `free` is set), never a panic or a NaN.
pub fn layout(items: &[Item], o: &LayoutOptions) -> Vec<Block> {
    layout_inner(items, o).0
}

/// [`layout`] plus the number of fitting passes that ran.
fn layout_inner(items: &[Item], o: &LayoutOptions) -> (Vec<Block>, usize) {
    let (w, h) = (f64::from(o.w), f64::from(o.h));
    let strip_free = o.free.filter(|_| o.total > 0);
    if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
        let blocks = strip_free
            .map(|f| vec![free_block(f, R::ZERO, 0.0)])
            .unwrap_or_default();
        return (blocks, 0);
    }
    let half_gutter = if o.gutter.is_finite() && o.gutter > 0.0 {
        f64::from(o.gutter) / 2.0
    } else {
        0.0
    };

    let strip_w = strip_free.map_or(0.0, |f| strip_width(f, o.total, w));
    let item_w = w - strip_w;
    let entries = if item_w > 0.0 {
        prepare(items, item_w * h)
    } else {
        Vec::new()
    };
    let (rects, passes) = fit(&entries, item_w, h, MinSize::with_gutter(2.0 * half_gutter));

    let mut blocks: Vec<Block> = entries
        .into_iter()
        .zip(rects)
        .map(|(e, r)| Block {
            real_value: e.value,
            kind: e.kind,
            rect: inset(r, half_gutter),
        })
        .collect();
    if let Some(f) = strip_free {
        let strip = R {
            x: item_w,
            y: 0.0,
            w: strip_w,
            h,
        };
        blocks.push(free_block(f, strip, half_gutter));
    }
    (blocks, passes)
}

/// Width of the free strip: proportional to `free / total`, at least
/// [`MIN_FREE_WIDTH`], and never wider than the canvas.
fn strip_width(free: u64, total: u64, w: f64) -> f64 {
    (w * free as f64 / total as f64).max(MIN_FREE_WIDTH).min(w)
}

fn free_block(free: u64, strip: R, half_gutter: f64) -> Block {
    Block {
        kind: BlockKind::Free,
        rect: inset(strip, half_gutter),
        real_value: free,
    }
}

/// Steps 1 and 3: sort, drop zero values and merge the small tail.
/// `area` is the item area `W x H` left after the free strip.
fn prepare(items: &[Item], area: f64) -> Vec<Entry> {
    let mut sorted: Vec<Item> = items.iter().copied().filter(|i| i.value > 0).collect();
    sorted.sort_unstable_by_key(|i| (Reverse(i.value), i.key));
    let sigma: f64 = sorted.iter().map(|i| i.value as f64).sum();
    if sorted.is_empty() || sigma <= 0.0 {
        return Vec::new();
    }

    // Sorted descending, so every item from the first small one on is small.
    let natural = |i: &Item| i.value as f64 / sigma * area;
    let first_small = sorted
        .iter()
        .position(|i| natural(i) < MIN_BLOCK_AREA)
        .unwrap_or(sorted.len());
    let tail_start = first_small.max(KEEP_ITEMS).min(sorted.len());

    let mut entries: Vec<Entry> = sorted[..tail_start]
        .iter()
        .map(|i| Entry {
            kind: BlockKind::Item(i.key),
            value: i.value,
        })
        .collect();
    let tail = &sorted[tail_start..];
    if tail.len() >= MIN_MERGE_COUNT {
        let value = tail.iter().fold(0u64, |s, i| s.saturating_add(i.value));
        let more = Entry {
            kind: BlockKind::More {
                keys: tail.iter().map(|i| i.key).collect(),
                value,
            },
            value,
        };
        // The sum may beat some kept items: keep the list descending, with
        // kept items ahead of `More` on a tie.
        let at = entries.partition_point(|e| e.value >= value);
        entries.insert(at, more);
    } else {
        entries.extend(tail.iter().map(|i| Entry {
            kind: BlockKind::Item(i.key),
            value: i.value,
        }));
    }
    entries
}

/// Step 4: each entry's layout value, floored so that its natural area is at
/// least [`MIN_BLOCK_AREA`] on a `w x h` canvas.
fn floored_values(entries: &[Entry], w: f64, h: f64) -> Vec<f64> {
    let sigma: f64 = entries.iter().map(|e| e.value as f64).sum();
    let floor = sigma * MIN_BLOCK_AREA / (w * h);
    entries
        .iter()
        .map(|e| (e.value as f64).max(floor))
        .collect()
}

/// Steps 4 to 7: floor the values, then lay out and enlarge failing blocks.
///
/// Each pass grows the blocks that failed in the previous pass, but growing
/// one block shrinks the others, so a later pass can score worse. The lowest
/// scoring layout over passes 0 to 8 is returned (the earlier pass on a tie),
/// and the passes stop early once every block fits. Returns the pre-gutter
/// rects (one per entry) and the number of passes that ran.
fn fit(entries: &[Entry], w: f64, h: f64, min: MinSize) -> (Vec<R>, usize) {
    if entries.is_empty() {
        return (Vec::new(), 0);
    }
    let bounds = R {
        x: 0.0,
        y: 0.0,
        w,
        h,
    };
    let mut values = floored_values(entries, w, h);

    let mut rects = best_layout(&values, bounds, min);
    let mut best = (score(&rects, min), rects.clone());
    let mut passes = 0;
    while passes < FIT_PASSES {
        let mut any = false;
        for (v, r) in values.iter_mut().zip(&rects) {
            if r.fails_fit(min) {
                *v *= FIT_GROWTH;
                any = true;
            }
        }
        if !any {
            break;
        }
        rects = best_layout(&values, bounds, min);
        passes += 1;
        let s = score(&rects, min);
        if s < best.0 {
            best = (s, rects.clone());
        }
    }
    (best.1, passes)
}

/// Steps 5 and 6: both candidates for `values`, the lower score wins
/// (the squarified one on a tie).
fn best_layout(values: &[f64], bounds: R, min: MinSize) -> Vec<R> {
    let sum: f64 = values.iter().sum();
    let scale = bounds.w * bounds.h / sum;
    let areas: Vec<f64> = values.iter().map(|v| v * scale).collect();
    let squarified = squarify(&areas, bounds);
    let split = binary_split(&areas, bounds);
    if score(&split, min) < score(&squarified, min) {
        split
    } else {
        squarified
    }
}

/// Readability score, lower is better: 10 per block below the minimum size,
/// plus how far each aspect ratio exceeds 2.5.
fn score(rects: &[R], min: MinSize) -> f64 {
    rects
        .iter()
        .map(|r| {
            let small = if r.is_small(min) { SMALL_PENALTY } else { 0.0 };
            small + (r.aspect() - FREE_SCORE_ASPECT).max(0.0)
        })
        .sum()
}

/// Squarified treemap (Bruls et al.): fill rows along the shorter side of
/// the space that is left, adding items while the worst aspect improves.
fn squarify(areas: &[f64], bounds: R) -> Vec<R> {
    let mut out = Vec::with_capacity(areas.len());
    let mut rest = bounds;
    let mut i = 0;
    while i < areas.len() {
        let side = rest.w.min(rest.h);
        if side <= 0.0 || side.is_nan() {
            // Rounding used up the space: nothing is left for the rest.
            let at = R {
                w: 0.0,
                h: 0.0,
                ..rest
            };
            out.resize(areas.len(), at);
            break;
        }
        let (end, sum) = best_row(&areas[i..], side);
        let row = &areas[i..i + end];
        if rest.w >= rest.h {
            // A column on the left, its items stacked top to bottom.
            let cw = sum / rest.h;
            let mut y = rest.y;
            for &a in row {
                let ch = rest.h * a / sum;
                out.push(R {
                    x: rest.x,
                    y,
                    w: cw,
                    h: ch,
                });
                y += ch;
            }
            rest.x += cw;
            rest.w = (rest.w - cw).max(0.0);
        } else {
            // A band on top, its items side by side.
            let rh = sum / rest.w;
            let mut x = rest.x;
            for &a in row {
                let cw = rest.w * a / sum;
                out.push(R {
                    x,
                    y: rest.y,
                    w: cw,
                    h: rh,
                });
                x += cw;
            }
            rest.y += rh;
            rest.h = (rest.h - rh).max(0.0);
        }
        i += end;
    }
    out
}

/// How many leading areas form the next row, and their sum. Grows the row
/// while the worst aspect ratio does not get worse.
fn best_row(areas: &[f64], side: f64) -> (usize, f64) {
    let (mut sum, mut min, mut max) = (0.0, f64::INFINITY, 0.0_f64);
    let mut worst = f64::INFINITY;
    let mut n = 0;
    for &a in areas {
        let (s, lo, hi) = (sum + a, min.min(a), max.max(a));
        let w = worst_aspect(s, lo, hi, side);
        if n > 0 && w > worst {
            break;
        }
        (sum, min, max, worst) = (s, lo, hi, w);
        n += 1;
    }
    (n, sum)
}

/// Worst aspect ratio of a row of total area `sum` laid along `side`.
fn worst_aspect(sum: f64, min: f64, max: f64, side: f64) -> f64 {
    if sum <= 0.0 || sum.is_nan() {
        return 0.0;
    }
    if min <= 0.0 || min.is_nan() {
        return f64::INFINITY;
    }
    let s2 = side * side;
    (s2 * max / (sum * sum)).max(sum * sum / (s2 * min))
}

/// Balanced binary split: divide the list at the index whose cumulative sum
/// is closest to half, cutting the longer side, and recurse on both halves.
fn binary_split(areas: &[f64], bounds: R) -> Vec<R> {
    let mut prefix = Vec::with_capacity(areas.len() + 1);
    let mut acc = 0.0;
    prefix.push(acc);
    for &a in areas {
        acc += a;
        prefix.push(acc);
    }

    let mut out = vec![R::ZERO; areas.len()];
    // Explicit stack: skewed input would make the recursion as deep as the list.
    let mut stack = vec![(0usize, areas.len(), bounds)];
    while let Some((lo, hi, r)) = stack.pop() {
        if hi - lo == 1 {
            out[lo] = r;
            continue;
        }
        let mid = split_index(&prefix, lo, hi);
        let part = prefix[mid] - prefix[lo];
        let whole = prefix[hi] - prefix[lo];
        let frac = if whole > 0.0 { part / whole } else { 0.5 };
        let (a, b) = if r.w >= r.h {
            let aw = r.w * frac;
            (
                R { w: aw, ..r },
                R {
                    x: r.x + aw,
                    w: r.w - aw,
                    ..r
                },
            )
        } else {
            let ah = r.h * frac;
            (
                R { h: ah, ..r },
                R {
                    y: r.y + ah,
                    h: r.h - ah,
                    ..r
                },
            )
        };
        stack.push((lo, mid, a));
        stack.push((mid, hi, b));
    }
    out
}

/// The split point in `lo + 1..hi` whose cumulative sum is closest to half
/// of `prefix[lo]..prefix[hi]`; the earlier point wins a tie.
fn split_index(prefix: &[f64], lo: usize, hi: usize) -> usize {
    let target = prefix[lo] + (prefix[hi] - prefix[lo]) / 2.0;
    let first_at_or_past = lo + 1 + prefix[lo + 1..hi].partition_point(|&p| p < target);
    let after = first_at_or_past.min(hi - 1);
    let before = (after - 1).max(lo + 1);
    if (target - prefix[before]).abs() <= (prefix[after] - target).abs() {
        before
    } else {
        after
    }
}

/// Step 8: shrink by `half` on every side (less on a rect too small for it)
/// and convert to `f32`, replacing anything not finite with zero.
fn inset(r: R, half: f64) -> Rect {
    let dx = half.min(r.w / 2.0);
    let dy = half.min(r.h / 2.0);
    let f = |v: f64| {
        let v = v as f32;
        if v.is_finite() {
            v
        } else {
            0.0
        }
    };
    Rect {
        x: f(r.x + dx),
        y: f(r.y + dy),
        w: f((r.w - 2.0 * dx).max(0.0)),
        h: f((r.h - 2.0 * dy).max(0.0)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    /// The minimum with the app's 8 pt gutter: 98 x 64 pt before it.
    const APP: MinSize = MinSize {
        w: MIN_LABEL_W + 8.0,
        h: MIN_LABEL_H + 8.0,
    };

    fn opts(w: f32, h: f32) -> LayoutOptions {
        LayoutOptions {
            w,
            h,
            free: None,
            total: 0,
            gutter: 0.0,
        }
    }

    fn items(values: &[u64]) -> Vec<Item> {
        values
            .iter()
            .enumerate()
            .map(|(i, &value)| Item {
                key: i as u32,
                value,
            })
            .collect()
    }

    fn area(r: &Rect) -> f64 {
        r.w as f64 * r.h as f64
    }

    fn is_free(b: &Block) -> bool {
        matches!(b.kind, BlockKind::Free)
    }

    fn finite(b: &Block) -> bool {
        let r = &b.rect;
        r.x.is_finite() && r.y.is_finite() && r.w.is_finite() && r.h.is_finite()
    }

    /// The mockup's 17 category totals in bytes (R10.1), largest first.
    fn mockup_categories() -> Vec<Item> {
        let gb = [
            151.0, 217.4, 106.7, 82.9, 54.2, 50.9, 40.8, 40.1, 39.2, 22.6, 20.6, 19.9, 14.0, 13.3,
            9.0, 6.3, 1.2,
        ];
        gb.iter()
            .enumerate()
            .map(|(i, &g)| Item {
                key: i as u32,
                value: (g * 10.0_f64).round() as u64 * 100_000_000,
            })
            .collect()
    }

    fn mockup_options() -> LayoutOptions {
        LayoutOptions {
            w: 704.0,
            h: 700.0,
            free: Some(103_000_000_000),
            total: 994_000_000_000,
            gutter: 8.0,
        }
    }

    #[test]
    fn areas_are_proportional_for_large_items() {
        let blocks = layout(&items(&[600, 300, 100]), &opts(1000.0, 600.0));
        assert_eq!(blocks.len(), 3);
        let canvas = 1000.0 * 600.0;
        for (b, share) in blocks.iter().zip([0.6, 0.3, 0.1]) {
            let got = area(&b.rect) / canvas;
            assert!(
                (got - share).abs() <= 0.02 * share,
                "share {got} vs {share}"
            );
        }
    }

    #[test]
    fn free_strip_is_right_edge_with_min_width() {
        let o = LayoutOptions {
            free: Some(10),
            total: 1000,
            ..opts(1000.0, 600.0)
        };
        let blocks = layout(&items(&[600, 300, 100]), &o);
        let free: Vec<_> = blocks.iter().filter(|b| is_free(b)).collect();
        assert_eq!(free.len(), 1);
        let f = free[0];
        assert_eq!(f.rect.x, 1000.0 - 112.0);
        assert_eq!(f.rect.y, 0.0);
        assert_eq!(f.rect.w, 112.0);
        assert_eq!(f.rect.h, 600.0);
        assert_eq!(f.real_value, 10);
        // Items stay left of the strip.
        for b in blocks.iter().filter(|b| !is_free(b)) {
            assert!(b.rect.x + b.rect.w <= 888.0 + 1e-3);
        }
    }

    #[test]
    fn free_strip_grows_with_free_share_and_is_clamped_to_canvas() {
        let o = LayoutOptions {
            free: Some(500),
            total: 1000,
            ..opts(1000.0, 600.0)
        };
        let blocks = layout(&items(&[5]), &o);
        let f = blocks.iter().find(|b| is_free(b)).unwrap();
        assert_eq!(f.rect.w, 500.0);
        assert_eq!(f.rect.x, 500.0);

        let o = LayoutOptions {
            free: Some(5000),
            total: 1000,
            ..opts(1000.0, 600.0)
        };
        let blocks = layout(&items(&[5]), &o);
        assert_eq!(blocks.len(), 1, "no room left for items");
        assert_eq!(blocks[0].rect.x, 0.0);
        assert_eq!(blocks[0].rect.w, 1000.0);
    }

    #[test]
    fn free_strip_is_skipped_when_total_is_zero() {
        let o = LayoutOptions {
            free: Some(10),
            total: 0,
            ..opts(1000.0, 600.0)
        };
        let blocks = layout(&items(&[5, 5]), &o);
        assert!(blocks.iter().all(|b| !is_free(b)));
        assert_eq!(blocks.len(), 2);
    }

    #[test]
    fn tiny_items_merge_into_more() {
        let blocks = layout(
            &items(&[
                1_000_000_000,
                1_000_000_000,
                1_000_000_000,
                1_000_000,
                1_000_000,
                1_000_000,
                1_000_000,
                1_000_000,
            ]),
            &opts(1000.0, 600.0),
        );
        let mores: Vec<_> = blocks
            .iter()
            .filter(|b| matches!(b.kind, BlockKind::More { .. }))
            .collect();
        assert_eq!(mores.len(), 1);
        match &mores[0].kind {
            BlockKind::More { keys, value } => {
                let mut k = keys.clone();
                k.sort_unstable();
                assert_eq!(k, vec![3, 4, 5, 6, 7]);
                assert_eq!(*value, 5_000_000);
            }
            _ => unreachable!(),
        }
        assert_eq!(mores[0].real_value, 5_000_000);
        assert_eq!(blocks.len(), 4, "three items plus one More");
    }

    #[test]
    fn fewer_than_three_tiny_items_do_not_merge() {
        let blocks = layout(
            &items(&[
                1_000_000_000,
                1_000_000_000,
                1_000_000_000,
                1_000_000,
                1_000_000,
            ]),
            &opts(1000.0, 600.0),
        );
        assert_eq!(blocks.len(), 5);
        assert!(blocks.iter().all(|b| matches!(b.kind, BlockKind::Item(_))));
    }

    #[test]
    fn the_three_largest_never_merge() {
        // Everything is tiny on a small canvas, but the top three stay.
        let blocks = layout(&items(&[50, 40, 30, 20, 10, 5]), &opts(100.0, 100.0));
        let singles = blocks
            .iter()
            .filter(|b| matches!(b.kind, BlockKind::Item(_)))
            .count();
        assert_eq!(singles, 3);
        assert_eq!(blocks.len(), 4);
    }

    #[test]
    fn no_block_below_readable_minimum() {
        let (blocks, passes) = layout_inner(&mockup_categories(), &mockup_options());
        let non_free: Vec<_> = blocks.iter().filter(|b| !is_free(b)).collect();
        let min_w = non_free.iter().map(|b| b.rect.w).fold(f32::MAX, f32::min);
        let min_h = non_free.iter().map(|b| b.rect.h).fold(f32::MAX, f32::min);
        eprintln!(
            "17 categories: {} blocks, min w {min_w:.2}, min h {min_h:.2}, {passes} fitting passes",
            non_free.len()
        );
        assert_eq!(non_free.len(), 13, "12 items plus one More");
        for b in &non_free {
            assert!(b.rect.w >= 90.0, "{:?}", b);
            assert!(b.rect.h >= 56.0, "{:?}", b);
            let aspect = (b.rect.w / b.rect.h).max(b.rect.h / b.rect.w);
            assert!(aspect <= 3.6, "aspect {aspect}: {:?}", b);
        }
        let more = non_free
            .iter()
            .find(|b| matches!(b.kind, BlockKind::More { .. }))
            .expect("a More block");
        match &more.kind {
            BlockKind::More { keys, .. } => assert_eq!(keys.len(), 5),
            _ => unreachable!(),
        }
        // The free strip is the 112 wide minimum (inset by half the gutter).
        let free = blocks.iter().find(|b| is_free(b)).unwrap();
        assert_eq!(free.rect.w, 112.0 - 8.0);
    }

    #[test]
    fn readable_minimum_follows_the_gutter() {
        let o = LayoutOptions {
            gutter: 0.0,
            ..mockup_options()
        };
        let (blocks, passes) = layout_inner(&mockup_categories(), &o);
        let min_w = blocks.iter().map(|b| b.rect.w).fold(f32::MAX, f32::min);
        let min_h = blocks.iter().map(|b| b.rect.h).fold(f32::MAX, f32::min);
        eprintln!("no gutter: min w {min_w:.2}, min h {min_h:.2}, {passes} fitting passes");
        for b in &blocks {
            assert!(b.rect.w >= 90.0, "{:?}", b);
            assert!(b.rect.h >= 56.0, "{:?}", b);
        }
    }

    #[test]
    fn readable_minimum_holds_on_every_canvas_size() {
        // With 100 x 58 pt before the gutter, 49 of these canvases left a
        // block 50 to 55 pt tall (or under 90 pt wide) after an 8 pt gutter.
        for gutter in [8.0, 0.0] {
            for w in (400..=900).step_by(16) {
                for h in (300..=800).step_by(20) {
                    let o = LayoutOptions {
                        w: w as f32,
                        h: h as f32,
                        gutter,
                        ..mockup_options()
                    };
                    for b in layout(&mockup_categories(), &o) {
                        assert!(
                            b.rect.w >= 90.0 && b.rect.h >= 56.0,
                            "{w}x{h}, gutter {gutter}: {b:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn real_value_is_preserved() {
        // Three big items and one tiny one: fewer than three tiny, so no merge.
        let blocks = layout(
            &items(&[1_000_000, 1_000_000, 1_000_000, 1]),
            &opts(800.0, 600.0),
        );
        assert_eq!(blocks.len(), 4);
        let tiny = blocks
            .iter()
            .find(|b| matches!(b.kind, BlockKind::Item(3)))
            .unwrap();
        assert_eq!(tiny.real_value, 1);
        // Floored: it takes far more than its natural share of the canvas.
        assert!(area(&tiny.rect) >= 5000.0, "area {}", area(&tiny.rect));
        for b in blocks
            .iter()
            .filter(|b| !matches!(b.kind, BlockKind::Item(3)))
        {
            assert_eq!(b.real_value, 1_000_000);
        }
    }

    #[test]
    fn real_value_of_more_is_the_sum_of_its_keys() {
        let (v, canvas) = ([900u64, 900, 900, 1, 2, 3], opts(400.0, 300.0));
        let blocks = layout(&items(&v), &canvas);
        let more = blocks
            .iter()
            .find(|b| matches!(b.kind, BlockKind::More { .. }))
            .unwrap();
        assert_eq!(more.real_value, 6);
    }

    #[test]
    fn deterministic() {
        let mut v: Vec<u64> = (1..=300u64).map(|i| (i * 7919) % 1000 + 1).collect();
        v.extend([5, 5, 5, 5, 5]); // ties
        let it = items(&v);
        let o = LayoutOptions {
            free: Some(10),
            total: 100,
            gutter: 8.0,
            ..opts(900.0, 700.0)
        };
        let a = layout(&it, &o);
        let b = layout(&it, &o);
        assert_eq!(a, b);
        // Bit-identical, not merely equal.
        for (x, y) in a.iter().zip(&b) {
            assert_eq!(x.rect.x.to_bits(), y.rect.x.to_bits());
            assert_eq!(x.rect.w.to_bits(), y.rect.w.to_bits());
        }
        // Input order does not matter either: ties break by key.
        let mut rev = it.clone();
        rev.reverse();
        assert_eq!(layout(&rev, &o), a);
    }

    #[test]
    fn ties_break_by_key_ascending() {
        let it = vec![
            Item { key: 9, value: 10 },
            Item { key: 2, value: 10 },
            Item { key: 5, value: 10 },
        ];
        let blocks = layout(&it, &opts(300.0, 300.0));
        let keys: Vec<u32> = blocks
            .iter()
            .map(|b| match b.kind {
                BlockKind::Item(k) => k,
                _ => u32::MAX,
            })
            .collect();
        assert_eq!(keys, vec![2, 5, 9]);
    }

    #[test]
    fn gutter_insets_every_rect_by_half() {
        let flat = layout(&items(&[600, 300, 100]), &opts(1000.0, 600.0));
        let guttered = layout(
            &items(&[600, 300, 100]),
            &LayoutOptions {
                gutter: 8.0,
                ..opts(1000.0, 600.0)
            },
        );
        for (a, b) in flat.iter().zip(&guttered) {
            assert!((b.rect.x - (a.rect.x + 4.0)).abs() < 1e-3);
            assert!((b.rect.y - (a.rect.y + 4.0)).abs() < 1e-3);
            assert!((b.rect.w - (a.rect.w - 8.0)).abs() < 1e-3);
            assert!((b.rect.h - (a.rect.h - 8.0)).abs() < 1e-3);
        }
    }

    #[test]
    fn blocks_tile_the_item_area_without_overlap() {
        let it = items(&[500, 400, 300, 250, 200, 150, 120, 100, 90, 80]);
        let blocks = layout(&it, &opts(800.0, 500.0));
        let total: f64 = blocks.iter().map(|b| area(&b.rect)).sum();
        assert!((total - 800.0 * 500.0).abs() < 1.0, "total {total}");
        for (i, a) in blocks.iter().enumerate() {
            assert!(a.rect.x >= -1e-3 && a.rect.x + a.rect.w <= 800.0 + 1e-3);
            assert!(a.rect.y >= -1e-3 && a.rect.y + a.rect.h <= 500.0 + 1e-3);
            for b in &blocks[i + 1..] {
                let ox = (a.rect.x + a.rect.w).min(b.rect.x + b.rect.w) - a.rect.x.max(b.rect.x);
                let oy = (a.rect.y + a.rect.h).min(b.rect.y + b.rect.h) - a.rect.y.max(b.rect.y);
                assert!(ox <= 1e-2 || oy <= 1e-2, "{:?} overlaps {:?}", a, b);
            }
        }
    }

    #[test]
    fn empty_input_returns_nothing_or_only_free() {
        assert!(layout(&[], &opts(500.0, 400.0)).is_empty());
        let o = LayoutOptions {
            free: Some(10),
            total: 100,
            ..opts(500.0, 400.0)
        };
        let blocks = layout(&[], &o);
        assert_eq!(blocks.len(), 1);
        assert!(is_free(&blocks[0]));
        assert_eq!(blocks[0].rect.h, 400.0);
    }

    #[test]
    fn zero_values_return_nothing_or_only_free() {
        assert!(layout(&items(&[0, 0, 0]), &opts(500.0, 400.0)).is_empty());
        let o = LayoutOptions {
            free: Some(10),
            total: 100,
            ..opts(500.0, 400.0)
        };
        let blocks = layout(&items(&[0, 0]), &o);
        assert_eq!(blocks.len(), 1);
        assert!(is_free(&blocks[0]));
        // Zero-valued items get no block next to real ones.
        let blocks = layout(&items(&[10, 0, 10]), &opts(500.0, 400.0));
        assert_eq!(blocks.len(), 2);
    }

    #[test]
    fn bad_canvas_sizes_never_panic_or_produce_nan() {
        let it = items(&[100, 50, 25, 1, 1, 1]);
        let bad = [
            (0.0, 0.0),
            (-5.0, 100.0),
            (100.0, -5.0),
            (f32::NAN, 100.0),
            (100.0, f32::NAN),
            (f32::INFINITY, 100.0),
            (100.0, f32::NEG_INFINITY),
            (f32::MIN_POSITIVE, f32::MIN_POSITIVE),
        ];
        for (w, h) in bad {
            for free in [None, Some(10)] {
                let o = LayoutOptions {
                    free,
                    total: 100,
                    gutter: 8.0,
                    ..opts(w, h)
                };
                let blocks = layout(&it, &o);
                assert!(blocks.iter().all(finite), "{w} x {h}: {blocks:?}");
                if w <= 0.0 || h <= 0.0 || !w.is_finite() || !h.is_finite() {
                    assert!(blocks.iter().all(is_free), "{w} x {h}");
                }
            }
        }
    }

    #[test]
    fn bad_gutters_are_ignored_or_clamped() {
        for g in [f32::NAN, f32::INFINITY, -4.0, 1e9] {
            let o = LayoutOptions {
                gutter: g,
                ..opts(300.0, 200.0)
            };
            let blocks = layout(&items(&[5, 4, 3]), &o);
            assert!(blocks.iter().all(finite));
            assert!(blocks.iter().all(|b| b.rect.w >= 0.0 && b.rect.h >= 0.0));
        }
    }

    #[test]
    fn huge_values_stay_finite() {
        let it = items(&[u64::MAX, u64::MAX, u64::MAX - 1, 1, 1, 1, u64::MAX / 2]);
        let o = LayoutOptions {
            free: Some(u64::MAX / 10),
            total: u64::MAX,
            gutter: 8.0,
            ..opts(1200.0, 800.0)
        };
        let blocks = layout(&it, &o);
        assert!(blocks.iter().all(finite));
        let more = blocks
            .iter()
            .find(|b| matches!(b.kind, BlockKind::More { .. }))
            .expect("the three 1s merge");
        assert_eq!(more.real_value, 3);

        // The sum of values overflows u64 inside a More block: saturate.
        let big = items(&[u64::MAX, u64::MAX, u64::MAX, 1, 1, 1]);
        assert!(layout(&big, &opts(5000.0, 4000.0)).iter().all(finite));
        let it = items(&[u64::MAX; 8]);
        assert!(layout(&it, &opts(f32::MAX, f32::MAX)).iter().all(finite));
    }

    #[test]
    fn many_equal_items_fill_the_canvas() {
        let it = items(&vec![1_000_000_000; 200]);
        let blocks = layout(&it, &opts(2000.0, 1500.0));
        assert!(blocks.iter().all(finite));
        assert!(!blocks.is_empty());
    }

    /// Every rect lies inside `bounds`, none overlap, the areas add up to the
    /// bounds and each is proportional to its value.
    fn assert_tiles(rects: &[R], areas: &[f64], bounds: R) {
        assert_eq!(rects.len(), areas.len());
        let eps = 1e-6 * bounds.w.max(bounds.h);
        let mut total = 0.0;
        for (i, (r, want)) in rects.iter().zip(areas).enumerate() {
            assert!(r.x >= bounds.x - eps && r.x + r.w <= bounds.x + bounds.w + eps);
            assert!(r.y >= bounds.y - eps && r.y + r.h <= bounds.y + bounds.h + eps);
            let got = r.w * r.h;
            assert!(
                (got - want).abs() <= 1e-6 * bounds.w * bounds.h,
                "{i}: {got} vs {want}"
            );
            total += got;
            for o in &rects[i + 1..] {
                let ox = (r.x + r.w).min(o.x + o.w) - r.x.max(o.x);
                let oy = (r.y + r.h).min(o.y + o.h) - r.y.max(o.y);
                assert!(ox <= eps || oy <= eps, "{r:?} overlaps {o:?}");
            }
        }
        assert!((total - bounds.w * bounds.h).abs() <= 1e-6 * bounds.w * bounds.h);
    }

    /// Descending values scaled to fill `bounds`, for the direct tests.
    fn scaled_areas(values: &[f64], bounds: R) -> Vec<f64> {
        let sum: f64 = values.iter().sum();
        values
            .iter()
            .map(|v| v * bounds.w * bounds.h / sum)
            .collect()
    }

    fn direct_cases() -> Vec<Vec<f64>> {
        let mut many: Vec<f64> = (1..=60).map(|i| 1000.0 / f64::from(i)).collect();
        many.push(0.5);
        vec![
            vec![1.0],
            vec![5.0, 5.0],
            vec![60.0, 30.0, 10.0],
            vec![99.0, 79.0, 63.0, 33.0],
            vec![1000.0, 200.0, 150.0, 120.0, 100.0],
            vec![9.0, 8.0, 7.0, 6.0, 5.0, 4.0, 3.0, 2.0, 1.0],
            vec![1.0; 17],
            many,
        ]
    }

    const DIRECT_BOUNDS: [R; 3] = [
        R {
            x: 10.0,
            y: 20.0,
            w: 300.0,
            h: 200.0,
        },
        R {
            x: 0.0,
            y: 0.0,
            w: 120.0,
            h: 900.0,
        },
        R {
            x: 5.0,
            y: 7.0,
            w: 1200.0,
            h: 150.0,
        },
    ];

    #[test]
    fn squarify_tiles_the_rect_proportionally() {
        for bounds in DIRECT_BOUNDS {
            for v in direct_cases() {
                let areas = scaled_areas(&v, bounds);
                assert_tiles(&squarify(&areas, bounds), &areas, bounds);
            }
        }
    }

    #[test]
    fn binary_split_tiles_the_rect_proportionally() {
        for bounds in DIRECT_BOUNDS {
            for v in direct_cases() {
                let areas = scaled_areas(&v, bounds);
                assert_tiles(&binary_split(&areas, bounds), &areas, bounds);
            }
        }
    }

    #[test]
    fn binary_split_divides_at_the_cumulative_half_along_the_longer_side() {
        // Total 80, half 40: the cumulative sums are 30, 40, 60, so the cut
        // falls after the second item. The canvas is wider than tall, so the
        // cut is vertical, at half the width.
        let bounds = R {
            x: 0.0,
            y: 0.0,
            w: 800.0,
            h: 100.0,
        };
        let areas = scaled_areas(&[30.0, 10.0, 20.0, 20.0], bounds);
        let rects = binary_split(&areas, bounds);
        let left: f64 = rects[..2].iter().map(|r| r.w * r.h).sum();
        assert!((left - 40.0 / 80.0 * 80_000.0).abs() < 1e-6);
        assert!(rects[..2].iter().all(|r| r.x + r.w <= 400.0 + 1e-9));
        assert!(rects[2..].iter().all(|r| r.x >= 400.0 - 1e-9));
    }

    #[test]
    fn best_layout_picks_the_binary_split_when_it_scores_lower() {
        let bounds = R {
            x: 0.0,
            y: 0.0,
            w: 800.0,
            h: 500.0,
        };
        let values = [99.0, 79.0, 63.0, 33.0];
        let areas = scaled_areas(&values, bounds);
        let (sq, split) = (squarify(&areas, bounds), binary_split(&areas, bounds));
        assert!(
            score(&split, APP) < score(&sq, APP),
            "{} vs {}",
            score(&split, APP),
            score(&sq, APP)
        );
        let best = best_layout(&values, bounds, APP);
        assert_eq!(score(&best, APP), score(&split, APP));
        let same = best
            .iter()
            .zip(&split)
            .all(|(a, b)| a.x == b.x && a.w == b.w && a.h == b.h);
        assert!(same, "the split layout was not returned");
    }

    #[test]
    fn best_layout_keeps_squarified_on_a_tie() {
        let bounds = R {
            x: 0.0,
            y: 0.0,
            w: 400.0,
            h: 400.0,
        };
        let best = best_layout(&[1.0], bounds, APP);
        assert_eq!(best.len(), 1);
        assert_eq!(best[0].w, 400.0);
    }

    #[test]
    fn fitting_never_returns_a_worse_layout_than_pass_zero() {
        // A wide strip: pass 0 scores about 22.6 and the last pass about 43.
        let it = items(&[1000, 200, 150, 120, 100]);
        let (w, h) = (1200.0, 150.0);
        let entries = prepare(&it, w * h);
        assert_eq!(entries.len(), 5);
        let bounds = R {
            x: 0.0,
            y: 0.0,
            w,
            h,
        };
        let pass_zero = best_layout(&floored_values(&entries, w, h), bounds, APP);
        assert!(
            pass_zero.iter().any(|r| r.fails_fit(APP)),
            "pass 0 should have failures"
        );
        let (rects, passes) = fit(&entries, w, h, APP);
        assert!(passes > 0, "fitting should run");
        assert!(
            score(&rects, APP) <= score(&pass_zero, APP),
            "{} vs pass 0 {}",
            score(&rects, APP),
            score(&pass_zero, APP)
        );
    }

    #[test]
    fn fitting_never_returns_a_worse_layout_than_pass_zero_on_the_perf_input() {
        let it = perf_items();
        let (w, h) = (5000.0, 4000.0);
        let entries = prepare(&it, w * h);
        let bounds = R {
            x: 0.0,
            y: 0.0,
            w,
            h,
        };
        let pass_zero = best_layout(&floored_values(&entries, w, h), bounds, APP);
        let (rects, _) = fit(&entries, w, h, APP);
        assert!(score(&rects, APP) <= score(&pass_zero, APP));
    }

    #[test]
    fn more_is_placed_at_its_value_sorted_position() {
        let (blocks, _) = layout_inner(&mockup_categories(), &mockup_options());
        let values: Vec<u64> = blocks
            .iter()
            .filter(|b| !is_free(b))
            .map(|b| b.real_value)
            .collect();
        assert!(values.windows(2).all(|p| p[0] >= p[1]), "{values:?}");
        // More (43.8 GB) sits between 50.9 GB and 40.8 GB.
        assert!(matches!(blocks[6].kind, BlockKind::More { .. }));
    }

    #[test]
    fn more_goes_after_kept_items_of_equal_value() {
        // More sums to 600, the same as the second and third items.
        let it = items(&[1000, 600, 600, 200, 200, 200]);
        let blocks = layout(&it, &opts(300.0, 200.0));
        let kinds: Vec<&BlockKind> = blocks.iter().map(|b| &b.kind).collect();
        assert_eq!(blocks.len(), 4);
        assert!(matches!(kinds[0], BlockKind::Item(0)));
        assert!(matches!(kinds[1], BlockKind::Item(1)));
        assert!(matches!(kinds[2], BlockKind::Item(2)));
        assert!(matches!(kinds[3], BlockKind::More { .. }));
    }

    #[test]
    fn no_items_are_placed_when_the_strip_takes_the_whole_width() {
        for (w, free, total) in [(100.0, 10, 1000), (112.0, 10, 1000), (500.0, 1000, 1000)] {
            let o = LayoutOptions {
                free: Some(free),
                total,
                ..opts(w, 300.0)
            };
            let blocks = layout(&items(&[5, 4, 3]), &o);
            assert_eq!(blocks.len(), 1, "width {w}");
            assert!(is_free(&blocks[0]));
        }
    }

    /// 2,000 pseudo-random values in [1, 2] x 1e9 (R10.4), from a fixed LCG.
    fn perf_items() -> Vec<Item> {
        let mut s: u64 = 0x9E37_79B9_7F4A_7C15;
        (0..2000u32)
            .map(|key| {
                s = s
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                Item {
                    key,
                    value: 1_000_000_000 + (s >> 33) % 1_000_000_001,
                }
            })
            .collect()
    }

    /// Best of 20 runs of `layout` on `canvas`, with the block count of one run.
    fn best_of_20(it: &[Item], canvas: (f32, f32)) -> (std::time::Duration, usize, usize) {
        let o = LayoutOptions {
            gutter: 8.0,
            ..opts(canvas.0, canvas.1)
        };
        let (blocks, passes) = layout_inner(it, &o);
        let best = (0..20)
            .map(|_| {
                let t = Instant::now();
                let out = layout(it, &o);
                let d = t.elapsed();
                assert_eq!(out.len(), blocks.len());
                d
            })
            .min()
            .unwrap();
        (best, blocks.len(), passes)
    }

    #[test]
    #[ignore = "timing test: run with --release"]
    fn layout_2000_blocks_under_4ms() {
        let it = perf_items();
        // R10.4's canvas: about 3% of the smallest items still merge into More.
        let (ruled, n, passes) = best_of_20(&it, (5000.0, 4000.0));
        eprintln!("layout 5000x4000: {n} blocks, {passes} passes, best of 20 = {ruled:?}");
        assert!(n >= 1900, "{n} blocks");
        // A canvas big enough that all 2,000 items keep their own block.
        let (full, n, passes) = best_of_20(&it, (5000.0, 4400.0));
        eprintln!("layout 5000x4400: {n} blocks, {passes} passes, best of 20 = {full:?}");
        assert_eq!(n, 2000);
        for best in [ruled, full] {
            assert!(best.as_secs_f64() < 0.004, "best of 20 was {best:?}");
        }
    }
}
