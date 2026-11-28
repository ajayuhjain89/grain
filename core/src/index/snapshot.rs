//! Saving and loading an [`Index`] so the app can show the last scan at once.
//!
//! File format: the magic `GRNS`, a little-endian `u16` format version (3),
//! then zstd (level 3, with checksum) of the bincode encoding of the FSEvents
//! id, the [`RULES_VERSION`] the index was classified with, the index, and
//! the index's bundle infos ([`super::BundleInfo`]) by node id. Format 2,
//! the same without the bundle infos, still loads (with none).
//! The index is stored with its built-in classification
//! ([`Index::builtin_category`]): a user-rules overlay is never saved, and
//! the caller applies it again after loading.
//! A snapshot comes from disk, so [`load`] treats it as untrusted:
//! anything corrupt, truncated, from another version or structurally invalid
//! is an error (`Io` with `InvalidData`), never a panic.

#[cfg(test)]
use super::Node;
use super::{BuiltinView, BundleInfo, Index, NodeId};
use crate::classify::RULES_VERSION;
use crate::error::io_error;
use crate::{GrainError, Result};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAGIC: &[u8; 4] = b"GRNS";
/// The format this build writes.
pub const VERSION: u16 = 3;
/// The oldest format this build reads.
const OLDEST: u16 = 2;

/// Whether this build reads snapshot format `version`.
pub fn reads_version(version: u16) -> bool {
    (OLDEST..=VERSION).contains(&version)
}
const ZSTD_LEVEL: i32 = 3;

/// The encoded payload. [`Payload`] and [`PayloadRef`] must keep the same
/// field order so they share one encoding.
#[derive(Deserialize)]
struct Payload {
    fsevents_id: u64,
    rules_version: u32,
    index: Index,
    bundles: Vec<(u32, BundleInfo)>,
}

#[derive(Serialize)]
struct PayloadRef<'a> {
    fsevents_id: u64,
    rules_version: u32,
    /// The index with its built-in classification: user rules are never
    /// saved (they are applied again after every load).
    index: BuiltinView<'a>,
    bundles: Vec<(u32, &'a BundleInfo)>,
}

/// Format 2's payload: no bundle infos.
#[derive(Deserialize)]
struct PayloadV2 {
    fsevents_id: u64,
    rules_version: u32,
    index: Index,
}

