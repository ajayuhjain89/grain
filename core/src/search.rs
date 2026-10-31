//! Search over an [`Index`]: query tokens and a compact name index.
//!
//! [`parse_query`] splits a query string into free text plus filters
//! (`>1gb`, `older:1y`, `kind:dev`, `ext:raw`). [`SearchIndex`] answers it
//! without scanning the tree:
//!
//! * text of three or more bytes is a substring match on names: the posting
//!   lists of its trigrams are intersected (smallest first, lazily) and each
//!   survivor is verified;
//! * text of one or two bytes is a prefix match on names, served by lists
//!   keyed on the first two lowercased bytes; a one byte prefix merges the
//!   lists that start with it, in rank order;
//! * text that contains `/` is a substring match on the display path (see
//!   [`SearchIndex::search`]);
//! * empty text with filters walks the nodes in result order. One byte per
//!   node each for category, extension and age lets a rare filter skip ahead
//!   without touching the nodes it rules out.
//!
//! Posting lists hold *rank positions*, not node ids. A node's rank is its
//! place in the final order (directories first, then larger first, then lower
//! id), so every list is already in result order and a query that matches
//! many nodes stops after the first `limit` of them. A list is stored in
//! blocks of [`BLOCK`] ranks: a skip header per block (its first rank and
//! byte offset), then the gaps between ranks as varints. That is one or two
//! bytes per entry, and a cursor still jumps over blocks it does not need.
//!
//! The root, [`flags::HARDLINK_DUP`] and [`flags::REMOVED`] nodes are never
//! results. Category labels are not nodes; callers that want category rows
//! use [`Category::ALL`] and [`Category::label`] themselves.

use crate::classify::Category;
use crate::index::{flags, Index, NodeId};
use rayon::prelude::*;
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::ops::Range;
use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds in an average month (365.2425 days / 12), for `older:`.
const AVG_MONTH_SECS: i64 = 2_629_746;

/// `parent` of the root.
const NO_PARENT: u32 = u32::MAX;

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
    /// Keep nodes whose lowercased name, after its last `.`, is `ext`
    /// (lowercase, no dot). So `tar.gz` never matches: the part after the
    /// last dot of `x.tar.gz` is `gz`.
    pub ext: Option<String>,
}

/// Parse a query string. Whitespace separates tokens:
///
/// * `>Ngb` / `>Nmb` (case-insensitive, `N` may have a fraction, decimal
///   units) sets `min_bytes`;
/// * `older:Ny` / `older:Nm` (`N` a whole number) sets `older_than_months`;
/// * `kind:<p>` picks the first [`Category::ALL`] entry whose label starts
///   with `p`, ignoring case; an empty `kind:` (still being typed) is
///   dropped, and one that matches no label stays in `text`;
/// * `ext:<e>` sets `ext`, lowercased and without leading dots. Only the
///   part after a name's last dot is compared, so `ext:tar.gz` matches
///   nothing; use `ext:gz`.
///
/// Anything else, including a malformed token such as `>xgb`, an unknown
/// `kind:zzz` or an empty `ext:` / `ext:.`, stays in `text`. Repeated size
/// or age tokens combine to the stricter one; for `kind:` and `ext:` the
/// last one wins.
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
            if val.is_empty() {
                return true;
            }
            match category_by_prefix(val) {
                Some(c) => {
                    q.category = Some(c);
                    true
                }
                None => false,
            }
        }
        "ext" => {
            let e = val.trim_start_matches('.').to_lowercase();
            if e.is_empty() {
                return false;
            }
            q.ext = Some(e);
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

// ---- names ----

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

/// List keys at or above this are prefix keys; below it, trigram keys.
const PREFIX_KEYS: u32 = 1 << 24;

/// The prefix key of a lowercased name: its first two bytes, a one byte
/// name padded with zero. Names on disk never contain a zero byte, so the
/// key of a one byte name `[a]` holds exactly the names equal to it; a query
/// with a zero byte is verified against the names, not trusted to its list.
fn prefix_key(lower: &[u8]) -> Option<u32> {
    let first = *lower.first()?;
    let second = lower.get(1).copied().unwrap_or(0);
    Some(PREFIX_KEYS | (u32::from(first) << 8) | u32::from(second))
}

/// Does the lowercased `name` start with `prefix` (lowercase)? Compares
/// in place when those bytes of `name` are ASCII: lowercasing changes only
/// the characters it maps, so an ASCII head lowercases on its own.
fn name_starts(name: &[u8], prefix: &[u8], buf: &mut Vec<u8>) -> bool {
    match name.get(..prefix.len()) {
        Some(head) if head.is_ascii() => head.eq_ignore_ascii_case(prefix),
        None if name.is_ascii() => false,
        _ => {
            lower_into(name, buf);
            buf.starts_with(prefix)
        }
    }
}

/// Is `want` the part of the lowercased `name` after its last dot? No
/// character lowercases to a dot, so that dot is the last dot of `name`
/// itself, and an ASCII part compares in place.
fn name_ext_is(name: &[u8], want: &[u8], buf: &mut Vec<u8>) -> bool {
    let Some(dot) = name.iter().rposition(|&b| b == b'.') else {
        return false;
    };
    match name.get(dot + 1..) {
        Some(part) if part.is_ascii() => part.eq_ignore_ascii_case(want),
        _ => {
            lower_into(name, buf);
            ext_of(buf) == Some(want)
        }
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    needle.is_empty() || hay.windows(needle.len()).any(|w| w == needle)
}

/// What follows the last `.` of a lowercased name.
fn ext_of(lower: &[u8]) -> Option<&[u8]> {
    let dot = lower.iter().rposition(|&b| b == b'.')?;
    lower.get(dot + 1..)
}

/// One byte for an extension, `1..=255`; 0 is kept for "no dot".
fn ext_code(ext: &[u8]) -> u8 {
    let mut h: u32 = 0x811c_9dc5;
    for &b in ext {
        h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
    }
    (h % 255) as u8 + 1
}

/// Whole average months from `mtime` back from `age_ref` (the newest
/// `mtime` in the index), 255 for that or more.
fn age_bucket(age_ref: i64, mtime: i64) -> u8 {
    let months = age_ref.saturating_sub(mtime).max(0) / AVG_MONTH_SECS;
    months.min(255) as u8
}

// ---- posting lists ----

/// Ranks per block of a posting list.
const BLOCK: usize = 128;

fn put_varint(out: &mut Vec<u8>, mut v: u32) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// The varint at `bytes[*pos..]`, moving `pos` past it. Missing bytes read
/// as zero.
fn get_varint(bytes: &[u8], pos: &mut usize) -> u32 {
    let mut v = 0u32;
    let mut shift = 0u32;
    while let Some(&b) = bytes.get(*pos) {
        *pos += 1;
        v |= u32::from(b & 0x7f).checked_shl(shift).unwrap_or(0);
        if b < 0x80 {
            break;
        }
        shift += 7;
    }
    v
}

/// How many entries of the ascending `list` are `<= target`, found by
/// doubling steps from the front, so a near target is cheap.
fn count_le(list: &[u32], target: u32) -> usize {
    let mut bound = 1;
    while bound < list.len() && list[bound] <= target {
        bound <<= 1;
    }
    let lo = bound >> 1;
    let hi = (bound + 1).min(list.len());
    lo + list[lo.min(hi)..hi].partition_point(|&x| x <= target)
}

/// One posting list: `len` ascending ranks in blocks of [`BLOCK`]. Block `b`
/// starts with `firsts[b]`; the gaps to its other ranks are varints from
/// `bytes[offs[b]..]`. A varint is never longer than the gap it holds and the
/// gaps of a list add up to less than its last rank, so a list's bytes, and
/// every `offs` entry, stay below `u32::MAX`.
#[derive(Debug, Clone, Copy, Default)]
struct List<'a> {
    len: usize,
    firsts: &'a [u32],
    offs: &'a [u32],
    bytes: &'a [u8],
}

impl List<'_> {
    /// Decode block `b` into `buf`; returns how many ranks it holds.
    fn decode(&self, b: usize, buf: &mut [u32; BLOCK]) -> usize {
        let Some(&first) = self.firsts.get(b) else {
            return 0;
        };
        let n = if b + 1 < self.firsts.len() {
            BLOCK
        } else {
            self.len.saturating_sub(BLOCK * b).clamp(1, BLOCK)
        };
        let mut pos = self.offs.get(b).map_or(usize::MAX, |&o| o as usize);
        let mut prev = first;
        buf[0] = first;
        for slot in &mut buf[1..n] {
            prev = prev.wrapping_add(get_varint(self.bytes, &mut pos));
            *slot = prev;
        }
        n
    }
}

/// Reads one [`List`] forward, decoding a block at a time.
struct Cursor<'a> {
    list: List<'a>,
    /// The decoded block; past the end when the list is used up.
    block: usize,
    /// Ranks in `buf`, and the current one.
    n: usize,
    i: usize,
    buf: [u32; BLOCK],
}

impl<'a> Cursor<'a> {
    fn new(list: List<'a>) -> Self {
        let mut c = Cursor {
            list,
            block: 0,
            n: 0,
            i: 0,
            buf: [0; BLOCK],
        };
        c.n = list.decode(0, &mut c.buf);
        c
    }

    /// The first rank `>= target` at or after the current one. Blocks that
    /// end before `target` are skipped by their headers, undecoded.
    fn seek(&mut self, target: u32) -> Option<u32> {
        loop {
            let blocks = self.list.firsts.len();
            if self.block >= blocks {
                return None;
            }
            if self.i < self.n && self.buf[self.n - 1] >= target {
                if self.buf[self.i] < target {
                    self.i += self.buf[self.i..self.n].partition_point(|&x| x < target);
                }
                return Some(self.buf[self.i]);
            }
            let later = &self.list.firsts[self.block + 1..];
            if later.is_empty() {
                self.block = blocks;
                return None;
            }
            // The last block that starts at or before `target`, or the next.
            self.block += count_le(later, target).max(1);
            self.n = self.list.decode(self.block, &mut self.buf);
            self.i = 0;
        }
    }
}

/// The posting lists of a run of keys, in flat arrays.
#[derive(Debug, Clone, Default)]
struct Group {
    /// List keys, ascending.
    keys: Vec<u32>,
    /// Per list: ranks, index of its first block, offset of its bytes.
    lens: Vec<u32>,
    block0: Vec<u32>,
    byte0: Vec<u64>,
    /// Per block: first rank, and offset of its gaps from its list's bytes.
    firsts: Vec<u32>,
    offs: Vec<u32>,
    bytes: Vec<u8>,
}

impl Group {
    fn start_list(&mut self, key: u32) {
        self.keys.push(key);
        self.lens.push(0);
        self.block0
            .push(u32::try_from(self.firsts.len()).unwrap_or(u32::MAX));
        self.byte0.push(self.bytes.len() as u64);
    }

    /// Append `rank` to the last list started. Ranks must ascend; `prev` is
    /// the rank appended before.
    fn push(&mut self, rank: u32, prev: &mut u32) {
        let Some(len) = self.lens.last_mut() else {
            return;
        };
        if (*len as usize).is_multiple_of(BLOCK) {
            let base = self.byte0.last().copied().unwrap_or(0);
            let off = (self.bytes.len() as u64).saturating_sub(base);
            self.offs.push(u32::try_from(off).unwrap_or(u32::MAX));
            self.firsts.push(rank);
        } else {
            put_varint(&mut self.bytes, rank.wrapping_sub(*prev));
        }
        *prev = rank;
        *len = len.saturating_add(1);
    }

    fn list(&self, i: usize) -> List<'_> {
        let (Some(&len), Some(&b0), Some(&y0)) =
            (self.lens.get(i), self.block0.get(i), self.byte0.get(i))
        else {
            return List::default();
        };
        let b1 = self
            .block0
            .get(i + 1)
            .map_or(self.firsts.len(), |&b| b as usize);
        let y1 = self
            .byte0
            .get(i + 1)
            .map_or(self.bytes.len(), |&y| usize::try_from(y).unwrap_or(0));
        let y0 = usize::try_from(y0).unwrap_or(usize::MAX);
        let blocks = b0 as usize..b1;
        List {
            len: len as usize,
            firsts: self.firsts.get(blocks.clone()).unwrap_or(&[]),
            offs: self.offs.get(blocks).unwrap_or(&[]),
            bytes: self.bytes.get(y0..y1).unwrap_or(&[]),
        }
    }

    fn shrink(&mut self) {
        self.keys.shrink_to_fit();
        self.lens.shrink_to_fit();
        self.block0.shrink_to_fit();
        self.byte0.shrink_to_fit();
        self.firsts.shrink_to_fit();
        self.offs.shrink_to_fit();
        self.bytes.shrink_to_fit();
    }

    fn heap_bytes(&self) -> usize {
        4 * (self.keys.capacity()
            + self.lens.capacity()
            + self.block0.capacity()
            + self.firsts.capacity()
            + self.offs.capacity())
            + 8 * self.byte0.capacity()
            + self.bytes.capacity()
    }
}

// ---- candidate sources ----

