//! Search over an [`Index`]: query tokens and a trigram index over names.
//!
//! [`parse_query`] splits a query string into free text plus filters
//! (`>1gb`, `older:1y`, `kind:dev`, `ext:raw`). [`SearchIndex`] answers the
//! text part without scanning the tree:
//!
//! * text of three or more bytes is a substring match on names: the posting
//!   lists of its trigrams are intersected (smallest first, lazily) and each
//!   survivor is verified;
//! * text of one or two bytes is a prefix match on names, served by prefix
//!   lists keyed on the first one and two lowercased bytes;
//! * text that contains `/` is a substring match on the display path. Only
//!   candidates are tested, by walking up their parents, so no display path
//!   is built for the rest;
//! * empty text with filters ranks the whole tree.
//!
//! Posting lists hold *rank positions*, not node ids. A node's rank is its
//! place in the final order (directories first, then larger first, then lower
//! id), so every list is already in result order and a query that matches
//! many nodes stops after the first `limit` of them instead of ranking all.
//!
//! The root and [`flags::HARDLINK_DUP`] nodes are never results. Category
//! labels are not nodes; callers that want category rows use
//! [`Category::ALL`] and [`Category::label`] themselves.

use crate::classify::Category;
use crate::index::{flags, Index, NodeId};
use rayon::prelude::*;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds in an average month (365.2425 days / 12), for `older:`.
const AVG_MONTH_SECS: i64 = 2_629_746;

/// A parsed search query. A zero or `None` filter is not applied.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query {
    /// Free text: what is left after the tokens are taken out, single-space
    /// joined, case as typed.
    pub text: String,
    /// Keep nodes with `allocated >= min_bytes`.
    pub min_bytes: u64,
    /// Keep nodes whose `mtime` is older than this many average months.
    pub older_than_months: u32,
    /// Keep nodes of this category.
    pub category: Option<Category>,
    /// Keep nodes whose name ends in `.<ext>` (lowercase, no dot).
    pub ext: Option<String>,
}

/// Parse a query string. Whitespace separates tokens:
///
/// * `>Ngb` / `>Nmb` (case-insensitive, `N` may have a fraction, decimal
///   units) sets `min_bytes`;
/// * `older:Ny` / `older:Nm` (`N` a whole number) sets `older_than_months`;
/// * `kind:<p>` picks the first [`Category::ALL`] entry whose label starts
///   with `p`, ignoring case; with no match the token is dropped;
/// * `ext:<e>` sets `ext`, lowercased and without a leading dot.
///
/// Anything else, including a malformed token such as `>xgb`, stays in
/// `text`. Repeated size or age tokens combine to the stricter one; for
/// `kind:` and `ext:` the last one wins.
pub fn parse_query(s: &str) -> Query {
    let mut q = Query::default();
    let mut words = Vec::new();
    for tok in s.split_whitespace() {
        if !apply_token(&mut q, tok) {
            words.push(tok);
        }
    }
    q.text = words.join(" ");
    q
}

/// Apply `tok` to `q`. False when it is not a well-formed token.
fn apply_token(q: &mut Query, tok: &str) -> bool {
    if let Some(rest) = tok.strip_prefix('>') {
        return match parse_size(rest) {
            Some(bytes) => {
                q.min_bytes = q.min_bytes.max(bytes);
                true
            }
            None => false,
        };
    }
    let Some((key, val)) = tok.split_once(':') else {
        return false;
    };
    match key.to_ascii_lowercase().as_str() {
        "older" => match parse_months(val) {
            Some(m) => {
                q.older_than_months = q.older_than_months.max(m);
                true
            }
            None => false,
        },
        "kind" => {
            if let Some(c) = category_by_prefix(val) {
                q.category = Some(c);
            }
            true
        }
        "ext" => {
            let e = val.trim_start_matches('.').to_lowercase();
            if !e.is_empty() {
                q.ext = Some(e);
            }
            true
        }
        _ => false,
    }
}

/// `1.5gb` / `250MB` to bytes. Integer arithmetic, so `0.3gb` is exactly
/// 300_000_000.
fn parse_size(s: &str) -> Option<u64> {
    let lower = s.to_ascii_lowercase();
    let (num, unit) = if let Some(n) = lower.strip_suffix("gb") {
        (n, 1_000_000_000u128)
    } else {
        (lower.strip_suffix("mb")?, 1_000_000u128)
    };
    let (whole, frac) = num.split_once('.').unwrap_or((num, ""));
    let digits = |d: &str| d.bytes().all(|b| b.is_ascii_digit());
    if (whole.is_empty() && frac.is_empty()) || !digits(whole) || !digits(frac) {
        return None;
    }
    let whole: u128 = if whole.is_empty() {
        0
    } else {
        whole.parse().unwrap_or(u128::MAX >> 64)
    };
    // Digits past the twelfth cannot change a byte count.
    let frac = &frac[..frac.len().min(12)];
    let frac_bytes = if frac.is_empty() {
        0
    } else {
        frac.parse::<u128>().ok()? * unit / 10u128.pow(frac.len() as u32)
    };
    let total = whole.saturating_mul(unit).saturating_add(frac_bytes);
    Some(u64::try_from(total).unwrap_or(u64::MAX))
}

/// `2y` / `18m` to months.
fn parse_months(s: &str) -> Option<u32> {
    let lower = s.to_ascii_lowercase();
    let (num, per_unit) = if let Some(n) = lower.strip_suffix('y') {
        (n, 12)
    } else {
        (lower.strip_suffix('m')?, 1)
    };
    if num.is_empty() || !num.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(
        num.parse::<u32>()
            .unwrap_or(u32::MAX)
            .saturating_mul(per_unit),
    )
}

/// The first category whose label starts with `prefix`, ignoring case.
fn category_by_prefix(prefix: &str) -> Option<Category> {
    let prefix = prefix.to_lowercase();
    if prefix.is_empty() {
        return None;
    }
    Category::ALL
        .into_iter()
        .find(|c| c.label().to_lowercase().starts_with(&prefix))
}

/// Lowercase `name` into `buf`: the form the indexes and queries share.
/// Non-UTF-8 bytes become U+FFFD first, like [`Index::display_path`].
fn lower_into(name: &[u8], buf: &mut Vec<u8>) {
    buf.clear();
    if name.is_ascii() {
        buf.extend(name.iter().map(u8::to_ascii_lowercase));
    } else {
        buf.extend_from_slice(String::from_utf8_lossy(name).to_lowercase().as_bytes());
    }
}

/// The byte trigram `w[0..3]` as a 24-bit key.
fn gram_key(w: &[u8]) -> u32 {
    (u32::from(w[0]) << 16) | (u32::from(w[1]) << 8) | u32::from(w[2])
}

/// The distinct trigram keys of `bytes`, sorted, in `out`.
fn grams_into(bytes: &[u8], out: &mut Vec<u32>) {
    out.clear();
    out.extend(bytes.windows(3).map(gram_key));
    out.sort_unstable();
    out.dedup();
}

/// The prefix key of a lowercased name: its first two bytes, zero padded.
fn prefix_key(lower: &[u8]) -> Option<usize> {
    let first = *lower.first()?;
    let second = lower.get(1).copied().unwrap_or(0);
    Some((usize::from(first) << 8) | usize::from(second))
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    needle.is_empty() || hay.windows(needle.len()).any(|w| w == needle)
}

/// Index of the first element of `list[from..]` that is `>= target`, found by
/// doubling steps, so a short probe list against a long one is cheap.
fn gallop(list: &[u32], from: usize, target: u32) -> usize {
    let (mut lo, mut hi, mut step) = (from, from, 1usize);
    while hi < list.len() && list[hi] < target {
        lo = hi + 1;
        hi = hi.saturating_add(step);
        step = step.saturating_mul(2);
    }
    let end = hi.saturating_add(1).min(list.len());
    lo + list[lo.min(end)..end].partition_point(|&x| x < target)
}

