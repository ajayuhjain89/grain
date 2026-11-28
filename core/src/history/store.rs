//! The history file: `GRAINHST`, a `u16` version, then records. A record is
//! a `u32` little-endian length, that many bytes (zstd of a bincode
//! [`Record`]), and a CRC-32 of those bytes. A torn last record (a crash
//! mid-write) is dropped on open; a file of another version, or one that
//! isn't ours, is moved aside to `.bad` and the store starts again.

use super::buckets::{Bucket, Buckets};
use super::sample::{day_of, DailySample, MAX_FOLDERS};
use super::LogEvent;
use crate::error::{io_error, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const MAGIC: &[u8; 8] = b"GRAINHST";
const VERSION: u16 = 1;
const HEADER_LEN: usize = 10;
const MODE: u32 = 0o600;
const ZSTD_LEVEL: i32 = 3;
/// A record longer than this is garbage, not data.
const MAX_RECORD: usize = 256 * 1024 * 1024;
const DAY: i64 = 86_400;
const KEEP_SAMPLE_DAYS: u32 = 730;
const KEEP_EVENT_SECS: i64 = 365 * DAY;

/// The notice when the file was unreadable and was set aside.
pub const RESET_NOTICE: &str = "Grain couldn't read its history and started recording again.";

/// A [`DailySample`] as written: folder paths are ids into the file's path
/// table (see [`Record::Paths`]), so a path that stays in the top folders
/// day after day is stored once.
#[derive(Serialize, Deserialize)]
struct DiskSample {
    day: u32,
    taken_at: i64,
    used: u64,
    free: u64,
    purgeable: u64,
    freed_by_grain: u64,
    reclaimable: u64,
    categories: Vec<(u8, u64)>,
    owners: Vec<(String, u64)>,
    folders: Vec<(u32, u64)>,
}

#[derive(Serialize, Deserialize)]
enum Record {
    /// New path table entries; the first is id `table length so far`.
    Paths(Vec<String>),
    Sample(DiskSample),
    Buckets(Vec<Bucket>),
    Event(LogEvent),
}

/// The CRC-32 (IEEE) of `data`.
fn crc32(data: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut t = [0u32; 256];
        let mut i = 0;
        while i < 256 {
            let mut c = i as u32;
            let mut k = 0;
            while k < 8 {
                c = if c & 1 != 0 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
                k += 1;
            }
            t[i] = c;
            i += 1;
        }
        t
    };
    !data.iter().fold(!0u32, |c, &b| {
        TABLE[((c ^ u32::from(b)) & 0xFF) as usize] ^ (c >> 8)
    })
}

fn header() -> Vec<u8> {
    let mut h = MAGIC.to_vec();
    h.extend_from_slice(&VERSION.to_le_bytes());
    h
}

fn encode(rec: &Record, out: &mut Vec<u8>) -> std::io::Result<()> {
    let raw = bincode::serialize(rec).map_err(std::io::Error::other)?;
    let body = zstd::encode_all(raw.as_slice(), ZSTD_LEVEL)?;
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out.extend_from_slice(&crc32(&body).to_le_bytes());
    Ok(())
}

/// The path table: every path written so far, by id. In memory the samples
/// share these allocations.
#[derive(Debug, Default)]
struct Paths {
    ids: HashMap<Arc<str>, u32>,
    names: Vec<Arc<str>>,
}

impl Paths {
    fn extend(&mut self, names: Vec<String>) {
        for n in names {
            let n: Arc<str> = Arc::from(n);
            self.ids.insert(n.clone(), self.names.len() as u32);
            self.names.push(n);
        }
    }

    /// The table's own allocation of `path`, added when new (then pushed
    /// on `fresh` too), and its id.
    fn intern(&mut self, path: &Arc<str>, fresh: &mut Vec<String>) -> (u32, Arc<str>) {
        if let Some((&id, ())) = self.ids.get(path).map(|id| (id, ())) {
            return (id, self.names[id as usize].clone());
        }
        let id = self.names.len() as u32;
        self.ids.insert(path.clone(), id);
        self.names.push(path.clone());
        fresh.push(path.to_string());
        (id, path.clone())
    }

    /// `s` as written, with its paths replaced by the table's shared
    /// allocations, and the paths the table lacked.
    fn disk(&mut self, s: &mut DailySample) -> (Vec<String>, DiskSample) {
        let mut fresh = Vec::new();
        let mut folders = Vec::with_capacity(s.folders.len());
        for (path, bytes) in &mut s.folders {
            let (id, shared) = self.intern(path, &mut fresh);
            *path = shared;
            folders.push((id, *bytes));
        }
        let d = DiskSample {
            day: s.day,
            taken_at: s.taken_at,
            used: s.used,
            free: s.free,
            purgeable: s.purgeable,
            freed_by_grain: s.freed_by_grain,
            reclaimable: s.reclaimable,
            categories: s.categories.clone(),
            owners: s.owners.clone(),
            folders,
        };
        (fresh, d)
    }

