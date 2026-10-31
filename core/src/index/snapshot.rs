//! Saving and loading an [`Index`] so the app can show the last scan at once.
//!
//! File format: the magic `GRNS`, a little-endian `u16` format version (2),
//! then zstd (level 3, with checksum) of the bincode encoding of the FSEvents
//! id, the [`RULES_VERSION`] the index was classified with, and the index.
//! A snapshot comes from disk, so [`load`] treats it as untrusted:
//! anything corrupt, truncated, from another version or structurally invalid
//! is an error (`Io` with `InvalidData`), never a panic.

use super::Index;
use crate::classify::RULES_VERSION;
use crate::{GrainError, Result};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const MAGIC: &[u8; 4] = b"GRNS";
const VERSION: u16 = 2;
const ZSTD_LEVEL: i32 = 3;

/// The encoded payload. [`Payload`] and [`PayloadRef`] must keep the same
/// field order so they share one encoding.
#[derive(Deserialize)]
struct Payload {
    fsevents_id: u64,
    rules_version: u32,
    index: Index,
}

#[derive(Serialize)]
struct PayloadRef<'a> {
    fsevents_id: u64,
    rules_version: u32,
    index: &'a Index,
}

/// A snapshot as [`load_with_meta`] reads it.
#[derive(Debug)]
pub struct LoadedSnapshot {
    pub index: Index,
    /// The FSEvents id from just before the scan.
    pub fsevents_id: u64,
    /// The [`RULES_VERSION`] the index was classified with when it was saved.
    pub rules_version: u32,
}

/// Map an I/O failure on `path` to the matching [`GrainError`].
fn io_error(path: &Path, source: io::Error) -> GrainError {
    match source.kind() {
        io::ErrorKind::NotFound => GrainError::NotFound(path.to_path_buf()),
        io::ErrorKind::PermissionDenied => GrainError::PermissionDenied(path.to_path_buf()),
        _ => GrainError::Io {
            path: path.to_path_buf(),
            source,
        },
    }
}

/// A snapshot that cannot be understood: `Io` with `InvalidData`.
fn invalid(path: &Path, msg: impl Into<String>) -> GrainError {
    GrainError::Io {
        path: path.to_path_buf(),
        source: io::Error::new(io::ErrorKind::InvalidData, msg.into()),
    }
}

/// Save `index` and the FSEvents id from just before its scan to `path`,
/// stamped with the current [`RULES_VERSION`].
///
/// Missing parent directories are created. The data goes to a temp file of
/// this save's own, `<path>.<pid>.<nanos>.tmp`, is synced, then renamed over
/// `path`, and the directory is synced so the rename is durable. A reader
/// sees the old snapshot or the new one, never half of one, and two writers
/// saving to one path (the app and the CLI) never share or touch each
/// other's temp file: the last rename wins. When the write or the rename
/// fails, this save's temp file is removed and an existing snapshot at `path`
/// is left as it was; a failed directory sync is an error after the rename.
pub fn save(index: &Index, fsevents_id: u64, path: &Path) -> Result<()> {
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(dir).map_err(|e| io_error(dir, e))?;
    let mut tmp_name = path.as_os_str().to_owned();
    tmp_name.push(format!(".{}.{}.tmp", std::process::id(), unique_nanos()));
    let tmp = PathBuf::from(tmp_name);

    // `create_new`: should the name exist after all, it is someone else's
    // file, so fail without removing it.
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|e| io_error(&tmp, e))?;
    let result = write_file(file, index, fsevents_id)
        .map_err(|e| io_error(&tmp, e))
        .and_then(|()| fs::rename(&tmp, path).map_err(|e| io_error(path, e)));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result?;
    File::open(dir)
        .and_then(|d| d.sync_all())
        .map_err(|e| io_error(dir, e))
}

/// Nanoseconds since the Unix epoch, made unique within this process: never
/// the same value twice, even from threads that read the clock in the same
/// tick (macOS's clock has microsecond resolution).
fn unique_nanos() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX));
    let mut last = LAST.load(Ordering::Relaxed);
    loop {
        let next = now.max(last.wrapping_add(1));
        match LAST.compare_exchange_weak(last, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return next,
            Err(actual) => last = actual,
        }
    }
}