/// A snapshot as [`load_with_meta`] reads it.
#[derive(Debug)]
pub struct LoadedSnapshot {
    pub index: Index,
    /// The FSEvents id from just before the scan.
    pub fsevents_id: u64,
    /// The [`RULES_VERSION`] the index was classified with when it was saved.
    pub rules_version: u32,
    /// Whether the file had the bundle infos (format 3 on); a format 2 file
    /// has none, though its bundles may have Info.plists.
    pub has_bundles: bool,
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
/// `path`, and the directory is synced so the rename is durable. Temp files
/// of that pattern left by a save that died (its pid is not a live process,
/// or the file is over an hour old) are removed first; nothing else is. A reader
/// sees the old snapshot or the new one, never half of one, and two writers
/// saving to one path (the app and the CLI) never share or touch each
/// other's temp file: the last rename wins. When the write or the rename
/// fails, this save's temp file is removed and an existing snapshot at `path`
/// is left as it was; a failed directory sync is an error after the rename.
pub fn save(index: &Index, fsevents_id: u64, path: &Path) -> Result<()> {
    save_stamped(index, fsevents_id, path, RULES_VERSION)
}

/// [`save`], stamped with another rules version, so tests can make a
/// snapshot that reads as classified by older rules.
#[cfg(test)]
pub(crate) fn save_with_rules_version(
    index: &Index,
    fsevents_id: u64,
    path: &Path,
    rules_version: u32,
) -> Result<()> {
    save_stamped(index, fsevents_id, path, rules_version)
}

fn save_stamped(index: &Index, fsevents_id: u64, path: &Path, rules_version: u32) -> Result<()> {
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(dir).map_err(|e| io_error(dir, e))?;
    remove_stale_temps(dir, path);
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
    let result = write_file(file, index, fsevents_id, rules_version)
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

/// A temp file this old is stale whatever its pid says: a save takes about a
/// second, and pids are reused.
const STALE_TEMP_AGE: Duration = Duration::from_secs(3600);

/// Remove the temp files `<file name of path>.<pid>.<nanos>.tmp` in `dir`
/// that a save which died left behind: its pid is not a live process, or
/// the file is older than [`STALE_TEMP_AGE`]. A temp file of a save still
/// running (this process's or another's) is young and its pid live, so it
/// stays; a name that doesn't match exactly is never touched. Best effort:
/// errors are ignored, the save goes on either way.
fn remove_stale_temps(dir: &Path, path: &Path) {
    let Some(base) = path.file_name() else {
        return;
    };
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Some(pid) = temp_pid(base.as_bytes(), entry.file_name().as_bytes()) else {
            continue;
        };
        // Not followed: a symlink is not a temp file of ours.
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let old = meta
            .modified()
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > STALE_TEMP_AGE);
        if meta.is_file() && (old || !process_is_alive(pid)) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// The pid in `name` when it is exactly `<base>.<pid>.<nanos>.tmp`, both
/// numbers decimal digits and the pid a positive `pid_t`.
fn temp_pid(base: &[u8], name: &[u8]) -> Option<i32> {
    let middle = name
        .strip_prefix(base)?
        .strip_prefix(b".")?
        .strip_suffix(b".tmp")?;
    let dot = middle.iter().position(|&b| b == b'.')?;
    let (pid, nanos) = (&middle[..dot], &middle[dot + 1..]);
    let digits = |s: &[u8]| !s.is_empty() && s.iter().all(u8::is_ascii_digit);
    if !digits(pid) || !digits(nanos) {
        return None;
    }
    std::str::from_utf8(pid)
        .ok()?
        .parse::<i32>()
        .ok()
        .filter(|&p| p > 0)
}

/// `kill(pid, 0)`: the process exists (`EPERM` means it does, owned by
/// someone else).
fn process_is_alive(pid: i32) -> bool {
    use nix::sys::signal::kill;
    use nix::unistd::Pid;
    !matches!(
        kill(Pid::from_raw(pid), None),
        Err(nix::errno::Errno::ESRCH)
    )
}

/// Nanoseconds since the Unix epoch, made unique within this process: never
/// the same value twice, even from threads that read the clock in the same
/// tick (macOS's clock has microsecond resolution). Also the source of
/// [`crate::actions`]' ids.
pub(crate) fn unique_nanos() -> u64 {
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

fn write_file(
    mut file: File,
    index: &Index,
    fsevents_id: u64,
    rules_version: u32,
) -> io::Result<()> {
    file.write_all(MAGIC)?;
    file.write_all(&VERSION.to_le_bytes())?;
    let mut enc = zstd::Encoder::new(BufWriter::new(file), ZSTD_LEVEL)?;
    // A content checksum lets load notice flipped bytes that still decode.
    enc.include_checksum(true)?;
    {
        // bincode makes many tiny writes; batch them before zstd sees them.
        let mut body = BufWriter::with_capacity(1 << 20, &mut enc);
        // Removed nodes are left out: the file holds only live ones, renumbered.
        // `None` when nothing was removed (the common case), so no remap vector.
        let remap = index.has_removed().then(|| index.live_remap());
        let bundles = match &remap {
            Some(r) => index
                .bundles()
                .filter(|(id, _)| r[id.index()] != u32::MAX)
                .map(|(id, b)| (r[id.index()], b))
                .collect(),
            None => index.bundles().map(|(id, b)| (id.0, b)).collect(),
        };
        let payload = PayloadRef {
            fsevents_id,
            rules_version,
            index: BuiltinView(index, remap.as_deref()),
            bundles,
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
    if !reads_version(version) {
        return Err(invalid(
            path,
            format!("unsupported snapshot version {version} (expected {VERSION})"),
        ));
    }

    let dec =
        zstd::Decoder::new(input).map_err(|e| invalid(path, format!("bad zstd data: {e}")))?;
    let mut body = BufReader::with_capacity(1 << 20, dec);
    let corrupt = |e: bincode::Error| invalid(path, format!("corrupt snapshot: {e}"));
    let payload: Payload = if version == OLDEST {
        let old: PayloadV2 = bincode::deserialize_from(&mut body).map_err(corrupt)?;
        Payload {
            fsevents_id: old.fsevents_id,
            rules_version: old.rules_version,
            index: old.index,
            bundles: Vec::new(),
        }
    } else {
        bincode::deserialize_from(&mut body).map_err(corrupt)?
    };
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
    let mut index = payload.index;
    // Device numbers don't survive a restart.
    index.refresh_root_dev();
    // `set_bundle` drops ids out of range: the file is untrusted.
    for (id, info) in payload.bundles {
        index.set_bundle(NodeId(id), info);
    }
    Ok(LoadedSnapshot {
        index,
        fsevents_id: payload.fsevents_id,
        rules_version: payload.rules_version,
        has_bundles: version >= 3,
    })
}

/// Write `idx` as a build before the bundle infos did: format 2.
#[cfg(test)]
pub(crate) fn save_format_2(idx: &Index, fsevents_id: u64, rules_version: u32, path: &Path) {
    #[derive(Serialize)]
    struct V2<'a> {
        fsevents_id: u64,
        rules_version: u32,
        index: &'a Index,
    }
    let mut bytes = MAGIC.to_vec();
    bytes.extend_from_slice(&2u16.to_le_bytes());
    let body = bincode::serialize(&V2 {
        fsevents_id,
        rules_version,
        index: idx,
    })
    .unwrap();
    bytes.extend(zstd::encode_all(body.as_slice(), ZSTD_LEVEL).unwrap());
    std::fs::write(path, bytes).unwrap();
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
        assert_eq!(&bytes[4..6], &[3, 0]);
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
                        .contains("unsupported snapshot version 1 (expected 3)"),
                    "{source}"
                );
            }
            other => panic!("unexpected error {other:?}"),
        }
    }