/// The ranks present in every one of several ascending lists, produced
/// lazily in ascending order. Leapfrogs: whichever list is behind gallops
/// forward to the other's position.
struct Intersection<'a> {
    /// The shortest list, which bounds the result.
    lead: &'a [u32],
    pos: usize,
    /// The other lists, each with its cursor.
    rest: Vec<(&'a [u32], usize)>,
}

impl<'a> Intersection<'a> {
    fn new(mut lists: Vec<&'a [u32]>) -> Self {
        lists.sort_by_key(|l| l.len());
        let mut lists = lists.into_iter();
        Intersection {
            lead: lists.next().unwrap_or(&[]),
            pos: 0,
            rest: lists.map(|l| (l, 0)).collect(),
        }
    }
}

impl Iterator for Intersection<'_> {
    type Item = u32;

    fn next(&mut self) -> Option<u32> {
        'candidates: loop {
            let &c = self.lead.get(self.pos)?;
            for (list, cur) in &mut self.rest {
                *cur = gallop(list, *cur, c);
                let &x = list.get(*cur)?;
                if x != c {
                    self.pos = gallop(self.lead, self.pos, x);
                    continue 'candidates;
                }
            }
            self.pos += 1;
            return Some(c);
        }
    }
}

/// Rank key: smaller is better. Directories first, then larger, then lower id.
type Key = (bool, Reverse<u64>, u32);

/// How many candidates a query looks at on one thread before it hands the
/// rest to all of them. Most queries fill their `limit` well inside this.
const SERIAL_BUDGET: usize = 8192;

/// Candidates per parallel work item.
const CHUNK: usize = 1 << 14;

/// The best `limit` keys seen so far.
struct TopK {
    heap: BinaryHeap<Key>,
    limit: usize,
}

impl TopK {
    fn new(limit: usize) -> Self {
        TopK {
            heap: BinaryHeap::new(),
            limit,
        }
    }

    fn is_full(&self) -> bool {
        self.heap.len() >= self.limit
    }

    /// Would `key` make it into the result?
    fn beats(&self, key: &Key) -> bool {
        !self.is_full() || self.heap.peek().is_some_and(|worst| key < worst)
    }

    /// True when the result is full of directories that all have at least
    /// `allocated` bytes, so nothing of at most that size can get in.
    fn out_of_reach(&self, allocated: u64) -> bool {
        self.is_full()
            && self
                .heap
                .peek()
                .is_some_and(|&(not_dir, Reverse(worst), _)| !not_dir && allocated < worst)
    }

    fn push(&mut self, key: Key) {
        if self.is_full() {
            self.heap.pop();
        }
        self.heap.push(key);
    }

    fn merge(&mut self, other: TopK) {
        for key in other.heap {
            if self.beats(&key) {
                self.push(key);
            }
        }
    }

    fn finish(self) -> Vec<NodeId> {
        self.heap
            .into_sorted_vec()
            .into_iter()
            .map(|(_, _, id)| NodeId(id))
            .collect()
    }
}

/// The filters of one query.
struct Run<'a> {
    index: &'a Index,
    min_bytes: u64,
    /// Keep nodes with `mtime < cutoff`.
    cutoff: Option<i64>,
    category: Option<u8>,
    ext: Option<&'a str>,
    /// Candidates per parallel work item.
    chunk: usize,
}

impl Run<'_> {
    /// Offer node `id` to `top`. `text_ok` is the text check, run last because
    /// it is the costly one.
    fn consider(&self, top: &mut TopK, id: u32, mut text_ok: impl FnMut(u32) -> bool) {
        if id == 0 {
            return; // the root
        }
        let node = self.index.node(NodeId(id));
        if node.has(flags::HARDLINK_DUP)
            || node.allocated < self.min_bytes
            || self.cutoff.is_some_and(|c| node.mtime >= c)
            || self.category.is_some_and(|c| node.category != c)
        {
            return;
        }
        let key = (!node.is_dir(), Reverse(node.allocated), id);
        if top.beats(&key) && self.ext_ok(id) && text_ok(id) {
            top.push(key);
        }
    }

    fn ext_ok(&self, id: u32) -> bool {
        let Some(want) = self.ext else {
            return true;
        };
        let name = self.index.name(NodeId(id));
        let Some(dot) = name.iter().rposition(|&b| b == b'.') else {
            return false;
        };
        let part = &name[dot + 1..];
        if want.is_ascii() {
            part.eq_ignore_ascii_case(want.as_bytes())
        } else {
            String::from_utf8_lossy(part).to_lowercase() == want
        }
    }

    /// Consider every node in id order on all threads. For filters so
    /// selective that ranked order would find too few hits early.
    fn scan_all(&self, limit: usize) -> TopK {
        let n = self.index.len() as u32;
        let chunks = (n as usize).div_ceil(self.chunk) as u32;
        (0..chunks)
            .into_par_iter()
            .map(|c| {
                let mut top = TopK::new(limit);
                let start = c as usize * self.chunk;
                for id in start..(start + self.chunk).min(n as usize) {
                    self.consider(&mut top, id as u32, |_| true);
                }
                top
            })
            .reduce(
                || TopK::new(limit),
                |mut a, b| {
                    a.merge(b);
                    a
                },
            )
    }
}

/// Posting lists for ⌘K search. Build once per scan with
/// [`SearchIndex::build`], query on every keystroke.
///
/// Everything is a flat array of `u32` with no per-entry allocation: about
/// 4 bytes per distinct (name, trigram) pair, 12 bytes per name for the
/// prefix lists and the rank table.
#[derive(Debug, Clone)]
pub struct SearchIndex {
    /// Number of nodes the lists were built from.
    node_count: usize,
    /// [`SERIAL_BUDGET`] and [`CHUNK`]; fields so tests can shrink them.
    serial_budget: usize,
    chunk: usize,
    /// Node id of each rank. The root and hard-link duplicates have none.
    by_rank: Vec<u32>,
    /// Ranks below this are directories.
    dir_count: usize,
    /// Distinct trigram keys, ascending.
    gram_keys: Vec<u32>,
    /// `gram_offsets[i]..gram_offsets[i + 1]` is the posting list of
    /// `gram_keys[i]` in `gram_ids`.
    gram_offsets: Vec<u32>,
    /// Posting lists: ranks, ascending and without repeats within a list.
    gram_ids: Vec<u32>,
    /// 65 537 offsets into `prefix2_ids`, one slot per two-byte prefix key.
    prefix2_offsets: Vec<u32>,
    /// Ranks grouped by the first two lowercased bytes (a one-byte name is
    /// padded with zero), ascending within a group.
    prefix2_ids: Vec<u32>,
    /// 257 offsets into `prefix1_ids`, one slot per first byte.
    prefix1_offsets: Vec<u32>,
    /// Ranks grouped by the first lowercased byte, ascending within a group.
    prefix1_ids: Vec<u32>,
}

/// Turn per-slot counts into start offsets in place; returns the offsets
/// (one more than there are slots).
fn counts_to_offsets(counts: &mut [u32]) -> Vec<u32> {
    let mut offsets = Vec::with_capacity(counts.len() + 1);
    let mut total = 0u32;
    for slot in counts.iter_mut() {
        offsets.push(total);
        let count = *slot;
        *slot = total;
        total = total.saturating_add(count);
    }
    offsets.push(total);
    offsets
}