    /// The sample `d` stands for; `None` when it names a path the table
    /// doesn't hold.
    fn sample(&self, d: DiskSample) -> Option<DailySample> {
        let folders = d
            .folders
            .iter()
            .map(|(id, b)| Some((self.names.get(*id as usize)?.clone(), *b)))
            .collect::<Option<Vec<_>>>()?;
        Some(DailySample {
            day: d.day,
            taken_at: d.taken_at,
            used: d.used,
            free: d.free,
            purgeable: d.purgeable,
            freed_by_grain: d.freed_by_grain,
            reclaimable: d.reclaimable,
            categories: d.categories,
            owners: d.owners,
            folders,
        })
    }
}

/// Encode `s` (and the paths it adds to `paths`) onto `out`.
fn encode_sample(paths: &mut Paths, s: &mut DailySample, out: &mut Vec<u8>) -> std::io::Result<()> {
    let (fresh, d) = paths.disk(s);
    if !fresh.is_empty() {
        encode(&Record::Paths(fresh), out)?;
    }
    encode(&Record::Sample(d), out)
}

enum Parsed {
    /// Records, the length of the valid prefix, and whether what follows
    /// it is only a torn last record (a write cut short) rather than a
    /// damaged one with more after it.
    Ok(Vec<Record>, usize, bool),
    /// Not ours, or another version.
    Foreign,
}

fn le_u32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

fn parse(bytes: &[u8]) -> Parsed {
    if bytes.len() < HEADER_LEN {
        // A header cut short is a torn first write; anything else is foreign.
        return if header().starts_with(bytes) {
            Parsed::Ok(Vec::new(), 0, true)
        } else {
            Parsed::Foreign
        };
    }
    if &bytes[..8] != MAGIC || u16::from_le_bytes([bytes[8], bytes[9]]) != VERSION {
        return Parsed::Foreign;
    }
    let mut records = Vec::new();
    let mut pos = HEADER_LEN;
    while let Some(len_bytes) = bytes.get(pos..pos + 4) {
        let len = le_u32(len_bytes) as usize;
        if len > MAX_RECORD {
            return Parsed::Ok(records, pos, false);
        }
        let (Some(body), Some(crc)) = (
            bytes.get(pos + 4..pos + 4 + len),
            bytes.get(pos + 4 + len..pos + 8 + len),
        ) else {
            // The record runs past the end: a write cut short.
            return Parsed::Ok(records, pos, true);
        };
        if le_u32(crc) != crc32(body) {
            return Parsed::Ok(records, pos, false);
        }
        let Some(rec) = zstd::decode_all(body)
            .ok()
            .and_then(|raw| bincode::deserialize::<Record>(&raw).ok())
        else {
            return Parsed::Ok(records, pos, false);
        };
        records.push(rec);
        pos += 8 + len;
    }
    // Fewer than 4 bytes left (or none): at most a torn length.
    Parsed::Ok(records, pos, true)
}

/// `<path>.bad`.
fn bad_path(path: &Path) -> PathBuf {
    let mut bad = path.as_os_str().to_owned();
    bad.push(".bad");
    PathBuf::from(bad)
}

/// How many set-aside files are kept: `.bad`, `.bad.1` ... `.bad.4`.
const BAD_KEPT: usize = 5;

/// Where to set the file aside: the first of `<path>.bad`, `<path>.bad.1`,
/// ... that doesn't exist, so an earlier one is never overwritten. When all
/// [`BAD_KEPT`] are taken the last one is replaced.
fn free_bad_path(path: &Path) -> PathBuf {
    let first = bad_path(path);
    let mut candidate = first.clone();
    for n in 1..BAD_KEPT {
        if std::fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
        let mut next = first.as_os_str().to_owned();
        next.push(format!(".{n}"));
        candidate = PathBuf::from(next);
    }
    candidate
}

/// Pending write buckets, merged by (start, folder, owner, background):
/// one Buckets record per flush, however many batches added to them
/// (final review 6).
type PendingBuckets = std::collections::BTreeMap<(i64, String, Option<String>, bool), i64>;