    #[test]
    fn round_trip_drops_detached_nodes() {
        // A snapshot saved after a trash (the app's debounced save).
        let mut f = Fixture::new();
        f.file("a/x.bin", 10_000)
            .file("a/y.bin", 20_000)
            .file("b/z.bin", 5_000);
        let mut idx = scan(
            &ScanOptions::new(f.root()),
            &NoProgress,
            &CancelToken::new(),
        )
        .unwrap()
        .index;
        let root = idx.root_path();
        let x = idx.find(&root.join("a/x.bin")).unwrap();
        let b = idx.find(&root.join("b")).unwrap();
        idx.detach_all(&[x, b]);
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("t.bin");
        save(&idx, 1, &path).unwrap();
        let back = load_with_meta(&path).unwrap().index;
        assert!(back.validate().is_ok());
        // Removed nodes are not saved: the file holds the compacted index.
        let (compact, _) = idx.compacted();
        let live_names = |i: &Index| -> Vec<String> {
            i.ids()
                // The file keeps the name handles; compacted() renumbers them.
                .map(|n| {
                    let node = Node {
                        name: 0,
                        ..i.node(n).clone()
                    };
                    format!("{node:?} {:?}", i.name(n))
                })
                .collect()
        };
        assert_eq!(live_names(&back), live_names(&compact));
        assert!(back.ids().all(|n| back.is_live(n)));
        assert_eq!(
            back.node(back.root()).allocated,
            idx.node(idx.root()).allocated
        );
        assert!(back.find(&root.join("a/y.bin")).is_some());
        assert!(back.find(&root.join("a/x.bin")).is_none());
    }

    #[test]
    fn round_trip_keeps_bundle_infos() {
        let mut idx = scanned_fixture();
        let a = idx.find(&idx.root_path().join("a")).unwrap();
        let info = BundleInfo {
            id: "com.example.A".into(),
            name: "A".into(),
            display_name: "A app".into(),
        };
        idx.set_bundle(a, info.clone());
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("b.bin");
        save(&idx, 3, &path).unwrap();
        let back = load_with_meta(&path).unwrap();
        assert!(back.has_bundles);
        assert_eq!(back.index.bundle(a), Some(&info));
        assert_eq!(back.index.bundles().count(), 1);
    }

    #[test]
    fn format_2_still_loads_without_bundle_infos() {
        let mut idx = scanned_fixture();
        let a = idx.find(&idx.root_path().join("a")).unwrap();
        idx.set_bundle(a, BundleInfo::default());
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("v2.bin");
        save_format_2(&idx, 9, RULES_VERSION, &path);
        let back = load_with_meta(&path).unwrap();
        assert!(!back.has_bundles);
        assert_eq!(back.fsevents_id, 9);
        assert_eq!(back.rules_version, RULES_VERSION);
        assert_eq!(debug_nodes(&back.index), debug_nodes(&idx));
        assert_eq!(back.index.bundles().count(), 0);
        assert!(reads_version(2) && reads_version(3));
        assert!(!reads_version(1) && !reads_version(4));
    }