impl SearchIndex {
    /// Index the names of `index`, lowercased. The root and
    /// [`flags::HARDLINK_DUP`] nodes are left out.
    pub fn build(index: &Index) -> SearchIndex {
        let n = index.len();
        let indexed =
            |id: usize| id != 0 && !index.node(NodeId(id as u32)).has(flags::HARDLINK_DUP);

        // Rank: dirs first, larger first, lower id first, packed into a
        // `u128` so a plain integer sort gives the order.
        let mut keys: Vec<u128> = (0..n)
            .filter(|&id| indexed(id))
            .map(|id| {
                let node = index.node(NodeId(id as u32));
                (u128::from(!node.is_dir()) << 96)
                    | (u128::from(u64::MAX - node.allocated) << 32)
                    | id as u128
            })
            .collect();
        keys.par_sort_unstable();
        let dir_count = keys.partition_point(|&k| k >> 96 == 0);
        let by_rank: Vec<u32> = keys.iter().map(|&k| k as u32).collect();
        drop(keys);

        let mut buf = Vec::new();
        let mut grams = Vec::new();
        let mut gram_counts = vec![0u32; 1 << 24];
        let mut prefix2_counts = vec![0u32; 1 << 16];
        let mut prefix1_counts = vec![0u32; 256];

        // Pass 1, in id order (names are stored in id order): count. Two
        // passes fill flat arrays without an intermediate pair list.
        for id in (0..n).filter(|&i| indexed(i)) {
            lower_into(index.name(NodeId(id as u32)), &mut buf);
            grams_into(&buf, &mut grams);
            for &g in &grams {
                gram_counts[g as usize] += 1;
            }
            if let Some(k) = prefix_key(&buf) {
                prefix2_counts[k] += 1;
                prefix1_counts[k >> 8] += 1;
            }
        }

        // Start offsets, which also serve as the write cursors below. Only
        // trigrams that occur get a key.
        let mut gram_keys = Vec::new();
        let mut gram_offsets = Vec::new();
        let mut total = 0u32;
        for (key, slot) in gram_counts.iter_mut().enumerate() {
            if *slot != 0 {
                gram_keys.push(key as u32);
                gram_offsets.push(total);
                let count = *slot;
                *slot = total;
                total = total.saturating_add(count);
            }
        }
        gram_offsets.push(total);
        let prefix2_offsets = counts_to_offsets(&mut prefix2_counts);
        let prefix1_offsets = counts_to_offsets(&mut prefix1_counts);

        // Pass 2, in rank order, so every list comes out in rank order.
        let mut gram_ids = vec![0u32; total as usize];
        let mut prefix2_ids = vec![0u32; by_rank.len()];
        let mut prefix1_ids = vec![0u32; by_rank.len()];
        for (rank, &id) in by_rank.iter().enumerate() {
            let rank = rank as u32;
            lower_into(index.name(NodeId(id)), &mut buf);
            grams_into(&buf, &mut grams);
            for &g in &grams {
                let cursor = &mut gram_counts[g as usize];
                gram_ids[*cursor as usize] = rank;
                *cursor += 1;
            }
            if let Some(k) = prefix_key(&buf) {
                prefix2_ids[prefix2_counts[k] as usize] = rank;
                prefix2_counts[k] += 1;
                prefix1_ids[prefix1_counts[k >> 8] as usize] = rank;
                prefix1_counts[k >> 8] += 1;
            }
        }
        SearchIndex {
            node_count: n,
            serial_budget: SERIAL_BUDGET,
            chunk: CHUNK,
            by_rank,
            dir_count,
            gram_keys,
            gram_offsets,
            gram_ids,
            prefix2_offsets,
            prefix2_ids,
            prefix1_offsets,
            prefix1_ids,
        }
    }

    /// Approximate heap size of the index, in bytes.
    pub fn heap_bytes(&self) -> usize {
        4 * (self.by_rank.capacity()
            + self.gram_keys.capacity()
            + self.gram_offsets.capacity()
            + self.gram_ids.capacity()
            + self.prefix2_offsets.capacity()
            + self.prefix2_ids.capacity()
            + self.prefix1_offsets.capacity()
            + self.prefix1_ids.capacity())
    }

