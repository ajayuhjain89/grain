//! The action log, `history.jsonl`: every item Grain moved to the Trash and
//! every Put back, appended and never rewritten, so Cleanup history and Put
//! back work across launches and between the app and the CLI.
//!
//! One JSON object per line, in the order written:
//!
//! - a trash: `{"v":1,"kind":"trash","id":…,"time":…,"source":…,"original":…,"trash":…,"bytes":…,"reclaimable":…,"dev":…,"inode":…}`
//! - a Put back: `{"v":1,"kind":"put_back","ref":<id of the trash>,"time":…}`
//! - a command run: `{"v":1,"kind":"command","id":…,"time":…,"rule":…,"command":[…],"exit":…,"bytes_before":…,"bytes_after":…,"freed":…}`
//!   (spec §3.8), `freed` measured (`bytes_before - bytes_after`), 0 for a
//!   failed run. A run the user stopped (SIGTERM, then SIGKILL after 5 s)
//!   adds `"stopped":true` and keeps what it measured as `freed`: the
//!   command may have removed some items before it stopped. Lines written before `bytes_before` / `bytes_after` were
//!   added still read (without them).
//!   A command can't be undone, so Put back refuses it.
//!
//! A line without `kind` (none was ever written so, but a hand-edited or
//! early log may have them) reads as a trash.
//!
//! A path is a JSON string when it is valid UTF-8, else `{"hex":"…"}` with
//! its bytes, so every path reads back exactly. Each append is one
//! `write_all` on a file opened for appending (`O_APPEND`), then
//! `sync_data`, so two writers (the app and the CLI) never interleave their
//! lines. Lines that can't be read (a line torn by a crash, another version
//! or kind) are skipped.

use crate::error::{io_error, GrainError};
use crate::index::snapshot::unique_nanos;
use crate::Result;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};

/// The `v` of every line this version writes and reads.
const LINE_VERSION: u32 = 1;

/// An item just moved to the Trash, for [`History::append`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewEntry {
    /// The screen or rule it was cleaned from.
    pub source: String,
    /// Where it was.
    pub original: PathBuf,
    /// Where it is in the Trash.
    pub trash: PathBuf,
    /// Its allocated size.
    pub bytes: u64,
    /// What moving it freed (as `safety::Plan::reclaimable` counts it).
    pub reclaimable: u64,
    /// Device and inode it had, as `safety::recheck` verified them.
    pub dev: i32,
    pub inode: u64,
}

/// A command run, for [`History::record_command`] (spec §3.8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandRecord {
    pub rule_id: String,
    /// The tool and its arguments, as run (no shell).
    pub command: Vec<String>,
    /// The exit status; anything but 0 is a failed run.
    pub exit: i32,
    /// What the rule's items took before and after the run, measured.
    pub bytes_before: u64,
    pub bytes_after: u64,
    /// Unix seconds.
    pub time: i64,
    /// The user stopped the run before it finished.
    pub stopped: bool,
}

impl CommandRecord {
    /// What the run freed: measured, never estimated; 0 for a failed run,
    /// but what was measured for a stopped one.
    pub fn freed(&self) -> u64 {
        if self.exit == 0 || self.stopped {
            self.bytes_before.saturating_sub(self.bytes_after)
        } else {
            0
        }
    }
}

/// What a history entry records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EntryKind {
    /// Items moved to the Trash; Put back can undo it.
    Trash,
    /// A command run; it can't be undone.
    Command,
}

/// What a command entry ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandRun {
    pub rule_id: String,
    pub command: Vec<String>,
    pub exit: i32,
    /// What the tool reported before and after the run; `None` on a line
    /// written before they were recorded.
    pub bytes_before: Option<u64>,
    pub bytes_after: Option<u64>,
    /// The user stopped it before it finished.
    pub stopped: bool,
}

