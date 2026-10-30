//! Deterministic tree generator for `grain bench`.
//!
//! Compiled under `cfg(test)` or the `bench-tree` feature (which `testkit`
//! includes). It only creates files below the root it is given, and panics
//! on I/O failure with a message that names the offending path.

use std::fs::{self, File};
use std::path::{Path, PathBuf};

const LCG_MUL: u64 = 6364136223846793005;
const LCG_INC: u64 = 1442695040888963407;
const MIN_SIZE: u64 = 1_000;
const MAX_SIZE: u64 = 4_000_000;

/// Create a deterministic nested tree of `files` sparse files under `root`
/// and return the sum of their logical sizes in bytes.
///
/// Sizes come from an LCG seeded with 42 and range from 1 KB to 4 MB
/// (decimal). Files are created sparse with `set_len`, so no data is written.
///
/// Layout: file `i` is addressed by the base-`fanout` digits of `i`, using
/// `depth = max(1, ceil(log_fanout(files)))` digits. The first `depth - 1`
/// digits name directories (`d00`, `d01`, ...) and the last names the file
/// (`f0000123.bin`, numbered by the global index `i`), so every directory
/// holds at most `fanout` children. Each directory is created once.
/// `fanout` below 2 is treated as 2.
pub fn generate_tree(root: &Path, files: usize, fanout: usize) -> u64 {
    if files == 0 {
        return 0;
    }
    let fanout = fanout.max(2);
    let mut depth = 1usize;
    let mut cap = fanout as u128;
    while cap < files as u128 {
        cap *= fanout as u128;
        depth += 1;
    }

    let mut state: u64 = 42;
    let mut total = 0u64;
    let mut cur_dir = PathBuf::new();
    for i in 0..files {
        state = state.wrapping_mul(LCG_MUL).wrapping_add(LCG_INC);
        let size = MIN_SIZE + (state >> 33) % (MAX_SIZE - MIN_SIZE + 1);

        let dir = tree_dir(root, i, fanout, depth);
        if dir != cur_dir {
            fs::create_dir_all(&dir)
                .unwrap_or_else(|e| panic!("create dir {}: {e}", dir.display()));
            cur_dir = dir;
        }
        let p = cur_dir.join(format!("f{i:07}.bin"));
        let f = File::create(&p).unwrap_or_else(|e| panic!("create file {}: {e}", p.display()));
        f.set_len(size)
            .unwrap_or_else(|e| panic!("set_len {}: {e}", p.display()));
        total += size;
    }
    total
}

/// Directory holding file `i`: the leading `depth - 1` base-`fanout` digits.
fn tree_dir(root: &Path, i: usize, fanout: usize, depth: usize) -> PathBuf {
    let mut digits = Vec::with_capacity(depth.saturating_sub(1));
    let mut n = i / fanout;
    for _ in 1..depth {
        digits.push(n % fanout);
        n /= fanout;
    }
    let mut p = root.to_path_buf();
    for d in digits.iter().rev() {
        p.push(format!("d{d:02}"));
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generate_tree_is_deterministic() {
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        assert_eq!(
            generate_tree(a.path(), 2_000, 16),
            generate_tree(b.path(), 2_000, 16)
        );
    }
}