    /// Up to `limit` nodes matching `q`, best first: directories, then
    /// everything else, then larger `allocated` first, then lower id.
    ///
    /// Text without `/` is a case-insensitive match on the node name:
    /// a prefix match for one or two bytes, a substring match otherwise.
    /// Text with `/` is a substring match on the display path, so a folder
    /// and everything below it match `caches/home`. Empty text applies only
    /// the filters; a query with neither text nor a filter matches nothing.
    ///
    /// The order follows the sizes seen by [`SearchIndex::build`]. `index`
    /// must be the index this was built from; for any other index of a
    /// different size the result is empty.
    pub fn search(&self, index: &Index, q: &Query, limit: usize) -> Vec<NodeId> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
        self.search_at(index, q, limit, now)
    }

    /// [`SearchIndex::search`] with the clock for `older:` given.
    fn search_at(&self, index: &Index, q: &Query, limit: usize, now: i64) -> Vec<NodeId> {
        let text = q.text.to_lowercase();
        let has_filter =
            q.min_bytes > 0 || q.older_than_months > 0 || q.category.is_some() || q.ext.is_some();
        if limit == 0 || self.node_count != index.len() || (text.is_empty() && !has_filter) {
            return Vec::new();
        }
        let run = Run {
            index,
            min_bytes: q.min_bytes,
            cutoff: (q.older_than_months > 0).then(|| {
                let age = i64::from(q.older_than_months).saturating_mul(AVG_MONTH_SECS);
                now.saturating_sub(age)
            }),
            category: q.category.map(|c| c as u8),
            ext: q.ext.as_deref(),
            chunk: self.chunk,
        };
        let needle = text.as_bytes();
        // `ext:zip` alone: names containing `.zip` are the candidates.
        let ext_needle = (text.is_empty())
            .then(|| {
                q.ext
                    .as_deref()
                    .filter(|e| e.len() >= 2)
                    .map(|e| format!(".{e}"))
            })
            .flatten();
        let top = if let Some(dotted) = ext_needle {
            let cands = self.substring_candidates(dotted.as_bytes());
            self.rank_list(&run, cands, limit, |_, _| true)
        } else if text.is_empty() {
            self.rank_everything(&run, limit)
        } else if text.contains('/') {
            self.search_path(&run, &text, limit)
        } else if needle.len() <= 2 {
            self.rank_list(
                &run,
                self.prefix_list(needle).iter().copied(),
                limit,
                |_, _| true,
            )
        } else {
            // Three bytes: the one trigram list is already exact.
            let exact = needle.len() == 3;
            let cands = self.substring_candidates(needle);
            self.rank_list(&run, cands, limit, |id, buf| {
                exact || name_contains(index, id, needle, buf)
            })
        };
        top.finish()
    }

    /// Rank the candidates in `list` (ranks, ascending) that pass the
    /// filters and `verify`. Walks the list in order and stops at `limit`
    /// hits; if a selective filter keeps it from filling up within the serial
    /// budget, the rest is processed on all threads.
    fn rank_list(
        &self,
        run: &Run,
        mut cands: impl Iterator<Item = u32>,
        limit: usize,
        verify: impl Fn(u32, &mut Vec<u8>) -> bool + Sync,
    ) -> TopK {
        let mut top = TopK::new(limit);
        let mut buf = Vec::new();
        for rank in cands.by_ref().take(self.serial_budget) {
            let id = self.by_rank[rank as usize];
            run.consider(&mut top, id, |id| verify(id, &mut buf));
            if top.is_full() {
                return top;
            }
        }
        let rest: Vec<u32> = cands.collect();
        let rest = rest
            .par_chunks(self.chunk)
            .map(|chunk| {
                let mut top = TopK::new(limit);
                let mut buf = Vec::new();
                for &rank in chunk {
                    let id = self.by_rank[rank as usize];
                    run.consider(&mut top, id, |id| verify(id, &mut buf));
                }
                top
            })
            .reduce(
                || TopK::new(limit),
                |mut a, b| {
                    a.merge(b);
                    a
                },
            );
        top.merge(rest);
        top
    }

    /// Rank every node that passes the filters, with no text to match.
    ///
    /// Only ranks that can pass `min_bytes` are looked at: sizes fall along
    /// each of the two runs (directories, then the rest), so a binary search
    /// finds where they drop below it. Those ranks are walked in order,
    /// stopping at `limit` hits. When hits are rare, a filter-less pass goes
    /// over all nodes in id order on all threads, and a size-limited one
    /// over just the eligible ranks.
    fn rank_everything(&self, run: &Run, limit: usize) -> TopK {
        let reaches = |&id: &u32| run.index.node(NodeId(id)).allocated >= run.min_bytes;
        let (dirs, files) = self.by_rank.split_at(self.dir_count);
        let eligible = [
            0..dirs.partition_point(reaches),
            self.dir_count..self.dir_count + files.partition_point(reaches),
        ];
        let mut top = TopK::new(limit);
        let mut seen = 0;
        for (i, range) in eligible.iter().enumerate() {
            for rank in range.clone() {
                if top.is_full() {
                    return top;
                }
                if seen >= self.serial_budget {
                    let rest = [rank..range.end, eligible[1].clone()];
                    let rest = if i == 0 { &rest[..] } else { &rest[..1] };
                    let total: usize = eligible.iter().map(|r| r.len()).sum();
                    return if total > self.by_rank.len() / 4 {
                        run.scan_all(limit)
                    } else {
                        self.rank_ranges(run, rest, limit)
                    };
                }
                run.consider(&mut top, self.by_rank[rank], |_| true);
                seen += 1;
            }
        }
        top
    }

    /// Rank every node whose rank is in `ranges`, on all threads.
    fn rank_ranges(&self, run: &Run, ranges: &[std::ops::Range<usize>], limit: usize) -> TopK {
        let pieces: Vec<std::ops::Range<usize>> = ranges
            .iter()
            .flat_map(|r| {
                (r.start..r.end)
                    .step_by(self.chunk)
                    .map(|s| s..(s + self.chunk).min(r.end))
            })
            .collect();
        pieces
            .into_par_iter()
            .map(|piece| {
                let mut top = TopK::new(limit);
                for rank in piece {
                    run.consider(&mut top, self.by_rank[rank], |_| true);
                }
                top
            })
            .reduce(
                || TopK::new(limit),
                |mut a, b| {
                    a.merge(b);
                    a
                },
            )
    }

    /// The posting list of a trigram key.
    fn gram_list(&self, key: u32) -> &[u32] {
        let Ok(i) = self.gram_keys.binary_search(&key) else {
            return &[];
        };
        match (self.gram_offsets.get(i), self.gram_offsets.get(i + 1)) {
            (Some(&s), Some(&e)) => self.gram_ids.get(s as usize..e as usize).unwrap_or(&[]),
            _ => &[],
        }
    }

    /// Ranks of the names whose lowercased bytes start with the one or two
    /// bytes `p` (empty for any other length).
    fn prefix_list(&self, p: &[u8]) -> &[u32] {
        let (offsets, ids, slot) = match *p {
            [a] => (&self.prefix1_offsets, &self.prefix1_ids, usize::from(a)),
            [a, b] => (
                &self.prefix2_offsets,
                &self.prefix2_ids,
                (usize::from(a) << 8) | usize::from(b),
            ),
            _ => return &[],
        };
        match (offsets.get(slot), offsets.get(slot + 1)) {
            (Some(&s), Some(&e)) => ids.get(s as usize..e as usize).unwrap_or(&[]),
            _ => &[],
        }
    }

    /// A superset of the ranks of names containing `needle` (three or more
    /// bytes): the ranks whose names have all of its trigrams. Exact for a
    /// three byte needle.
    fn substring_candidates(&self, needle: &[u8]) -> Intersection<'_> {
        let mut grams = Vec::new();
        grams_into(needle, &mut grams);
        Intersection::new(grams.iter().map(|&g| self.gram_list(g)).collect())
    }

    /// Path queries. `text` is lowercased and contains `/`.
    ///
    /// A node matches when its display path contains `text`. The match ends
    /// in some ancestor-or-self `A`, and since `text` after its last `/` has
    /// no `/`, that tail is a prefix of `A`'s own name. So the nodes to find
    /// are the `A`s ([`ends_here`]), and the result is each `A` with its
    /// subtree. Text found inside the root's own path matches every node.
    ///
    /// `A`s are found from a *host*: a node whose name carries one of the
    /// segments of `text` (see [`SearchIndex::path_hosts`]), then following
    /// the later segments down by name. The segments that are in the root's
    /// path above the scan have no node, so the root also hosts the segment
    /// its path ends with.
    fn search_path(&self, run: &Run, text: &str, limit: usize) -> TopK {
        let index = run.index;
        let root_path = index.display_path(index.root()).to_lowercase();
        if root_path.contains(text) {
            return self.rank_everything(run, limit);
        }
        let segs: Vec<&str> = text.split('/').collect();
        let k = segs.len() - 1;
        let test = |&id: &u32| id != 0 && ends_here(index, &root_path, text, &segs, id);
        let par = |cands: Vec<u32>| -> Vec<u32> {
            if cands.len() >= self.chunk {
                cands.into_par_iter().filter(|id| test(id)).collect()
            } else {
                cands.into_iter().filter(|id| test(id)).collect()
            }
        };
        let mut ends = Vec::new();
        match self.path_hosts(index, &segs) {
            Some((j, hosts)) => ends.extend(par(self.follow(index, &hosts, &segs, j))),
            None => {
                let all = (1..index.len() as u32).into_par_iter();
                ends.extend(all.filter(|id| test(id)).collect::<Vec<u32>>());
            }
        }
        // Segments above the scan root: the root hosts the one its path ends with.
        let mut end = 0;
        for j in 0..k {
            end += segs[j].len();
            if root_path.ends_with(&text[..end]) {
                ends.extend(par(self.follow(index, &[0], &segs, j)));
            }
            end += 1;
        }
        ends.sort_unstable();
        ends.dedup();
        rank_subtrees(run, &ends, limit)
    }

    /// Pick the cheapest segment of a path query to look up, and return its
    /// index `j` with the nodes that may host it. Hosts of an earlier
    /// segment are folders, since they have to hold the rest of the path.
    /// `None` when no segment is usable (all empty or one or two bytes with
    /// only a name's end to go on), which means every node is a candidate.
    fn path_hosts(&self, index: &Index, segs: &[&str]) -> Option<(usize, Vec<u32>)> {
        let k = segs.len() - 1;
        // Per segment: its posting lists, and whether they cover folders only.
        let mut best: Option<(usize, usize, Vec<&[u32]>)> = None;
        for (j, seg) in segs.iter().enumerate() {
            let lists: Vec<&[u32]> = match seg.len() {
                0 => continue,
                // A one or two byte segment is the start of a name (the tail
                // or a whole interior name), never just the end of one.
                1 | 2 if j == 0 => continue,
                1 | 2 => vec![self.prefix_list(seg.as_bytes())],
                _ => {
                    let mut grams = Vec::new();
                    grams_into(seg.as_bytes(), &mut grams);
                    grams.iter().map(|&g| self.gram_list(g)).collect()
                }
            };
            let smallest = lists.iter().map(|l| l.len()).min().unwrap_or(0);
            let cost = if j < k {
                // Folders sort first, so they are a prefix of the list.
                let l = lists.iter().min_by_key(|l| l.len())?;
                8 * l.partition_point(|&r| (r as usize) < self.dir_count)
            } else {
                smallest
            };
            if best.as_ref().is_none_or(|b| cost < b.0) {
                best = Some((cost, j, lists));
            }
        }
        let (_, j, lists) = best?;
        let ranks = Intersection::new(lists);
        let hosts = if j < k {
            // Keep the folders whose name really fits the segment, so their
            // children are not read for nothing.
            let mut buf = Vec::new();
            ranks
                .take_while(|&r| (r as usize) < self.dir_count)
                .map(|r| self.by_rank[r as usize])
                .filter(|&id| {
                    lower_into(index.name(NodeId(id)), &mut buf);
                    if j == 0 {
                        buf.ends_with(segs[0].as_bytes())
                    } else {
                        buf == segs[j].as_bytes()
                    }
                })
                .collect()
        } else {
            ranks.map(|r| self.by_rank[r as usize]).collect()
        };
        Some((j, hosts))
    }

    /// From `hosts` of segment `j`, the nodes reached by following the later
    /// segments down: each middle one is a child's whole name, the last one
    /// the start of a child's name. For the last segment itself, the hosts.
    fn follow(&self, index: &Index, hosts: &[u32], segs: &[&str], j: usize) -> Vec<u32> {
        let k = segs.len() - 1;
        let mut cur = hosts.to_vec();
        for (level, seg) in segs.iter().enumerate().take(k + 1).skip(j + 1) {
            let step = |h: &u32| -> Vec<u32> {
                let mut buf = Vec::new();
                index
                    .children(NodeId(*h))
                    .filter(|c| {
                        if level == k && seg.is_empty() {
                            return true;
                        }
                        lower_into(index.name(*c), &mut buf);
                        if level == k {
                            buf.starts_with(seg.as_bytes())
                        } else {
                            buf == seg.as_bytes()
                        }
                    })
                    .map(|c| c.0)
                    .collect()
            };
            cur = if cur.len() >= self.chunk / 16 {
                cur.par_iter().flat_map_iter(step).collect()
            } else {
                cur.iter().flat_map(step).collect()
            };
        }
        cur
    }
}