/// Candidate ranks, ascending, produced on demand.
enum Src<'a> {
    /// Ranks in every list (leapfrog, shortest list first).
    Inter(Vec<Cursor<'a>>),
    /// Ranks in any list (a heap merge, started at the first target).
    Union {
        curs: Vec<Cursor<'a>>,
        heap: BinaryHeap<Reverse<(u32, usize)>>,
        started: bool,
    },
    /// Every rank, skipping by the one-byte filter columns.
    Scan(Scan<'a>),
    /// The ranks of an ascending list.
    Ranks { ranks: &'a [u32], pos: usize },
}

impl<'a> Src<'a> {
    fn inter(mut lists: Vec<List<'a>>) -> Self {
        lists.sort_by_key(|l| l.len);
        Src::Inter(lists.into_iter().map(Cursor::new).collect())
    }

    fn union(lists: Vec<List<'a>>) -> Self {
        Src::Union {
            curs: lists.into_iter().map(Cursor::new).collect(),
            heap: BinaryHeap::new(),
            started: false,
        }
    }

    /// About how many candidates there are.
    fn estimate(&self) -> usize {
        match self {
            Src::Inter(curs) => curs.iter().map(|c| c.list.len).min().unwrap_or(0),
            Src::Union { curs, .. } => curs.iter().map(|c| c.list.len).sum(),
            Src::Scan(s) => s.end,
            Src::Ranks { ranks, .. } => ranks.len(),
        }
    }

    /// The first candidate `>= target`. Targets must not go down.
    fn seek(&mut self, target: u32) -> Option<u32> {
        match self {
            Src::Inter(curs) => {
                let (lead, rest) = curs.split_first_mut()?;
                let mut t = target;
                'candidates: loop {
                    t = lead.seek(t)?;
                    for c in rest.iter_mut() {
                        let x = c.seek(t)?;
                        if x != t {
                            t = x;
                            continue 'candidates;
                        }
                    }
                    return Some(t);
                }
            }
            Src::Union {
                curs,
                heap,
                started,
            } => {
                if !*started {
                    *started = true;
                    for (i, c) in curs.iter_mut().enumerate() {
                        if let Some(v) = c.seek(target) {
                            heap.push(Reverse((v, i)));
                        }
                    }
                }
                while let Some(&Reverse((v, i))) = heap.peek() {
                    if v >= target {
                        return Some(v);
                    }
                    heap.pop();
                    if let Some(next) = curs.get_mut(i).and_then(|c| c.seek(target)) {
                        heap.push(Reverse((next, i)));
                    }
                }
                None
            }
            Src::Scan(s) => s.seek(target),
            Src::Ranks { ranks, pos } => {
                let rest = ranks.get(*pos..)?;
                *pos += target.checked_sub(1).map_or(0, |t| count_le(rest, t));
                ranks.get(*pos).copied()
            }
        }
    }
}

/// Ranks that pass the one-byte filter columns.
struct Scan<'a> {
    end: usize,
    cats: &'a [u8],
    exts: &'a [u8],
    ages: &'a [u8],
    category: Option<u8>,
    ext: Option<u8>,
    age_floor: Option<u8>,
    /// Only the ranks set in this bitset.
    mask: Option<&'a [u64]>,
}

impl Scan<'_> {
    fn ok(&self, r: usize) -> bool {
        self.mask.is_none_or(|m| bit(m, r as u32))
            && self.category.is_none_or(|c| self.cats.get(r) == Some(&c))
            && self.ext.is_none_or(|e| self.exts.get(r) == Some(&e))
            && self
                .age_floor
                .is_none_or(|a| self.ages.get(r).is_some_and(|&b| b > a))
    }

    fn seek(&mut self, target: u32) -> Option<u32> {
        let mut t = target as usize;
        loop {
            let r = if let Some(c) = self.category {
                find_eq(self.cats, t, c)?
            } else if let Some(e) = self.ext {
                find_eq(self.exts, t, e)?
            } else if let Some(a) = self.age_floor {
                find_gt(self.ages, t, a)?
            } else {
                t
            };
            if r >= self.end {
                return None;
            }
            if self.ok(r) {
                return u32::try_from(r).ok();
            }
            t = r + 1;
        }
    }
}

/// Bytes per step of [`find_eq`] and [`find_gt`].
const SCAN_STEP: usize = 256;

/// The first index `>= from` holding `want`.
fn find_eq(bytes: &[u8], from: usize, want: u8) -> Option<usize> {
    let mut start = from;
    while start < bytes.len() {
        let end = (start + SCAN_STEP).min(bytes.len());
        let chunk = &bytes[start..end];
        if chunk.contains(&want) {
            return chunk.iter().position(|&b| b == want).map(|p| start + p);
        }
        start = end;
    }
    None
}

/// The first index `>= from` holding more than `floor`.
fn find_gt(bytes: &[u8], from: usize, floor: u8) -> Option<usize> {
    let mut start = from;
    while start < bytes.len() {
        let end = (start + SCAN_STEP).min(bytes.len());
        let chunk = &bytes[start..end];
        if chunk.iter().fold(0, |m, &b| m.max(b)) > floor {
            return chunk.iter().position(|&b| b > floor).map(|p| start + p);
        }
        start = end;
    }
    None
}

// ---- query execution ----

/// The filters of one query.
struct Filters<'a> {
    min_bytes: u64,
    /// Keep nodes with `mtime < cutoff`.
    cutoff: Option<i64>,
    category: Option<u8>,
    /// Lowercased extension and its [`ext_code`].
    ext: Option<(&'a [u8], u8)>,
    /// Age buckets up to this one are all too young for `cutoff`.
    age_floor: Option<u8>,
}

impl Filters<'_> {
    /// The filters, checked on the node itself.
    fn node_ok(&self, index: &Index, id: u32, buf: &mut Vec<u8>) -> bool {
        let Some(node) = index.try_node(NodeId(id)) else {
            return false;
        };
        if node.flags & (flags::HARDLINK_DUP | flags::REMOVED) != 0
            || node.allocated < self.min_bytes
            || self.cutoff.is_some_and(|c| node.mtime >= c)
            || self.category.is_some_and(|c| node.category != c)
        {
            return false;
        }
        match self.ext {
            Some((want, _)) => index
                .try_name(NodeId(id))
                .is_some_and(|name| name_ext_is(name, want, buf)),
            None => true,
        }
    }
}

/// Per-thread scratch space for checks.
#[derive(Default)]
struct Scratch {
    buf: Vec<u8>,
}

/// Rank key of a node: smaller is better. Directories first, then larger,
/// then lower id.
type Key = (bool, Reverse<u64>, u32);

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

    /// Would `key` make it into the result?
    fn beats(&self, key: &Key) -> bool {
        self.heap.len() < self.limit || self.heap.peek().is_some_and(|worst| key < worst)
    }

    fn push(&mut self, key: Key) {
        if self.heap.len() >= self.limit {
            self.heap.pop();
        }
        self.heap.push(key);
    }

    fn merge(mut self, other: TopK) -> TopK {
        for key in other.heap {
            if self.beats(&key) {
                self.push(key);
            }
        }
        self
    }

    fn finish(self) -> Vec<u32> {
        self.heap
            .into_sorted_vec()
            .into_iter()
            .map(|(_, _, id)| id)
            .collect()
    }
}

fn bit(bits: &[u64], id: u32) -> bool {
    bits.get(id as usize / 64)
        .is_some_and(|w| (w >> (id % 64)) & 1 == 1)
}

fn set_bit(bits: &mut [u64], id: u32) {
    if let Some(w) = bits.get_mut(id as usize / 64) {
        *w |= 1 << (id % 64);
    }
}

/// The folders a path match can continue from.
enum Parents {
    /// Every folder (the text before the last `/` is empty).
    Dirs,
    /// A bitset over directory ranks, and whether the root is one.
    Set { ranks: Vec<u64>, root: bool },
}

impl Parents {
    /// Is directory rank `r` one of them?
    fn has_rank(&self, r: u32) -> bool {
        match self {
            Parents::Dirs => true,
            Parents::Set { ranks, .. } => bit(ranks, r),
        }
    }

    fn has_root(&self) -> bool {
        match self {
            Parents::Dirs => true,
            Parents::Set { root, .. } => *root,
        }
    }
}

/// A path query `head/tail`. A node's display path contains it when some
/// ancestor-or-self `A` other than the root is an *end*: `A`'s name starts
/// with `tail` and `A`'s parent is in `parents`, the folders whose display
/// path ends with `head`. The result is the union of the ends' subtrees.
struct PathQuery<'a> {
    index: &'a Index,
    parents: Parents,
    tail: &'a [u8],
}

impl PathQuery<'_> {
    fn starts(&self, id: u32, buf: &mut Vec<u8>) -> bool {
        self.index
            .try_name(NodeId(id))
            .is_some_and(|name| name_starts(name, self.tail, buf))
    }
}

/// Where the result of a path query lies, from [`SearchIndex::cover`].
/// Folders are given by directory rank, the root as `u32::MAX`.
#[derive(Default)]
struct Cover {
    /// Ranks of the folders in the result, ascending, and as a bitset.
    ranks: Vec<u32>,
    bits: Vec<u64>,
    /// Folders whose file children are all in the result (the covered
    /// ones, and with an empty tail the parents), and how many children
    /// they have in all.
    all: Vec<u32>,
    all_children: u64,
    /// Parents not covered, whose file children that start with the tail
    /// are in the result, and how many children they have.
    some: Vec<u32>,
    some_children: u64,
}

/// Children per work item when one folder's children are walked.
const WALK_PIECE: u32 = 1 << 14;

/// How much a query does on one thread before it hands the rest to all of
/// them: one unit per candidate the filter columns reject, [`NODE_COST`]
/// per candidate read from its node. Most queries fill their `limit` well
/// inside this.
const SERIAL_BUDGET: usize = 8192;

/// Budget units for a candidate that is read from its node.
const NODE_COST: usize = 8;

/// Fewest ranks per parallel work item.
const PIECE: usize = 1 << 14;

/// Up to this many children, a path query finds its files by walking the
/// folders that hold them; past it, it first tests files in rank order for a
/// while, which is fast when they are common.
const WALK_LIMIT: u64 = 1 << 12;

/// Ranks per work item of [`SearchIndex::build`]; tests build with smaller
/// chunks through [`SearchIndex::build_with`].
const BUILD_CHUNK: usize = 1 << 15;

/// Build chunks in flight at once. A chunk's postings buffer holds 8 bytes
/// per trigram of its names, several times their share of the finished
/// index, so the chunks are built (each on all cores) and folded into the
/// per-key [`Acc`]s this many at a time; that bounds the build's transient
/// memory whatever the index size or core count.
const BUILD_WAVE: usize = 2;

/// The build's [`Acc`]s are sharded by the first byte of their key (see
/// [`shard_of`]), so the shards fold in parallel and stay in key order.
const SHARDS: usize = 512;

/// The shard of `key`: a trigram's first byte, or 256 plus a prefix key's
/// first byte. Ascending in `key`.
fn shard_of(key: u32) -> usize {
    if key < PREFIX_KEYS {
        (key >> 16) as usize
    } else {
        256 + ((key >> 8) & 0xff) as usize
    }
}

/// Posting groups, about equal in size, built in parallel.
const GROUPS: usize = 64;

/// Posting lists and per-node columns for ⌘K search. Build once per scan
/// with [`SearchIndex::build`], query on every keystroke.
///
/// Holds, per indexed node: its rank entry (4 bytes), three one-byte filter
/// columns, and its share of the compressed trigram and prefix lists (about
/// one to two bytes per distinct trigram of its name); per folder, also the
/// lowercased name, the parent's rank, the child count and where its
/// children start (12 bytes plus the name).
#[derive(Debug, Clone)]
pub struct SearchIndex {
    /// Number of nodes the lists were built from.
    node_count: usize,
    /// [`SERIAL_BUDGET`], [`PIECE`] and [`WALK_LIMIT`]; fields so tests can
    /// change them. For path files, `scan_share` divides the children into
    /// the rank-order candidates to try first (0: no cap), and `name_lists`
    /// allows the tail's name lists.
    serial_budget: usize,
    piece: usize,
    walk_limit: u64,
    scan_share: u64,
    name_lists: bool,
    /// [`WALK_PIECE`].
    walk_piece: u32,
    /// Node id of each rank. The root and hard-link duplicates have none.
    by_rank: Vec<u32>,
    /// Ranks below this are directories.
    dir_count: usize,
    /// Per rank: category, [`ext_code`] of the name, [`age_bucket`].
    cats: Vec<u8>,
    exts: Vec<u8>,
    ages: Vec<u8>,
    /// The newest `mtime`, which [`age_bucket`] counts back from.
    age_ref: i64,
    /// How many ranks hold each value of `cats`, `exts` and `ages`.
    cat_counts: [u32; 256],
    ext_counts: [u32; 256],
    age_counts: [u32; 256],
    /// Lowercased names of the directory ranks, back to back;
    /// `dir_ends[r]` is where the name of rank `r` ends.
    dir_names: Vec<u8>,
    dir_ends: Vec<u64>,
    /// Per directory rank: the parent's directory rank (`u32::MAX` for the
    /// root, `u32::MAX - 1` for a folder without a rank), and the number of
    /// children. A folder is never smaller than its child and has a lower
    /// id, so it ranks before it.
    dir_parent: Vec<u32>,
    dir_fanout: Vec<u32>,
    /// Per directory rank: the first child's id when its children are the
    /// ids that follow it (as a scan adds them), else `u32::MAX`.
    dir_first: Vec<u32>,
    /// Number of children of the root, and its `dir_first`.
    root_fanout: u32,
    root_first: u32,
    /// First key of each group, ascending.
    group_lo: Vec<u32>,
    /// Posting lists: trigram keys, then [`PREFIX_KEYS`] and up.
    groups: Vec<Group>,
}

/// What one build chunk of ranks contributes to the index.
#[derive(Default)]
struct ChunkOut {
    cats: Vec<u8>,
    exts: Vec<u8>,
    ages: Vec<u8>,
    dir_names: Vec<u8>,
    dir_lens: Vec<usize>,
    /// Its postings, `key << 32 | rank`, as runs in rank order (one per
    /// piece of [`BUILD_PIECE`] ranks), each sorted. Shard `s` of run `r`
    /// is `cuts[r * (SHARDS + 1) + s]..cuts[r * (SHARDS + 1) + s + 1]`.
    pairs: Vec<u64>,
    cuts: Vec<usize>,
}

/// One key's posting list while the build runs: `count` ranks, ascending,
/// as varint gaps from zero, the last of them `last`.
#[derive(Debug, Default)]
struct Acc {
    key: u32,
    count: u32,
    last: u32,
    bytes: Vec<u8>,
}

impl Acc {
    /// Append the ranks of `list` (`key << 32 | rank`, ascending, above
    /// every rank appended before).
    fn append(&mut self, list: &[u64]) {
        // A varint takes at most 5 bytes. Grow by a quarter, not double:
        // the lists are most of the index, so their slack is most of the
        // build's.
        let need = 5 * list.len();
        if self.bytes.capacity() - self.bytes.len() < need {
            self.bytes.reserve_exact(need.max(self.bytes.len() / 4));
        }
        let mut last = self.last;
        for &p in list {
            let rank = p as u32;
            put_varint(&mut self.bytes, rank.wrapping_sub(last));
            last = rank;
        }
        self.last = last;
        let n = u32::try_from(list.len()).unwrap_or(u32::MAX);
        self.count = self.count.saturating_add(n);
    }
}