fn write_file(mut file: File, index: &Index, fsevents_id: u64) -> io::Result<()> {
    file.write_all(MAGIC)?;
    file.write_all(&VERSION.to_le_bytes())?;
    let mut enc = zstd::Encoder::new(BufWriter::new(file), ZSTD_LEVEL)?;
    // A content checksum lets load notice flipped bytes that still decode.
    enc.include_checksum(true)?;
    {
        // bincode makes many tiny writes; batch them before zstd sees them.
        let mut body = BufWriter::with_capacity(1 << 20, &mut enc);
        let payload = PayloadRef {
            fsevents_id,
            rules_version: RULES_VERSION,
            index,
        };
        bincode::serialize_into(&mut body, &payload).map_err(|e| match *e {
            bincode::ErrorKind::Io(e) => e,
            other => io::Error::other(other),
        })?;
        body.flush()?;
    }
    let file = enc.finish()?.into_inner().map_err(|e| e.into_error())?;
    file.sync_all()
}

/// Load a snapshot written by [`save`]: the index and its FSEvents id. A
/// thin wrapper over [`load_with_meta`].
pub fn load(path: &Path) -> Result<(Index, u64)> {
    let snap = load_with_meta(path)?;
    Ok((snap.index, snap.fsevents_id))
}

/// Load a snapshot written by [`save`], with the FSEvents id and the rules
/// version it was saved with.
///
/// A missing or unreadable file gives `NotFound` or `PermissionDenied`.
/// Everything else wrong with it (bad magic, other version, truncated or
/// corrupt data, trailing bytes, an index that fails
/// [`Index::validate`]) gives `Io` with `InvalidData`.
pub fn load_with_meta(path: &Path) -> Result<LoadedSnapshot> {
    let file = File::open(path).map_err(|e| io_error(path, e))?;
    let mut input = BufReader::new(file);

    let mut header = [0u8; 6];
    input.read_exact(&mut header).map_err(|e| match e.kind() {
        io::ErrorKind::UnexpectedEof => invalid(path, "snapshot is truncated"),
        _ => io_error(path, e),
    })?;
    if &header[..4] != MAGIC {
        return Err(invalid(path, "not a Grain snapshot (bad magic)"));
    }
    let version = u16::from_le_bytes([header[4], header[5]]);
    if version != VERSION {
        return Err(invalid(
            path,
            format!("unsupported snapshot version {version} (expected {VERSION})"),
        ));
    }

    let dec =
        zstd::Decoder::new(input).map_err(|e| invalid(path, format!("bad zstd data: {e}")))?;
    let mut body = BufReader::with_capacity(1 << 20, dec);
    let payload: Payload = bincode::deserialize_from(&mut body)
        .map_err(|e| invalid(path, format!("corrupt snapshot: {e}")))?;
    let mut extra = [0u8; 1];
    match body.read(&mut extra) {
        Ok(0) => {}
        Ok(_) => return Err(invalid(path, "trailing data after the snapshot")),
        Err(e) => return Err(invalid(path, format!("corrupt snapshot: {e}"))),
    }
    payload
        .index
        .validate()
        .map_err(|msg| invalid(path, format!("invalid snapshot: {msg}")))?;
    Ok(LoadedSnapshot {
        index: payload.index,
        fsevents_id: payload.fsevents_id,
        rules_version: payload.rules_version,
    })
}

/// Where the snapshot of the volume with `volume_uuid` lives:
/// `~/Library/Application Support/Grain/snapshots/<uuid>.bin`.
///
/// The home directory is `$HOME`, else the user database entry
/// (`std::env::home_dir`), else the current directory (a relative path).
/// Characters in `volume_uuid` other than ASCII letters, digits, `-` and `_`
/// become `_`, so the name cannot point outside the snapshots directory.
pub fn snapshot_path(volume_uuid: &str) -> PathBuf {
    let name: String = volume_uuid
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut path = std::env::home_dir().unwrap_or_default();
    path.push("Library/Application Support/Grain/snapshots");
    path.push(format!("{name}.bin"));
    path
}