/// A trash or a command run as [`History::entries`] reads it back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub kind: EntryKind,
    /// 16 hex digits, unique to this trash.
    pub id: String,
    /// The `now` it was appended with.
    pub time: i64,
    pub source: String,
    pub original: PathBuf,
    pub trash: PathBuf,
    pub bytes: u64,
    pub reclaimable: u64,
    pub dev: i32,
    pub inode: u64,
    /// The `now` of its first Put back, if it was put back.
    pub put_back_at: Option<i64>,
    /// For a [`EntryKind::Command`] entry, what ran. Such an entry has the
    /// rule id as `source`, empty paths, dev and inode 0, and what the run
    /// freed as `bytes` and `reclaimable`.
    pub command: Option<CommandRun>,
}

impl HistoryEntry {
    /// Whether Put back can undo it: trashes only, never a command run.
    pub fn can_put_back(&self) -> bool {
        self.kind == EntryKind::Trash
    }
}

/// The action log at one path. Cheap: it holds only the path, and every call
/// opens the file, so any number of handles (in one process or several) can
/// share a file.
#[derive(Debug, Clone)]
pub struct History {
    path: PathBuf,
}

impl History {
    /// The log at `path` (usually [`crate::store::history_file`]). Nothing is
    /// read or created until it is used.
    pub fn open(path: impl Into<PathBuf>) -> History {
        History { path: path.into() }
    }

    /// Record `entries` as trashed at `now`, all in one write, and return
    /// them with their new ids. The file and its folder are created when
    /// missing. Nothing is written for no entries.
    pub fn append(&self, entries: &[NewEntry], now: i64) -> Result<Vec<HistoryEntry>> {
        let added: Vec<HistoryEntry> = entries
            .iter()
            .map(|e| HistoryEntry {
                kind: EntryKind::Trash,
                command: None,
                id: new_id(),
                time: now,
                source: e.source.clone(),
                original: e.original.clone(),
                trash: e.trash.clone(),
                bytes: e.bytes,
                reclaimable: e.reclaimable,
                dev: e.dev,
                inode: e.inode,
                put_back_at: None,
            })
            .collect();
        let mut lines = Vec::new();
        for e in &added {
            push_line(
                &mut lines,
                &TrashLine {
                    v: LINE_VERSION,
                    kind: "trash",
                    id: &e.id,
                    time: e.time,
                    source: &e.source,
                    original: &e.original,
                    trash: &e.trash,
                    bytes: e.bytes,
                    reclaimable: e.reclaimable,
                    dev: e.dev,
                    inode: e.inode,
                },
            )
            .map_err(|e| io_error(&self.path, e))?;
        }
        self.write_lines(lines)?;
        Ok(added)
    }

    /// Record a command run, and return it as an entry.
    pub fn record_command(&self, run: &CommandRecord) -> Result<HistoryEntry> {
        let freed = run.freed();
        let entry = HistoryEntry {
            kind: EntryKind::Command,
            id: new_id(),
            time: run.time,
            source: run.rule_id.clone(),
            original: PathBuf::new(),
            trash: PathBuf::new(),
            bytes: freed,
            reclaimable: freed,
            dev: 0,
            inode: 0,
            put_back_at: None,
            command: Some(CommandRun {
                rule_id: run.rule_id.clone(),
                command: run.command.clone(),
                exit: run.exit,
                bytes_before: Some(run.bytes_before),
                bytes_after: Some(run.bytes_after),
                stopped: run.stopped,
            }),
        };
        let mut lines = Vec::new();
        push_line(
            &mut lines,
            &CommandLine {
                v: LINE_VERSION,
                kind: "command",
                id: &entry.id,
                time: entry.time,
                rule: &run.rule_id,
                command: &run.command,
                exit: run.exit,
                bytes_before: run.bytes_before,
                bytes_after: run.bytes_after,
                freed,
                stopped: run.stopped,
            },
        )
        .map_err(|e| io_error(&self.path, e))?;
        self.write_lines(lines)?;
        Ok(entry)
    }

