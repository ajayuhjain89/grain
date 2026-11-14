//! The feature store: what Grain knows about each user file, kept between
//! launches (spec §6.1).
//!
//! Stored at `<support dir>/relevance.v1.bin`: the magic `GRLV`, a format
//! version (`u16`, little endian), the judging stamp (`u64`, little endian:
//! `sensitive::judging_stamp`, the term lists and rules the content was
//! judged under; when it differs, what was read inside files is dropped and
//! read again), then the features encoded with `bincode` and compressed
//! with `zstd` (the snapshot's encoding). The file is written
//! to a temp file with mode `0o600` and renamed into place, so a crash leaves
//! either the old file or the new one.
//!
//! A file is keyed by [`FileKey`] `(dev, inode, mtime, size)`: a file that is
//! edited gets a new key, so what was read from it before (its [`Content`])
//! no longer applies, and it is read again. The store holds one entry per
//! `(dev, inode)`, the newest put.
//!
//! **No extracted text, ever.** [`TextHits`] holds categories, not the words
//! or numbers that matched; [`Meta`] holds flags, tags and a camera make.
//!
//! A file that can't be decoded (damaged, another version) is moved aside to
//! `relevance.v1.bin.bad`, and the store starts empty with a one-time notice
//! (the pattern of `overrides`). It is rebuilt by the next collection pass.

use crate::error::{io_error, Result};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// The store's file name in the support folder.
pub const FILE: &str = "relevance.v1.bin";
const MAGIC: &[u8; 4] = b"GRLV";
/// 2: `Usage::fallback` (2026-11-14). 3: `Content::archive` replaces the
/// names inside a zip, `Content::partial`, term counts, and the judging
/// stamp in the header (final review fix pass, 2026-11-14). An older store
/// is dropped quietly and rebuilt by the next pass.
const VERSION: u16 = 3;
const ZSTD_LEVEL: i32 = 3;
/// The file mode: only this user reads it.
const MODE: u32 = 0o600;

/// One version of one file: a changed mtime or size is a new key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct FileKey {
    pub dev: u64,
    pub inode: u64,
    /// Modification time, Unix seconds.
    pub mtime: i64,
    /// Logical size in bytes.
    pub size: u64,
}

/// Spotlight's usage signals for a file, as Spotlight gave them. `None` and
/// empty mean "Spotlight doesn't say", never "unused" (spec §2). Impossible
/// dates are kept as given and judged by `baseline`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    /// `kMDItemLastUsedDate`, Unix seconds.
    pub last_used: Option<i64>,
    /// `kMDItemUseCount`.
    pub use_count: Option<u32>,
    /// `kMDItemUsedDates`, Unix seconds (Spotlight keeps one per day).
    pub used_dates: Vec<i64>,
    /// `kMDItemDateAdded`, Unix seconds.
    pub date_added: Option<i64>,
    /// The download URL (first of `kMDItemWhereFroms`).
    pub where_from: Option<String>,
    /// Read from the file itself because Spotlight indexing is off (user
    /// decision, 2026-11-14): `last_used` is the file's own last-opened
    /// date (`com.apple.lastuseddate#PS`) and `date_added` its creation
    /// time; there is no use count and no per-day history. Such evidence is
    /// at most Medium (spec §6.2).
    pub fallback: bool,
}

/// Cheap metadata, from pass 1 (Spotlight) and merged from pass 2 (ImageIO).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meta {
    /// The uniform type identifier (`public.png`, `com.adobe.pdf`); empty
    /// when unknown.
    pub content_type: String,
    /// `kMDItemIsScreenCapture`.
    pub is_screen_capture: bool,
    /// Finder tags (`kMDItemUserTags`).
    pub tags: Vec<String>,
    /// The camera or phone that made it (EXIF / QuickTime make).
    pub camera_make: Option<String>,
    /// Made by an AI model: IPTC `DigitalSourceType` = trained algorithmic
    /// media, a C2PA manifest, or a known AI name pattern.
    pub ai_source: bool,
    /// An iCloud placeholder that isn't downloaded.
    pub dataless: bool,
    /// In an iCloud-synced folder: moving it to the Trash removes it from
    /// the user's other devices too.
    pub icloud: bool,
}