/// Does the lowercased name of `id` contain `needle`?
fn name_contains(index: &Index, id: u32, needle: &[u8], buf: &mut Vec<u8>) -> bool {
    lower_into(index.name(NodeId(id)), buf);
    contains(buf, needle)
}

/// Does a match of `text` (split at `/` into `segs`) end in the name of
/// `id`, i.e. does `text` occur in the lowercased display path of `id` with
/// its last segment starting where the node's own name starts?
///
/// Walks up the parents instead of building the path: the last segment must
/// begin the node's name, each middle segment must equal an ancestor's name,
/// and the first segment must end an ancestor's name. Segments left when the
/// walk reaches the root are matched against the end of the root's path.
fn ends_here(index: &Index, root_path: &str, text: &str, segs: &[&str], id: u32) -> bool {
    let mut buf = Vec::new();
    let k = segs.len() - 1;
    if !segs[k].is_empty() {
        lower_into(index.name(NodeId(id)), &mut buf);
        if !buf.starts_with(segs[k].as_bytes()) {
            return false;
        }
    }
    let mut cur = id;
    // Bytes of `text` up to and including segment `j`.
    let mut end = text.len() - segs[k].len() - 1;
    for j in (0..k).rev() {
        let parent = index.node(NodeId(cur)).parent;
        if parent == 0 {
            return root_path.ends_with(&text[..end]);
        }
        lower_into(index.name(NodeId(parent)), &mut buf);
        if j == 0 {
            return buf.ends_with(segs[0].as_bytes());
        }
        if buf != segs[j].as_bytes() {
            return false;
        }
        end -= segs[j].len() + 1;
        cur = parent;
    }
    true
}

