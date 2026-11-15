//! Content hashing for the duplicate finder (spec §A2): BLAKE3 over a file's
//! first and last 16 KiB (the partial hash, which splits most same-size
//! clusters cheaply), then over the whole file for what still collides.
//!
//! Files are opened with `O_NOFOLLOW`, so a symlink is an error, never the
//! file it points to. The full hash streams through one fixed 1 MiB buffer
//! (a 40 GB video costs 1 MiB of memory) and checks the cancel token before
//! every read, so a cancel stops within one buffer.

use crate::scan::CancelToken;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

/// A BLAKE3 digest.
pub type Digest = [u8; 32];

/// Bytes hashed at each end of a file by [`partial_hash`]: 16 KiB.
pub const PARTIAL_EDGE: u64 = 16_384;
/// The buffer [`full_hash`] streams through: 1 MiB.
pub const FULL_BUFFER: usize = 1 << 20;

/// Whether `m` (`lstat`) is an iCloud placeholder whose data isn't on disk
/// (it went dataless after the scan): reading it would download it, so the
/// file is skipped, never read and never counted as unreadable.
pub fn is_dataless(m: &std::fs::Metadata) -> bool {
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        crate::scan::attrs::is_dataless(m.st_flags())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = m;
        false
    }
}

/// Open `path` for reading without following a final symlink, and refuse
/// anything that isn't a regular file.
fn open_file(path: &Path) -> io::Result<File> {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    Ok(file)
}

/// BLAKE3 over `size` (little endian) and the first and last
/// [`PARTIAL_EDGE`] bytes of the file, or the whole file when `size` is at
/// most twice that. `size` is the index's size; a file shorter than it is
/// an error, a longer one is hashed as if it had `size` bytes (the cache
/// key holds the size, and the full hash settles any doubt).
pub fn partial_hash(path: &Path, size: u64) -> io::Result<Digest> {
    let mut file = open_file(path)?;
    let mut hasher = blake3::Hasher::new();
    hasher.update(&size.to_le_bytes());
    let mut edge = [0u8; PARTIAL_EDGE as usize];
    if size <= 2 * PARTIAL_EDGE {
        let mut whole = [0u8; 2 * PARTIAL_EDGE as usize];
        let whole = &mut whole[..size as usize];
        file.read_exact(whole)?;
        hasher.update(whole);
    } else {
        file.read_exact(&mut edge)?;
        hasher.update(&edge);
        file.seek(SeekFrom::Start(size - PARTIAL_EDGE))?;
        file.read_exact(&mut edge)?;
        hasher.update(&edge);
    }
    Ok(*hasher.finalize().as_bytes())
}

/// BLAKE3 over the whole file, read in [`FULL_BUFFER`] chunks. `Ok(None)`
/// when `cancel` was set before the hash finished (checked before every
/// read).
pub fn full_hash(path: &Path, cancel: &CancelToken) -> io::Result<Option<Digest>> {
    let mut file = open_file(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; FULL_BUFFER];
    loop {
        if cancel.is_cancelled() {
            return Ok(None);
        }
        let n = match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        hasher.update(&buf[..n]);
    }
    Ok(Some(*hasher.finalize().as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::CancelToken;
    use crate::testkit::Fixture;
    use std::io::Write;

    fn write(path: &std::path::Path, bytes: &[u8]) {
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn same_bytes_same_digests() {
        let mut fx = Fixture::new();
        fx.file("a.bin", 200_000).file("b.bin", 200_000);
        let (a, b) = (fx.root().join("a.bin"), fx.root().join("b.bin"));
        let c = CancelToken::new();
        assert_eq!(
            partial_hash(&a, 200_000).unwrap(),
            partial_hash(&b, 200_000).unwrap()
        );
        assert_eq!(full_hash(&a, &c).unwrap(), full_hash(&b, &c).unwrap());
        assert!(full_hash(&a, &c).unwrap().is_some());
    }

    #[test]
    fn different_middle_same_partial_different_full() {
        let fx = Fixture::new();
        let mut one = vec![7u8; 100_000];
        let mut two = one.clone();
        one[50_000] = 1;
        two[50_000] = 2;
        let (a, b) = (fx.root().join("a.bin"), fx.root().join("b.bin"));
        write(&a, &one);
        write(&b, &two);
        assert_eq!(
            partial_hash(&a, 100_000).unwrap(),
            partial_hash(&b, 100_000).unwrap()
        );
        let c = CancelToken::new();
        assert_ne!(full_hash(&a, &c).unwrap(), full_hash(&b, &c).unwrap());
        // The size is mixed in: the same edges at another size differ.
        assert_ne!(
            partial_hash(&a, 100_000).unwrap(),
            partial_hash(&a, 99_999).unwrap()
        );
    }

    #[test]
    fn small_file_partial_covers_whole_file() {
        let fx = Fixture::new();
        let mut one = vec![3u8; 32_768];
        let mut two = one.clone();
        // Outside the first and last 16 KiB of a big file, but this file is
        // small enough to be read whole.
        one[16_384] = 1;
        two[16_384] = 2;
        let (a, b) = (fx.root().join("a.bin"), fx.root().join("b.bin"));
        write(&a, &one);
        write(&b, &two);
        assert_ne!(
            partial_hash(&a, 32_768).unwrap(),
            partial_hash(&b, 32_768).unwrap()
        );
        // A file that doesn't have the size it was given is an error, not a
        // digest of something else.
        assert!(partial_hash(&a, 40_000).is_err());
    }

    #[test]
    fn hashing_streams_without_loading_the_file() {
        // Review Focus 3. No allocator counter in testkit (peak_alloc is a
        // global allocator, used only by its own integration test binary),
        // so: fixed 1 MiB buffers, and nothing that reads a whole file.
        assert_eq!(FULL_BUFFER, 1 << 20);
        assert_eq!(PARTIAL_EDGE, 16_384);
        let src = include_str!("hash.rs");
        let body = src.split("#[cfg(test)]").next().unwrap();
        for whole in ["fs::read(", "read_to_end", "read_to_string"] {
            assert!(!body.contains(whole), "hash.rs calls {whole}");
        }
        // A 64 MB sparse file hashes to BLAKE3 of 64 MB of zeros.
        let fx = Fixture::new();
        let path = fx.root().join("sparse.bin");
        let size = 64 * 1024 * 1024u64;
        std::fs::File::create(&path).unwrap().set_len(size).unwrap();
        let mut expect = blake3::Hasher::new();
        let zeros = vec![0u8; 1 << 20];
        for _ in 0..64 {
            expect.update(&zeros);
        }
        let got = full_hash(&path, &CancelToken::new()).unwrap().unwrap();
        assert_eq!(got, *expect.finalize().as_bytes());
        assert!(partial_hash(&path, size).is_ok());
    }

    #[test]
    fn full_hash_refuses_a_symlink() {
        let mut fx = Fixture::new();
        fx.file("real.bin", 50_000).symlink("real.bin", "link.bin");
        let link = fx.root().join("link.bin");
        assert!(full_hash(&link, &CancelToken::new()).is_err());
        assert!(partial_hash(&link, 50_000).is_err());
    }

    #[test]
    fn full_hash_returns_none_when_cancelled() {
        let fx = Fixture::new();
        let path = fx.root().join("big.bin");
        let mut f = std::fs::File::create(&path).unwrap();
        f.write_all(&vec![1u8; 3 << 20]).unwrap();
        let c = CancelToken::new();
        c.cancel();
        assert_eq!(full_hash(&path, &c).unwrap(), None);
    }
}