/// The history of one container, in memory, backed by one append-only file.
#[derive(Debug)]
pub struct HistoryStore {
    path: PathBuf,
    samples: Vec<DailySample>,
    buckets: Buckets,
    events: Vec<LogEvent>,
    paths: Paths,
    /// Encoded records not yet written.
    pending: Vec<u8>,
    /// Write buckets not yet written (encoded at the flush).
    pending_buckets: PendingBuckets,
    /// The file is never written: opened to read only, or an unreadable
    /// file that couldn't be moved aside is still there.
    read_only: bool,
}

impl HistoryStore {
    /// Open the store at `path`. A missing file is an empty store. A torn
    /// last record is dropped (and cut from the file) without a notice. A
    /// file of another version, not ours, or that can't be read is moved
    /// to `<path>.bad` and the notice is returned; when it can't be moved
    /// either, it is still at `path` (the caller then keeps the store in
    /// memory, so the file is never overwritten). A damaged record with
    /// more after it is copied to `<path>.bad` before the file is cut
    /// there, and the notice is returned.
    pub fn open(path: &Path) -> (HistoryStore, Option<String>) {
        Self::open_with(path, true)
    }

    /// Open the store at `path` to read only: the file is never cut,
    /// copied or moved (for the CLI, while the app may be appending).
    pub fn open_read_only(path: &Path) -> (HistoryStore, Option<String>) {
        Self::open_with(path, false)
    }