/// What can make a file sensitive or personal (spec §6.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum SensitiveCategory {
    Identity,
    Financial,
    Medical,
    Legal,
    EducationWork,
    Credentials,
    Communication,
    PersonalMedia,
    /// Personal, but no one category is clear (final review I2, I3): weak
    /// terms of two categories, or a photo of a document with no telling
    /// text. "Looks like it holds personal details".
    Other,
}

/// Which categories a text hit, and how. Categories only: never the text,
/// the matched words or the numbers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextHits {
    /// A number of that category that passed its checksum (Luhn, mod-97,
    /// Verhoeff).
    pub validated: Vec<SensitiveCategory>,
    /// A number with the right format but no checksum to test, and whether a
    /// term of its category was nearby.
    pub format_only: Vec<(SensitiveCategory, bool)>,
    /// A strong term of that category, once per use (up to 20 per
    /// category): the counts choose the label.
    pub strong_terms: Vec<SensitiveCategory>,
    /// A weak term of that category, once per use (up to 20 per category).
    pub weak_terms: Vec<SensitiveCategory>,
}

/// What Vision found in an image (or a scanned PDF's first page).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisionResult {
    /// A photo of a document or card.
    pub document: bool,
    pub faces: u32,
    /// Hits in the text Vision recognised.
    pub text_hits: TextHits,
}

/// What the names inside a `.zip` say, worked out when they arrive
/// (`sensitive::archive_summary`). The names themselves are never kept
/// (final review I9: they are content read from the file).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveSummary {
    /// A name says it is protected: sensitive (`true`) or maybe, and the
    /// category.
    pub verdict: Option<(bool, SensitiveCategory)>,
    /// It holds files whose contents Grain didn't read (documents,
    /// pictures, videos, archives, text-like files).
    pub unread_inside: bool,
}

/// What pass 2 read from inside a file. `None` fields were not read.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Content {
    pub text_hits: Option<TextHits>,
    pub vision: Option<VisionResult>,
    /// What a `.zip`'s file list says (never the names).
    pub archive: Option<ArchiveSummary>,
    /// Only part of what the file needs was read (a PDF with more scanned
    /// pages than Vision reads: final review C1). Unless what was read
    /// protects it, such a file is unknown, never "not sensitive".
    pub partial: bool,
    /// False when the file couldn't be read (encrypted, corrupt, a format
    /// Grain can't open): such a file is never suggested.
    pub readable: bool,
    /// The camera make ImageIO read (EXIF / QuickTime); merged into
    /// [`Meta::camera_make`] by [`FeatureStore::put_content`].
    pub camera_make: Option<String>,
    /// ImageIO found AI provenance (IPTC `DigitalSourceType`, C2PA); merged
    /// into [`Meta::ai_source`].
    pub ai_source: bool,
}

/// Everything Grain keeps about one file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileFeatures {
    pub key: FileKey,
    /// The display path.
    pub path: String,
    /// The file name.
    pub name: String,
    pub usage: Usage,
    pub meta: Meta,
    /// `None` until pass 2 has read the file.
    pub content: Option<Content>,
}

#[derive(Serialize, Deserialize)]
struct Payload {
    files: Vec<FileFeatures>,
}

/// The features of every user file Grain has collected, by [`FileKey`].
#[derive(Debug, Default, Clone)]
pub struct FeatureStore {
    dir: PathBuf,
    files: HashMap<FileKey, FileFeatures>,
    /// inode → the one key held for each file with that inode (one per
    /// device, almost always just one).
    by_inode: HashMap<u64, Vec<FileKey>>,
}

impl FeatureStore {
    /// An empty store that saves into `dir`.
    pub fn empty(dir: &Path) -> FeatureStore {
        FeatureStore {
            dir: dir.to_path_buf(),
            ..FeatureStore::default()
        }
    }

