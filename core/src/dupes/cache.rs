//! The hash cache (spec §A2): partial and full digests kept between runs,
//! so a later check only hashes files that changed.
//!
//! Stored at `<support dir>/dupes-hashes.v2.bin`: the magic `GRDH`, a
//! format version (`u16`, little endian), then the entries encoded with
//! `bincode` and compressed with `zstd` (the snapshot's encoding). Written
//! to a temp file with mode `0o600` and renamed into place, so a crash
//! leaves either the old file or the new one.
//!
//! Keyed by [`CacheKey`] `(dev, inode, size, mtime with nanoseconds,
//! ctime with nanoseconds)`: a file that is edited gets a new key and is
//! hashed again, even within the same second or when a tool restored its
//! mtime (`touch -r`, some sync tools): the ctime moves on every change and
//! can't be set by users. (Version 1 keyed by whole-second mtime only; its
//! file is removed on the first save.) **Keys and digests only: no names,
//! no paths.**
//!
//! A file that can't be decoded (damaged, or another version) is moved
//! aside to `dupes-hashes.v2.bin.bad`, and the cache starts empty with a
//! one-time notice (the pattern of `overrides`).

use super::hash::Digest;
use crate::error::{io_error, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// The cache's file name in the support folder.
pub const FILE: &str = "dupes-hashes.v2.bin";
const MAGIC: &[u8; 4] = b"GRDH";
const VERSION: u16 = 2;
/// Version 1's file, removed on save.
const OLD_FILE: &str = "dupes-hashes.v1.bin";
const ZSTD_LEVEL: i32 = 3;
/// The file mode: only this user reads it.
const MODE: u32 = 0o600;

/// One version of one file: a changed size, mtime or ctime is a new key.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
pub struct CacheKey {
    pub dev: u64,
    pub inode: u64,
    /// Logical size in bytes.
    pub size: u64,
    /// Modification time, Unix seconds.
    pub mtime: i64,
    /// The modification time's nanoseconds.
    pub mtime_nsec: i64,
    /// Status change time (Unix seconds, nanoseconds): moves on every
    /// write and can't be set back by a user.
    pub ctime: i64,
    pub ctime_nsec: i64,
}

impl CacheKey {
    /// The key of the file `m` (`lstat`) describes, on device `dev`.
    pub fn of(dev: u64, m: &std::fs::Metadata) -> CacheKey {
        use std::os::unix::fs::MetadataExt;
        CacheKey {
            dev,
            inode: m.ino(),
            size: m.size(),
            mtime: m.mtime(),
            mtime_nsec: m.mtime_nsec(),
            ctime: m.ctime(),
            ctime_nsec: m.ctime_nsec(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    partial: Digest,
    full: Option<Digest>,
}

#[derive(Serialize, Deserialize)]
struct Payload {
    entries: Vec<(CacheKey, Entry)>,
}

/// Digests by file version, saved in the support folder.
#[derive(Debug, Default)]
pub struct HashCache {
    dir: PathBuf,
    entries: HashMap<CacheKey, Entry>,
}

impl HashCache {
    /// Load `dir/dupes-hashes.v2.bin`. A missing file gives an empty cache.
    /// A file that can't be read gives an empty cache and a notice; one that
    /// can't be decoded (damaged, or another version) is first moved aside
    /// to `dupes-hashes.v2.bin.bad`.
    pub fn load(dir: &Path) -> (HashCache, Option<String>) {
        let mut cache = HashCache {
            dir: dir.to_path_buf(),
            entries: HashMap::new(),
        };
        let path = dir.join(FILE);
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (cache, None),
            Err(e) => {
                return (
                    cache,
                    Some(format!(
                        "Grain couldn't read its saved duplicate checks ({e}), so it will check files again."
                    )),
                )
            }
        };
        let Some(payload) = decode(&bytes) else {
            let bad = dir.join(format!("{FILE}.bad"));
            let notice = if std::fs::rename(&path, &bad).is_ok() {
                format!(
                    "Grain's saved duplicate checks were damaged, so it will check files again. The old file is at {}.",
                    bad.display()
                )
            } else {
                "Grain's saved duplicate checks were damaged, so it will check files again."
                    .to_string()
            };
            return (cache, Some(notice));
        };
        cache.entries = payload.entries.into_iter().collect();
        (cache, None)
    }

    /// The partial digest, and the full one when known, of exactly `k`.
    pub fn get(&self, k: &CacheKey) -> Option<(Digest, Option<Digest>)> {
        self.entries.get(k).map(|e| (e.partial, e.full))
    }

    /// Record `k`'s partial digest. A different partial than the one held
    /// drops the full digest with it.
    pub fn put_partial(&mut self, k: CacheKey, partial: Digest) {
        let e = self.entries.entry(k).or_insert(Entry {
            partial,
            full: None,
        });
        if e.partial != partial {
            *e = Entry {
                partial,
                full: None,
            };
        }
    }

    /// Record `k`'s full digest. Returns false (and does nothing) when the
    /// cache holds no partial digest for `k`: the pipeline always hashes the
    /// partial first, so a full one alone means a stale or mixed-up key.
    pub fn put_full(&mut self, k: CacheKey, full: Digest) -> bool {
        match self.entries.get_mut(&k) {
            Some(e) => {
                e.full = Some(full);
                true
            }
            None => false,
        }
    }

    /// Keep only the entries `live` accepts (files still in the index,
    /// unchanged); call before [`HashCache::save`].
    pub fn retain(&mut self, live: impl Fn(&CacheKey) -> bool) {
        self.entries.retain(|k, _| live(k));
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Write the cache: a temp file with mode `0o600`, synced, then renamed
    /// over `dupes-hashes.v2.bin`.
    pub fn save(&self) -> Result<()> {
        let path = self.dir.join(FILE);
        // Per process and per save: the CLI and the app share the folder,
        // and one must never rename the other's half-written file.
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let tmp = self
            .dir
            .join(format!("{FILE}.{}.{nanos:09}.tmp", std::process::id()));
        let bytes = self.encode().map_err(|e| io_error(&path, e))?;
        std::fs::create_dir_all(&self.dir).map_err(|e| io_error(&self.dir, e))?;
        let result = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(MODE)
            .open(&tmp)
            .and_then(|mut file| {
                // `mode` is cut by the umask only; set it exactly anyway.
                file.set_permissions(std::fs::Permissions::from_mode(MODE))?;
                file.write_all(&bytes)?;
                file.sync_all()
            })
            .map_err(|e| io_error(&tmp, e))
            .and_then(|()| std::fs::rename(&tmp, &path).map_err(|e| io_error(&path, e)));
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        } else {
            let _ = std::fs::remove_file(self.dir.join(OLD_FILE));
        }
        result
    }

    fn encode(&self) -> std::io::Result<Vec<u8>> {
        let mut entries: Vec<(CacheKey, Entry)> =
            self.entries.iter().map(|(k, e)| (*k, *e)).collect();
        entries.sort_by_key(|(k, _)| *k);
        let body = bincode::serialize(&Payload { entries }).map_err(std::io::Error::other)?;
        let mut out = Vec::with_capacity(body.len() / 2 + 6);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend(zstd::encode_all(body.as_slice(), ZSTD_LEVEL)?);
        Ok(out)
    }
}

/// The payload of a cache file, or `None` when it isn't one of ours in this
/// version, or is damaged.
fn decode(bytes: &[u8]) -> Option<Payload> {
    let rest = bytes.strip_prefix(MAGIC.as_slice())?;
    let (version, body) = rest.split_first_chunk::<2>()?;
    if u16::from_le_bytes(*version) != VERSION {
        return None;
    }
    let raw = zstd::decode_all(body).ok()?;
    let payload: Payload = bincode::deserialize(&raw).ok()?;
    // Trailing bytes mean the file isn't what it says it is.
    let used = bincode::serialized_size(&payload).ok()?;
    (used == raw.len() as u64).then_some(payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::Fixture;
    use std::os::unix::fs::PermissionsExt;

    fn key(inode: u64, mtime: i64) -> CacheKey {
        CacheKey {
            dev: 1,
            inode,
            size: 4_000_000,
            mtime,
            ..CacheKey::default()
        }
    }

    #[test]
    fn cache_round_trip() {
        let fx = Fixture::new();
        let mut c = HashCache::load(fx.root()).0;
        c.put_partial(key(1, 10), [1; 32]);
        c.put_partial(key(2, 10), [2; 32]);
        assert!(c.put_full(key(2, 10), [3; 32]));
        // A full digest without a partial one isn't kept.
        assert!(!c.put_full(key(9, 10), [9; 32]));
        c.save().unwrap();
        let (back, notice) = HashCache::load(fx.root());
        assert!(notice.is_none());
        assert_eq!(back.len(), 2);
        assert_eq!(back.get(&key(1, 10)), Some(([1; 32], None)));
        assert_eq!(back.get(&key(2, 10)), Some(([2; 32], Some([3; 32]))));
        assert_eq!(back.get(&key(9, 10)), None);
        // Dropped on save when no longer live.
        let mut back = back;
        back.retain(|k| k.inode == 2);
        back.save().unwrap();
        let again = HashCache::load(fx.root()).0;
        assert_eq!(again.len(), 1);
        assert_eq!(again.get(&key(1, 10)), None);
    }

    #[test]
    fn a_changed_mtime_is_a_miss() {
        let fx = Fixture::new();
        let mut c = HashCache::load(fx.root()).0;
        c.put_partial(key(1, 10), [1; 32]);
        c.put_full(key(1, 10), [2; 32]);
        assert_eq!(c.get(&key(1, 11)), None);
        let mut other_size = key(1, 10);
        other_size.size += 1;
        assert_eq!(c.get(&other_size), None);
        // A new partial for a changed file starts without a full digest.
        c.put_partial(key(1, 11), [4; 32]);
        assert_eq!(c.get(&key(1, 11)), Some(([4; 32], None)));
    }

    #[test]
    fn cache_file_is_0600_and_holds_no_paths() {
        let mut fx = Fixture::new();
        fx.dir("support-folder-xyz");
        let dir = fx.root().join("support-folder-xyz");
        let mut c = HashCache::load(&dir).0;
        for i in 0..50 {
            c.put_partial(key(i, 10), [i as u8; 32]);
        }
        c.save().unwrap();
        let path = dir.join(FILE);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert!(!dir.join(format!("{FILE}.tmp")).exists());
        let bytes = std::fs::read(&path).unwrap();
        let body = zstd::decode_all(&bytes[6..]).unwrap();
        let root = fx.root().to_string_lossy().into_owned();
        let name = fx
            .root()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        for needle in [root.as_str(), name.as_str(), "support-folder-xyz"] {
            for hay in [&bytes, &body] {
                assert!(!hay.windows(needle.len()).any(|w| w == needle.as_bytes()));
            }
        }
    }

    #[test]
    fn a_bad_cache_is_moved_aside() {
        for bad in [
            b"not a cache".to_vec(),
            [MAGIC.as_slice(), &(VERSION + 1).to_le_bytes(), b"x"].concat(),
            [MAGIC.as_slice(), &(VERSION - 1).to_le_bytes(), b"x"].concat(),
            [MAGIC.as_slice(), &VERSION.to_le_bytes(), b"garbage"].concat(),
        ] {
            let fx = Fixture::new();
            std::fs::write(fx.root().join(FILE), &bad).unwrap();
            let (c, notice) = HashCache::load(fx.root());
            assert!(c.is_empty());
            assert!(notice.is_some());
            assert!(!fx.root().join(FILE).exists());
            assert_eq!(
                std::fs::read(fx.root().join(format!("{FILE}.bad"))).unwrap(),
                bad
            );
            // One-time: the next load is quiet.
            assert!(HashCache::load(fx.root()).1.is_none());
        }
    }
}