    /// Record that the trashes with `ids` were put back at `now`, in one
    /// write. An id with no trash in the log is written but has no effect.
    /// An id of a command run is refused ([`GrainError::Protected`], naming
    /// the id) and nothing is written: a command can't be undone.
    pub fn mark_put_back(&self, ids: &[String], now: i64) -> Result<()> {
        if !ids.is_empty() {
            let entries = self.entries()?;
            if let Some(e) = entries
                .iter()
                .find(|e| !e.can_put_back() && ids.contains(&e.id))
            {
                return Err(GrainError::Protected(PathBuf::from(&e.id)));
            }
        }
        let mut lines = Vec::new();
        for id in ids {
            push_line(
                &mut lines,
                &PutBackLine {
                    v: LINE_VERSION,
                    kind: "put_back",
                    id,
                    time: now,
                },
            )
            .map_err(|e| io_error(&self.path, e))?;
        }
        self.write_lines(lines)
    }

    /// Every trash in the log, newest (last written) first, each with the
    /// time of its first Put back. A missing file is an empty log.
    pub fn entries(&self) -> Result<Vec<HistoryEntry>> {
        let data = match fs::read(&self.path) {
            Ok(data) => data,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(io_error(&self.path, e)),
        };
        let mut trashed = Vec::new();
        let mut put_back: HashMap<String, i64> = HashMap::new();
        for line in data.split(|&b| b == b'\n') {
            match parse_line(line) {
                Some(Line::Trash(t)) if t.v == LINE_VERSION => trashed.push(HistoryEntry {
                    kind: EntryKind::Trash,
                    command: None,
                    id: t.id,
                    time: t.time,
                    source: t.source,
                    original: t.original,
                    trash: t.trash,
                    bytes: t.bytes,
                    reclaimable: t.reclaimable,
                    dev: t.dev,
                    inode: t.inode,
                    put_back_at: None,
                }),
                Some(Line::Command(c)) if c.v == LINE_VERSION => trashed.push(HistoryEntry {
                    kind: EntryKind::Command,
                    id: c.id,
                    time: c.time,
                    source: c.rule.clone(),
                    original: PathBuf::new(),
                    trash: PathBuf::new(),
                    bytes: c.freed,
                    reclaimable: c.freed,
                    dev: 0,
                    inode: 0,
                    put_back_at: None,
                    command: Some(CommandRun {
                        rule_id: c.rule,
                        command: c.command,
                        exit: c.exit,
                        bytes_before: c.bytes_before,
                        bytes_after: c.bytes_after,
                        stopped: c.stopped,
                    }),
                }),
                Some(Line::PutBack(p)) if p.v == LINE_VERSION => {
                    put_back.entry(p.id).or_insert(p.time);
                }
                // Torn, empty, or another version or kind.
                _ => {}
            }
        }
        for e in trashed.iter_mut().filter(|e| e.can_put_back()) {
            e.put_back_at = put_back.get(&e.id).copied();
        }
        trashed.reverse();
        Ok(trashed)
    }

    /// Append `lines` (whole lines, each ending in `\n`) with one `write_all`
    /// and sync them.
    fn write_lines(&self, mut lines: Vec<u8>) -> Result<()> {
        if lines.is_empty() {
            return Ok(());
        }
        let path = &self.path;
        let dir = path
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(dir).map_err(|e| io_error(dir, e))?;
        let created = fs::symlink_metadata(path).is_err();
        let mut file = OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .open(path)
            .map_err(|e| io_error(path, e))?;
        // A writer that died mid-line left no `\n`: start a new line, so the
        // torn one doesn't swallow the first of ours. The size can also catch
        // another writer's append half copied; that write still lands whole
        // before ours, and the extra `\n` only makes an empty line, which
        // reading skips.
        let len = file.metadata().map_err(|e| io_error(path, e))?.len();
        if len > 0 {
            let mut last = [0u8];
            file.read_exact_at(&mut last, len - 1)
                .map_err(|e| io_error(path, e))?;
            if last[0] != b'\n' {
                lines.insert(0, b'\n');
            }
        }
        file.write_all(&lines)
            .and_then(|()| file.sync_data())
            .map_err(|e| io_error(path, e))?;
        if created {
            // The new file's name is durable once its folder is synced.
            File::open(dir)
                .and_then(|d| d.sync_all())
                .map_err(|e| io_error(dir, e))?;
        }
        Ok(())
    }
}