    /// Load `dir/relevance.v1.bin`. A missing file gives an empty store. A
    /// file that can't be read gives an empty store and a notice; one that
    /// can't be decoded is first moved aside to `relevance.v1.bin.bad`.
    pub fn load(dir: &Path) -> (FeatureStore, Option<String>) {
        let mut store = FeatureStore::empty(dir);
        let path = dir.join(FILE);
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (store, None),
            Err(e) => {
                return (
                    store,
                    Some(format!(
                        "Grain couldn't read what it learned about your files ({e}), so it is learning again."
                    )),
                )
            }
        };
        if older_version(&bytes) {
            return (store, None);
        }
        let Some((stamp, payload)) = decode(&bytes) else {
            let bad = dir.join(format!("{FILE}.bad"));
            let moved = std::fs::rename(&path, &bad).is_ok();
            let notice = if moved {
                format!(
                    "What Grain learned about your files was damaged, so it is learning again. The old file is at {}.",
                    bad.display()
                )
            } else {
                "What Grain learned about your files was damaged, so it is learning again."
                    .to_string()
            };
            return (store, Some(notice));
        };
        // Read under other term lists or judging rules: what was found
        // inside the files is read again (final review M7); usage stays.
        let fresh = stamp == super::sensitive::judging_stamp();
        for mut f in payload.files {
            if !fresh {
                f.content = None;
            }
            store.put(f);
        }
        (store, None)
    }

    /// Add or replace a file's features. Any older version of the same file
    /// (same dev and inode, another mtime or size) is dropped with what was
    /// read from it.
    pub fn put(&mut self, f: FileFeatures) {
        let keys = self.by_inode.entry(f.key.inode).or_default();
        match keys.iter_mut().find(|k| k.dev == f.key.dev) {
            Some(old) if *old != f.key => {
                self.files.remove(old);
                *old = f.key;
            }
            Some(_) => {}
            None => keys.push(f.key),
        }
        self.files.insert(f.key, f);
    }

    /// Record what pass 2 read from the file at `key`, and merge ImageIO's
    /// camera make and AI provenance into its [`Meta`]. Returns false (and
    /// does nothing) when the store has no such key: the file changed or
    /// went away since it was asked for, so the result is stale.
    pub fn put_content(&mut self, key: &FileKey, c: Content) -> bool {
        let Some(f) = self.files.get_mut(key) else {
            return false;
        };
        if let Some(make) = c.camera_make.as_ref().filter(|m| !m.trim().is_empty()) {
            f.meta.camera_make = Some(make.clone());
        }
        f.meta.ai_source |= c.ai_source;
        f.content = Some(c);
        true
    }

    /// The features at exactly `key`.
    pub fn get(&self, key: &FileKey) -> Option<&FileFeatures> {
        self.files.get(key)
    }

    /// The features of a live index node, matched by `(inode, mtime, size)`
    /// (the index stores no device). `None` when the store's version of that
    /// inode has another mtime or size: the file changed since it was
    /// collected, and is ignored until it is collected again.
    pub fn find_live(&self, inode: u64, mtime: i64, size: u64) -> Option<&FileFeatures> {
        self.by_inode
            .get(&inode)?
            .iter()
            .find(|k| k.mtime == mtime && k.size == size)
            .and_then(|k| self.files.get(k))
    }

    /// Drop every file whose key isn't in `live` (deleted or changed).
    pub fn retain_live(&mut self, live: &HashSet<FileKey>) {
        self.files.retain(|k, _| live.contains(k));
        self.by_inode.retain(|_, keys| {
            keys.retain(|k| live.contains(k));
            !keys.is_empty()
        });
    }

    /// Every file's features, in no particular order.
    pub fn iter(&self) -> impl Iterator<Item = &FileFeatures> {
        self.files.values()
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Write the store: a temp file with mode `0o600`, synced, then renamed
    /// over `relevance.v1.bin`.
    pub fn save(&self) -> Result<()> {
        let path = self.dir.join(FILE);
        let tmp = self.dir.join(format!("{FILE}.tmp"));
        let bytes = self.encode().map_err(|e| io_error(&path, e))?;
        std::fs::create_dir_all(&self.dir).map_err(|e| io_error(&self.dir, e))?;
        // A leftover temp from an interrupted save is ours to replace.
        let _ = std::fs::remove_file(&tmp);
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
        }
        result
    }

    fn encode(&self) -> std::io::Result<Vec<u8>> {
        let mut files: Vec<&FileFeatures> = self.files.values().collect();
        files.sort_by_key(|f| f.key);
        #[derive(Serialize)]
        struct PayloadRef<'a> {
            files: Vec<&'a FileFeatures>,
        }
        let body = bincode::serialize(&PayloadRef { files }).map_err(std::io::Error::other)?;
        let mut out = Vec::with_capacity(body.len() / 4 + 8);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&super::sensitive::judging_stamp().to_le_bytes());
        out.extend(zstd::encode_all(body.as_slice(), ZSTD_LEVEL)?);
        Ok(out)
    }
}