    fn open_with(path: &Path, writable: bool) -> (HistoryStore, Option<String>) {
        let mut store = HistoryStore {
            path: path.to_path_buf(),
            samples: Vec::new(),
            buckets: Buckets::default(),
            events: Vec::new(),
            paths: Paths::default(),
            pending: Vec::new(),
            pending_buckets: PendingBuckets::new(),
            read_only: !writable,
        };
        let notice = Some(RESET_NOTICE.to_string());
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (store, None),
            Err(_) => {
                // Unreadable (permissions, I/O): set aside, never pruned
                // over (final review 7).
                if !writable || std::fs::rename(path, free_bad_path(path)).is_err() {
                    store.read_only = true;
                }
                return (store, notice);
            }
        };
        match parse(&bytes) {
            Parsed::Foreign => {
                if !writable || std::fs::rename(path, free_bad_path(path)).is_err() {
                    store.read_only = true;
                }
                (store, notice)
            }
            Parsed::Ok(records, valid, torn) => {
                let mut out = None;
                if valid < bytes.len() && writable {
                    // A damaged record mid-file loses what follows it: keep
                    // the whole file aside first (final review 10).
                    let mut cut = true;
                    if !torn {
                        // Cut only when the copy is kept; otherwise the
                        // file stays as it is and the store never writes
                        // (like an unreadable file that can't be moved).
                        if std::fs::copy(path, free_bad_path(path)).is_err() {
                            cut = false;
                            store.read_only = true;
                        }
                        out = notice;
                    }
                    // Cut the tail so new records follow valid ones.
                    if cut {
                        if let Ok(f) = std::fs::OpenOptions::new().write(true).open(path) {
                            let _ = f.set_len(valid as u64);
                        }
                    }
                }
                for r in records {
                    match r {
                        Record::Paths(names) => store.paths.extend(names),
                        Record::Sample(d) => {
                            if let Some(s) = store.paths.sample(d) {
                                store.put_sample(s);
                            }
                        }
                        Record::Buckets(bs) => store.put_buckets(&bs),
                        Record::Event(e) => store.events.push(e),
                    }
                }
                (store, out)
            }
        }
    }

    fn put_sample(&mut self, s: DailySample) {
        match self.samples.binary_search_by_key(&s.day, |x| x.day) {
            Ok(i) => self.samples[i] = s,
            Err(i) => self.samples.insert(i, s),
        }
    }

    fn put_buckets(&mut self, bs: &[Bucket]) {
        for b in bs {
            self.buckets
                .add(b.start, &b.folder, b.owner.as_deref(), b.grew, b.background);
        }
        if let Some(now) = self.buckets.newest() {
            self.buckets.roll(now);
        }
    }

    fn queue(&mut self, rec: &Record) -> Result<()> {
        let path = self.path.clone();
        encode(rec, &mut self.pending).map_err(|e| io_error(&path, e))
    }

    /// Record `s`. A sample of a day already held replaces it.
    pub fn append_sample(&mut self, mut s: DailySample) -> Result<()> {
        let path = self.path.clone();
        encode_sample(&mut self.paths, &mut s, &mut self.pending)
            .map_err(|e| io_error(&path, e))?;
        self.put_sample(s);
        Ok(())
    }

    /// Record write buckets. They are merged with the ones not yet
    /// written and encoded as one record at the next flush.
    pub fn append_buckets(&mut self, b: &[Bucket]) -> Result<()> {
        if b.is_empty() {
            return Ok(());
        }
        for x in b {
            let key = (x.start, x.folder.clone(), x.owner.clone(), x.background);
            let slot = self.pending_buckets.entry(key).or_insert(0);
            *slot = slot.saturating_add(x.grew);
        }
        self.put_buckets(b);
        Ok(())
    }

    /// Encode the pending write buckets as one record.
    fn queue_buckets(&mut self) -> Result<()> {
        if self.pending_buckets.is_empty() {
            return Ok(());
        }
        let list: Vec<Bucket> = std::mem::take(&mut self.pending_buckets)
            .into_iter()
            .map(|((start, folder, owner, background), grew)| Bucket {
                start,
                folder,
                owner,
                grew,
                background,
            })
            .collect();
        self.queue(&Record::Buckets(list))
    }

    /// Record an event.
    pub fn append_event(&mut self, e: LogEvent) -> Result<()> {
        self.queue(&Record::Event(e.clone()))?;
        self.events.push(e);
        Ok(())
    }

    /// Write what was appended since the last flush.
    pub fn flush(&mut self) -> Result<()> {
        if self.read_only {
            // Kept in memory only: never written over the file there.
            self.pending.clear();
            self.pending_buckets.clear();
            return Ok(());
        }
        self.queue_buckets()?;
        if self.pending.is_empty() {
            return Ok(());
        }
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| io_error(dir, e))?;
        }
        let path = self.path.clone();
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(MODE)
            .open(&path)
            .map_err(|e| io_error(&path, e))?;
        let fresh = file.metadata().map_err(|e| io_error(&path, e))?.len() == 0;
        let mut out = if fresh { header() } else { Vec::new() };
        out.extend_from_slice(&self.pending);
        file.write_all(&out)
            .and_then(|()| file.set_permissions(std::fs::Permissions::from_mode(MODE)))
            .and_then(|()| file.sync_data())
            .map_err(|e| io_error(&path, e))?;
        self.pending.clear();
        Ok(())
    }

    /// One sample per day, sorted by day.
    pub fn samples(&self) -> &[DailySample] {
        &self.samples
    }

    pub fn buckets(&self) -> &Buckets {
        &self.buckets
    }

    pub fn events(&self) -> &[LogEvent] {
        &self.events
    }

    /// Whether appends reach the file (false: opened to read only, or the
    /// file there couldn't be read or moved aside).
    pub fn is_on_disk(&self) -> bool {
        !self.read_only
    }

    /// The first day with a sample.
    pub fn recording_since(&self) -> Option<u32> {
        self.samples.first().map(|s| s.day)
    }

    /// Drop samples older than 2 years, folders beyond 5,000 per sample and
    /// events older than a year, roll the buckets, and rewrite the file
    /// atomically (a temp file, then a rename). The sample cut-off counts
    /// days in UTC.
    pub fn prune(&mut self, now: i64) -> Result<()> {
        let first_day = day_of(now, 0).saturating_sub(KEEP_SAMPLE_DAYS);
        self.samples.retain(|s| s.day >= first_day);
        for s in &mut self.samples {
            if s.folders.len() > MAX_FOLDERS {
                s.folders
                    .sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                s.folders.truncate(MAX_FOLDERS);
            }
        }
        let cutoff = now.saturating_sub(KEEP_EVENT_SECS);
        self.events.retain(|e| e.at() >= cutoff);
        self.buckets.roll(now);
        self.rewrite()
    }

    /// The whole store, written to `<file>.tmp` and renamed over the file.
    fn rewrite(&mut self) -> Result<()> {
        if self.read_only {
            return Ok(());
        }
        let path = self.path.clone();
        let mut out = header();
        let io = |e| io_error(&path, e);
        let mut paths = Paths::default();
        for s in &mut self.samples {
            encode_sample(&mut paths, s, &mut out).map_err(io)?;
        }
        for chunk in self.buckets.all().chunks(50_000) {
            encode(&Record::Buckets(chunk.to_vec()), &mut out).map_err(io)?;
        }
        for e in &self.events {
            encode(&Record::Event(e.clone()), &mut out).map_err(io)?;
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| io_error(dir, e))?;
        }
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        let result = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(MODE)
            .open(&tmp)
            .and_then(|mut f| {
                f.set_permissions(std::fs::Permissions::from_mode(MODE))?;
                f.write_all(&out)?;
                f.sync_all()
            })
            .map_err(|e| io_error(&tmp, e))
            .and_then(|()| std::fs::rename(&tmp, &path).map_err(|e| io_error(&path, e)));
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        } else {
            // Everything queued is in the new file.
            self.pending.clear();
            self.pending_buckets.clear();
            self.paths = paths;
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{AlertRecord, FindingRecord};
    use std::os::unix::fs::PermissionsExt;

    fn sample(day: u32, used: u64, folders: usize) -> DailySample {
        DailySample {
            day,
            taken_at: i64::from(day) * DAY + 100,
            used,
            free: 5,
            purgeable: 1,
            freed_by_grain: 0,
            reclaimable: 2,
            categories: vec![(1, 10)],
            owners: vec![("Docker".into(), 3)],
            folders: (0..folders)
                .map(|i| (Arc::from(format!("/Users/me/f{i}")), (i as u64) * 10))
                .collect(),
        }
    }

    fn path() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("history-x.v1.log");
        (dir, p)
    }

    fn alert(at: i64) -> LogEvent {
        LogEvent::Alert(AlertRecord {
            id: format!("a{at}"),
            at,
            folder: "/x".into(),
            owner: None,
            bytes: 9,
            window_secs: 60,
            title: "t".into(),
        })
    }

    #[test]
    fn samples_round_trip_and_the_last_of_a_day_wins() {
        let (_d, p) = path();
        let (mut s, notice) = HistoryStore::open(&p);
        assert!(notice.is_none());
        s.append_sample(sample(10, 1, 3)).unwrap();
        s.append_sample(sample(11, 2, 3)).unwrap();
        s.append_sample(sample(10, 99, 3)).unwrap();
        s.append_event(alert(5)).unwrap();
        s.append_event(LogEvent::Finding(FindingRecord {
            id: "f".into(),
            kind: 1,
            at: 6,
            level: 7,
            title: "t".into(),
        }))
        .unwrap();
        s.append_buckets(&[Bucket {
            start: 60,
            folder: "/a".into(),
            owner: Some("o".into()),
            grew: 4,
            background: true,
        }])
        .unwrap();
        s.flush().unwrap();
        let (r, notice) = HistoryStore::open(&p);
        assert!(notice.is_none());
        assert_eq!(r.samples(), s.samples());
        assert_eq!(r.samples().len(), 2);
        assert_eq!(r.samples()[0].used, 99);
        assert_eq!(r.events().len(), 2);
        assert_eq!(r.buckets().minute_series(0).len(), 1);
    }

    #[test]
    fn clock_moving_back_keeps_one_sample_per_day() {
        let (_d, p) = path();
        let (mut s, _) = HistoryStore::open(&p);
        for d in [12, 11, 12, 10, 11] {
            s.append_sample(sample(d, u64::from(d), 1)).unwrap();
        }
        s.flush().unwrap();
        let days: Vec<u32> = s.samples().iter().map(|x| x.day).collect();
        assert_eq!(days, [10, 11, 12]);
        let (r, _) = HistoryStore::open(&p);
        assert_eq!(r.samples().len(), 3);
        assert_eq!(r.samples()[2].used, 12);
    }

    #[test]
    fn a_torn_last_record_is_dropped() {
        let (_d, p) = path();
        let (mut s, _) = HistoryStore::open(&p);
        s.append_sample(sample(1, 1, 2)).unwrap();
        s.append_sample(sample(2, 2, 2)).unwrap();
        s.flush().unwrap();
        s.append_sample(sample(3, 3, 2)).unwrap();
        s.flush().unwrap();
        let len = std::fs::metadata(&p).unwrap().len();
        let f = std::fs::OpenOptions::new().write(true).open(&p).unwrap();
        f.set_len(len - 7).unwrap();
        let (mut r, notice) = HistoryStore::open(&p);
        assert!(notice.is_none());
        assert_eq!(r.samples().len(), 2);
        // New records follow the valid ones.
        r.append_sample(sample(4, 4, 2)).unwrap();
        r.flush().unwrap();
        let (r2, notice) = HistoryStore::open(&p);
        assert!(notice.is_none());
        assert_eq!(
            r2.samples().iter().map(|x| x.day).collect::<Vec<_>>(),
            [1, 2, 4]
        );
    }

    fn bucket(start: i64, grew: i64) -> Bucket {
        Bucket {
            start,
            folder: "/a".into(),
            owner: Some("o".into()),
            grew,
            background: false,
        }
    }

    /// Records of each kind in the file at `p`: [buckets, others].
    fn record_counts(p: &Path) -> [usize; 2] {
        let bytes = std::fs::read(p).unwrap();
        let Parsed::Ok(records, _, _) = parse(&bytes) else {
            panic!("foreign")
        };
        let b = records
            .iter()
            .filter(|r| matches!(r, Record::Buckets(_)))
            .count();
        [b, records.len() - b]
    }

    #[test]
    fn many_bucket_appends_flush_as_one_merged_record() {
        let (_d, p) = path();
        let (mut s, _) = HistoryStore::open(&p);
        for i in 0..200 {
            s.append_buckets(&[bucket(60, 1), bucket(120 + (i % 2) * 60, 2)])
                .unwrap();
        }
        s.flush().unwrap();
        assert_eq!(record_counts(&p), [1, 0]);
        let (r, notice) = HistoryStore::open(&p);
        assert!(notice.is_none());
        let all = r.buckets().all();
        let grew = |start| all.iter().find(|b| b.start == start).unwrap().grew;
        assert_eq!((grew(60), grew(120), grew(180)), (200, 200, 200));
        // A second flush with nothing new writes nothing.
        s.flush().unwrap();
        assert_eq!(record_counts(&p), [1, 0]);
    }

    #[test]
    fn an_unreadable_file_is_set_aside_with_the_notice() {
        let (d, p) = path();
        let (mut s, _) = HistoryStore::open(&p);
        s.append_sample(sample(1, 1, 2)).unwrap();
        s.flush().unwrap();
        // A directory where the file should be reads as an I/O error.
        std::fs::remove_file(&p).unwrap();
        std::fs::create_dir(&p).unwrap();
        std::fs::write(p.join("keep"), b"x").unwrap();
        let (r, notice) = HistoryStore::open(&p);
        assert_eq!(notice.as_deref(), Some(RESET_NOTICE));
        assert!(r.samples().is_empty());
        // Moved aside, its content kept.
        assert!(!p.exists());
        assert!(d.path().join("history-x.v1.log.bad/keep").exists());
    }

    #[test]
    fn an_unreadable_file_that_cant_be_moved_is_never_written_over() {
        let (d, p) = path();
        let (mut s, _) = HistoryStore::open(&p);
        s.append_sample(sample(1, 1, 2)).unwrap();
        s.flush().unwrap();
        let before = std::fs::read(&p).unwrap();
        let mode = |path: &Path, m: u32| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(m)).unwrap()
        };
        mode(&p, 0o000);
        mode(d.path(), 0o500);
        if std::fs::read(&p).is_ok() {
            // Running as root: permissions don't stop the read.
            mode(d.path(), 0o700);
            return;
        }
        let (mut r, notice) = HistoryStore::open(&p);
        assert_eq!(notice.as_deref(), Some(RESET_NOTICE));
        assert!(!r.is_on_disk());
        r.append_sample(sample(2, 2, 2)).unwrap();
        r.flush().unwrap();
        r.prune(10 * DAY).unwrap();
        mode(d.path(), 0o700);
        mode(&p, 0o600);
        assert_eq!(std::fs::read(&p).unwrap(), before);
    }

    #[test]
    fn a_damaged_record_mid_file_keeps_a_bad_copy_and_says_so() {
        let (d, p) = path();
        let (mut s, _) = HistoryStore::open(&p);
        s.append_sample(sample(1, 1, 2)).unwrap();
        s.flush().unwrap();
        let first_len = std::fs::metadata(&p).unwrap().len() as usize;
        s.append_sample(sample(2, 2, 2)).unwrap();
        s.append_sample(sample(3, 3, 2)).unwrap();
        s.flush().unwrap();
        let mut bytes = std::fs::read(&p).unwrap();
        let whole = bytes.len();
        // Flip a byte inside the second flush's first record body.
        bytes[first_len + 6] ^= 0xFF;
        std::fs::write(&p, &bytes).unwrap();
        let (r, notice) = HistoryStore::open(&p);
        assert_eq!(notice.as_deref(), Some(RESET_NOTICE));
        assert_eq!(r.samples().len(), 1);
        let bad = d.path().join("history-x.v1.log.bad");
        assert_eq!(std::fs::metadata(&bad).unwrap().len() as usize, whole);
    }

    fn damaged_file(p: &Path) -> Vec<u8> {
        let (mut s, _) = HistoryStore::open(p);
        s.append_sample(sample(1, 1, 2)).unwrap();
        s.flush().unwrap();
        let first_len = std::fs::metadata(p).unwrap().len() as usize;
        s.append_sample(sample(2, 2, 2)).unwrap();
        s.append_sample(sample(3, 3, 2)).unwrap();
        s.flush().unwrap();
        let mut bytes = std::fs::read(p).unwrap();
        bytes[first_len + 6] ^= 0xFF;
        std::fs::write(p, &bytes).unwrap();
        bytes
    }

    #[test]
    fn a_failed_bad_copy_leaves_the_file_whole_and_read_only() {
        let (d, p) = path();
        let bytes = damaged_file(&p);
        // Directories in every slot: the copy can't be written.
        std::fs::create_dir(d.path().join("history-x.v1.log.bad")).unwrap();
        for n in 1..BAD_KEPT {
            std::fs::create_dir(d.path().join(format!("history-x.v1.log.bad.{n}"))).unwrap();
        }
        let (mut r, notice) = HistoryStore::open(&p);
        assert_eq!(notice.as_deref(), Some(RESET_NOTICE));
        assert!(!r.is_on_disk());
        r.append_sample(sample(9, 9, 2)).unwrap();
        r.flush().unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), bytes, "never cut or written");
    }

    #[test]
    fn each_damaged_open_keeps_its_own_bad_file_up_to_a_few() {
        let (d, p) = path();
        let name = |n: usize| {
            let base = "history-x.v1.log.bad";
            d.path().join(if n == 0 {
                base.to_string()
            } else {
                format!("{base}.{n}")
            })
        };
        let mut firsts = Vec::new();
        for i in 0..(BAD_KEPT + 2) {
            std::fs::remove_file(&p).ok();
            let mut bytes = damaged_file(&p);
            // Make each round's file distinct.
            bytes.push(i as u8);
            std::fs::write(&p, &bytes).unwrap();
            if i < BAD_KEPT {
                firsts.push(bytes);
            }
            let (_r, notice) = HistoryStore::open(&p);
            assert_eq!(notice.as_deref(), Some(RESET_NOTICE));
        }
        for (n, b) in firsts.iter().enumerate().take(BAD_KEPT - 1) {
            assert_eq!(&std::fs::read(name(n)).unwrap(), b, "slot {n} kept");
        }
        assert!(!name(BAD_KEPT).exists(), "at most {BAD_KEPT} kept");
        let mode = std::fs::metadata(name(0)).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn read_only_open_never_cuts_the_file() {
        let (_d, p) = path();
        let (mut s, _) = HistoryStore::open(&p);
        s.append_sample(sample(1, 1, 2)).unwrap();
        s.append_sample(sample(2, 2, 2)).unwrap();
        s.flush().unwrap();
        let len = std::fs::metadata(&p).unwrap().len();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&p)
            .unwrap()
            .set_len(len - 3)
            .unwrap();
        let (r, notice) = HistoryStore::open_read_only(&p);
        assert!(notice.is_none());
        assert_eq!(r.samples().len(), 1);
        assert_eq!(std::fs::metadata(&p).unwrap().len(), len - 3);
    }

    #[test]
    fn a_future_version_file_is_moved_aside() {
        let (d, p) = path();
        let mut bytes = MAGIC.to_vec();
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(b"whatever");
        std::fs::write(&p, &bytes).unwrap();
        let (s, notice) = HistoryStore::open(&p);
        assert_eq!(
            notice.as_deref(),
            Some("Grain couldn't read its history and started recording again.")
        );
        assert!(s.samples().is_empty());
        assert!(!p.exists());
        assert_eq!(
            std::fs::read(d.path().join("history-x.v1.log.bad")).unwrap(),
            bytes
        );
    }

    #[test]
    fn prune_keeps_two_years_and_5000_folders() {
        let (_d, p) = path();
        let now = 1_800_000_000;
        let today = day_of(now, 0);
        let (mut s, _) = HistoryStore::open(&p);
        s.append_sample(sample(today - 731, 1, 1)).unwrap();
        s.append_sample(sample(today - 730, 2, 1)).unwrap();
        s.append_sample(sample(today, 3, 6_000)).unwrap();
        s.append_event(alert(now - 366 * DAY)).unwrap();
        s.append_event(alert(now - 10)).unwrap();
        s.flush().unwrap();
        s.prune(now).unwrap();
        assert_eq!(s.samples().len(), 2);
        assert_eq!(s.recording_since(), Some(today - 730));
        let big = &s.samples()[1];
        assert_eq!(big.folders.len(), 5_000);
        assert!(big.folders.iter().all(|(_, b)| *b >= 1_000 * 10));
        assert_eq!(s.events().len(), 1);
        let (r, _) = HistoryStore::open(&p);
        assert_eq!(r.samples(), s.samples());
        assert_eq!(r.events(), s.events());
    }

    #[test]
    fn prune_is_atomic() {
        let (d, p) = path();
        let (mut s, _) = HistoryStore::open(&p);
        s.append_sample(sample(1, 1, 2)).unwrap();
        s.flush().unwrap();
        // A crash after the temp write, before the rename: only the temp exists.
        std::fs::write(d.path().join("history-x.v1.log.tmp"), b"half a rewrite").unwrap();
        let (r, notice) = HistoryStore::open(&p);
        assert!(notice.is_none());
        assert_eq!(r.samples().len(), 1);
        // A later prune replaces the stale temp and leaves none behind.
        let (mut r, _) = HistoryStore::open(&p);
        r.prune(i64::from(1u32) * DAY).unwrap();
        assert!(!d.path().join("history-x.v1.log.tmp").exists());
        assert_eq!(HistoryStore::open(&p).0.samples().len(), 1);
    }

    #[test]
    fn a_year_of_samples_stays_under_20_mb() {
        let (_d, p) = path();
        let (mut s, _) = HistoryStore::open(&p);
        let vendors = [
            "Google",
            "Apple",
            "Adobe",
            "Microsoft",
            "JetBrains",
            "Docker",
        ];
        let kinds = [
            "Caches",
            "Application Support",
            "Containers",
            "Logs",
            "Developer",
        ];
        let mut rng = 0x2545_F491_4F6C_DD1Du64;
        let mut next = move || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };
        let base: Vec<(Arc<str>, u64)> = (0..5_000)
            .map(|i| {
                let a = next();
                let path = format!(
                    "/Users/me/Library/{}/{}/com.{}.app{}/Data/Project{}/sub{}",
                    kinds[(a % 5) as usize],
                    vendors[((a >> 8) % 6) as usize],
                    vendors[((a >> 16) % 6) as usize].to_lowercase(),
                    a % 200,
                    i,
                    (a >> 24) % 50
                );
                (Arc::from(path), (a >> 20) % 50_000_000_000)
            })
            .collect();
        for day in 0..365u32 {
            let mut folders = base.clone();
            // Most folders hold still from one day to the next.
            for f in folders.iter_mut() {
                if next() % 10 == 0 {
                    f.1 = f.1.saturating_add(next() % 1_000_000);
                }
            }
            let mut smp = sample(20_000 + day, 1, 0);
            smp.folders = folders;
            s.append_sample(smp).unwrap();
        }
        s.flush().unwrap();
        let len = std::fs::metadata(&p).unwrap().len();
        assert!(len < 20 * 1024 * 1024, "{len} bytes");
    }

    #[test]
    fn a_year_of_samples_in_memory_shares_paths() {
        let (_d, p) = path();
        let (mut s, _) = HistoryStore::open(&p);
        let distinct = 5_200;
        for day in 0..365u32 {
            // Each day builds its own strings, as `sample_from` does; 5,000
            // of the 5,200 paths are in the top list on any day.
            let mut smp = sample(day, 1, 0);
            smp.folders = (0..5_000)
                .map(|i| {
                    let n = (i + day as usize) % distinct;
                    (
                        Arc::from(format!("/Users/me/Library/Caches/f{n}")),
                        n as u64,
                    )
                })
                .collect();
            s.append_sample(smp).unwrap();
        }
        s.flush().unwrap();
        let mut ptrs = std::collections::HashSet::new();
        let mut names = std::collections::HashSet::new();
        for smp in s.samples() {
            for (path, _) in &smp.folders {
                ptrs.insert(Arc::as_ptr(path) as *const u8 as usize);
                names.insert(path.to_string());
            }
        }
        assert_eq!(ptrs.len(), names.len());
        assert_eq!(names.len(), distinct);
        // A reopened store shares them the same way.
        let (r, _) = HistoryStore::open(&p);
        let reptrs: std::collections::HashSet<usize> = r
            .samples()
            .iter()
            .flat_map(|x| {
                x.folders
                    .iter()
                    .map(|(p, _)| Arc::as_ptr(p) as *const u8 as usize)
            })
            .collect();
        assert_eq!(reptrs.len(), distinct);
    }

    #[test]
    fn file_mode_is_0600() {
        let (_d, p) = path();
        let (mut s, _) = HistoryStore::open(&p);
        s.append_sample(sample(1, 1, 1)).unwrap();
        s.flush().unwrap();
        assert_eq!(
            std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
        s.prune(DAY).unwrap();
        assert_eq!(
            std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn recording_since_is_the_first_day() {
        let (_d, p) = path();
        let (mut s, _) = HistoryStore::open(&p);
        assert_eq!(s.recording_since(), None);
        s.append_sample(sample(30, 1, 1)).unwrap();
        s.append_sample(sample(20, 1, 1)).unwrap();
        assert_eq!(s.recording_since(), Some(20));
    }

    #[test]
    fn crc32_matches_the_standard_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }
}