/// Rank every node in the subtrees of `ends`.
///
/// Best first by `allocated`: a folder's size is at least that of anything
/// below it, so once the result is full of folders at least as big as what is
/// left, the rest cannot get in. Nodes under a size filter are not entered.
fn rank_subtrees(run: &Run, ends: &[u32], limit: usize) -> TopK {
    let index = run.index;
    let mut top = TopK::new(limit);
    let set: HashSet<u32> = ends.iter().copied().collect();
    let mut queue: BinaryHeap<(u64, Reverse<u32>)> = BinaryHeap::new();
    let push = |queue: &mut BinaryHeap<_>, id: u32| {
        let allocated = index.node(NodeId(id)).allocated;
        if allocated >= run.min_bytes {
            queue.push((allocated, Reverse(id)));
        }
    };
    for &a in ends {
        // A match nested in another is reached through that one.
        let mut up = index.node(NodeId(a)).parent;
        let mut nested = false;
        while up != u32::MAX {
            if set.contains(&up) {
                nested = true;
                break;
            }
            up = index.node(NodeId(up)).parent;
        }
        if !nested {
            push(&mut queue, a);
        }
    }
    while let Some((allocated, Reverse(id))) = queue.pop() {
        if top.out_of_reach(allocated) {
            break;
        }
        run.consider(&mut top, id, |_| true);
        for child in index.children(NodeId(id)) {
            push(&mut queue, child.0);
        }
    }
    top
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::IndexBuilder;
    use crate::scan::attrs::{ObjType, RawEntry};
    use std::path::Path;

    const NOW: i64 = 2_000_000_000;

    fn entry(name: &[u8], kind: ObjType, allocated: u64, mtime: i64) -> RawEntry {
        RawEntry {
            name: name.to_vec(),
            kind,
            dev: 1,
            inode: 1,
            link_count: 1,
            logical: allocated,
            allocated,
            private_size: None,
            clone_id: None,
            mtime,
            flags: 0,
            mount_point: false,
        }
    }

    fn file(b: &mut IndexBuilder, parent: NodeId, name: &str, size: u64) -> NodeId {
        b.add(parent, &entry(name.as_bytes(), ObjType::File, size, 0), 0)
    }

    fn dir(b: &mut IndexBuilder, parent: NodeId, name: &str) -> NodeId {
        b.add(parent, &entry(name.as_bytes(), ObjType::Dir, 0, 0), 0)
    }

    /// `/data` with Docker, Library/Caches/Homebrew and a few loose files.
    fn sample() -> Index {
        let mut b = IndexBuilder::new(Path::new("/data"));
        let root = b.root();
        let docker = dir(&mut b, root, "Docker");
        file(&mut b, docker, "image.raw", 500);
        file(&mut b, docker, "readme.txt", 5);
        file(&mut b, root, "docker-compose.yml", 10);
        let lib = dir(&mut b, root, "Library");
        let caches = dir(&mut b, lib, "Caches");
        let brew = dir(&mut b, caches, "Homebrew");
        file(&mut b, brew, "bottle.tar.gz", 300);
        file(&mut b, caches, "home.cfg", 7);
        dir(&mut b, lib, "Photos");
        file(&mut b, root, "dog.raw", 100);
        dir(&mut b, root, "DOCS");
        b.finish()
    }

    fn run(index: &Index, query: &str) -> Vec<String> {
        let s = SearchIndex::build(index);
        let ids = s.search(index, &parse_query(query), 100);
        ids.iter()
            .map(|&id| String::from_utf8_lossy(index.name(id)).into_owned())
            .collect()
    }

    fn sorted(mut v: Vec<String>) -> Vec<String> {
        v.sort();
        v
    }

    // ---- parse_query ----

    #[test]
    fn parses_tokens() {
        let q = parse_query("docker >1gb older:1y ext:raw");
        assert_eq!(
            (
                q.text.as_str(),
                q.min_bytes,
                q.older_than_months,
                q.ext.as_deref()
            ),
            ("docker", 1_000_000_000, 12, Some("raw"))
        );
    }

    #[test]
    fn kind_token_matches_label_prefix() {
        assert_eq!(parse_query("kind:dev").category, Some(Category::Developer));
        assert_eq!(parse_query("KIND:VID").category, Some(Category::Videos));
        assert_eq!(
            parse_query("kind:caches").category,
            Some(Category::CachesTemp)
        );
        // "Other" comes before "Other accounts" in Category::ALL.
        assert_eq!(parse_query("kind:other").category, Some(Category::Other));
    }

    #[test]
    fn kind_with_no_match_is_ignored() {
        let q = parse_query("kind:zzz foo");
        assert_eq!(q.category, None);
        assert_eq!(q.text, "foo");
        assert_eq!(parse_query("kind:").category, None);
    }

    #[test]
    fn size_tokens_use_decimal_units_and_may_be_fractional() {
        assert_eq!(parse_query(">1.5gb").min_bytes, 1_500_000_000);
        assert_eq!(parse_query(">250MB").min_bytes, 250_000_000);
        assert_eq!(parse_query(">0.5Gb").min_bytes, 500_000_000);
        assert_eq!(parse_query(">1gb").text, "");
    }

    #[test]
    fn older_token_counts_months_or_years() {
        assert_eq!(parse_query("older:18m").older_than_months, 18);
        assert_eq!(parse_query("older:2y").older_than_months, 24);
        assert_eq!(parse_query("older:2Y").older_than_months, 24);
    }

    #[test]
    fn ext_token_is_lowercased_and_dot_stripped() {
        assert_eq!(parse_query("ext:.RAW").ext.as_deref(), Some("raw"));
        assert_eq!(parse_query("ext:Mov").ext.as_deref(), Some("mov"));
    }

    #[test]
    fn malformed_tokens_stay_in_text() {
        let q = parse_query(">xgb older:abc older:1.5y >1tb in:foo dupes 5gb  big   >");
        assert_eq!(q.min_bytes, 0);
        assert_eq!(q.older_than_months, 0);
        assert_eq!(q.ext, None);
        assert_eq!(q.category, None);
        assert_eq!(
            q.text,
            ">xgb older:abc older:1.5y >1tb in:foo dupes 5gb big >"
        );
    }

    #[test]
    fn text_words_are_joined_by_single_spaces() {
        assert_eq!(parse_query("  my   docs ext:pdf ").text, "my docs");
        assert_eq!(parse_query("").text, "");
    }

    // ---- search ----

    #[test]
    fn finds_by_substring_case_insensitive() {
        let idx = sample();
        assert_eq!(
            sorted(run(&idx, "DOCK")),
            ["Docker", "docker-compose.yml"].map(String::from)
        );
        assert_eq!(run(&idx, "OMPOS"), ["docker-compose.yml"]);
        assert_eq!(run(&idx, "tar.gz"), ["bottle.tar.gz"]);
        assert!(run(&idx, "nothing here").is_empty());
    }

    #[test]
    fn ranks_folders_before_files_then_by_size() {
        let idx = sample();
        // Folders first (Docker 505 before DOCS 0), then files by size.
        assert_eq!(
            run(&idx, "do"),
            ["Docker", "DOCS", "dog.raw", "docker-compose.yml"]
        );
        assert_eq!(run(&idx, "raw"), ["image.raw", "dog.raw"]);
    }

    #[test]
    fn short_text_under_3_chars_uses_prefix_scan() {
        let idx = sample();
        assert_eq!(
            sorted(run(&idx, "do")),
            ["DOCS", "Docker", "docker-compose.yml", "dog.raw"].map(String::from)
        );
        // A 2-char prefix does not match in the middle of a name.
        assert!(!run(&idx, "ck").contains(&"Docker".to_string()));
        assert_eq!(run(&idx, "Do").len(), 4);
    }

    #[test]
    fn one_char_prefix_matches_first_byte_only() {
        let idx = sample();
        assert_eq!(
            sorted(run(&idx, "H")),
            ["Homebrew", "home.cfg"].map(String::from)
        );
        assert_eq!(
            sorted(run(&idx, "p")),
            ["Photos"].map(String::from),
            "only names that start with p"
        );
    }

    #[test]
    fn min_bytes_is_inclusive() {
        let mut b = IndexBuilder::new(Path::new("/data"));
        let root = b.root();
        file(&mut b, root, "x.bin", 500_000);
        file(&mut b, root, "y.bin", 499_999);
        file(&mut b, root, "z.bin", 1_000_000);
        let idx = b.finish();
        assert_eq!(run(&idx, "bin >0.5mb"), ["z.bin", "x.bin"]);
        assert_eq!(run(&idx, "bin >0.500001mb"), ["z.bin"]);
        assert_eq!(run(&idx, "bin >1gb"), Vec::<String>::new());
        // A size token without a unit is plain text.
        assert!(run(&idx, "bin >500").is_empty());
    }

    #[test]
    fn older_filter_uses_average_month_via_search_at() {
        let month = 2_629_746;
        let mut b = IndexBuilder::new(Path::new("/data"));
        let root = b.root();
        for (name, age_months) in [("old.bin", 20), ("edge.bin", 12), ("new.bin", 1)] {
            let mtime = NOW - age_months * month;
            b.add(root, &entry(name.as_bytes(), ObjType::File, 10, mtime), 0);
        }
        // One second younger than 12 months: not older than a year.
        b.add(
            root,
            &entry(b"almost.bin", ObjType::File, 10, NOW - 12 * month + 1),
            0,
        );
        let idx = b.finish();
        let s = SearchIndex::build(&idx);
        let q = parse_query("bin older:1y");
        let ids = s.search_at(&idx, &q, 10, NOW);
        let names: Vec<_> = ids.iter().map(|&i| idx.name(i).to_vec()).collect();
        // mtime < now - 12 months: strictly older. `edge.bin` sits exactly on it.
        assert_eq!(names, [b"old.bin".to_vec()]);
        let q = parse_query("bin older:6m");
        assert_eq!(s.search_at(&idx, &q, 10, NOW).len(), 3);
        let q = parse_query("bin");
        assert_eq!(s.search_at(&idx, &q, 10, NOW).len(), 4);
    }

    #[test]
    fn ext_filter_is_case_insensitive_on_the_last_extension() {
        let mut b = IndexBuilder::new(Path::new("/data"));
        let root = b.root();
        file(&mut b, root, "a.RAW", 5);
        file(&mut b, root, "b.raw", 6);
        file(&mut b, root, "c.raw.txt", 7);
        file(&mut b, root, "raw", 8);
        dir(&mut b, root, "d.raw");
        let idx = b.finish();
        assert_eq!(
            sorted(run(&idx, "ext:raw")),
            ["a.RAW", "b.raw", "d.raw"].map(String::from)
        );
        assert_eq!(run(&idx, "ext:.TXT"), ["c.raw.txt"]);
        assert_eq!(run(&idx, "b ext:raw"), ["b.raw"]);
    }

    #[test]
    fn category_filter_matches_node_category() {
        let mut idx = sample();
        let ids: Vec<NodeId> = idx.ids().collect();
        for id in ids {
            let videos = idx.name(id).ends_with(b".raw");
            idx.node_mut(id).category = if videos {
                Category::Videos
            } else {
                Category::Other
            } as u8;
        }
        assert_eq!(run(&idx, "kind:vid"), ["image.raw", "dog.raw"]);
        assert_eq!(run(&idx, "kind:vid dog"), ["dog.raw"]);
        // Unknown kind: the filter is dropped, not applied.
        assert!(run(&idx, "kind:zzz").is_empty());
        assert_eq!(run(&idx, "kind:zzz dog"), ["dog.raw"]);
    }

    #[test]
    fn path_query_matches_display_path() {
        let idx = sample();
        // The folder, then everything inside it (its path contains the text).
        assert_eq!(
            run(&idx, "caches/home"),
            ["Homebrew", "bottle.tar.gz", "home.cfg"]
        );
        assert_eq!(
            run(&idx, "Library/Caches/Homeb"),
            ["Homebrew", "bottle.tar.gz"]
        );
        // A trailing slash: strictly below the folder.
        assert_eq!(
            run(&idx, "library/caches/"),
            ["Homebrew", "bottle.tar.gz", "home.cfg"]
        );
        // The first segment may be the tail of a name.
        assert_eq!(run(&idx, "ibrary/photos"), ["Photos"]);
        assert!(run(&idx, "photos/home").is_empty());
    }

    #[test]
    fn path_query_reaches_into_the_root_path() {
        let idx = sample();
        // Text inside the root path matches every node below it.
        assert_eq!(run(&idx, "/dat").len(), idx.len() - 1);
        // A match that starts in the root name and ends in a child.
        assert_eq!(
            run(&idx, "data/dock"),
            ["Docker", "image.raw", "docker-compose.yml", "readme.txt"]
        );
    }

    #[test]
    fn empty_text_with_filters_scans_every_node() {
        let idx = sample();
        assert_eq!(
            run(&idx, ">0.0001mb"),
            [
                "Docker",
                "Library",
                "Caches",
                "Homebrew",
                "image.raw",
                "bottle.tar.gz",
                "dog.raw"
            ]
        );
        assert_eq!(run(&idx, "ext:cfg"), ["home.cfg"]);
    }

    #[test]
    fn empty_query_returns_nothing() {
        let idx = sample();
        assert!(run(&idx, "").is_empty());
        assert!(run(&idx, "   ").is_empty());
        assert!(run(&idx, "kind:zzz").is_empty());
    }

    #[test]
    fn root_and_hardlink_dups_are_never_results() {
        let mut b = IndexBuilder::new(Path::new("/data/rootname"));
        let root = b.root();
        file(&mut b, root, "rootname-file", 10);
        let dup = file(&mut b, root, "rootname-dup", 10);
        b.add_flags(dup, flags::HARDLINK_DUP);
        let idx = b.finish();
        assert_eq!(run(&idx, "rootname"), ["rootname-file"]);
        assert_eq!(run(&idx, "ro"), ["rootname-file"]);
        assert_eq!(run(&idx, ">0gb ext:zzz"), Vec::<String>::new());
        assert_eq!(run(&idx, "/data/rootname"), ["rootname-file"]);
        let s = SearchIndex::build(&idx);
        let q = Query {
            min_bytes: 1,
            ..Query::default()
        };
        assert_eq!(s.search(&idx, &q, 10).len(), 1);
    }

    #[test]
    fn non_utf8_and_unicode_names() {
        let mut b = IndexBuilder::new(Path::new("/data"));
        let root = b.root();
        b.add(root, &entry(b"caf\xE9.txt", ObjType::File, 10, 0), 0);
        file(&mut b, root, "\u{c9}COLE notes.txt", 20);
        file(&mut b, root, "\u{65e5}\u{672c}\u{8a9e}.md", 30);
        file(&mut b, root, "plain.txt", 1);
        let idx = b.finish();
        assert_eq!(run(&idx, "caf"), ["caf\u{fffd}.txt"]);
        assert_eq!(run(&idx, "\u{e9}cole"), ["\u{c9}COLE notes.txt"]);
        assert_eq!(run(&idx, "\u{c9}COLE"), ["\u{c9}COLE notes.txt"]);
        assert_eq!(
            run(&idx, "\u{672c}\u{8a9e}"),
            ["\u{65e5}\u{672c}\u{8a9e}.md"]
        );
        assert_eq!(run(&idx, "\u{65e5}"), ["\u{65e5}\u{672c}\u{8a9e}.md"]);
        assert!(run(&idx, "ecole").is_empty());
        assert_eq!(run(&idx, "ext:TXT").len(), 3);
    }

    #[test]
    fn limit_is_respected_and_keeps_the_best() {
        let idx = sample();
        let s = SearchIndex::build(&idx);
        let q = parse_query("do");
        let all = s.search(&idx, &q, 100);
        assert_eq!(all.len(), 4);
        for n in 0..=5 {
            let got = s.search(&idx, &q, n);
            assert_eq!(got, all[..n.min(4)]);
        }
        assert_eq!(s.search(&idx, &q, usize::MAX), all);
    }

    #[test]
    fn equal_keys_order_by_id() {
        let mut b = IndexBuilder::new(Path::new("/data"));
        let root = b.root();
        let ids: Vec<NodeId> = (0..6)
            .map(|i| file(&mut b, root, &format!("same{i}"), 9))
            .collect();
        let idx = b.finish();
        let s = SearchIndex::build(&idx);
        for limit in [3, 6, 100] {
            let got = s.search(&idx, &parse_query("same"), limit);
            assert_eq!(got, ids[..limit.min(6)]);
        }
    }

    #[test]
    fn a_stale_search_index_returns_nothing() {
        let idx = sample();
        let s = SearchIndex::build(&idx);
        let mut b = IndexBuilder::new(Path::new("/data"));
        let root = b.root();
        file(&mut b, root, "dock", 1);
        let other = b.finish();
        assert!(s.search(&other, &parse_query("dock"), 10).is_empty());
    }

    // ---- brute force comparison ----

    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self, n: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((self.0 >> 33) as usize) % n
        }
    }

    fn random_index() -> Index {
        const WORDS: [&str; 14] = [
            "Cache",
            "cache",
            "Docker",
            "doc",
            "node_modules",
            "IMG",
            "img",
            "a",
            "b",
            "ab",
            "Report",
            "home",
            "caf\u{e9}",
            "x.y",
        ];
        const EXTS: [&str; 5] = ["", ".raw", ".TXT", ".txt", ".tar.gz"];
        let mut rng = Lcg(7);
        let mut b = IndexBuilder::new(Path::new("/data/Users"));
        let root = b.root();
        let mut dirs = vec![root];
        for i in 0..1500 {
            let parent = dirs[rng.next(dirs.len())];
            let w = WORDS[rng.next(WORDS.len())];
            let name = format!(
                "{w}{}",
                if rng.next(3) == 0 {
                    i.to_string()
                } else {
                    String::new()
                }
            );
            if rng.next(4) == 0 {
                dirs.push(dir(&mut b, parent, &name));
            } else {
                let full = format!("{name}{}", EXTS[rng.next(EXTS.len())]);
                let size = (rng.next(1000) as u64) * 1000 + rng.next(3) as u64 * 1_000_000;
                let mtime = NOW - (rng.next(40) as i64) * 2_629_746 - rng.next(5) as i64;
                let id = b.add(
                    parent,
                    &entry(full.as_bytes(), ObjType::File, size, mtime),
                    0,
                );
                if rng.next(15) == 0 {
                    b.add_flags(id, flags::HARDLINK_DUP);
                }
            }
        }
        let mut idx = b.finish();
        let ids: Vec<NodeId> = idx.ids().collect();
        for id in ids {
            idx.node_mut(id).category = rng.next(3) as u8;
        }
        idx
    }

    fn brute(index: &Index, q: &Query, limit: usize, now: i64) -> Vec<NodeId> {
        let text = q.text.to_lowercase();
        let mut hits: Vec<NodeId> = index
            .ids()
            .filter(|&id| id != index.root())
            .filter(|&id| {
                let n = index.node(id);
                if n.has(flags::HARDLINK_DUP) || n.allocated < q.min_bytes {
                    return false;
                }
                if q.older_than_months > 0
                    && n.mtime >= now - q.older_than_months as i64 * 2_629_746
                {
                    return false;
                }
                if q.category.is_some_and(|c| n.category != c as u8) {
                    return false;
                }
                let name = String::from_utf8_lossy(index.name(id)).to_lowercase();
                if let Some(e) = &q.ext {
                    match name.rsplit_once('.') {
                        Some((_, x)) if x == e => {}
                        _ => return false,
                    }
                }
                if text.contains('/') {
                    index.display_path(id).to_lowercase().contains(&text)
                } else if text.len() <= 2 {
                    name.starts_with(&text)
                } else {
                    name.contains(&text)
                }
            })
            .collect();
        hits.sort_by_key(|&id| {
            let n = index.node(id);
            (!n.is_dir(), Reverse(n.allocated), id.0)
        });
        hits.truncate(limit);
        hits
    }

    #[test]
    fn matches_brute_force_on_a_random_tree() {
        let idx = random_index();
        let mut s = SearchIndex::build(&idx);
        // Small batches, so the parallel paths run on this small tree too.
        (s.serial_budget, s.chunk) = (16, 64);
        let queries = [
            "a",
            "A",
            "d",
            "i",
            "ab",
            "do",
            "ca",
            "cache",
            "CACHE",
            "doc",
            "img",
            "node_modules",
            "e1",
            "9",
            "report1",
            "x.y",
            "caf\u{e9}",
            "\u{e9}",
            "zzz",
            "cache >1mb",
            "doc ext:txt",
            "img older:6m",
            "img older:2y",
            "kind:vid",
            "kind:dev cache",
            "ext:raw",
            "ext:gz",
            ">2mb",
            ">0.0015gb",
            "older:3y",
            "ab ext:raw",
            "/",
            "users/",
            "users/doc",
            "/data/users/c",
            "data/users/cache",
            "cache/doc",
            "docker/",
            "cache/cache",
            "a/",
            "a/b",
            "ab/a",
            "doc/img/",
            "cache/doc/img",
            "x.y/",
            "caf\u{e9}/",
            "//",
            "a//b",
            "node_modules/doc",
            "ers/c",
            "nomatch/nothing",
            "cache/ doc",
        ];
        let mut checked_nonempty = 0;
        for text in queries {
            let q = parse_query(text);
            for limit in [5, 1000] {
                let got = s.search_at(&idx, &q, limit, NOW);
                let want = brute(&idx, &q, limit, NOW);
                assert_eq!(got, want, "query {text:?} limit {limit}");
                checked_nonempty += usize::from(!want.is_empty());
            }
        }
        assert!(
            checked_nonempty > 60,
            "queries should mostly hit: {checked_nonempty}"
        );
    }

    // ---- performance ----

    /// Deterministic 5M-node index with varied names, in memory.
    fn big_index(nodes: usize) -> Index {
        const WORDS: [&str; 64] = [
            "report",
            "invoice",
            "photo",
            "image",
            "backup",
            "cache",
            "docker",
            "node_modules",
            "project",
            "screenshot",
            "movie",
            "holiday",
            "budget",
            "notes",
            "meeting",
            "draft",
            "final",
            "archive",
            "export",
            "download",
            "music",
            "track",
            "album",
            "video",
            "clip",
            "render",
            "scene",
            "texture",
            "model",
            "build",
            "target",
            "debug",
            "release",
            "log",
            "config",
            "settings",
            "preferences",
            "library",
            "application",
            "support",
            "session",
            "document",
            "letter",
            "resume",
            "contract",
            "receipt",
            "tax",
            "travel",
            "ticket",
            "recipe",
            "garden",
            "family",
            "school",
            "work",
            "client",
            "design",
            "mockup",
            "icon",
            "font",
            "theme",
            "plugin",
            "module",
            "package",
            "vendor",
        ];
        const EXTS: [&str; 16] = [
            "", ".txt", ".pdf", ".jpg", ".png", ".raw", ".mov", ".mp4", ".json", ".log", ".rs",
            ".js", ".zip", ".dmg", ".plist", ".tar.gz",
        ];
        let mut rng = Lcg(42);
        let mut b = IndexBuilder::new(Path::new("/Users/test"));
        let root = b.root();
        let mut e = entry(b"", ObjType::Dir, 0, 0);
        let mut dirs: Vec<NodeId> = vec![root];
        for i in 1..nodes {
            // Mostly shallow parents, sometimes the most recent folder, so
            // some chains get deep.
            let parent = if rng.next(4) == 0 {
                dirs[dirs.len() - 1 - rng.next(dirs.len().min(8))]
            } else {
                dirs[rng.next(dirs.len())]
            };
            let w = WORDS[rng.next(WORDS.len())];
            let name = &mut e.name;
            name.clear();
            name.extend_from_slice(w.as_bytes());
            if rng.next(2) == 0 {
                name.push(b'_');
                name.extend_from_slice(w.to_uppercase().as_bytes());
            }
            name.push(b'-');
            name.extend_from_slice((rng.next(100_000) + i % 7).to_string().as_bytes());
            if rng.next(20) == 0 {
                e.kind = ObjType::Dir;
                e.allocated = 0;
                e.logical = 0;
                e.mtime = NOW - rng.next(3000) as i64 * 86_400;
                let id = b.add(parent, &e, 0);
                dirs.push(id);
            } else {
                name.extend_from_slice(EXTS[rng.next(EXTS.len())].as_bytes());
                e.kind = ObjType::File;
                let size = (rng.next(1 << 20) as u64) << rng.next(12);
                e.allocated = size;
                e.logical = size;
                e.mtime = NOW - rng.next(3000) as i64 * 86_400;
                b.add(parent, &e, 0);
            }
        }
        let mut idx = b.finish();
        let ids: Vec<NodeId> = idx.ids().collect();
        for id in ids {
            idx.node_mut(id).category = rng.next(Category::ALL.len()) as u8;
        }
        idx
    }

    #[test]
    #[ignore = "5M nodes; run with --release -- --ignored --nocapture"]
    fn search_5m_names_under_16ms() {
        use std::time::Instant;
        let t = Instant::now();
        let idx = big_index(5_000_000);
        println!("generated {} nodes in {:?}", idx.len(), t.elapsed());
        let t = Instant::now();
        let s = SearchIndex::build(&idx);
        println!(
            "search index built in {:?}, ~{} MB heap",
            t.elapsed(),
            s.heap_bytes() / 1_000_000
        );
        let queries = [
            "a",
            "e",
            "m",
            "s",
            "p",
            "d",
            "do",
            "ph",
            "re",
            "pr",
            "ba",
            "tr",
            "rep",
            "ima",
            "bac",
            "ing",
            "202",
            "log",
            "invoice",
            "screenshot",
            "node_modules",
            "backup-1",
            "report_rep",
            "holiday-12",
            "budget_budget",
            "project/",
            "cache-1/",
            "library/doc",
            "photo-1/report",
            "/users/test/music",
            "test/design",
            "photo >1mb",
            "backup older:1y",
            "report ext:pdf",
            "kind:dev cache",
            "movie kind:vid >100mb",
            "invoice ext:pdf older:2y",
            "render >1gb",
            "log older:6m",
            "ext:raw >1gb",
            ">4gb",
            "client design ext:json",
            "recipe",
            "tax",
            "ticket",
            "vendor",
            "mockup",
            "texture ext:png",
            "ext:zip",
            "older:8y",
        ];
        assert_eq!(queries.len(), 50);
        let mut times = Vec::new();
        for text in queries {
            let q = parse_query(text);
            let t = Instant::now();
            let got = s.search_at(&idx, &q, 50, NOW);
            let dt = t.elapsed();
            println!("{:>8.2?}  {:>3} hits  {text:?}", dt, got.len());
            times.push(dt);
        }
        times.sort();
        let (p50, p95, max) = (times[24], times[47], times[49]);
        println!("p50 {p50:?}  p95 {p95:?}  max {max:?}");
        assert!(p95.as_secs_f64() * 1000.0 < 16.0, "p95 {p95:?} >= 16 ms");
    }
}