/// Fold the postings of shard `shard` from `chunks` (in rank order) into
/// `accs`, that shard's accumulators sorted by key, adding the keys they
/// have not seen.
fn fold(accs: &mut Vec<Acc>, chunks: &[ChunkOut], shard: usize) {
    let key = |p: u64| (p >> 32) as u32;
    // Lists of keys `accs` lacks wait here, in rank order, until the keys
    // are added.
    let mut waiting: Vec<(u32, &[u64])> = Vec::new();
    for c in chunks {
        for cuts in c.cuts.as_chunks::<{ SHARDS + 1 }>().0 {
            let part = &c.pairs[cuts[shard]..cuts[shard + 1]];
            let mut i = 0;
            for list in part.chunk_by(|x, y| key(*x) == key(*y)) {
                let k = key(list[0]);
                i += accs[i..].partition_point(|acc| acc.key < k);
                match accs.get_mut(i) {
                    Some(acc) if acc.key == k => acc.append(list),
                    _ => waiting.push((k, list)),
                }
            }
        }
    }
    if waiting.is_empty() {
        return;
    }
    // Stable: a key's lists stay in rank order.
    waiting.sort_by_key(|w| w.0);
    let mut old = std::mem::take(accs).into_iter().peekable();
    let mut merged = Vec::with_capacity(old.len() + waiting.len());
    for (k, list) in waiting {
        if merged.last().is_none_or(|acc: &Acc| acc.key != k) {
            while let Some(acc) = old.next_if(|acc| acc.key < k) {
                merged.push(acc);
            }
            merged.push(Acc {
                key: k,
                ..Acc::default()
            });
        }
        if let Some(acc) = merged.last_mut() {
            acc.append(list);
        }
    }
    merged.extend(old);
    *accs = merged;
}

/// Ranks per parallel piece of one build chunk.
const BUILD_PIECE: usize = 1 << 10;

/// What one piece of a build chunk gives besides its sorted run.
#[derive(Default)]
struct PieceOut {
    cats: Vec<u8>,
    exts: Vec<u8>,
    ages: Vec<u8>,
    dir_names: Vec<u8>,
    dir_lens: Vec<usize>,
    /// Entries the piece wrote to its slice, and where each shard starts
    /// in them (`SHARDS + 1` cuts).
    len: usize,
    cuts: Vec<usize>,
}

/// At most how many postings `name` gives: `len - 2` trigrams of its
/// lowercased form, and a prefix key. `buf` is scratch.
fn entry_bound(name: &[u8], buf: &mut Vec<u8>) -> u32 {
    let len = if name.is_ascii() {
        name.len()
    } else {
        lower_into(name, buf);
        buf.len()
    };
    u32::try_from(len.saturating_sub(2) + 1).unwrap_or(u32::MAX)
}

fn build_chunk(
    index: &Index,
    by_rank: &[u32],
    bounds: &[u32],
    ranks: Range<usize>,
    dir_count: usize,
    age_ref: i64,
) -> ChunkOut {
    // The postings buffer is sized once from `bounds` (per node id, see
    // [`entry_bound`]) and filled in pieces on all cores: each piece writes
    // its names' postings to its own slice and sorts it while it is in
    // cache. The pieces' runs stay in rank order, so a key's ranks ascend
    // from one run to the next and the chunk needs no sort of its own.
    let pieces: Vec<Range<usize>> = ranks
        .clone()
        .step_by(BUILD_PIECE)
        .map(|lo| lo..(lo + BUILD_PIECE).min(ranks.end))
        .collect();
    let sizes: Vec<usize> = pieces
        .par_iter()
        .map(|piece| {
            piece
                .clone()
                .map(|r| bounds.get(by_rank[r] as usize).map_or(0, |&b| b as usize))
                .sum()
        })
        .collect();
    let mut pairs = vec![0u64; sizes.iter().sum()];
    let mut slices: Vec<&mut [u64]> = Vec::with_capacity(pieces.len());
    let mut rest = &mut pairs[..];
    for &size in &sizes {
        let (slice, tail) = rest.split_at_mut(size);
        slices.push(slice);
        rest = tail;
    }
    let outs: Vec<PieceOut> = pieces
        .into_par_iter()
        .zip(slices)
        .map(|(piece, slice)| {
            let mut out = PieceOut {
                cats: Vec::with_capacity(piece.len()),
                exts: Vec::with_capacity(piece.len()),
                ages: Vec::with_capacity(piece.len()),
                ..PieceOut::default()
            };
            let mut buf = Vec::new();
            let mut grams = Vec::new();
            for r in piece {
                let id = NodeId(by_rank[r]);
                let node = index.node(id);
                lower_into(index.name(id), &mut buf);
                out.cats.push(node.category);
                out.exts.push(ext_of(&buf).map_or(0, ext_code));
                out.ages.push(age_bucket(age_ref, node.mtime));
                if r < dir_count {
                    out.dir_names.extend_from_slice(&buf);
                    out.dir_lens.push(buf.len());
                }
                grams_into(&buf, &mut grams);
                let rank = r as u64;
                for k in grams.iter().copied().chain(prefix_key(&buf)) {
                    // `bounds` holds for the names it was computed from.
                    if let Some(slot) = slice.get_mut(out.len) {
                        *slot = (u64::from(k) << 32) | rank;
                        out.len += 1;
                    }
                }
            }
            let run = &mut slice[..out.len];
            run.sort_unstable();
            out.cuts = Vec::with_capacity(SHARDS + 1);
            let mut at = 0;
            for s in 0..SHARDS {
                at += run[at..].partition_point(|&p| shard_of((p >> 32) as u32) < s);
                out.cuts.push(at);
            }
            out.cuts.push(run.len());
            out
        })
        .collect();
    let mut out = ChunkOut {
        cats: Vec::with_capacity(ranks.len()),
        exts: Vec::with_capacity(ranks.len()),
        ages: Vec::with_capacity(ranks.len()),
        cuts: Vec::with_capacity(outs.len() * (SHARDS + 1)),
        ..ChunkOut::default()
    };
    let mut start = 0;
    for (mut p, size) in outs.into_iter().zip(sizes) {
        out.cuts.extend(p.cuts.iter().map(|&c| start + c));
        start += size;
        out.cats.append(&mut p.cats);
        out.exts.append(&mut p.exts);
        out.ages.append(&mut p.ages);
        out.dir_names.append(&mut p.dir_names);
        out.dir_lens.append(&mut p.dir_lens);
    }
    out.pairs = pairs;
    out
}

/// Encode `accs` (ascending keys) into one group, freeing each list as it
/// is copied.
fn encode_group(accs: &mut [Acc]) -> Group {
    let mut g = Group::default();
    let blocks: u64 = accs
        .iter()
        .map(|a| u64::from(a.count).div_ceil(BLOCK as u64))
        .sum();
    // A block's first rank moves to `firsts`, so the gaps take at most the
    // bytes the lists hold now.
    let bytes: usize = accs.iter().map(|a| a.bytes.len()).sum();
    g.keys.reserve_exact(accs.len());
    g.lens.reserve_exact(accs.len());
    g.block0.reserve_exact(accs.len());
    g.byte0.reserve_exact(accs.len());
    g.firsts.reserve_exact(blocks as usize);
    g.offs.reserve_exact(blocks as usize);
    g.bytes.reserve_exact(bytes);
    for acc in accs {
        g.start_list(acc.key);
        let (mut prev, mut rank, mut pos) = (0, 0u32, 0);
        for _ in 0..acc.count {
            rank = rank.wrapping_add(get_varint(&acc.bytes, &mut pos));
            g.push(rank, &mut prev);
        }
        acc.bytes = Vec::new();
    }
    g.shrink();
    g
}

impl SearchIndex {
    /// Index the names of `index`, lowercased, on all cores. The root,
    /// [`flags::HARDLINK_DUP`] and [`flags::REMOVED`] nodes are left out. Sizes (for the order) and
    /// categories (for `kind:`) are read now: classify before building, and
    /// rebuild after a rescan.
    ///
    /// Its transient memory peaks at about twice the finished index (see
    /// [`BUILD_WAVE`]), and it takes a while on a big index: call it off the
    /// main thread.
    pub fn build(index: &Index) -> SearchIndex {
        SearchIndex::build_with(index, BUILD_CHUNK, BUILD_WAVE)
    }

    /// [`SearchIndex::build`] with `wave` chunks in flight at once instead
    /// of [`BUILD_WAVE`]. Gives the same index; for tests that compare the
    /// bounded build with an unbounded one (`usize::MAX`).
    #[doc(hidden)]
    pub fn build_with_wave(index: &Index, wave: usize) -> SearchIndex {
        SearchIndex::build_with(index, BUILD_CHUNK, wave)
    }

    /// [`SearchIndex::build`] with `chunk_len` ranks per work item and
    /// `wave` work items at once (both at least one).
    fn build_with(index: &Index, chunk_len: usize, wave: usize) -> SearchIndex {
        let (chunk_len, wave) = (chunk_len.max(1), wave.max(1));
        let n = index.len();
        // Rank: dirs first, larger first, lower id first, packed into a
        // `u128` so a plain integer sort gives the order. Hard-link
        // duplicates and removed nodes sort last as `u128::MAX` and are cut
        // off: a mapped collect is sized exactly, a filtered one is not.
        let mut keys: Vec<u128> = (1..n)
            .into_par_iter()
            .map(|id| {
                let node = index.node(NodeId(id as u32));
                if node.flags & (flags::HARDLINK_DUP | flags::REMOVED) != 0 {
                    u128::MAX
                } else {
                    (u128::from(!node.is_dir()) << 96)
                        | (u128::from(u64::MAX - node.allocated) << 32)
                        | id as u128
                }
            })
            .collect();
        keys.par_sort_unstable();
        keys.truncate(keys.partition_point(|&k| k != u128::MAX));
        let dir_count = keys.partition_point(|&k| k >> 96 == 0);
        let by_rank: Vec<u32> = keys.par_iter().map(|&k| k as u32).collect();
        drop(keys);
        let age_ref = by_rank
            .par_iter()
            .map(|&id| index.node(NodeId(id)).mtime)
            .max()
            .unwrap_or(0);

        // Children per node id, and the highest child id.
        let mut fanout = vec![0u32; n];
        let mut last = vec![0u32; n];
        for id in 1..n {
            let p = index.node(NodeId(id as u32)).parent as usize;
            if let (Some(c), Some(l)) = (fanout.get_mut(p), last.get_mut(p)) {
                *c = c.saturating_add(1);
                *l = id as u32;
            }
        }
        // Children are added after their parent, in id order, so they are
        // the ids `first..=last` exactly when there are that many.
        let first_run = |id: u32| {
            let (count, last) = (fanout[id as usize], last[id as usize]);
            let first = index.node(NodeId(id)).first_child;
            let run = count > 0 && last.checked_sub(first) == Some(count - 1);
            if run {
                first
            } else {
                u32::MAX
            }
        };
        let dirs = &by_rank[..dir_count];
        let dir_fanout: Vec<u32> = dirs.iter().map(|&id| fanout[id as usize]).collect();
        let dir_first: Vec<u32> = dirs.par_iter().map(|&id| first_run(id)).collect();
        let root_fanout = fanout.first().copied().unwrap_or(0);
        let root_first = if n > 0 { first_run(0) } else { u32::MAX };
        drop(fanout);
        drop(last);
        // A folder outside the ranks (a hard-link duplicate, never for a
        // scan) keeps `NO_RANK`, so its children do not read as the root's.
        const NO_RANK: u32 = u32::MAX - 1;
        let mut dir_rank = vec![NO_RANK; n];
        for (r, &id) in dirs.iter().enumerate() {
            dir_rank[id as usize] = r as u32;
        }
        let dir_parent: Vec<u32> = dirs
            .par_iter()
            .map(|&id| match index.node(NodeId(id)).parent {
                0 => u32::MAX,
                p => dir_rank.get(p as usize).copied().unwrap_or(NO_RANK),
            })
            .collect();
        drop(dir_rank);

        // Build the chunks `wave` at a time; fold each wave's columns and
        // lists into the accumulators, then drop it.
        let total = by_rank.len();
        let mut cats = Vec::with_capacity(total);
        let mut exts = Vec::with_capacity(total);
        let mut ages = Vec::with_capacity(total);
        let mut dir_names = Vec::new();
        let mut dir_ends = Vec::with_capacity(dir_count);
        let mut end = 0u64;
        let mut shards: Vec<Vec<Acc>> = (0..SHARDS).map(|_| Vec::new()).collect();
        // Postings per node id, at most: sizes the chunks' buffers. A pass
        // in id order reads the names where they lie.
        let bounds: Vec<u32> = (0..n)
            .into_par_iter()
            .map_init(Vec::new, |buf, id| {
                entry_bound(index.name(NodeId(id as u32)), buf)
            })
            .collect();
        let chunk_count = total.div_ceil(chunk_len);
        let mut next = 0;
        while next < chunk_count {
            let wave_end = next.saturating_add(wave).min(chunk_count);
            let mut chunks: Vec<ChunkOut> = (next..wave_end)
                .into_par_iter()
                .map(|c| {
                    let lo = c * chunk_len;
                    let hi = (lo + chunk_len).min(total);
                    build_chunk(index, &by_rank, &bounds, lo..hi, dir_count, age_ref)
                })
                .collect();
            for c in &mut chunks {
                cats.append(&mut c.cats);
                exts.append(&mut c.exts);
                ages.append(&mut c.ages);
                dir_names.append(&mut c.dir_names);
                for &len in &c.dir_lens {
                    end += len as u64;
                    dir_ends.push(end);
                }
                c.dir_lens = Vec::new();
            }
            shards
                .par_iter_mut()
                .enumerate()
                .for_each(|(s, accs)| fold(accs, &chunks, s));
            next = wave_end;
        }
        drop(bounds);
        dir_names.shrink_to_fit();
        let counts = |col: &[u8]| {
            let mut out = [0u32; 256];
            for &b in col {
                out[b as usize] = out[b as usize].saturating_add(1);
            }
            out
        };

        // Every key's list, ascending, cut into groups of about equal size.
        let mut accs: Vec<Acc> = Vec::with_capacity(shards.iter().map(Vec::len).sum());
        for shard in shards {
            accs.extend(shard);
        }
        let postings: u64 = accs.iter().map(|a| u64::from(a.count)).sum();
        let per_group = postings.div_ceil(GROUPS as u64).max(1);
        let mut parts: Vec<&mut [Acc]> = Vec::with_capacity(GROUPS + 1);
        let mut rest = &mut accs[..];
        while !rest.is_empty() || parts.is_empty() {
            let mut acc = 0;
            let mut cut = rest.len();
            for (i, a) in rest.iter().enumerate() {
                acc += u64::from(a.count);
                if acc >= per_group {
                    cut = i + 1;
                    break;
                }
            }
            let (part, tail) = rest.split_at_mut(cut);
            parts.push(part);
            rest = tail;
        }
        let groups: Vec<Group> = parts.into_par_iter().map(encode_group).collect();
        drop(accs);
        let group_lo = groups
            .iter()
            .map(|g| g.keys.first().copied().unwrap_or(u32::MAX))
            .collect();

        SearchIndex {
            node_count: n,
            serial_budget: SERIAL_BUDGET,
            piece: PIECE,
            walk_limit: WALK_LIMIT,
            scan_share: 4,
            name_lists: true,
            walk_piece: WALK_PIECE,
            by_rank,
            dir_count,
            cat_counts: counts(&cats),
            ext_counts: counts(&exts),
            age_counts: counts(&ages),
            cats,
            exts,
            ages,
            age_ref,
            dir_names,
            dir_ends,
            dir_parent,
            dir_fanout,
            dir_first,
            root_fanout,
            root_first,
            group_lo,
            groups,
        }
    }