/// A store file of ours from an earlier format version: not damaged, just
/// old. It is replaced at the next save.
fn older_version(bytes: &[u8]) -> bool {
    bytes
        .strip_prefix(MAGIC.as_slice())
        .and_then(|rest| rest.first_chunk::<2>())
        .is_some_and(|v| u16::from_le_bytes(*v) < VERSION)
}

/// The judging stamp and payload of a store file, or `None` when it isn't
/// one of ours in this version, or is damaged.
fn decode(bytes: &[u8]) -> Option<(u64, Payload)> {
    let rest = bytes.strip_prefix(MAGIC.as_slice())?;
    let (version, rest) = rest.split_first_chunk::<2>()?;
    if u16::from_le_bytes(*version) != VERSION {
        return None;
    }
    let (stamp, body) = rest.split_first_chunk::<8>()?;
    let raw = zstd::decode_all(body).ok()?;
    let payload: Payload = bincode::deserialize(&raw).ok()?;
    // Trailing bytes mean the file isn't what it says it is.
    let used = bincode::serialized_size(&payload).ok()?;
    (used == raw.len() as u64).then_some((u64::from_le_bytes(*stamp), payload))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(inode: u64, mtime: i64, size: u64) -> FileKey {
        FileKey {
            dev: 16_777_230,
            inode,
            mtime,
            size,
        }
    }

    fn hits() -> TextHits {
        TextHits {
            validated: vec![SensitiveCategory::Financial],
            format_only: vec![(SensitiveCategory::Identity, true)],
            strong_terms: vec![SensitiveCategory::Medical, SensitiveCategory::Legal],
            weak_terms: vec![SensitiveCategory::EducationWork],
        }
    }

    fn full(inode: u64) -> FileFeatures {
        FileFeatures {
            key: key(inode, 1_700_000_000, 4096),
            path: format!("/Users/me/Documents/Screenshot {inode}.png"),
            name: format!("Screenshot {inode}.png"),
            usage: Usage {
                last_used: Some(1_700_100_000),
                use_count: Some(3),
                used_dates: vec![1_700_000_000, 1_700_086_400],
                date_added: Some(1_699_000_000),
                where_from: Some("https://example.com/a.png".into()),
                fallback: true,
            },
            meta: Meta {
                content_type: "public.png".into(),
                is_screen_capture: true,
                tags: vec!["Red".into()],
                camera_make: Some("Apple".into()),
                ai_source: true,
                dataless: true,
                icloud: true,
            },
            content: Some(Content {
                text_hits: Some(hits()),
                vision: Some(VisionResult {
                    document: true,
                    faces: 2,
                    text_hits: hits(),
                }),
                archive: Some(ArchiveSummary {
                    verdict: Some((false, SensitiveCategory::PersonalMedia)),
                    unread_inside: true,
                }),
                partial: true,
                readable: true,
                camera_make: Some("Apple".into()),
                ai_source: true,
            }),
        }
    }

    #[test]
    fn round_trip_keeps_every_field() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = FeatureStore::empty(dir.path());
        s.put(full(7));
        s.put(full(8));
        s.save().unwrap();
        let (back, notice) = FeatureStore::load(dir.path());
        assert!(notice.is_none());
        assert_eq!(back.len(), 2);
        assert_eq!(back.get(&full(7).key), Some(&full(7)));
        assert_eq!(back.get(&full(8).key), Some(&full(8)));
    }

    #[test]
    fn a_changed_mtime_or_size_is_a_new_key() {
        let mut s = FeatureStore::empty(Path::new("/nonexistent"));
        let old = full(7);
        s.put(old.clone());
        for new_key in [
            key(7, old.key.mtime + 60, 4096),
            key(7, old.key.mtime, 5000),
        ] {
            let mut new = old.clone();
            new.key = new_key;
            new.content = None;
            s.put(new);
            // What was read from the old version doesn't carry over.
            assert_eq!(s.get(&new_key).unwrap().content, None);
            // The old version is gone; content for it is stale.
            assert!(s.get(&old.key).is_none());
            assert!(!s.put_content(&old.key, Content::default()));
            assert_eq!(s.len(), 1);
            assert!(s.find_live(7, old.key.mtime, old.key.size).is_none());
            assert!(s.find_live(7, new_key.mtime, new_key.size).is_some());
        }
    }

    #[test]
    fn put_content_merges_imageio_metadata() {
        let mut s = FeatureStore::empty(Path::new("/nonexistent"));
        let mut f = full(9);
        f.meta.camera_make = None;
        f.meta.ai_source = false;
        f.content = None;
        s.put(f.clone());
        let c = Content {
            readable: true,
            camera_make: Some("Canon".into()),
            ai_source: true,
            ..Content::default()
        };
        assert!(s.put_content(&f.key, c.clone()));
        let got = s.get(&f.key).unwrap();
        assert_eq!(got.meta.camera_make.as_deref(), Some("Canon"));
        assert!(got.meta.ai_source);
        assert_eq!(got.content.as_ref(), Some(&c));
        // A later read without them doesn't erase what was found.
        assert!(s.put_content(&f.key, Content::default()));
        let got = s.get(&f.key).unwrap();
        assert_eq!(got.meta.camera_make.as_deref(), Some("Canon"));
        assert!(got.meta.ai_source);
    }

    #[test]
    fn retain_live_drops_deleted_files() {
        let mut s = FeatureStore::empty(Path::new("/nonexistent"));
        s.put(full(1));
        s.put(full(2));
        s.put(full(3));
        let live: HashSet<FileKey> = [full(1).key, full(3).key].into_iter().collect();
        s.retain_live(&live);
        assert_eq!(s.len(), 2);
        assert!(s.get(&full(2).key).is_none());
        assert!(s.get(&full(1).key).is_some());
        // A file put again after being dropped is a fresh entry.
        s.put(full(2));
        assert_eq!(s.len(), 3);
    }

    #[test]
    fn the_file_is_0600_and_atomic() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = FeatureStore::empty(dir.path());
        s.put(full(1));
        s.save().unwrap();
        let path = dir.path().join(FILE);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert!(!dir.path().join(format!("{FILE}.tmp")).exists());
        // A leftover temp from an interrupted save is replaced, and the old
        // file stays whole until the rename.
        std::fs::write(dir.path().join(format!("{FILE}.tmp")), b"half").unwrap();
        s.put(full(2));
        s.save().unwrap();
        let (back, notice) = FeatureStore::load(dir.path());
        assert!(notice.is_none());
        assert_eq!(back.len(), 2);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert!(!dir.path().join(format!("{FILE}.tmp")).exists());
    }

    #[test]
    fn a_bad_file_is_moved_aside() {
        for bad in [
            b"not a store".to_vec(),
            [MAGIC.as_slice(), &(VERSION + 1).to_le_bytes(), b"x"].concat(),
            [MAGIC.as_slice(), &VERSION.to_le_bytes(), b"garbage"].concat(),
        ] {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join(FILE), &bad).unwrap();
            let (s, notice) = FeatureStore::load(dir.path());
            assert!(s.is_empty());
            assert!(notice.unwrap().contains("damaged"));
            assert!(!dir.path().join(FILE).exists());
            assert_eq!(
                std::fs::read(dir.path().join(format!("{FILE}.bad"))).unwrap(),
                bad
            );
            // The next load is quiet: the notice is one-time.
            assert!(FeatureStore::load(dir.path()).1.is_none());
        }
    }

    #[test]
    fn an_older_version_starts_empty_quietly() {
        // Version 1 had no `Usage::fallback`, version 2 kept zip member
        // names: not damaged, just old. The next pass rebuilds it, so no
        // notice and nothing moved aside.
        for v in [1u16, 2] {
            let dir = tempfile::tempdir().unwrap();
            let old = [MAGIC.as_slice(), &v.to_le_bytes(), b"anything"].concat();
            std::fs::write(dir.path().join(FILE), &old).unwrap();
            let (s, notice) = FeatureStore::load(dir.path());
            assert!(s.is_empty());
            assert!(notice.is_none());
            assert!(!dir.path().join(format!("{FILE}.bad")).exists());
        }
    }

    #[test]
    fn another_judging_stamp_drops_what_was_read_and_keeps_usage() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = FeatureStore::empty(dir.path());
        s.put(full(1));
        s.save().unwrap();
        // The same store saved under other term lists or rules.
        let path = dir.path().join(FILE);
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[6] ^= 0xff;
        std::fs::write(&path, &bytes).unwrap();
        let (back, notice) = FeatureStore::load(dir.path());
        assert!(notice.is_none());
        let got = back.get(&full(1).key).unwrap();
        assert_eq!(got.content, None);
        assert_eq!(got.usage, full(1).usage);
        assert_eq!(got.meta, full(1).meta);
    }

    #[test]
    fn a_truncated_file_is_moved_aside() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = FeatureStore::empty(dir.path());
        s.put(full(1));
        s.save().unwrap();
        let path = dir.path().join(FILE);
        let bytes = std::fs::read(&path).unwrap();
        std::fs::write(&path, &bytes[..bytes.len() - 5]).unwrap();
        let (s, notice) = FeatureStore::load(dir.path());
        assert!(s.is_empty());
        assert!(notice.is_some());
    }

    #[test]
    fn no_text_is_ever_stored() {
        const PHRASE: &str = "ZEBRA-PHRASE-7781";
        let text = format!("Statement for account 12345 {PHRASE} total due");
        // What pass 2 keeps from that text: categories only.
        let from_text = TextHits {
            weak_terms: vec![SensitiveCategory::Financial],
            ..TextHits::default()
        };
        assert!(text.contains(PHRASE));
        let dir = tempfile::tempdir().unwrap();
        let mut s = FeatureStore::empty(dir.path());
        let mut f = full(1);
        f.content = Some(Content {
            text_hits: Some(from_text.clone()),
            vision: Some(VisionResult {
                document: true,
                faces: 0,
                text_hits: from_text,
            }),
            archive: None,
            partial: false,
            readable: true,
            camera_make: None,
            ai_source: false,
        });
        s.put(f.clone());
        s.save().unwrap();
        let raw = std::fs::read(dir.path().join(FILE)).unwrap();
        let decoded = zstd::decode_all(&raw[14..]).unwrap();
        for bytes in [&raw, &decoded] {
            assert!(!bytes.windows(PHRASE.len()).any(|w| w == PHRASE.as_bytes()));
        }
        // The check can see strings: the path is there in the decoded body.
        assert!(decoded
            .windows(f.path.len())
            .any(|w| w == f.path.as_bytes()));
    }
}