/// A new id: 16 hex digits of the time in nanoseconds, made strictly
/// increasing within this process (a counter: the clock, or the last value
/// plus one when the clock hasn't moved), xor the pid rotated into the top
/// bits. Two ids from one process never collide; two processes collide only
/// if their clocks read values whose difference matches their pids' bits.
fn new_id() -> String {
    let pid = u64::from(std::process::id()).rotate_left(44);
    format!("{:016x}", unique_nanos() ^ pid)
}

/// Append `line` as JSON and a `\n`. JSON escapes control characters, so a
/// name holding a newline stays on one line.
fn push_line(out: &mut Vec<u8>, line: &impl Serialize) -> std::io::Result<()> {
    serde_json::to_writer(&mut *out, line)?;
    out.push(b'\n');
    Ok(())
}

/// A trash line as written; the fields in the documented order.
#[derive(Serialize)]
struct TrashLine<'a> {
    v: u32,
    kind: &'static str,
    id: &'a str,
    time: i64,
    source: &'a str,
    #[serde(serialize_with = "ser_path")]
    original: &'a Path,
    #[serde(serialize_with = "ser_path")]
    trash: &'a Path,
    bytes: u64,
    reclaimable: u64,
    dev: i32,
    inode: u64,
}

/// A Put back line as written.
#[derive(Serialize)]
struct PutBackLine<'a> {
    v: u32,
    kind: &'static str,
    #[serde(rename = "ref")]
    id: &'a str,
    time: i64,
}

/// A command line as written.
#[derive(Serialize)]
struct CommandLine<'a> {
    v: u32,
    kind: &'static str,
    id: &'a str,
    time: i64,
    rule: &'a str,
    command: &'a [String],
    exit: i32,
    bytes_before: u64,
    bytes_after: u64,
    freed: u64,
    #[serde(skip_serializing_if = "is_false")]
    stopped: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Any line as read.
enum Line {
    Trash(TrashIn),
    PutBack(PutBackIn),
    Command(CommandIn),
}

/// Read one line: by its `kind`, a trash when it has none. `None` for a
/// torn or empty line, another kind, or one that doesn't parse.
fn parse_line(line: &[u8]) -> Option<Line> {
    let value: serde_json::Value = serde_json::from_slice(line).ok()?;
    let kind = match value.get("kind") {
        None => "trash",
        Some(k) => k.as_str()?,
    };
    match kind {
        "trash" => serde_json::from_value(value).ok().map(Line::Trash),
        "put_back" => serde_json::from_value(value).ok().map(Line::PutBack),
        "command" => serde_json::from_value(value).ok().map(Line::Command),
        _ => None,
    }
}

#[derive(Deserialize)]
struct CommandIn {
    v: u32,
    id: String,
    time: i64,
    rule: String,
    command: Vec<String>,
    exit: i32,
    #[serde(default)]
    bytes_before: Option<u64>,
    #[serde(default)]
    bytes_after: Option<u64>,
    freed: u64,
    #[serde(default)]
    stopped: bool,
}

#[derive(Deserialize)]
struct TrashIn {
    v: u32,
    id: String,
    time: i64,
    source: String,
    #[serde(deserialize_with = "de_path")]
    original: PathBuf,
    #[serde(deserialize_with = "de_path")]
    trash: PathBuf,
    bytes: u64,
    reclaimable: u64,
    dev: i32,
    inode: u64,
}

#[derive(Deserialize)]
struct PutBackIn {
    v: u32,
    #[serde(rename = "ref")]
    id: String,
    time: i64,
}