    /// Approximate heap size of the index, in bytes. A diagnostic for tests
    /// and benchmarks; not part of the search interface.
    #[doc(hidden)]
    pub fn heap_bytes(&self) -> usize {
        4 * (self.by_rank.capacity() + self.group_lo.capacity())
            + self.cats.capacity()
            + self.exts.capacity()
            + self.ages.capacity()
            + self.dir_names.capacity()
            + 8 * self.dir_ends.capacity()
            + 4 * (self.dir_parent.capacity()
                + self.dir_fanout.capacity()
                + self.dir_first.capacity())
            + self.groups.capacity() * std::mem::size_of::<Group>()
            + self.groups.iter().map(Group::heap_bytes).sum::<usize>()
    }

    /// Up to `limit` nodes matching `q`, best first: directories, then
    /// everything else, then larger `allocated` first, then lower id.
    ///
    /// Text without `/` is a case-insensitive match on the node name:
    /// a prefix match for one or two bytes, a substring match otherwise.
    /// The rule counts UTF-8 bytes of the lowercased text, not characters:
    /// `é` (two bytes) is a prefix match, `日` (three bytes) a substring
    /// match. A zero byte is compared like any other byte.
    /// Text with `/` is a substring match on the display path, so a folder
    /// and everything below it match `caches/home`. Empty text applies only
    /// the filters; a query with neither text nor a filter matches nothing.
    ///
    /// The order follows the sizes seen by [`SearchIndex::build`], and
    /// `kind:` candidates come from the categories seen then. `index` should
    /// be the index this was built from, but any index works without a
    /// panic: one with fewer nodes gives an empty result, and in one that
    /// grew since (or another index of at least that size) every candidate
    /// is looked up with [`Index::try_node`] and checked against it. Only
    /// [`Index::is_live`] ids are returned.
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
        if limit == 0 || index.len() < self.node_count || (text.is_empty() && !has_filter) {
            return Vec::new();
        }
        let ext = q.ext.as_deref().map(str::to_lowercase);
        let cutoff = (q.older_than_months > 0).then(|| {
            let age = i64::from(q.older_than_months).saturating_mul(AVG_MONTH_SECS);
            now.saturating_sub(age)
        });
        // A bucket b < 255 holds mtimes above `age_ref - (b + 1) months`; all
        // of them fail `mtime < cutoff` when that is `>= cutoff - 1`.
        let age_floor = cutoff.and_then(|c| {
            let span = i128::from(self.age_ref) - i128::from(c) + 1;
            let full = span.div_euclid(i128::from(AVG_MONTH_SECS)) - 1;
            (full >= 0).then(|| full.min(254) as u8)
        });
        let f = Filters {
            min_bytes: q.min_bytes,
            cutoff,
            category: q.category.map(|c| c as u8),
            ext: ext
                .as_deref()
                .map(|e| (e.as_bytes(), ext_code(e.as_bytes()))),
            age_floor,
        };
        let ids = if text.is_empty() {
            self.collect(index, &f, limit, || self.scan(&f), |_, _| true)
        } else if text.contains('/') {
            self.search_path(index, &f, &text, limit)
        } else {
            self.search_name(index, &f, text.as_bytes(), limit)
        };
        ids.into_iter()
            .map(NodeId)
            .filter(|&id| index.is_live(id))
            .collect()
    }

    /// Text without `/`: a prefix (one or two bytes) or substring match on
    /// names. Driven by the posting lists, or, when a filter column is much
    /// rarer than the text, by that column.
    fn search_name(&self, index: &Index, f: &Filters, needle: &[u8], limit: usize) -> Vec<u32> {
        let matches = |id: u32, s: &mut Scratch| {
            let Some(name) = index.try_name(NodeId(id)) else {
                return false;
            };
            if needle.len() <= 2 {
                return name_starts(name, needle, &mut s.buf);
            }
            lower_into(name, &mut s.buf);
            contains(&s.buf, needle)
        };
        let by_text = self.name_src(needle).estimate();
        let by_filter = self.filter_estimate(f).map(|c| self.by_rank.len() / 32 + c);
        if by_filter.is_some_and(|c| c < by_text) {
            return self.collect(index, f, limit, || self.scan(f), matches);
        }
        // Up to three bytes the lists are exact, except that a prefix key
        // pads a one byte name with zero (see [`prefix_key`]).
        let exact = needle.len() <= 3 && !needle.contains(&0);
        self.collect(
            index,
            f,
            limit,
            || self.name_src(needle),
            |id, s| exact || matches(id, s),
        )
    }

    /// About how many ranks pass the filter columns, if any is set.
    fn filter_estimate(&self, f: &Filters) -> Option<usize> {
        let cat = f.category.map(|c| self.cat_counts[c as usize] as usize);
        let ext = f.ext.map(|(_, e)| self.ext_counts[e as usize] as usize);
        let age = f.age_floor.map(|a| {
            self.age_counts[a as usize + 1..]
                .iter()
                .map(|&n| n as usize)
                .sum()
        });
        [cat, ext, age].into_iter().flatten().min()
    }

    fn scan(&self, f: &Filters) -> Src<'_> {
        self.scan_masked(f, None)
    }

    /// [`SearchIndex::scan`] over the ranks set in `mask`.
    fn scan_masked<'a>(&'a self, f: &Filters, mask: Option<&'a [u64]>) -> Src<'a> {
        let end = mask.map_or(usize::MAX, |m| m.len().saturating_mul(64));
        Src::Scan(Scan {
            end: self.by_rank.len().min(end),
            cats: &self.cats,
            exts: &self.exts,
            ages: &self.ages,
            category: f.category,
            ext: f.ext.map(|e| e.1),
            age_floor: f.age_floor,
            mask,
        })
    }

    /// The ranks that can pass `min_bytes`: sizes fall along each of the two
    /// runs (directories, then the rest), so each keeps a prefix.
    fn allowed(&self, index: &Index, min_bytes: u64) -> [Range<u32>; 2] {
        let reaches = |&id: &u32| {
            index
                .try_node(NodeId(id))
                .is_some_and(|n| n.allocated >= min_bytes)
        };
        let (dirs, files) = self
            .by_rank
            .split_at(self.dir_count.min(self.by_rank.len()));
        let keep = |run: &[u32]| {
            if min_bytes == 0 {
                run.len()
            } else {
                run.partition_point(reaches)
            }
        };
        let d = dirs.len() as u32;
        [0..keep(dirs) as u32, d..d + keep(files) as u32]
    }

    /// Up to `limit` node ids, in rank order, of the candidates from `make`
    /// that pass the filters and `verify`. Walks on one thread until the
    /// serial budget is spent, then splits the rest into pieces and walks
    /// them on all threads, a wave at a time, until `limit` are found.
    fn collect<'s, M, V>(
        &'s self,
        index: &Index,
        f: &Filters,
        limit: usize,
        make: M,
        verify: V,
    ) -> Vec<u32>
    where
        M: Fn() -> Src<'s> + Sync,
        V: Fn(u32, &mut Scratch) -> bool + Sync,
    {
        let all = 0..self.by_rank.len() as u32;
        self.collect_in(index, f, limit, all, usize::MAX, make, verify)
            .unwrap_or_default()
    }

    /// [`SearchIndex::collect`] over the ranks in `within`, giving up (`None`)
    /// after about `cap` budget units.
    #[allow(clippy::too_many_arguments)]
    fn collect_in<'s, M, V>(
        &'s self,
        index: &Index,
        f: &Filters,
        limit: usize,
        within: Range<u32>,
        cap: usize,
        make: M,
        verify: V,
    ) -> Option<Vec<u32>>
    where
        M: Fn() -> Src<'s> + Sync,
        V: Fn(u32, &mut Scratch) -> bool + Sync,
    {
        let ranges = self.allowed(index, f.min_bytes).map(|r| {
            r.start.max(within.start)..r.end.min(within.end).max(r.start.max(within.start))
        });
        let mut out = Vec::new();
        let mut s = Scratch::default();
        let mut cap_left = cap;
        let serial = self.serial_budget.min(cap_left);
        let mut budget = serial;
        let mut src = make();
        let mut rest = Vec::new();
        for (i, range) in ranges.iter().enumerate() {
            let resume = self.walk(
                index,
                f,
                &mut src,
                range.clone(),
                limit,
                &mut budget,
                &verify,
                &mut s,
                &mut out,
            );
            if out.len() >= limit {
                return Some(out);
            }
            if let Some(at) = resume {
                rest.push(at..range.end);
                rest.extend(ranges[i + 1..].iter().cloned());
                break;
            }
        }
        drop(src);
        if cap != usize::MAX {
            cap_left -= serial - budget;
            if cap_left == 0 && rest.iter().any(|r| !r.is_empty()) {
                return None;
            }
        }
        let threads = rayon::current_num_threads().max(1);
        let left: u64 = rest.iter().map(|r| u64::from(r.end - r.start)).sum();
        let width = left
            .div_ceil(8 * threads as u64)
            .max(self.piece as u64)
            .max(1);
        let mut pieces = Vec::new();
        for r in &rest {
            let mut at = r.start;
            while at < r.end {
                let end = (u64::from(at) + width).min(u64::from(r.end)) as u32;
                pieces.push(at..end);
                at = end;
            }
        }
        for wave in pieces.chunks(2 * threads) {
            let need = limit - out.len();
            let share = if cap == usize::MAX {
                usize::MAX
            } else {
                (cap_left / wave.len()).max(1)
            };
            let found: Vec<(Vec<u32>, usize, bool)> = wave
                .par_iter()
                .map(|piece| {
                    let mut src = make();
                    let mut s = Scratch::default();
                    let mut found = Vec::new();
                    let mut budget = share;
                    let resume = self.walk(
                        index,
                        f,
                        &mut src,
                        piece.clone(),
                        need,
                        &mut budget,
                        &verify,
                        &mut s,
                        &mut found,
                    );
                    // Out of budget before the piece was done (or full).
                    let gave_up = resume.is_some_and(|at| at < piece.end) && found.len() < need;
                    (found, share - budget, gave_up)
                })
                .collect();
            let mut gave_up = false;
            for (v, used, quit) in found {
                // Pieces after one that gave up are not usable, unless the
                // ones before already hold enough.
                if gave_up && out.len() < limit {
                    return None;
                }
                out.extend(v);
                gave_up |= quit;
                cap_left = cap_left.saturating_sub(used);
            }
            if out.len() >= limit {
                out.truncate(limit);
                break;
            }
            if gave_up || (cap != usize::MAX && cap_left == 0) {
                return None;
            }
        }
        Some(out)
    }

    /// Candidates of `src` in `range`, in order, until `out` holds `need`.
    /// Returns where to resume when `budget` (see [`SERIAL_BUDGET`]) runs
    /// out first.
    #[allow(clippy::too_many_arguments)]
    fn walk<V: Fn(u32, &mut Scratch) -> bool>(
        &self,
        index: &Index,
        f: &Filters,
        src: &mut Src,
        range: Range<u32>,
        need: usize,
        budget: &mut usize,
        verify: &V,
        s: &mut Scratch,
        out: &mut Vec<u32>,
    ) -> Option<u32> {
        let mut t = range.start;
        while t < range.end {
            let r = src.seek(t)?;
            if r >= range.end {
                return None;
            }
            t = r + 1;
            let rank = r as usize;
            let column_ok = f.category.is_none_or(|c| self.cats.get(rank) == Some(&c))
                && f.ext.is_none_or(|(_, e)| self.exts.get(rank) == Some(&e))
                && f.age_floor
                    .is_none_or(|a| self.ages.get(rank).is_some_and(|&b| b > a));
            if column_ok {
                if let Some(&id) = self.by_rank.get(rank) {
                    if f.node_ok(index, id, &mut s.buf) && verify(id, s) {
                        out.push(id);
                        if out.len() >= need {
                            return None;
                        }
                    }
                }
            }
            // A candidate read from the node costs a few cache misses.
            let cost = if column_ok { NODE_COST } else { 1 };
            *budget = budget.saturating_sub(cost);
            if *budget == 0 {
                return Some(t);
            }
        }
        None
    }

    /// The posting list of `key`, empty when there is none.
    fn list(&self, key: u32) -> List<'_> {
        let g = self.group_lo.partition_point(|&k| k <= key);
        let Some(group) = g.checked_sub(1).and_then(|g| self.groups.get(g)) else {
            return List::default();
        };
        match group.keys.binary_search(&key) {
            Ok(i) => group.list(i),
            Err(_) => List::default(),
        }
    }

    /// The posting lists of the keys in `lo..=hi`.
    fn lists_in(&self, lo: u32, hi: u32) -> Vec<List<'_>> {
        let start = self
            .group_lo
            .partition_point(|&k| k <= lo)
            .saturating_sub(1);
        let mut out = Vec::new();
        for group in self.groups.iter().skip(start) {
            if group.keys.first().is_some_and(|&k| k > hi) {
                break;
            }
            let a = group.keys.partition_point(|&k| k < lo);
            let b = group.keys.partition_point(|&k| k <= hi);
            out.extend((a..b).map(|i| group.list(i)));
        }
        out
    }

    fn trigram_lists(&self, s: &[u8]) -> Vec<List<'_>> {
        let mut grams = Vec::new();
        grams_into(s, &mut grams);
        grams.iter().map(|&g| self.list(g)).collect()
    }

    /// Candidates for names that start with `needle` (one or two bytes,
    /// exact) or contain it (three or more: the names with all of its
    /// trigrams, exact for three).
    fn name_src(&self, needle: &[u8]) -> Src<'_> {
        match *needle {
            [] => Src::inter(Vec::new()),
            [a] => {
                let lo = PREFIX_KEYS | (u32::from(a) << 8);
                Src::union(self.lists_in(lo, lo | 0xff))
            }
            [_, _] => Src::inter(
                prefix_key(needle)
                    .map(|k| self.list(k))
                    .into_iter()
                    .collect(),
            ),
            _ => Src::inter(self.trigram_lists(needle)),
        }
    }

    /// Candidates for names that start with `s` (not empty); a superset for
    /// three or more bytes.
    fn start_src(&self, s: &[u8]) -> Src<'_> {
        if s.len() <= 2 {
            return self.name_src(s);
        }
        let mut lists = self.trigram_lists(s);
        lists.extend(prefix_key(s).map(|k| self.list(k)));
        Src::inter(lists)
    }

    /// The lowercased name of directory rank `r`.
    fn dir_name(&self, r: usize) -> Option<&[u8]> {
        let start = match r.checked_sub(1) {
            Some(p) => *self.dir_ends.get(p)?,
            None => 0,
        };
        let end = *self.dir_ends.get(r)?;
        self.dir_names
            .get(usize::try_from(start).ok()?..usize::try_from(end).ok()?)
    }

    /// Directory ranks whose lowercased name is `s` (`exact`) or ends with
    /// it, ascending: a scan of the folder names on all threads.
    fn dirs_named(&self, s: &[u8], exact: bool) -> Vec<u32> {
        let dirs = self.dir_count.min(self.dir_ends.len()) as u32;
        (0..dirs)
            .into_par_iter()
            .with_min_len(1 << 12)
            .filter(|&r| {
                self.dir_name(r as usize)
                    .is_some_and(|n| if exact { n == s } else { n.ends_with(s) })
            })
            .collect()
    }

    /// The folders whose display path (`root` for the root, without a
    /// trailing `/`) ends with `head`, which has no trailing `/`; `None`
    /// when there are none.
    fn path_parents(&self, index: &Index, root: &str, head: &str) -> Option<Parents> {
        let segs: Vec<&str> = head.split('/').collect();
        let k = segs.len();
        let last = segs.last().copied().unwrap_or("");
        let ranks = if k == 1 {
            if last.is_empty() {
                return Some(Parents::Dirs);
            }
            self.dirs_named(last.as_bytes(), false)
        } else {
            // Byte end of each segment in `head`.
            let mut ends = Vec::with_capacity(k);
            let mut e = 0;
            for s in &segs {
                e += s.len();
                ends.push(e);
                e += 1;
            }
            // Folder rank `r` is named `segs[k - 1]`; do its ancestors
            // carry the segments before?
            let chain_ok = |buf: &mut Vec<u8>, r: u32| {
                let Some(&d) = self.by_rank.get(r as usize) else {
                    return false;
                };
                let mut cur = d;
                for j in (0..k - 1).rev() {
                    let Some(p) = index.try_node(NodeId(cur)).map(|n| n.parent) else {
                        return false;
                    };
                    if p == NO_PARENT {
                        return false;
                    }
                    if p == 0 {
                        return head.get(..ends[j]).is_some_and(|h| root.ends_with(h));
                    }
                    let Some(name) = index.try_name(NodeId(p)) else {
                        return false;
                    };
                    lower_into(name, buf);
                    if j == 0 {
                        return buf.ends_with(segs[0].as_bytes());
                    }
                    if *buf != segs[j].as_bytes() {
                        return false;
                    }
                    cur = p;
                }
                true
            };
            self.dirs_named(last.as_bytes(), true)
                .into_par_iter()
                .with_min_len(1 << 9)
                .map_init(Vec::new, |buf, r| chain_ok(buf, r).then_some(r))
                .flatten()
                .collect()
        };
        let root_in = root.ends_with(head);
        if ranks.is_empty() && !root_in {
            return None;
        }
        let mut bits = vec![0u64; self.dir_count.div_ceil(64)];
        for &r in &ranks {
            set_bit(&mut bits, r);
        }
        Some(Parents::Set {
            ranks: bits,
            root: root_in,
        })
    }

    /// Text with `/`: every node whose lowercased display path contains it.
    ///
    /// Text inside the root's own path matches every node. Otherwise the
    /// match ends in the name of some ancestor-or-self (see [`PathQuery`]).
    /// One pass over the folder ranks finds the folders in the result
    /// ([`SearchIndex::cover`]); they rank first. The files after them are
    /// the children of some of those folders ([`SearchIndex::path_files`]).
    fn search_path(&self, index: &Index, f: &Filters, text: &str, limit: usize) -> Vec<u32> {
        let root = index
            .try_display_path(index.root())
            .unwrap_or_default()
            .to_lowercase();
        if root.contains(text) {
            return self.collect(index, f, limit, || self.scan(f), |_, _| true);
        }
        // A child of the root shows as `root/name`, or `/name` for `/`.
        let root_trim = root.strip_suffix('/').unwrap_or(&root);
        let Some((head, tail)) = text.rsplit_once('/') else {
            return Vec::new();
        };
        let Some(parents) = self.path_parents(index, root_trim, head) else {
            return Vec::new();
        };
        let q = PathQuery {
            index,
            parents,
            tail: tail.as_bytes(),
        };
        let cover = self.cover(&q);
        let dirs = self.dir_count.min(self.by_rank.len()) as u32;
        // The folders: from their list, or with a filter column, by that
        // column over the covered ranks.
        let mut out = if self.filter_estimate(f).is_some() {
            let make = || self.scan_masked(f, Some(&cover.bits));
            self.collect_in(index, f, limit, 0..dirs, usize::MAX, make, |_, _| true)
        } else {
            let make = || Src::Ranks {
                ranks: &cover.ranks,
                pos: 0,
            };
            self.collect_in(index, f, limit, 0..dirs, usize::MAX, make, |_, _| true)
        }
        .unwrap_or_default();
        if out.len() >= limit {
            return out;
        }
        let need = limit - out.len();
        let all = self.path_files(index, f, &cover.all, cover.all_children, None, need);
        let some = self.path_files(index, f, &cover.some, cover.some_children, Some(&q), need);
        let mut top = TopK::new(need);
        for id in all.into_iter().chain(some) {
            let Some(node) = index.try_node(NodeId(id)) else {
                continue;
            };
            let key = (true, Reverse(node.allocated), id);
            if top.beats(&key) {
                top.push(key);
            }
        }
        out.extend(top.finish());
        out
    }

    /// Where the result of `q` lies. A folder is in when it is an end or its
    /// parent is in. The ends are found on all threads; then one pass in rank
    /// order, where a parent comes before its children, spreads them down.
    fn cover(&self, q: &PathQuery) -> Cover {
        let dirs = self
            .dir_count
            .min(self.by_rank.len())
            .min(self.dir_parent.len());
        let parent_in = |p: u32| {
            if p == u32::MAX {
                q.parents.has_root()
            } else {
                q.parents.has_rank(p)
            }
        };
        // Folder ends, 64 ranks to a word.
        let mut covered = vec![0u64; dirs.div_ceil(64)];
        covered
            .par_iter_mut()
            .enumerate()
            .with_min_len(64)
            .for_each(|(w, word)| {
                for b in 0..64 {
                    let r = w * 64 + b;
                    if r >= dirs {
                        break;
                    }
                    if parent_in(self.dir_parent[r])
                        && self
                            .dir_name(r)
                            .is_some_and(|name| name.starts_with(q.tail))
                    {
                        *word |= 1 << b;
                    }
                }
            });
        // A parent is a lower rank: in an earlier word, or earlier in this
        // one, which is already updated.
        for (w, parents) in self.dir_parent[..dirs].chunks(64).enumerate() {
            let mut word = covered[w];
            for (b, &p) in parents.iter().enumerate() {
                let (pw, pb) = (p as usize / 64, p % 64);
                let from = if pw == w {
                    word
                } else {
                    covered.get(pw).copied().unwrap_or(0)
                };
                word |= ((from >> pb) & 1) << b;
            }
            covered[w] = word;
        }
        // Covered folders, and the parents that are not covered, on all
        // threads, 4096 ranks at a time.
        let whole = q.tail.is_empty();
        let gather = |base: usize, words: &[u64]| {
            let mut c = Cover::default();
            for (i, &word) in words.iter().enumerate() {
                let w = base + i;
                let others = match &q.parents {
                    Parents::Dirs => !word,
                    Parents::Set { ranks, .. } => ranks.get(w).copied().unwrap_or(0) & !word,
                };
                for (mut bits, is_covered) in [(word, true), (others, false)] {
                    while bits != 0 {
                        let r = w * 64 + bits.trailing_zeros() as usize;
                        bits &= bits - 1;
                        if r >= dirs {
                            break;
                        }
                        let fanout = u64::from(self.dir_fanout.get(r).copied().unwrap_or(0));
                        if is_covered {
                            c.ranks.push(r as u32);
                        }
                        if is_covered || whole {
                            c.all.push(r as u32);
                            c.all_children += fanout;
                        } else {
                            c.some.push(r as u32);
                            c.some_children += fanout;
                        }
                    }
                }
            }
            c
        };
        let parts: Vec<Cover> = covered
            .par_chunks(64)
            .enumerate()
            .map(|(i, words)| gather(i * 64, words))
            .collect();
        let mut c = Cover {
            ranks: Vec::with_capacity(parts.iter().map(|p| p.ranks.len()).sum()),
            bits: Vec::new(),
            all: Vec::with_capacity(parts.iter().map(|p| p.all.len()).sum::<usize>() + 1),
            some: Vec::with_capacity(parts.iter().map(|p| p.some.len()).sum::<usize>() + 1),
            ..Cover::default()
        };
        for p in parts {
            c.ranks.extend(p.ranks);
            c.all.extend(p.all);
            c.some.extend(p.some);
            c.all_children += p.all_children;
            c.some_children += p.some_children;
        }
        c.bits = covered;
        if q.parents.has_root() {
            let fanout = u64::from(self.root_fanout);
            if whole {
                c.all.push(u32::MAX);
                c.all_children += fanout;
            } else {
                c.some.push(u32::MAX);
                c.some_children += fanout;
            }
        }
        c
    }

    /// Node id of a folder in a [`Cover`].
    fn folder_id(&self, r: u32) -> Option<u32> {
        if r == u32::MAX {
            Some(0)
        } else {
            self.by_rank.get(r as usize).copied()
        }
    }

    /// The best `need` files (non-folders) among the children of `folders`
    /// (`children` of them in all), or with `tail` among those that start
    /// with its tail. Taken from the tail's name lists when those are
    /// shorter than the walk; else tried in rank order for a while when that
    /// should find them soon; else found by walking the folders.
    fn path_files(
        &self,
        index: &Index,
        f: &Filters,
        folders: &[u32],
        children: u64,
        tail: Option<&PathQuery>,
        need: usize,
    ) -> Vec<u32> {
        if folders.is_empty() || need == 0 {
            return Vec::new();
        }
        let dirs = self.dir_count.min(self.by_rank.len()) as u32;
        let files = dirs..self.by_rank.len() as u32;
        let file_count = u64::from(files.end - files.start).max(1);
        let tail_est = tail.map(|q| self.start_src(q.tail).estimate() as u64);
        // A name-list candidate or a candidate in rank order is a few cache
        // misses ([`NODE_COST`]); a child in a walk is next to the one
        // before.
        let node_cost = NODE_COST as u64;
        let by_names = self.name_lists
            && tail_est.is_some_and(|est| est.saturating_mul(node_cost) <= children);
        // In rank order, about `need * files / matching` candidates should
        // do if the matching files are spread evenly.
        let matching = match tail_est {
            Some(est) => children.saturating_mul(est.min(file_count)) / file_count,
            None => children,
        };
        let expect = (need as u64).saturating_mul(file_count) / matching.max(1);
        let try_scan = !by_names
            && children > self.walk_limit
            && (self.scan_share == 0 || expect.saturating_mul(node_cost) <= children);
        if !by_names && !try_scan {
            return self.walk_files(index, f, folders, tail, need);
        }
        let mut bits = vec![0u64; index.len().div_ceil(64)];
        for &r in folders {
            if let Some(id) = self.folder_id(r) {
                set_bit(&mut bits, id);
            }
        }
        let parent_in = |id: u32| {
            index
                .try_node(NodeId(id))
                .is_some_and(|n| bit(&bits, n.parent))
        };
        if let (true, Some(q)) = (by_names, tail) {
            let exact = q.tail.len() <= 2 && !q.tail.contains(&0);
            let make = || self.start_src(q.tail);
            let verify = |id, s: &mut Scratch| parent_in(id) && (exact || q.starts(id, &mut s.buf));
            return self
                .collect_in(index, f, need, files, usize::MAX, make, verify)
                .unwrap_or_default();
        }
        // Give up well past the expected count, and before the attempt
        // costs a `1 / scan_share` part of the walk (in budget units, where a
        // walked child is one).
        let cap = match self.scan_share {
            0 => usize::MAX,
            share => {
                let past = (expect.saturating_mul(4) + 256).saturating_mul(node_cost);
                usize::try_from((children / share).min(past)).unwrap_or(usize::MAX)
            }
        };
        let verify =
            |id, s: &mut Scratch| parent_in(id) && tail.is_none_or(|q| q.starts(id, &mut s.buf));
        if let Some(found) = self.collect_in(index, f, need, files, cap, || self.scan(f), verify) {
            return found;
        }
        self.walk_files(index, f, folders, tail, need)
    }

    /// [`SearchIndex::path_files`] by walking the children of `folders` on
    /// all threads. A large folder whose children are a run of ids (as a
    /// scan adds them) is cut into slices of that run.
    fn walk_files(
        &self,
        index: &Index,
        f: &Filters,
        folders: &[u32],
        tail: Option<&PathQuery>,
        need: usize,
    ) -> Vec<u32> {
        // (folder id, or the start of a run of child ids, and its length)
        let mut items: Vec<(u32, u32, bool)> = Vec::with_capacity(folders.len());
        for &r in folders {
            let Some(id) = self.folder_id(r) else {
                continue;
            };
            // Nothing in a folder is larger than the folder.
            if index
                .try_node(NodeId(id))
                .is_none_or(|n| n.allocated < f.min_bytes)
            {
                continue;
            }
            let (first, count) = if r == u32::MAX {
                (self.root_first, self.root_fanout)
            } else {
                let i = r as usize;
                let first = self.dir_first.get(i).copied().unwrap_or(u32::MAX);
                (first, self.dir_fanout.get(i).copied().unwrap_or(0))
            };
            if first == u32::MAX || count <= self.walk_piece {
                items.push((id, 0, false));
                continue;
            }
            let end = u64::from(first) + u64::from(count);
            let mut at = first;
            while u64::from(at) < end {
                let len = (end - u64::from(at)).min(u64::from(self.walk_piece.max(1))) as u32;
                items.push((at, len, true));
                at += len;
            }
        }
        let offer = |top: &mut TopK, buf: &mut Vec<u8>, c: u32| {
            let Some(n) = index.try_node(NodeId(c)) else {
                return;
            };
            let key = (true, Reverse(n.allocated), c);
            if !n.is_dir()
                && top.beats(&key)
                && tail.is_none_or(|q| q.starts(c, buf))
                && f.node_ok(index, c, buf)
            {
                top.push(key);
            }
        };
        items
            .par_iter()
            .fold(
                || (TopK::new(need), Vec::new()),
                |(mut top, mut buf), &(at, len, run)| {
                    if run {
                        for c in at..at + len {
                            offer(&mut top, &mut buf, c);
                        }
                    } else if index.is_live(NodeId(at)) {
                        for c in index.children(NodeId(at)) {
                            offer(&mut top, &mut buf, c.0);
                        }
                    }
                    (top, buf)
                },
            )
            .map(|(top, _)| top)
            .reduce(|| TopK::new(need), TopK::merge)
            .finish()
    }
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
    fn kind_with_no_match_stays_in_text() {
        // R11.11: a typo gives zero results, not a broad unfiltered list.
        let q = parse_query("kind:zzz foo");
        assert_eq!(q.category, None);
        assert_eq!(q.text, "kind:zzz foo");
        assert_eq!(parse_query("foo KIND:Zzz").text, "foo KIND:Zzz");
        // An empty `kind:` is still being typed: dropped.
        let q = parse_query("kind: foo");
        assert_eq!(q.category, None);
        assert_eq!(q.text, "foo");
        assert_eq!(parse_query("kind:"), Query::default());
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
        // Unknown kind: the token stays text, so nothing matches it.
        assert!(run(&idx, "kind:zzz").is_empty());
        assert!(run(&idx, "kind:zzz dog").is_empty());
        // An empty `kind:` is dropped.
        assert_eq!(run(&idx, "kind: dog"), ["dog.raw"]);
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
        assert!(run(&idx, "kind:").is_empty());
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
    fn a_folder_below_an_unranked_folder_is_not_a_root_child() {
        // A hard-link duplicate folder has no rank. Its child folder must not
        // read as a child of the root, whose own path ends with `rootname`.
        let mut b = IndexBuilder::new(Path::new("/data/rootname"));
        let root = b.root();
        let dup = dir(&mut b, root, "dup");
        b.add_flags(dup, flags::HARDLINK_DUP);
        dir(&mut b, dup, "kid");
        dir(&mut b, root, "kidreal");
        let idx = b.finish();
        assert_eq!(run(&idx, "rootname/kid"), ["kidreal"]);
        // Its own path still contains `/kid`.
        assert_eq!(sorted(run(&idx, "/kid")), ["kid", "kidreal"]);
    }

    #[test]
    fn a_zero_byte_in_a_short_query_is_an_ordinary_byte() {
        // The prefix key of the one byte name `a` is `a` padded with zero, so
        // `a\0` must not read as the exact list of `a`.
        let mut b = IndexBuilder::new(Path::new("/data"));
        let root = b.root();
        let x = dir(&mut b, root, "x");
        file(&mut b, x, "a", 10);
        // Enough siblings that `x/a…` takes the tail's name lists.
        for i in 0..32 {
            file(&mut b, x, &format!("z{i}"), 1);
        }
        file(&mut b, root, "a", 20);
        file(&mut b, root, "ab", 5);
        let idx = b.finish();
        for q in ["a\0", "\0", "\0a", "a\0b", "x/a\0", "x/\0", "/a\0"] {
            assert!(run(&idx, q).is_empty(), "{q:?}");
        }
        // Names that do hold a zero byte (only in memory) still match.
        let mut b = IndexBuilder::new(Path::new("/data"));
        let root = b.root();
        let x = dir(&mut b, root, "x");
        file(&mut b, x, "a\0z", 10);
        file(&mut b, root, "a", 20);
        let idx = b.finish();
        assert_eq!(run(&idx, "a\0"), ["a\0z"]);
        assert_eq!(run(&idx, "x/a\0"), ["a\0z"]);
    }

    #[test]
    fn short_queries_count_bytes_not_characters() {
        let mut b = IndexBuilder::new(Path::new("/data"));
        let root = b.root();
        file(&mut b, root, "\u{e9}t\u{e9}", 30);
        file(&mut b, root, "caf\u{e9}", 20);
        file(&mut b, root, "\u{65e5}\u{672c}", 10);
        file(&mut b, root, "\u{672c}\u{65e5}", 5);
        let idx = b.finish();
        // `é` is two bytes: a prefix match.
        assert_eq!(run(&idx, "\u{e9}"), ["\u{e9}t\u{e9}"]);
        // `日` is three bytes: a substring match.
        assert_eq!(
            run(&idx, "\u{65e5}"),
            ["\u{65e5}\u{672c}", "\u{672c}\u{65e5}"]
        );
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

    /// A random tree of `n` nodes (the root included) named from `words`,
    /// then `extra` files `zzqq-extra-<i>` added under the root.
    fn word_tree(n: usize, seed: u64, words: &[&str], extra: usize) -> Index {
        let mut rng = Lcg(seed);
        let mut b = IndexBuilder::new(Path::new("/System/Volumes/Data"));
        let mut dirs = vec![b.root()];
        let mut cats = vec![0u8];
        for i in 1..n {
            let parent = dirs[rng.next(dirs.len())];
            let name = format!("{}{}", words[rng.next(words.len())], i % 7);
            let mtime = NOW - rng.next(3650) as i64 * 86_400;
            let id = if rng.next(4) == 0 {
                let id = b.add(parent, &entry(name.as_bytes(), ObjType::Dir, 0, mtime), 0);
                dirs.push(id);
                id
            } else {
                let name = format!("{name}{}", [".raw", ".txt", ""][rng.next(3)]);
                let size = rng.next(5_000) as u64 * 1_000;
                b.add(
                    parent,
                    &entry(name.as_bytes(), ObjType::File, size, mtime),
                    0,
                )
            };
            if rng.next(13) == 0 {
                b.add_flags(id, flags::HARDLINK_DUP);
            }
            cats.push(Category::ALL[rng.next(4)] as u8);
        }
        let root = b.root();
        for i in 0..extra {
            let name = format!("zzqq-extra-{i}");
            b.add(root, &entry(name.as_bytes(), ObjType::File, 1, NOW), 0);
            cats.push(Category::Other as u8);
        }
        let mut idx = b.finish();
        for (i, &c) in cats.iter().enumerate() {
            idx.node_mut(NodeId(i as u32)).category = c;
        }
        idx
    }

    /// 50 queries of every kind: prefixes, substrings, paths, filters.
    fn mixed_queries(words: &[&str]) -> Vec<Query> {
        let mut out = Vec::new();
        for (i, w) in words.iter().cycle().take(10).enumerate() {
            let lw = w.to_lowercase();
            let two: String = lw.chars().take(2).collect();
            let one: String = lw.chars().take(1).collect();
            out.extend(
                [
                    one,
                    two,
                    lw.clone(),
                    format!("{lw}/"),
                    match i % 5 {
                        0 => format!("/{lw}"),
                        1 => format!("{lw}{i}/{}", words[(i + 1) % words.len()]),
                        2 => format!(">1mb {lw}"),
                        3 => "kind:vid older:1y".to_string(),
                        _ => format!("ext:raw {lw}"),
                    },
                ]
                .map(|q| parse_query(&q)),
            );
        }
        assert_eq!(out.len(), 50);
        out
    }

    #[test]
    fn search_never_panics_on_a_foreign_index() {
        const A: [&str; 6] = ["Cache", "docker", "Report", "img", "node_modules", "ab"];
        const B: [&str; 5] = ["zeta", "Photos", "lib", "x", "Movies"];
        let a = word_tree(1_000, 3, &A, 0);
        let s = SearchIndex::build(&a);
        let b = word_tree(3_000, 11, &B, 0);
        let c = word_tree(10, 5, &B, 0);
        // A must answer its own queries, or the test proves little.
        let queries: Vec<Query> = mixed_queries(&A)
            .into_iter()
            .chain(mixed_queries(&B))
            .collect();
        assert!(queries.iter().any(|q| !s.search(&a, q, 50).is_empty()));
        let mut hits = 0;
        for other in [&b, &c] {
            for q in &queries {
                for limit in [1, 50] {
                    let found = s.search(other, q, limit);
                    hits += usize::from(other.len() == b.len() && !found.is_empty());
                    for id in found {
                        assert!(id.index() < other.len(), "{q:?}: {id:?}");
                    }
                }
            }
        }
        // B is large enough to be searched (C is too small), so the lookups
        // into it really ran.
        assert!(hits > 0);
    }

    #[test]
    fn search_on_a_grown_index_still_answers() {
        const A: [&str; 6] = ["Cache", "docker", "Report", "img", "node_modules", "ab"];
        let a = word_tree(1_000, 3, &A, 0);
        let grown = word_tree(1_000, 3, &A, 5);
        assert_eq!(grown.len(), a.len() + 5);
        let s = SearchIndex::build(&a);
        let mut answered = 0;
        for q in mixed_queries(&A) {
            let before = s.search(&a, &q, 50);
            answered += usize::from(!before.is_empty());
            assert_eq!(s.search(&grown, &q, 50), before, "{q:?}");
        }
        assert!(answered > 10, "{answered}");
    }

    #[test]
    fn search_skips_removed_nodes() {
        const A: [&str; 6] = ["Cache", "docker", "Report", "img", "node_modules", "ab"];
        let mut idx = word_tree(1_000, 3, &A, 0);
        let s = SearchIndex::build(&idx);
        let queries = mixed_queries(&A);
        let before: Vec<Vec<NodeId>> = queries.iter().map(|q| s.search(&idx, q, 50)).collect();
        // Detach every third hit (folders take their subtree with them).
        let mut hits: Vec<NodeId> = before.iter().flatten().copied().collect();
        hits.sort();
        hits.dedup();
        for &id in hits.iter().step_by(3) {
            if id != idx.root() && idx.is_live(id) {
                idx.detach(id).expect("detach");
            }
        }
        let removed = |id: &NodeId| idx.node(*id).has(flags::REMOVED);
        assert!(before.iter().flatten().filter(|id| removed(id)).count() > 20);
        for (q, was) in queries.iter().zip(&before) {
            for limit in [1, 5, 50] {
                let got = s.search(&idx, q, limit);
                assert!(got.iter().all(|&id| idx.is_live(id)), "{q:?}: {got:?}");
                // Removed hits make room for live ones; nothing new appears
                // that the full answer did not have.
                let live_before = was.iter().filter(|id| !removed(id)).count();
                assert!(got.len() >= live_before.min(limit), "{q:?} limit {limit}");
            }
        }
    }

    #[test]
    fn empty_ext_token_stays_in_text() {
        for s in ["ext:", "ext:.", "EXT:.."] {
            let q = parse_query(&format!("foo {s}"));
            assert_eq!(q.ext, None, "{s}");
            assert_eq!(q.text, format!("foo {s}"));
        }
        // Only the part after the last dot counts, so `tar.gz` never matches.
        let idx = sample();
        assert!(run(&idx, "ext:tar.gz").is_empty());
        assert_eq!(run(&idx, "ext:gz"), ["bottle.tar.gz"]);
    }

    #[test]
    fn path_queries_on_the_root_volume() {
        // `/` and the Data volume both show as `/`: a child is `/name`.
        for root_path in ["/", "/System/Volumes/Data"] {
            let mut b = IndexBuilder::new(Path::new(root_path));
            let root = b.root();
            let users = dir(&mut b, root, "Users");
            file(&mut b, users, "note.txt", 5);
            file(&mut b, root, "users.txt", 1);
            let idx = b.finish();
            assert!(run(&idx, "//users").is_empty(), "{root_path}");
            assert_eq!(run(&idx, "/users"), ["Users", "note.txt", "users.txt"]);
            assert_eq!(run(&idx, "users/"), ["note.txt"]);
            assert_eq!(run(&idx, "/users/n"), ["note.txt"]);
            assert!(run(&idx, "x/users").is_empty());
            assert_eq!(run(&idx, "/").len(), 3);
        }
    }

    #[test]
    fn path_query_with_filters() {
        let idx = sample();
        assert_eq!(
            run(&idx, "data/ >0.0003mb"),
            [
                "Docker",
                "Library",
                "Caches",
                "Homebrew",
                "image.raw",
                "bottle.tar.gz"
            ]
        );
        assert_eq!(run(&idx, "docker/ ext:txt"), ["readme.txt"]);
        assert_eq!(run(&idx, "library/ ext:gz"), ["bottle.tar.gz"]);
        assert!(run(&idx, "library/ ext:raw").is_empty());
    }

    #[test]
    fn posting_blocks_round_trip_and_seek() {
        let mut rng = Lcg(3);
        let mut lists: Vec<Vec<u32>> = Vec::new();
        for (i, len) in [0usize, 1, 2, 127, 128, 129, 255, 256, 257, 1000, 5000]
            .into_iter()
            .enumerate()
        {
            let mut v = Vec::with_capacity(len);
            let mut r = rng.next(5) as u32;
            for _ in 0..len {
                v.push(r);
                let gap = match i % 3 {
                    0 => 1 + rng.next(3),
                    1 => 1 + rng.next(300),
                    _ => 1 + rng.next(1 << 20),
                };
                r = r.saturating_add(gap as u32);
            }
            v.dedup();
            lists.push(v);
        }
        lists.push(vec![0, 1 << 31, u32::MAX - 1]);
        let mut g = Group::default();
        for (k, l) in lists.iter().enumerate() {
            g.start_list(k as u32);
            let mut prev = 0;
            for &r in l {
                g.push(r, &mut prev);
            }
        }
        for (k, l) in lists.iter().enumerate() {
            let list = g.list(k);
            assert_eq!(list.len, l.len());
            let mut c = Cursor::new(list);
            let mut got = Vec::new();
            let mut t = 0u32;
            while let Some(r) = c.seek(t) {
                got.push(r);
                match r.checked_add(1) {
                    Some(n) => t = n,
                    None => break,
                }
            }
            assert_eq!(&got, l, "list {k}");
            let mut c = Cursor::new(list);
            let mut t = 0u32;
            for _ in 0..300 {
                let step = rng.next(1 << 12) as u32 * if k % 2 == 0 { 1 } else { 97 };
                t = t.saturating_add(step);
                let want = l.get(l.partition_point(|&x| x < t)).copied();
                assert_eq!(c.seek(t), want, "list {k} target {t}");
                // Seeking the same target again stays put.
                assert_eq!(c.seek(t), want);
            }
        }
        assert!(g.list(lists.len()).len == 0);
    }

    #[test]
    fn count_le_matches_partition_point() {
        let list: Vec<u32> = (0..100).map(|i| i * 3).collect();
        for n in [0, 1, 2, 3, 7, 64, 100] {
            for t in 0..310 {
                let l = &list[..n];
                assert_eq!(count_le(l, t), l.partition_point(|&x| x <= t), "{n} {t}");
            }
        }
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

    /// A 1500-node tree with dups, categories, ages and Unicode names. Nodes
    /// are added in creation order (children scattered), or with `by_folder`
    /// folder by folder, each folder's children in one run like a scan.
    fn random_index(root_path: &str, by_folder: bool) -> Index {
        const WORDS: [&str; 16] = [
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
            "Users",
            "s",
        ];
        const EXTS: [&str; 6] = ["", ".raw", ".TXT", ".txt", ".tar.gz", ".c"];
        let mut rng = Lcg(7);
        let mut parent = vec![usize::MAX];
        let mut is_dir = vec![true];
        let mut dirs = vec![0];
        for v in 1..=1500 {
            parent.push(dirs[rng.next(dirs.len())]);
            is_dir.push(rng.next(4) == 0);
            if is_dir[v] {
                dirs.push(v);
            }
        }
        let order: Vec<usize> = if by_folder {
            let mut order = Vec::new();
            let mut queue = std::collections::VecDeque::from([0]);
            while let Some(d) = queue.pop_front() {
                for v in 1..parent.len() {
                    if parent[v] == d {
                        order.push(v);
                        if is_dir[v] {
                            queue.push_back(v);
                        }
                    }
                }
            }
            order
        } else {
            (1..parent.len()).collect()
        };
        let mut b = IndexBuilder::new(Path::new(root_path));
        let mut real = vec![b.root(); parent.len()];
        let mut cats = vec![0u8; parent.len()];
        for &v in &order {
            let mut rng = Lcg(v as u64 * 7919 + 13);
            let w = WORDS[rng.next(WORDS.len())];
            let name = format!(
                "{w}{}",
                if rng.next(3) == 0 {
                    v.to_string()
                } else {
                    String::new()
                }
            );
            let mtime = NOW - (rng.next(40) as i64) * 2_629_746 - rng.next(5) as i64;
            let id = if is_dir[v] {
                let e = entry(name.as_bytes(), ObjType::Dir, 0, mtime);
                b.add(real[parent[v]], &e, 0)
            } else {
                let full = format!("{name}{}", EXTS[rng.next(EXTS.len())]);
                let size = (rng.next(1000) as u64) * 1000 + rng.next(3) as u64 * 1_000_000;
                let e = entry(full.as_bytes(), ObjType::File, size, mtime);
                let id = b.add(real[parent[v]], &e, 0);
                if rng.next(15) == 0 {
                    b.add_flags(id, flags::HARDLINK_DUP);
                }
                id
            };
            real[v] = id;
            // Mostly three common categories (Videos, Developer, Photos),
            // now and then a rare one.
            cats[id.index()] = if rng.next(40) == 0 {
                Category::Messages as u8
            } else {
                Category::ALL[rng.next(3)] as u8
            };
        }
        let mut idx = b.finish();
        for (i, &c) in cats.iter().enumerate() {
            idx.node_mut(NodeId(i as u32)).category = c;
        }
        idx
    }

    fn brute(index: &Index, q: &Query, limit: usize, now: i64) -> Vec<NodeId> {
        let text = q.text.to_lowercase();
        let mut hits: Vec<NodeId> = index
            .ids()
            .filter(|&id| id != index.root() && index.is_live(id))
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
    fn path_files_from_runs_of_children() {
        // Files straight under the root and in one folder, each a run of
        // ids, walked in slices of three, or tested in rank order.
        let mut b = IndexBuilder::new(Path::new("/data"));
        let root = b.root();
        let d = dir(&mut b, root, "flat");
        for i in 0..20 {
            file(&mut b, root, &format!("top{i}.txt"), 100 + i);
        }
        for i in 0..20 {
            file(&mut b, d, &format!("f{i}.c"), 50 + i * 7 % 13);
        }
        let idx = b.finish();
        let built = SearchIndex::build(&idx);
        let mut walk = built.clone();
        (walk.walk_limit, walk.name_lists, walk.walk_piece) = (u64::MAX, false, 3);
        let mut scan = built.clone();
        (scan.walk_limit, scan.scan_share) = (0, 0);
        for text in [
            "data/",
            "data/t",
            "data/top1",
            "flat/",
            "flat/f1",
            "/ ext:c",
            "data/ ext:txt",
        ] {
            let q = parse_query(text);
            for limit in [1, 7, 100] {
                let want = brute(&idx, &q, limit, NOW);
                assert!(!want.is_empty(), "{text:?}");
                for (name, s) in [("default", &built), ("walk", &walk), ("scan", &scan)] {
                    assert_eq!(
                        s.search_at(&idx, &q, limit, NOW),
                        want,
                        "{text:?} {limit} {name}"
                    );
                }
            }
        }
    }

    const BRUTE_QUERIES: [&str; 96] = [
        "a",
        "A",
        "d",
        "i",
        "s",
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
        "cachedoc",
        "cache >1mb",
        "doc ext:txt",
        "img older:6m",
        "img older:2y",
        "kind:vid",
        "kind:mess",
        "kind:dev cache",
        "a kind:mess",
        "do kind:mess",
        "ext:raw",
        "ext:gz",
        "ext:c",
        "ext:tar.gz",
        "ext:zzz",
        "a ext:c",
        "ext: a",
        "ext:.",
        ">2mb",
        ">0.0015gb",
        "older:3y",
        "older:100y",
        "older:1m",
        ">1mb older:2y kind:dev",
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
        "s/",
        "e/",
        "a/b",
        "ab/a",
        "ab/x",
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
        "/a",
        "/ab/",
        "/cache",
        "/s/a",
        "b/a/",
        "doc/ab",
        "/users/doc",
        "//users",
        "users/ >1mb",
        "doc/ ext:txt",
        "cache/ kind:mess",
        "a/ older:2y",
        "/ab >2mb",
        "data/ ext:raw",
        "users/cache ext:txt older:1y",
        "img/ >0.5mb kind:dev",
        "x.y/ ext:gz",
        "cache/ ext:tar.gz",
        "s/ ext:c",
        "a/ kind:mess",
        "users/ older:100y",
        "/a ext:zzz",
        "s/s/s",
        "data/",
        "ta/",
        "volumes/",
        "a/b/ >1mb older:1y",
    ];

    #[test]
    fn matches_brute_force_on_a_random_tree() {
        let roots = ["/data/Users", "/", "/System/Volumes/Data/Users"];
        for (root, by_folder) in roots.into_iter().flat_map(|r| [(r, false), (r, true)]) {
            let idx = random_index(root, by_folder);
            let built = SearchIndex::build(&idx);
            // Defaults; small batches, so the parallel paths run on this
            // small tree too, with path files tested in rank order under a
            // small cap that often runs out; path files only ever tested in
            // rank order; and only ever found by walking folders.
            let mut tiny = built.clone();
            (tiny.serial_budget, tiny.piece, tiny.walk_piece) = (16, 64, 2);
            (tiny.walk_limit, tiny.scan_share) = (0, 50);
            let mut scan = built.clone();
            (scan.walk_limit, scan.scan_share) = (0, 0);
            let mut walk = built.clone();
            (walk.walk_limit, walk.name_lists, walk.walk_piece) = (u64::MAX, false, 3);
            // Many build chunks, each list joined across them, and many
            // posting groups; once on the default pool, once on one thread.
            let chunked = SearchIndex::build_with(&idx, 64, BUILD_WAVE);
            assert!(idx.len() > 16 * 64, "several build chunks");
            assert!(chunked.groups.len() > 16, "several posting groups");
            let one = rayon::ThreadPoolBuilder::new()
                .num_threads(1)
                .build()
                .expect("one-thread pool");
            let single = one.install(|| SearchIndex::build_with(&idx, 64, BUILD_WAVE));
            let settings = [
                ("default", &built),
                ("tiny", &tiny),
                ("scan", &scan),
                ("walk", &walk),
                ("chunked", &chunked),
            ];
            let mut nonempty = 0;
            for text in BRUTE_QUERIES {
                let q = parse_query(text);
                for limit in [1, 5, 1000] {
                    let want = brute(&idx, &q, limit, NOW);
                    for (name, s) in settings {
                        let got = s.search_at(&idx, &q, limit, NOW);
                        assert_eq!(
                            got, want,
                            "root {root} by_folder {by_folder} query {text:?} limit {limit} {name}"
                        );
                    }
                    // The one-thread pool against the default pool.
                    let got = one.install(|| single.search_at(&idx, &q, limit, NOW));
                    assert_eq!(
                        got,
                        chunked.search_at(&idx, &q, limit, NOW),
                        "root {root} by_folder {by_folder} query {text:?} limit {limit} 1 thread"
                    );
                    nonempty += usize::from(!want.is_empty());
                }
            }
            assert!(
                nonempty > 150,
                "root {root} by_folder {by_folder}: queries should mostly hit: {nonempty}"
            );
        }
    }

    #[test]
    fn build_leaves_removed_nodes_out() {
        let mut idx = random_index("/data/Users", true);
        let full = SearchIndex::build(&idx);
        // Detach every 9th live node: files and folders, some inside runs of
        // children, some taking a subtree with them.
        let picks: Vec<NodeId> = idx.ids().skip(1).step_by(9).collect();
        for id in picks {
            if idx.is_live(id) {
                idx.detach(id).expect("detach");
            }
        }
        let removed: Vec<NodeId> = idx
            .ids()
            .filter(|&id| idx.node(id).has(flags::REMOVED))
            .collect();
        assert!(removed.len() > 200, "{}", removed.len());

        let built = SearchIndex::build(&idx);
        let indexed = |id: &NodeId| *id != idx.root() && !idx.node(*id).has(flags::HARDLINK_DUP);
        let live = idx
            .ids()
            .filter(|&id| idx.is_live(id) && indexed(&id))
            .count();
        assert_eq!(built.by_rank.len(), live);
        assert!(built.by_rank.iter().all(|&id| idx.is_live(NodeId(id))));
        assert!(
            built.heap_bytes() < full.heap_bytes(),
            "{} vs {}",
            built.heap_bytes(),
            full.heap_bytes()
        );
        // The same answers as brute force over the live nodes, however the
        // folders are walked.
        let mut walk = built.clone();
        (walk.walk_limit, walk.name_lists, walk.walk_piece) = (u64::MAX, false, 3);
        let mut scan = built.clone();
        (scan.walk_limit, scan.scan_share) = (0, 0);
        let mut nonempty = 0;
        for text in BRUTE_QUERIES {
            let q = parse_query(text);
            for limit in [1, 5, 1000] {
                let want = brute(&idx, &q, limit, NOW);
                for (name, s) in [("default", &built), ("walk", &walk), ("scan", &scan)] {
                    assert_eq!(
                        s.search_at(&idx, &q, limit, NOW),
                        want,
                        "{text:?} {limit} {name}"
                    );
                }
                nonempty += usize::from(!want.is_empty());
            }
        }
        assert!(nonempty > 100, "{nonempty}");
    }

    // ---- performance ----

    /// Deterministic index of `nodes` nodes, in memory, under `/`: a home
    /// folder grown at random below a few fixed folders, with one flat cache
    /// folder of `flat` files named by 16 hex digits. Folders are Other;
    /// files take their category from the extension, so Developer and Photos
    /// are common, Videos rare, and a few files are Messages or Backups.
    /// Like a scan, each folder's children are added in one run.
    fn big_index(nodes: usize, flat: usize) -> Index {
        const WORDS: [&str; 64] = [
            "report",
            "invoice",
            "photo",
            "image",
            "backup",
            "cache",
            "docker",
            "node",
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
        const DIR_WORDS: [&str; 32] = [
            "src",
            "lib",
            "docs",
            "test",
            "assets",
            "build",
            "node_modules",
            "vendor",
            "images",
            "photos",
            "music",
            "videos",
            "projects",
            "work",
            "archive",
            "backup",
            "data",
            "media",
            "cache",
            "logs",
            "tmp",
            "bin",
            "include",
            "java",
            "go",
            "js",
            "a",
            "ab",
            "x",
            "res",
            "config",
            "clients",
        ];
        const SOURCE: [&str; 12] = [
            "index", "main", "mod", "lib", "util", "test", "app", "server", "types", "api",
            "model", "store",
        ];
        // (extension, category, per mille of files)
        let exts: [(&str, Category, usize); 22] = [
            ("", Category::Other, 60),
            (".txt", Category::Documents, 60),
            (".pdf", Category::Documents, 60),
            (".docx", Category::Documents, 20),
            (".jpg", Category::Photos, 100),
            (".png", Category::Photos, 80),
            (".heic", Category::Photos, 40),
            (".js", Category::Developer, 150),
            (".rs", Category::Developer, 40),
            (".c", Category::Developer, 10),
            (".h", Category::Developer, 10),
            (".json", Category::Developer, 60),
            (".ts", Category::Developer, 40),
            (".mp3", Category::Audio, 20),
            (".zip", Category::Archives, 10),
            (".dmg", Category::Archives, 5),
            (".mov", Category::Videos, 3),
            (".mp4", Category::Videos, 2),
            (".plist", Category::SystemInternals, 30),
            (".log", Category::Other, 40),
            (".tar.gz", Category::Archives, 10),
            (".dat", Category::Other, 150),
        ];
        assert_eq!(exts.iter().map(|e| e.2).sum::<usize>(), 1000);
        let mut slots = Vec::with_capacity(1000);
        for (i, e) in exts.iter().enumerate() {
            slots.extend(std::iter::repeat_n(i, e.2));
        }
        let hex = |rng: &mut Lcg, n: usize, out: &mut Vec<u8>| {
            for _ in 0..n {
                out.push(b"0123456789abcdef"[rng.next(16)]);
            }
        };

        // A file name and its category, drawn from `rng`.
        let file_name = |rng: &mut Lcg, name: &mut Vec<u8>| -> Category {
            let (ext, mut cat, _) = exts[slots[rng.next(1000)]];
            match rng.next(100) {
                0..=39 => {
                    let w = WORDS[rng.next(WORDS.len())];
                    name.extend_from_slice(w.as_bytes());
                    if rng.next(2) == 0 {
                        name.push(b'_');
                        name.extend_from_slice(w.to_uppercase().as_bytes());
                    }
                    name.push(b'-');
                    name.extend_from_slice(rng.next(100_000).to_string().as_bytes());
                    name.extend_from_slice(ext.as_bytes());
                }
                40..=59 => {
                    name.extend_from_slice(SOURCE[rng.next(SOURCE.len())].as_bytes());
                    if rng.next(2) == 0 {
                        name.extend_from_slice(rng.next(100).to_string().as_bytes());
                    }
                    name.extend_from_slice(ext.as_bytes());
                }
                60..=69 => {
                    name.extend_from_slice(b"IMG_");
                    name.extend_from_slice(format!("{:04}", rng.next(10_000)).as_bytes());
                    name.extend_from_slice(if rng.next(2) == 0 { b".JPG" } else { b".HEIC" });
                    cat = Category::Photos;
                }
                70..=71 => {
                    hex(rng, 38, name);
                    cat = Category::Developer;
                }
                72..=74 => {
                    let dot = [".DS_Store", ".gitignore", ".env", ".localized"];
                    name.extend_from_slice(dot[rng.next(dot.len())].as_bytes());
                }
                _ => {
                    let w1 = WORDS[rng.next(WORDS.len())];
                    let w2 = WORDS[rng.next(WORDS.len())];
                    let title = |w: &str| w[..1].to_uppercase() + &w[1..];
                    name.extend_from_slice(title(w1).as_bytes());
                    name.push(b' ');
                    name.extend_from_slice(w2.as_bytes());
                    name.push(b' ');
                    name.extend_from_slice((2000 + rng.next(26)).to_string().as_bytes());
                    name.extend_from_slice(ext.as_bytes());
                }
            }
            if rng.next(5000) == 0 {
                cat = Category::Messages;
            } else if rng.next(2000) == 0 {
                cat = Category::Backups;
            }
            cat
        };

        // The shape first: per node its parent, and whether it is a file
        // (0), a folder (1) or a flat-folder file (2). Mostly any folder is
        // the parent, sometimes a recent one, so chains get deep.
        let mut rng = Lcg(42);
        let mut parent: Vec<u32> = vec![u32::MAX];
        let mut kind: Vec<u8> = vec![1];
        let mut fixed: std::collections::HashMap<u32, &str> = Default::default();
        let add = |parent: &mut Vec<u32>, kind: &mut Vec<u8>, p: u32, k: u8| {
            parent.push(p);
            kind.push(k);
            (parent.len() - 1) as u32
        };
        let mut fixed_dir = |parent: &mut Vec<u32>, kind: &mut Vec<u8>, p: u32, name| {
            let v = add(parent, kind, p, 1);
            fixed.insert(v, name);
            v
        };
        let mut dirs = Vec::new();
        for top in ["Applications", "Library", "System"] {
            dirs.push(fixed_dir(&mut parent, &mut kind, 0, top));
        }
        let users = fixed_dir(&mut parent, &mut kind, 0, "Users");
        let home = fixed_dir(&mut parent, &mut kind, users, "test");
        for d in [
            "Documents",
            "Downloads",
            "Desktop",
            "Pictures",
            "Movies",
            "Music",
            "Projects",
            "go",
        ] {
            dirs.push(fixed_dir(&mut parent, &mut kind, home, d));
        }
        let lib = fixed_dir(&mut parent, &mut kind, home, "Library");
        let caches = fixed_dir(&mut parent, &mut kind, lib, "Caches");
        for d in ["Application Support", "Containers", "Mail", "Messages"] {
            dirs.push(fixed_dir(&mut parent, &mut kind, lib, d));
        }
        dirs.extend([home, lib, caches]);
        let flat_dir = fixed_dir(&mut parent, &mut kind, caches, "ThumbnailCache");
        let mut flat_left = flat;
        while parent.len() < nodes {
            if flat_left > 0 && parent.len() >= nodes / 2 {
                for _ in 0..flat_left.min(nodes - parent.len()) {
                    add(&mut parent, &mut kind, flat_dir, 2);
                }
                flat_left = 0;
                continue;
            }
            let p = if rng.next(4) == 0 {
                dirs[dirs.len() - 1 - rng.next(dirs.len().min(8))]
            } else {
                dirs[rng.next(dirs.len())]
            };
            if rng.next(100) < 8 {
                dirs.push(add(&mut parent, &mut kind, p, 1));
            } else {
                add(&mut parent, &mut kind, p, 0);
            }
        }

        // Then the index, folder by folder (breadth first), each folder's
        // children added in one run like the scanner does. A node's name,
        // size and age come from its own seed.
        let n = parent.len();
        let mut start = vec![0usize; n + 1];
        for &p in &parent[1..] {
            start[p as usize + 1] += 1;
        }
        for i in 0..n {
            start[i + 1] += start[i];
        }
        let mut order = vec![0u32; n.saturating_sub(1)];
        let mut fill = start.clone();
        for (v, &p) in parent.iter().enumerate().skip(1) {
            order[fill[p as usize]] = v as u32;
            fill[p as usize] += 1;
        }
        drop(fill);
        let mut b = IndexBuilder::new(Path::new("/"));
        let mut cats: Vec<u8> = vec![Category::Other as u8];
        let mut e = entry(b"", ObjType::Dir, 0, NOW);
        let mut queue = std::collections::VecDeque::from([(0u32, b.root())]);
        while let Some((v, id)) = queue.pop_front() {
            for &c in &order[start[v as usize]..start[v as usize + 1]] {
                let mut rng = Lcg(u64::from(c).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 42);
                e.name.clear();
                e.mtime = NOW - rng.next(3650) as i64 * 86_400 - rng.next(86_400) as i64;
                let cat = match kind[c as usize] {
                    1 => {
                        if let Some(name) = fixed.get(&c) {
                            e.name.extend_from_slice(name.as_bytes());
                        } else {
                            let w = DIR_WORDS[rng.next(DIR_WORDS.len())];
                            e.name.extend_from_slice(w.as_bytes());
                            if rng.next(5) < 2 {
                                e.name.push(b'-');
                                e.name
                                    .extend_from_slice(rng.next(1000).to_string().as_bytes());
                            }
                        }
                        e.kind = ObjType::Dir;
                        e.allocated = 0;
                        Category::Other
                    }
                    2 => {
                        hex(&mut rng, 16, &mut e.name);
                        e.kind = ObjType::File;
                        e.allocated = 4096 * (1 + rng.next(64) as u64);
                        e.mtime = NOW - rng.next(400) as i64 * 86_400;
                        Category::CachesTemp
                    }
                    _ => {
                        e.kind = ObjType::File;
                        e.allocated = (rng.next(1 << 16) as u64) << rng.next(18);
                        file_name(&mut rng, &mut e.name)
                    }
                };
                let cid = b.add(id, &e, 0);
                cats.push(cat as u8);
                if e.kind == ObjType::Dir {
                    queue.push_back((c, cid));
                }
            }
        }
        let mut idx = b.finish();
        for (i, &c) in cats.iter().enumerate() {
            idx.node_mut(NodeId(i as u32)).category = c;
        }
        idx
    }

    /// Query classes of the perf gate. Each must stay under 16 ms.
    const PERF_CLASSES: [(&str, &[&str]); 12] = [
        ("prefix-1", &["a", "e", "m", "s", "x", "z", "i", "."]),
        (
            "prefix-2",
            &["do", "ph", "re", "im", "in", "zz", "qx", "1f"],
        ),
        (
            "substring",
            &[
                "rep",
                "ima",
                "ing",
                "log",
                "invoice",
                "screenshot",
                "node_modules",
                "backup-1",
                "report_rep",
                "index.js",
                "img_12",
                "holiday 2",
            ],
        ),
        (
            "zero-hit common trigrams",
            &[
                "screenshot_report",
                "invoice_photo",
                "image_release",
                "music_model",
                "draft_final",
                "budget_report",
                "export_texture",
            ],
        ),
        (
            "filter-only",
            &[
                "kind:vid",
                "kind:messages",
                "kind:backups",
                "kind:audio",
                "kind:dev",
                "ext:c",
                "ext:h",
                "ext:mov",
                "ext:zzz",
                "ext:q",
                ">4gb",
                ">100gb",
                "older:9y",
                "older:20y",
                ">1gb older:5y kind:doc",
                "kind:messages older:5y",
            ],
        ),
        (
            "text+filter",
            &[
                "photo >1mb",
                "report ext:pdf",
                "kind:dev cache",
                "movie kind:vid >100mb",
                "index ext:js older:2y",
                "a ext:c",
                "a kind:messages",
                "do kind:vid",
                "s ext:zzz",
                "invoice ext:pdf older:2y",
                "render >1gb",
                "img ext:mov",
            ],
        ),
        (
            "path short segments",
            &[
                "go/", "a/", "ab/x", "s/", "x/", "/x", "js/a", "a/b/c", "a/s", "o/", "/a/",
            ],
        ),
        (
            "path long",
            &[
                "library/caches/",
                "users/test/documents/",
                "caches/home",
                "projects/src/main",
                "test/download",
                "/users/test/music",
                "node_modules/index",
            ],
        ),
        (
            "path flat folder",
            &[
                "thumbnailcache/",
                "thumbnailcache/a",
                "thumbnailcache/ab",
                "thumbnailcache/abc",
                "thumbnailcache/zzz",
                "caches/thumbnailcache/1f",
                "/thumbnailcache/",
            ],
        ),
        (
            "path + filter",
            &[
                "users/ >1mb",
                "documents/ ext:pdf",
                "go/ kind:dev",
                "thumbnailcache/ >1mb",
                "a/ ext:c",
                "src/ kind:vid",
                "music/ older:5y",
                "thumbnailcache/ ext:c",
                "projects/ kind:messages",
            ],
        ),
        ("root path", &["/users", "/users/test", "/"]),
        (
            "adversarial",
            &[
                "users/ older:20y",
                "projects/ older:9y",
                "music/ older:9y",
                "s/ older:9y kind:messages",
                "/x older:20y",
                "a older:20y",
                "e ext:zzz",
                "/ ext:zzz",
                "s/s/s/s",
                "a/a/a/",
                "zz/",
                "test/ kind:messages >1gb",
                "thumbnailcache/ older:2y",
                "documents/ older:9y ext:pdf",
            ],
        ),
    ];

    #[test]
    #[ignore = "5M nodes; run with --release -- --ignored --nocapture"]
    fn search_5m_names_under_16ms() {
        use std::time::{Duration, Instant};
        let t = Instant::now();
        let idx = big_index(5_000_000, 500_000);
        println!("generated {} nodes in {:?}", idx.len(), t.elapsed());
        // Peak memory of the build over what was there before (Linux only).
        let status = |field: &str| -> Option<u64> {
            let text = std::fs::read_to_string("/proc/self/status").ok()?;
            let line = text.lines().find(|l| l.starts_with(field))?;
            line.split_whitespace().nth(1)?.parse().ok()
        };
        let _ = std::fs::write("/proc/self/clear_refs", "5");
        let rss_before = status("VmRSS:");
        let t = Instant::now();
        let s = SearchIndex::build(&idx);
        let built = t.elapsed();
        if let (Some(before), Some(peak)) = (rss_before, status("VmHWM:")) {
            println!(
                "build peak RSS +{:.0} MB over the {:.0} MB before it",
                (peak.saturating_sub(before)) as f64 / 1e3,
                before as f64 / 1e3
            );
        }
        let heap = s.heap_bytes();
        println!(
            "search index built in {built:?} on {} threads, {:.1} MB heap ({:.1} B/node)",
            rayon::current_num_threads(),
            heap as f64 / 1e6,
            heap as f64 / idx.len() as f64
        );
        let mut all: Vec<(Duration, &str, usize)> = Vec::new();
        let mut failed = Vec::new();
        for (class, queries) in PERF_CLASSES {
            let mut times = Vec::new();
            let mut worst = (Duration::ZERO, "");
            for &text in queries {
                let q = parse_query(text);
                let mut hits = 0;
                // Three runs each; the class max covers all of them.
                for _ in 0..3 {
                    let t = Instant::now();
                    hits = s.search_at(&idx, &q, 50, NOW).len();
                    let dt = t.elapsed();
                    times.push(dt);
                    all.push((dt, text, hits));
                    worst = worst.max((dt, text));
                }
                if class.starts_with("zero-hit") {
                    assert_eq!(hits, 0, "{text:?} should match nothing");
                    let shortest = s.trigram_lists(text.as_bytes()).iter().map(|l| l.len).min();
                    assert!(
                        shortest.is_some_and(|n| n >= 10_000),
                        "{text:?}: every trigram should be common, shortest list {shortest:?}"
                    );
                }
            }
            times.sort();
            let max = times[times.len() - 1];
            let p95 = times[(times.len() * 95).div_ceil(100) - 1];
            println!(
                "{class:<26} max {max:>9.2?}  p95 {p95:>9.2?}  ({} runs, slowest {:?})",
                times.len(),
                worst.1
            );
            if max.as_secs_f64() * 1000.0 >= 16.0 {
                failed.push((class, max));
            }
        }
        all.sort_by_key(|a| Reverse(a.0));
        println!("slowest:");
        for (dt, text, hits) in &all[..12] {
            println!("  {dt:>9.2?}  {hits:>3} hits  {text:?}");
        }
        let mut sorted: Vec<Duration> = all.iter().map(|a| a.0).collect();
        sorted.sort();
        println!(
            "all {} runs: p50 {:?}  p95 {:?}  max {:?}",
            sorted.len(),
            sorted[sorted.len() / 2],
            sorted[(sorted.len() * 95).div_ceil(100) - 1],
            sorted[sorted.len() - 1]
        );
        assert!(heap <= 160_000_000, "search index heap {heap} B > 160 MB");
        assert!(failed.is_empty(), "classes at or over 16 ms: {failed:?}");
    }
}
