//! The search-index build's transient memory, measured with a counting
//! global allocator (`peak_alloc`: current and peak bytes, resettable), so
//! this file is its own test binary.

use std::path::Path;
use std::sync::Mutex;

use grain_core::index::{Index, IndexBuilder, NodeId};
use grain_core::scan::attrs::{ObjType, RawEntry};
use grain_core::search::{parse_query, SearchIndex};
use peak_alloc::PeakAlloc;

#[global_allocator]
static ALLOC: PeakAlloc = PeakAlloc;

/// The counters are global: one test at a time.
static SERIAL: Mutex<()> = Mutex::new(());

/// Starts a new peak at the current usage and returns that usage.
fn reset_peak() -> usize {
    ALLOC.reset_peak_usage();
    ALLOC.current_usage()
}

fn peak() -> usize {
    ALLOC.peak_usage()
}

const NODES: usize = 300_000;
/// `grain bench`'s layout: base-`FANOUT` digits of the file number, the
/// leading ones naming folders `d00`, `d01`, ... and the file `f0000123.bin`.
const FANOUT: usize = 5;
/// Levels below the root: seven of folders, then the files.
const DEPTH: usize = 8;

fn entry(name: String, kind: ObjType, allocated: u64, mtime: i64) -> RawEntry {
    RawEntry {
        name: name.into_bytes(),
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

/// A `NODES`-node index named like `grain bench`'s tree, `DEPTH` levels
/// deep, built in memory. Sizes (1 KB to 4 MB) and mtimes come from an LCG.
fn bench_index() -> Index {
    let mut b = IndexBuilder::new(Path::new("/bench"));
    // The folder chain of the current file, by level.
    let mut chain: Vec<(usize, NodeId)> = Vec::new();
    let mut state: u64 = 42;
    let mut nodes = 1;
    let mut i = 0usize;
    while nodes < NODES {
        let mut digits = [0usize; DEPTH - 1];
        let mut n = i / FANOUT;
        for d in digits.iter_mut().rev() {
            *d = n % FANOUT;
            n /= FANOUT;
        }
        // Keep the shared head of the chain, add the folders that differ.
        let keep = chain
            .iter()
            .zip(&digits)
            .take_while(|((d, _), want)| d == *want)
            .count();
        chain.truncate(keep);
        for &d in &digits[keep..] {
            if nodes >= NODES {
                break;
            }
            let parent = chain.last().map_or(b.root(), |&(_, id)| id);
            let id = b.add(parent, &entry(format!("d{d:02}"), ObjType::Dir, 0, 0), 0);
            chain.push((d, id));
            nodes += 1;
        }
        if nodes >= NODES {
            break;
        }
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let size = 1_000 + (state >> 33) % 3_999_001;
        let mtime = 1_600_000_000 + ((state >> 13) % 200_000_000) as i64;
        let parent = chain.last().map_or(b.root(), |&(_, id)| id);
        b.add(
            parent,
            &entry(format!("f{i:07}.bin"), ObjType::File, size, mtime),
            0,
        );
        nodes += 1;
        i += 1;
    }
    let ix = b.finish();
    assert_eq!(ix.len(), NODES);
    ix
}

#[test]
fn build_peak_is_at_most_2_5x_the_final_heap() {
    let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let ix = bench_index();
    let base = reset_peak();
    let s = SearchIndex::build(&ix);
    let (transient, heap) = (peak() - base, s.heap_bytes());
    eprintln!(
        "build peak {transient} B over a {heap} B index: {:.2}x",
        transient as f64 / heap as f64
    );
    assert!(
        transient as f64 <= 2.5 * heap as f64,
        "peak {transient} vs heap {heap}"
    );
}

/// 200 queries over the bench names: substrings, one- and two-byte
/// prefixes, folder paths, and filters alone and with text; each one hits.
fn queries() -> Vec<String> {
    let mut out = Vec::with_capacity(200);
    let mut state: u64 = 7;
    let mut next = |n: u64| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) % n
    };
    for k in 0..200 {
        let q = match k % 8 {
            0 => format!("f{:04}", next(25)),
            1 => format!("{:03}", next(1_000)),
            2 => format!("{:05}.bin", next(100_000)),
            3 => ["f", "d", "f0", "d0", "d03", "f02"][next(6) as usize].to_owned(),
            4 => format!("d{:02}/d{:02}", next(5), next(5)),
            5 => format!("d0{}/f0{:02}", next(5), next(25)),
            6 => format!("{:03} >{}mb", next(1_000), 1 + next(3)),
            _ => [
                "ext:bin",
                ">3.5mb",
                "ext:bin >3mb",
                "f01 ext:bin",
                "bin >2mb",
            ][next(5) as usize]
                .to_owned(),
        };
        out.push(q);
    }
    out
}

#[test]
fn bounded_build_answers_like_before() {
    let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let ix = bench_index();
    let bounded = SearchIndex::build(&ix);
    let unbounded = SearchIndex::build_with_wave(&ix, usize::MAX);
    let mut nonempty = 0;
    for text in queries() {
        let q = parse_query(&text);
        let want = unbounded.search(&ix, &q, 50);
        assert_eq!(bounded.search(&ix, &q, 50), want, "{text:?}");
        nonempty += usize::from(!want.is_empty());
    }
    assert_eq!(nonempty, 200, "every query should hit");
}