#[cfg(test)]
mod tests {
    use super::super::names::NameArena;
    use super::*;
    use crate::scan::{scan, CancelToken, NoProgress, ScanOptions};
    use crate::testkit::Fixture;
    use std::io::ErrorKind;
    use std::os::unix::fs::PermissionsExt;

    fn invalid_data(err: GrainError) -> bool {
        matches!(err, GrainError::Io { source, .. } if source.kind() == ErrorKind::InvalidData)
    }

    fn scanned_fixture() -> Index {
        let mut f = Fixture::new();
        f.file("a/big.bin", 100_000)
            .file("a/b/small.txt", 10)
            .file("emoji 🚀/e\u{301}.txt", 5)
            .file("new\nline", 7)
            .dir("empty");
        scan(
            &ScanOptions::new(f.root()),
            &NoProgress,
            &CancelToken::new(),
        )
        .unwrap()
        .index
    }

    /// Names of the `*.tmp` files in `dir`.
    fn tmp_files(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".tmp"))
            .collect()
    }

    fn debug_nodes(idx: &Index) -> Vec<String> {
        idx.ids()
            .map(|i| format!("{:?} {:?}", idx.node(i), idx.name(i)))
            .collect()
    }

    #[test]
    fn round_trip_preserves_everything() {
        let idx = scanned_fixture();
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("nested/dir/v.bin");
        save(&idx, 12345, &path).unwrap();
        assert_eq!(tmp_files(path.parent().unwrap()), Vec::<String>::new());
        let (back, id) = load(&path).unwrap();
        assert_eq!(id, 12345);
        assert_eq!(back.len(), idx.len());
        assert_eq!(
            back.node(back.root()).allocated,
            idx.node(idx.root()).allocated
        );
        assert_eq!(back.root_path(), idx.root_path());
        assert_eq!(debug_nodes(&back), debug_nodes(&idx));
        for id in idx.ids() {
            assert_eq!(back.path(id), idx.path(id));
            assert_eq!(
                back.children(id).collect::<Vec<_>>(),
                idx.children(id).collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn corrupt_file_is_an_error_not_a_panic() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("bad.bin");
        // Garbage with no magic.
        std::fs::write(
            &path,
            (0..4096u32)
                .map(|i| (i * 31 % 251) as u8)
                .collect::<Vec<_>>(),
        )
        .unwrap();
        assert!(invalid_data(load(&path).unwrap_err()));
        // Shorter than the header.
        std::fs::write(&path, b"GR").unwrap();
        assert!(invalid_data(load(&path).unwrap_err()));
        // Right header, garbage body.
        let mut bytes = b"GRNS\x02\x00".to_vec();
        bytes.extend((0..4096u32).map(|i| (i * 31 % 251) as u8));
        std::fs::write(&path, &bytes).unwrap();
        assert!(invalid_data(load(&path).unwrap_err()));
        // A real snapshot cut short, and one with a flipped byte.
        let good = tmp.path().join("good.bin");
        save(&scanned_fixture(), 1, &good).unwrap();
        let bytes = std::fs::read(&good).unwrap();
        std::fs::write(&path, &bytes[..bytes.len() - 8]).unwrap();
        assert!(invalid_data(load(&path).unwrap_err()));
        let mut flipped = bytes.clone();
        let mid = flipped.len() / 2;
        flipped[mid] ^= 0xff;
        std::fs::write(&path, &flipped).unwrap();
        assert!(load(&path).is_err());
        // Missing file.
        assert!(matches!(
            load(&tmp.path().join("nope.bin")),
            Err(GrainError::NotFound(_))
        ));
    }

    #[test]
    fn wrong_version_is_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("v.bin");
        save(&scanned_fixture(), 1, &path).unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[..4], b"GRNS");
        assert_eq!(&bytes[4..6], &[2, 0]);
        bytes[4..6].copy_from_slice(&99u16.to_le_bytes());
        std::fs::write(&path, &bytes).unwrap();
        match load(&path).unwrap_err() {
            GrainError::Io { source, .. } => {
                assert_eq!(source.kind(), ErrorKind::InvalidData);
                assert!(source.to_string().contains("version 99"), "{source}");
            }
            other => panic!("unexpected error {other:?}"),
        }
    }

    #[test]
    fn version_1_is_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("v1.bin");
        let mut bytes = b"GRNS".to_vec();
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend((0..64u32).map(|i| i as u8));
        std::fs::write(&path, &bytes).unwrap();
        match load_with_meta(&path).map(|_| ()).unwrap_err() {
            GrainError::Io { source, .. } => {
                assert_eq!(source.kind(), ErrorKind::InvalidData);
                assert!(
                    source
                        .to_string()
                        .contains("unsupported snapshot version 1 (expected 2)"),
                    "{source}"
                );
            }
            other => panic!("unexpected error {other:?}"),
        }
    }

    #[test]
    fn round_trip_keeps_root_dev_flags_and_rules_version() {
        let mut f = Fixture::new();
        f.file("a/x.bin", 10_000).hardlink("a/x.bin", "b/y.bin");
        let idx = scan(
            &ScanOptions::new(f.root()),
            &NoProgress,
            &CancelToken::new(),
        )
        .unwrap()
        .index;
        let linked: Vec<_> = idx
            .ids()
            .filter(|&i| idx.node(i).has(super::super::flags::HARDLINKED))
            .collect();
        assert_eq!(linked.len(), 2);
        assert_ne!(idx.root_dev(), 0);

        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("v.bin");
        save(&idx, 77, &path).unwrap();
        let back = load_with_meta(&path).unwrap();
        assert_eq!(back.fsevents_id, 77);
        assert_eq!(back.rules_version, crate::classify::RULES_VERSION);
        assert_eq!(back.index.root_dev(), idx.root_dev());
        for &id in &linked {
            assert!(back.index.node(id).has(super::super::flags::HARDLINKED));
        }
        assert_eq!(debug_nodes(&back.index), debug_nodes(&idx));
        // `load` is the same file, without the metadata.
        let (plain, id) = load(&path).unwrap();
        assert_eq!(
            (plain.len(), plain.root_dev(), id),
            (idx.len(), idx.root_dev(), 77)
        );
    }

    #[test]
    fn save_is_atomic() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("snaps");
        let path = dir.join("v.bin");
        let first = scanned_fixture();
        save(&first, 1, &path).unwrap();
        let before = std::fs::read(&path).unwrap();

        // A failed save into a read-only directory leaves the old file alone.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let mut f = Fixture::new();
        f.file("other.bin", 1);
        let second = scan(
            &ScanOptions::new(f.root()),
            &NoProgress,
            &CancelToken::new(),
        )
        .unwrap()
        .index;
        let res = save(&second, 2, &path);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(res.is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(tmp_files(&dir), Vec::<String>::new());
        let (loaded, id) = load(&path).unwrap();
        assert_eq!((loaded.len(), id), (first.len(), 1));

        // A successful save replaces it and leaves no temp file behind.
        save(&second, 2, &path).unwrap();
        assert_eq!(tmp_files(&dir), Vec::<String>::new());
        let (loaded, id) = load(&path).unwrap();
        assert_eq!((loaded.len(), id), (second.len(), 2));
    }

    #[test]
    fn concurrent_saves_to_one_path_all_succeed() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("v.bin");
        let a = scanned_fixture();
        let mut f = Fixture::new();
        f.file("other/one.bin", 1_000).file("two.bin", 20);
        let b = scan(
            &ScanOptions::new(f.root()),
            &NoProgress,
            &CancelToken::new(),
        )
        .unwrap()
        .index;
        std::thread::scope(|s| {
            for (idx, id) in [(&a, 1), (&b, 2)] {
                let path = &path;
                s.spawn(move || {
                    for _ in 0..20 {
                        save(idx, id, path).expect("concurrent save");
                    }
                });
            }
        });
        let (back, id) = load(&path).unwrap();
        let expected = if id == 1 { &a } else { &b };
        assert!(id == 1 || id == 2, "{id}");
        assert_eq!(debug_nodes(&back), debug_nodes(expected));
        assert_eq!(tmp_files(tmp.path()), Vec::<String>::new());
    }

    #[test]
    fn foreign_tmp_file_is_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("v.bin");
        let foreign = tmp.path().join("v.bin.tmp");
        std::fs::write(&foreign, b"x").unwrap();
        save(&scanned_fixture(), 1, &path).unwrap();
        assert_eq!(std::fs::read(&foreign).unwrap(), b"x");
        assert!(load(&path).is_ok());
    }

    #[test]
    fn corrupt_name_table_is_invalid_data() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("n.bin");
        let mut idx = scanned_fixture();
        idx.names = NameArena::from_parts(b"abcdefghij".to_vec(), vec![0, 9, 3]);
        save(&idx, 1, &path).unwrap();
        match load(&path).unwrap_err() {
            GrainError::Io { source, .. } => {
                assert_eq!(source.kind(), ErrorKind::InvalidData);
                assert!(source.to_string().contains("name offsets"), "{source}");
            }
            other => panic!("unexpected error {other:?}"),
        }
    }

    #[test]
    fn invalid_structure_is_an_error_not_a_hang() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("t.bin");
        let base = scanned_fixture();
        assert!(base.len() > 3);
        type Tamper = Box<dyn Fn(&mut Index)>;
        let tampers: Vec<(&str, Tamper)> = vec![
            (
                "sibling points backwards",
                Box::new(|i| i.nodes[2].next_sibling = 1),
            ),
            (
                "sibling is itself",
                Box::new(|i| i.nodes[1].next_sibling = 1),
            ),
            (
                "sibling out of bounds",
                Box::new(|i| i.nodes[1].next_sibling = 9_999),
            ),
            (
                "first_child points backwards",
                Box::new(|i| i.nodes[2].first_child = 0),
            ),
            (
                "first_child out of bounds",
                Box::new(|i| i.nodes[0].first_child = 9_999),
            ),
            (
                "parent out of bounds",
                Box::new(|i| i.nodes[2].parent = 9_999),
            ),
            (
                "parent is a later node",
                Box::new(|i| i.nodes[1].parent = 2),
            ),
            ("root has a parent", Box::new(|i| i.nodes[0].parent = 0)),
            ("name handle invalid", Box::new(|i| i.nodes[1].name = 9_999)),
            (
                "child of another parent",
                Box::new(|i| {
                    let other = (1..i.nodes.len())
                        .find(|&n| i.nodes[n].parent != 0)
                        .unwrap();
                    i.nodes[0].first_child = other as u32;
                }),
            ),
            ("no nodes", Box::new(|i| i.nodes.clear())),
        ];
        for (what, tamper) in tampers {
            let mut idx = base.clone();
            tamper(&mut idx);
            save(&idx, 1, &path).unwrap();
            let err = load(&path).expect_err(what);
            assert!(invalid_data(err), "{what}");
        }
        // Name table damage.
        let mut idx = base.clone();
        idx.names = {
            let mut n = NameArena::new();
            n.push(b"only");
            n
        };
        save(&idx, 1, &path).unwrap();
        assert!(invalid_data(load(&path).unwrap_err()));
        // Untouched index still loads.
        save(&base, 1, &path).unwrap();
        assert!(load(&path).is_ok());
    }

    #[test]
    fn snapshot_path_is_under_application_support() {
        let p = snapshot_path("ABCD-1234");
        assert!(p.ends_with("Library/Application Support/Grain/snapshots/ABCD-1234.bin"));
        // A uuid cannot escape the snapshots directory.
        let p = snapshot_path("../../etc/passwd");
        assert_eq!(p.parent(), snapshot_path("x").parent());
        assert!(p.file_name().unwrap().to_str().unwrap().ends_with(".bin"));
    }
}