/// A path as stored: its text, or its bytes when it isn't UTF-8.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum StoredPath {
    Text(String),
    Bytes { hex: String },
}

fn ser_path<S: Serializer>(path: &&Path, s: S) -> std::result::Result<S::Ok, S::Error> {
    match path.to_str() {
        Some(text) => s.serialize_str(text),
        None => {
            let hex = path
                .as_os_str()
                .as_bytes()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            StoredPath::Bytes { hex }.serialize(s)
        }
    }
}

fn de_path<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<PathBuf, D::Error> {
    match StoredPath::deserialize(d)? {
        StoredPath::Text(text) => Ok(PathBuf::from(text)),
        StoredPath::Bytes { hex } => {
            let digits = hex.as_bytes();
            if digits.len() % 2 != 0 {
                return Err(D::Error::custom("odd number of hex digits"));
            }
            let bytes = digits
                .chunks(2)
                .map(|pair| {
                    std::str::from_utf8(pair)
                        .ok()
                        .and_then(|p| u8::from_str_radix(p, 16).ok())
                })
                .collect::<Option<Vec<u8>>>()
                .ok_or_else(|| D::Error::custom("bad hex digit"))?;
            Ok(PathBuf::from(OsString::from_vec(bytes)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    fn entry(original: &str, bytes: u64) -> NewEntry {
        NewEntry {
            source: "Large files".into(),
            original: PathBuf::from(original),
            trash: Path::new("/Users/me/.Trash").join(Path::new(original).file_name().unwrap()),
            bytes,
            reclaimable: bytes / 2,
            dev: -7,
            inode: u64::MAX - bytes,
        }
    }

    fn matches(h: &HistoryEntry, e: &NewEntry, time: i64) -> bool {
        h.time == time
            && h.source == e.source
            && h.original == e.original
            && h.trash == e.trash
            && h.bytes == e.bytes
            && h.reclaimable == e.reclaimable
            && h.dev == e.dev
            && h.inode == e.inode
            && h.put_back_at.is_none()
    }

    fn history() -> (tempfile::TempDir, History) {
        let tmp = tempfile::tempdir().unwrap();
        let h = History::open(tmp.path().join("Grain/history.jsonl"));
        (tmp, h)
    }

    #[test]
    fn append_then_read_back_newest_first() {
        let (_tmp, h) = history();
        // No file yet: an empty history.
        assert!(h.entries().unwrap().is_empty());
        assert!(h.append(&[], 50).unwrap().is_empty());

        let first = [entry("/Users/me/a.mov", 100), entry("/Users/me/b.mov", 200)];
        let second = [entry("/Users/me/c.mov", 300)];
        let a = h.append(&first, 1_000).unwrap();
        let b = h.append(&second, 2_000).unwrap();
        assert_eq!(a.len(), 2);
        assert!(matches(&a[0], &first[0], 1_000) && matches(&a[1], &first[1], 1_000));
        assert!(matches(&b[0], &second[0], 2_000));

        let all = h.entries().unwrap();
        assert_eq!(all, vec![b[0].clone(), a[1].clone(), a[0].clone()]);
        // A second handle on the same file reads the same.
        assert_eq!(History::open(&h.path).entries().unwrap(), all);

        let ids: HashSet<_> = all.iter().map(|e| e.id.clone()).collect();
        assert_eq!(ids.len(), 3);
        for id in &ids {
            assert_eq!(id.len(), 16);
            assert!(id.bytes().all(|c| c.is_ascii_hexdigit()));
        }
    }

    #[test]
    fn ids_never_repeat_in_one_process() {
        let ids: Vec<String> = (0..10_000).map(|_| new_id()).collect();
        assert_eq!(ids.iter().collect::<HashSet<_>>().len(), ids.len());
    }

    #[test]
    fn put_back_folds_into_its_entry() {
        let (_tmp, h) = history();
        let added = h
            .append(
                &[entry("/Users/me/a.mov", 1), entry("/Users/me/b.mov", 2)],
                10,
            )
            .unwrap();
        h.mark_put_back(&[added[1].id.clone(), "0123456789abcdef".into()], 20)
            .unwrap();
        h.mark_put_back(&[], 25).unwrap();
        let all = h.entries().unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].id, added[1].id);
        assert_eq!(all[0].put_back_at, Some(20));
        assert_eq!(all[1].put_back_at, None);
        // A second put back of the same entry doesn't move the first.
        h.mark_put_back(&[added[1].id.clone()], 30).unwrap();
        assert_eq!(h.entries().unwrap()[0].put_back_at, Some(20));
    }

    #[test]
    fn lines_have_the_documented_format() {
        let (_tmp, h) = history();
        let added = h.append(&[entry("/Users/me/a.mov", 4)], 10).unwrap();
        h.mark_put_back(&[added[0].id.clone()], 20).unwrap();
        let text = std::fs::read_to_string(&h.path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(text.ends_with('\n'));
        let id = &added[0].id;
        assert_eq!(
            lines[0],
            format!(
                r#"{{"v":1,"kind":"trash","id":"{id}","time":10,"source":"Large files","original":"/Users/me/a.mov","trash":"/Users/me/.Trash/a.mov","bytes":4,"reclaimable":2,"dev":-7,"inode":{}}}"#,
                u64::MAX - 4
            )
        );
        assert_eq!(
            lines[1],
            format!(r#"{{"v":1,"kind":"put_back","ref":"{id}","time":20}}"#)
        );
    }

    #[test]
    fn torn_last_line_is_ignored() {
        let (_tmp, h) = history();
        h.append(
            &[entry("/Users/me/a.mov", 1), entry("/Users/me/b.mov", 2)],
            10,
        )
        .unwrap();
        let mut f = OpenOptions::new().append(true).open(&h.path).unwrap();
        f.write_all(br#"{"v":1,"kind":"trash","id":"00ff00ff00ff00ff","ti"#)
            .unwrap();
        drop(f);
        assert_eq!(h.entries().unwrap().len(), 2);
    }

    #[test]
    fn append_after_a_torn_line_is_kept() {
        let (_tmp, h) = history();
        h.append(&[entry("/Users/me/a.mov", 1)], 10).unwrap();
        let mut f = OpenOptions::new().append(true).open(&h.path).unwrap();
        f.write_all(br#"{"v":1,"kind":"tra"#).unwrap();
        drop(f);
        let added = h.append(&[entry("/Users/me/b.mov", 2)], 20).unwrap();
        let all = h.entries().unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0], added[0]);
        // Lines of other versions and kinds, and garbage, are skipped too.
        let mut f = OpenOptions::new().append(true).open(&h.path).unwrap();
        f.write_all(
            b"\n{\"v\":2,\"kind\":\"trash\"}\n{\"v\":1,\"kind\":\"shrink\"}\n\xff\xfe\n[]\n",
        )
        .unwrap();
        drop(f);
        assert_eq!(h.entries().unwrap(), all);
    }

    #[test]
    fn two_writers_never_interleave() {
        let (_tmp, h) = history();
        let path = h.path.clone();
        let writers: Vec<_> = (0..2)
            .map(|w| {
                let path = path.clone();
                std::thread::spawn(move || {
                    let h = History::open(path);
                    for i in 0..500u64 {
                        let mut e = entry(&format!("/Users/me/w{w}/file {i}.bin"), i);
                        e.source = format!("writer {w}");
                        h.append(&[e], i as i64).unwrap();
                    }
                })
            })
            .collect();
        for t in writers {
            t.join().unwrap();
        }
        let all = h.entries().unwrap();
        assert_eq!(all.len(), 1_000);
        // Every line whole: 1,000 trash lines, plus any empty ones the
        // torn-line guard added (see `write_lines`).
        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().filter(|l| !l.is_empty()).collect();
        assert_eq!(lines.len(), 1_000);
        assert!(lines
            .iter()
            .all(|l| matches!(parse_line(l.as_bytes()), Some(Line::Trash(_)))));
        let mut seen = HashSet::new();
        for got in &all {
            let w = got.source.strip_prefix("writer ").unwrap();
            let i = got.bytes;
            let mut want = entry(&format!("/Users/me/w{w}/file {i}.bin"), i);
            want.source = got.source.clone();
            assert!(matches(got, &want, i as i64), "{got:?}");
            assert!(seen.insert((w.to_owned(), i)));
        }
        assert_eq!(
            all.iter().map(|e| &e.id).collect::<HashSet<_>>().len(),
            1_000
        );
    }

    fn run(exit: i32, before: u64, after: u64) -> CommandRecord {
        CommandRecord {
            rule_id: "docker.unused_images".into(),
            command: vec![
                "docker".into(),
                "image".into(),
                "rm".into(),
                "sha256:aaa".into(),
            ],
            exit,
            bytes_before: before,
            bytes_after: after,
            time: 40,
            stopped: false,
        }
    }

    #[test]
    fn a_stopped_run_keeps_what_it_measured() {
        let (_tmp, h) = history();
        let stopped = CommandRecord {
            exit: -15,
            stopped: true,
            ..run(-15, 5_000, 3_000)
        };
        let e = h.record_command(&stopped).unwrap();
        assert_eq!(e.reclaimable, 2_000);
        assert!(e.command.as_ref().unwrap().stopped);
        let back = h.entries().unwrap();
        assert_eq!(back, vec![e]);
        let text = std::fs::read_to_string(&h.path).unwrap();
        assert!(text.contains(r#""freed":2000,"stopped":true}"#), "{text}");
        // A run that wasn't stopped writes no `stopped`.
        h.record_command(&run(0, 2, 1)).unwrap();
        let text = std::fs::read_to_string(&h.path).unwrap();
        assert!(!text.lines().last().unwrap().contains("stopped"));
    }

    #[test]
    fn a_command_record_round_trips_and_freed_is_measured() {
        let (_tmp, h) = history();
        let trashed = h.append(&[entry("/Users/me/a.mov", 4)], 10).unwrap();
        let ok = h.record_command(&run(0, 5_000, 1_000)).unwrap();
        assert_eq!(ok.kind, EntryKind::Command);
        assert_eq!(ok.bytes, 4_000);
        assert_eq!(ok.reclaimable, 4_000);
        // A failed run frees nothing, whatever the sizes say; so does a run
        // after which the tool reports more.
        let failed = h.record_command(&run(1, 5_000, 1_000)).unwrap();
        assert_eq!(failed.reclaimable, 0);
        let grew = h.record_command(&run(0, 1_000, 5_000)).unwrap();
        assert_eq!(grew.reclaimable, 0);

        let all = h.entries().unwrap();
        assert_eq!(all, vec![grew, failed, ok.clone(), trashed[0].clone()]);
        assert_eq!(all[3].kind, EntryKind::Trash);
        let cmd = ok.command.as_ref().unwrap();
        assert_eq!(cmd.rule_id, "docker.unused_images");
        assert_eq!(cmd.command[0], "docker");
        assert_eq!(cmd.exit, 0);
        assert_eq!(
            (cmd.bytes_before, cmd.bytes_after),
            (Some(5_000), Some(1_000))
        );
        assert_eq!(ok.time, 40);

        let text = std::fs::read_to_string(&h.path).unwrap();
        let line = text.lines().nth(1).unwrap();
        assert_eq!(
            line,
            format!(
                r#"{{"v":1,"kind":"command","id":"{}","time":40,"rule":"docker.unused_images","command":["docker","image","rm","sha256:aaa"],"exit":0,"bytes_before":5000,"bytes_after":1000,"freed":4000}}"#,
                ok.id
            )
        );
    }

    #[test]
    fn put_back_refuses_a_command_entry() {
        let (_tmp, h) = history();
        let trashed = h.append(&[entry("/Users/me/a.mov", 4)], 10).unwrap();
        let ran = h.record_command(&run(0, 2, 1)).unwrap();
        assert!(!ran.can_put_back());
        assert!(trashed[0].can_put_back());
        let err = h
            .mark_put_back(&[trashed[0].id.clone(), ran.id.clone()], 50)
            .unwrap_err();
        assert!(matches!(err, GrainError::Protected(_)), "{err:?}");
        // Nothing was written: the trash isn't put back either.
        assert!(h.entries().unwrap().iter().all(|e| e.put_back_at.is_none()));
        h.mark_put_back(std::slice::from_ref(&trashed[0].id), 60)
            .unwrap();
        assert_eq!(h.entries().unwrap()[1].put_back_at, Some(60));
    }

    #[test]
    fn old_history_lines_still_parse() {
        let (_tmp, h) = history();
        std::fs::create_dir_all(h.path.parent().unwrap()).unwrap();
        std::fs::write(
            &h.path,
            concat!(
                r#"{"v":1,"id":"00000000000000aa","time":5,"source":"Large files","original":"/Users/me/a","trash":"/Users/me/.Trash/a","bytes":7,"reclaimable":7,"dev":1,"inode":9}"#,
                "\n",
                r#"{"v":1,"kind":"trash","id":"00000000000000bb","time":6,"source":"Large files","original":"/Users/me/b","trash":"/Users/me/.Trash/b","bytes":8,"reclaimable":8,"dev":1,"inode":10}"#,
                "\n",
                // A command line from before `bytes_before` / `bytes_after`.
                r#"{"v":1,"kind":"command","id":"00000000000000cc","time":7,"rule":"docker.build_cache","command":["docker","builder","prune","--force"],"exit":0,"freed":900}"#,
                "\n",
            ),
        )
        .unwrap();
        let all = h.entries().unwrap();
        assert_eq!(all.len(), 3);
        let old = &all[0];
        assert_eq!(old.kind, EntryKind::Command);
        assert_eq!(old.reclaimable, 900);
        let run = old.command.as_ref().unwrap();
        assert_eq!((run.bytes_before, run.bytes_after), (None, None));
        assert!(all[1..]
            .iter()
            .all(|e| e.kind == EntryKind::Trash && e.command.is_none()));
        assert_eq!(all[2].id, "00000000000000aa");
        assert_eq!(all[2].bytes, 7);
    }

    #[test]
    fn odd_paths_round_trip() {
        let (_tmp, h) = history();
        let long = format!("{}a", "é".repeat(127));
        assert_eq!(long.len(), 255);
        let non_utf8 = PathBuf::from(OsStr::from_bytes(b"/Users/me/bad \xff\xfe.mov"));
        let mut odd = vec![
            entry("/Users/me/a\nb.mov", 1),
            entry("/Users/me/émoji 🚀", 2),
            entry(&format!("/Users/me/{long}"), 3),
            entry("/Users/me/quote\" back\\slash\ttab", 4),
        ];
        let mut e = entry("/Users/me/x", 5);
        e.original = non_utf8.clone();
        e.trash = PathBuf::from(OsStr::from_bytes(b"/Users/me/.Trash/bad \xff\xfe.mov"));
        odd.push(e);
        let added = h.append(&odd, 10).unwrap();
        // One line per entry, whatever the names hold.
        let raw = std::fs::read(&h.path).unwrap();
        assert_eq!(raw.iter().filter(|&&b| b == b'\n').count(), odd.len());

        let mut all = h.entries().unwrap();
        all.reverse();
        assert_eq!(all, added);
        for (got, want) in all.iter().zip(&odd) {
            assert!(matches(got, want, 10), "{got:?}");
        }
        assert_eq!(all[2].original.file_name().unwrap().len(), 255);
        assert_eq!(all[4].original, non_utf8);
    }
}