    #[test]
    fn load_takes_the_root_device_from_the_disk_after_a_restart() {
        let mut f = Fixture::new();
        f.file("a/x.bin", 10_000);
        let mut idx = scan(
            &ScanOptions::new(f.root()),
            &NoProgress,
            &CancelToken::new(),
        )
        .unwrap()
        .index;
        let real = idx.root_dev();
        let x = idx.find(&idx.root_path().join("a/x.bin")).unwrap();
        // A restart renumbered the device the scan saw.
        idx.set_root_dev(real.wrapping_add(1));
        assert!(crate::safety::recheck(&idx, x).is_err());
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("v.bin");
        save(&idx, 1, &path).unwrap();
        let (back, _) = load(&path).unwrap();
        assert_eq!(back.root_dev(), real);
        assert!(crate::safety::recheck(&back, x).is_ok());

        // A root that is another folder now keeps the stored number.
        std::fs::rename(f.root(), tmp.path().join("moved")).unwrap();
        std::fs::create_dir(f.root()).unwrap();
        let (other, _) = load(&path).unwrap();
        assert_eq!(other.root_dev(), real.wrapping_add(1));
        std::fs::remove_dir(f.root()).unwrap();
        std::fs::rename(tmp.path().join("moved"), f.root()).unwrap();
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
    fn stale_temp_files_of_dead_saves_are_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let path = dir.join("v.bin");
        // A process that has exited: its pid is free now.
        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", "exit 0"])
            .spawn()
            .unwrap();
        let dead = child.id();
        child.wait().unwrap();
        let me = std::process::id();
        let put = |name: &str| {
            std::fs::write(dir.join(name), b"x").unwrap();
            name.to_owned()
        };
        let dead_tmp = put(&format!("v.bin.{dead}.123.tmp"));
        let live_tmp = put(&format!("v.bin.{me}.456.tmp"));
        let old_tmp = put(&format!("v.bin.{me}.789.tmp"));
        let hours_ago = SystemTime::now() - std::time::Duration::from_secs(2 * 3600);
        File::options()
            .write(true)
            .open(dir.join(&old_tmp))
            .and_then(|f| f.set_modified(hours_ago))
            .unwrap();
        // Names that don't match `v.bin.<pid>.<nanos>.tmp` are never touched.
        let foreign = [
            put("v.bin.tmp"),
            put(&format!("v.bin.{dead}.tmp")),
            put(&format!("v.bin.{dead}.12x.tmp")),
            put(&format!("v.bin.{dead}.1.2.tmp")),
            put(&format!("w.bin.{dead}.123.tmp")),
            put(&format!("v.bin.{dead}.123.tmp.keep")),
            put("v.bin.0.123.tmp"),
        ];

        save(&scanned_fixture(), 1, &path).unwrap();

        let mut left = tmp_files(dir);
        left.sort();
        let mut want: Vec<String> = foreign
            .iter()
            .filter(|n| n.ends_with(".tmp"))
            .cloned()
            .collect();
        want.push(live_tmp);
        want.sort();
        assert_eq!(left, want, "{dead_tmp} and {old_tmp} should be gone");
        assert!(dir.join(&foreign[5]).exists());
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
}

#[cfg(test)]
mod live_only_tests {
    use super::*;
    use crate::scan::{scan, CancelToken, NoProgress, ScanOptions};
    use crate::testkit::Fixture;

    #[test]
    fn save_skips_removed_nodes_and_loads_equal_totals() {
        let mut f = Fixture::new();
        f.file("a/x.bin", 9000)
            .file("a/y.bin", 100)
            .file("b/z.bin", 300);
        let mut ix = scan(
            &ScanOptions::new(f.root()),
            &NoProgress,
            &CancelToken::new(),
        )
        .unwrap()
        .index;
        let a = ix.find(&ix.root_path().join("a")).unwrap();
        ix.detach(a).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.grns");
        save(&ix, 7, &path).unwrap();
        let loaded = load_with_meta(&path).unwrap();
        let got = loaded.index;
        assert_eq!(loaded.fsevents_id, 7);
        assert!(got.ids().all(|i| got.is_live(i)));
        assert_eq!(got.len(), ix.ids().filter(|&i| ix.is_live(i)).count());
        let (r, l) = (ix.node(ix.root()), got.node(got.root()));
        assert_eq!(
            (r.allocated, r.logical, r.private),
            (l.allocated, l.logical, l.private)
        );
        assert!(got.find(&got.root_path().join("a")).is_none());
        assert!(got.find(&got.root_path().join("b/z.bin")).is_some());
    }
}
