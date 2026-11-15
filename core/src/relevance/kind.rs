//! What kind of file it is, whether it still has the name it came with, and
//! which files smart suggestions look at at all (spec §3, §6.1, §6.2).
//!
//! - [`kind_of`]: the kind group baselines are learned per.
//! - [`has_default_name`] / [`is_renamed`]: a screenshot still called
//!   `Screenshot 2026-…` was never touched; one the user renamed was.
//! - [`Scope`]: the user's own files: the home folder minus `~/Library`,
//!   hidden folders, the Photos library, packages' insides, code projects,
//!   notes vaults and anything protected. Editors and note apps don't record
//!   use in Spotlight, so files there would wrongly read as "never opened".

use super::features::FileFeatures;
use crate::classify::Category;
use crate::index::{flags, Index};
use crate::safety::Protection;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// The kind groups baselines are learned per (spec §6.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum KindGroup {
    Screenshots,
    ScreenRecordings,
    AiImages,
    CameraPhotos,
    OtherImages,
    Videos,
    Documents,
    Spreadsheets,
    Presentations,
    Archives,
    Installers,
    Audio,
    Other,
}

impl KindGroup {
    /// Every group, in declaration order.
    pub const ALL: [KindGroup; 13] = [
        KindGroup::Screenshots,
        KindGroup::ScreenRecordings,
        KindGroup::AiImages,
        KindGroup::CameraPhotos,
        KindGroup::OtherImages,
        KindGroup::Videos,
        KindGroup::Documents,
        KindGroup::Spreadsheets,
        KindGroup::Presentations,
        KindGroup::Archives,
        KindGroup::Installers,
        KindGroup::Audio,
        KindGroup::Other,
    ];

    /// The plural the reasons use: "You usually stop opening <plural> …".
    pub fn plural(self) -> &'static str {
        match self {
            KindGroup::Screenshots => "screenshots",
            KindGroup::ScreenRecordings => "screen recordings",
            KindGroup::AiImages => "AI images",
            KindGroup::CameraPhotos => "camera photos",
            KindGroup::OtherImages => "images",
            KindGroup::Videos => "videos",
            KindGroup::Documents => "documents",
            KindGroup::Spreadsheets => "spreadsheets",
            KindGroup::Presentations => "presentations",
            KindGroup::Archives => "archives",
            KindGroup::Installers => "installers",
            KindGroup::Audio => "audio files",
            KindGroup::Other => "files",
        }
    }
}

/// The broad type of a file, before screenshots, AI images and camera
/// photos are told apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Base {
    Image,
    Movie,
    Document,
    Spreadsheet,
    Presentation,
    Archive,
    Installer,
    Audio,
    Other,
}

fn base_by_ext(name: &str) -> Base {
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return Base::Other;
    };
    if stem.is_empty() {
        return Base::Other;
    }
    match ext.to_ascii_lowercase().as_str() {
        "png" | "jpg" | "jpeg" | "heic" | "heif" | "gif" | "tif" | "tiff" | "bmp" | "webp"
        | "avif" | "dng" | "cr2" | "cr3" | "nef" | "arw" | "raf" | "orf" | "rw2" => Base::Image,
        "mov" | "mp4" | "m4v" | "avi" | "mkv" | "webm" | "3gp" | "mpg" | "mpeg" | "wmv" => {
            Base::Movie
        }
        "pdf" | "rtf" | "rtfd" | "doc" | "docx" | "odt" | "pages" | "txt" | "md" | "epub" => {
            Base::Document
        }
        "xls" | "xlsx" | "numbers" | "csv" | "tsv" | "ods" => Base::Spreadsheet,
        "ppt" | "pptx" | "key" | "odp" => Base::Presentation,
        "zip" | "rar" | "7z" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst" => Base::Archive,
        "dmg" | "pkg" | "mpkg" | "iso" => Base::Installer,
        "mp3" | "m4a" | "wav" | "aif" | "aiff" | "flac" | "aac" | "ogg" | "opus" | "caf" => {
            Base::Audio
        }
        _ => Base::Other,
    }
}

fn base_by_type(uti: &str) -> Base {
    match uti {
        "public.png"
        | "public.jpeg"
        | "public.heic"
        | "public.heif"
        | "public.tiff"
        | "com.compuserve.gif"
        | "com.microsoft.bmp"
        | "org.webmproject.webp"
        | "public.avif"
        | "public.image"
        | "public.camera-raw-image" => Base::Image,
        "public.movie"
        | "com.apple.quicktime-movie"
        | "public.mpeg-4"
        | "public.avi"
        | "public.mpeg"
        | "com.apple.m4v-video"
        | "org.matroska.mkv"
        | "org.webmproject.webm"
        | "public.3gpp" => Base::Movie,
        "com.adobe.pdf"
        | "public.rtf"
        | "com.apple.rtfd"
        | "public.plain-text"
        | "public.utf8-plain-text"
        | "net.daringfireball.markdown"
        | "com.microsoft.word.doc"
        | "org.openxmlformats.wordprocessingml.document"
        | "org.oasis-open.opendocument.text"
        | "com.apple.iwork.pages.pages"
        | "com.apple.iwork.pages.sffpages"
        | "org.idpf.epub-container" => Base::Document,
        "com.microsoft.excel.xls"
        | "org.openxmlformats.spreadsheetml.sheet"
        | "com.apple.iwork.numbers.numbers"
        | "com.apple.iwork.numbers.sffnumbers"
        | "public.comma-separated-values-text"
        | "org.oasis-open.opendocument.spreadsheet" => Base::Spreadsheet,
        "com.microsoft.powerpoint.ppt"
        | "org.openxmlformats.presentationml.presentation"
        | "com.apple.iwork.keynote.key"
        | "com.apple.iwork.keynote.sffkey"
        | "org.oasis-open.opendocument.presentation" => Base::Presentation,
        "public.zip-archive"
        | "com.rarlab.rar-archive"
        | "org.7-zip.7-zip-archive"
        | "public.tar-archive"
        | "org.gnu.gnu-zip-archive"
        | "public.bzip2-archive"
        | "org.tukaani.xz-archive" => Base::Archive,
        "com.apple.disk-image-udif"
        | "com.apple.disk-image"
        | "public.iso-image"
        | "com.apple.installer-package-archive"
        | "com.apple.installer-package" => Base::Installer,
        "public.mp3"
        | "com.apple.m4a-audio"
        | "public.aiff-audio"
        | "public.aifc-audio"
        | "com.microsoft.waveform-audio"
        | "public.audio"
        | "org.xiph.flac"
        | "public.aac-audio"
        | "com.apple.coreaudio-format" => Base::Audio,
        t if t.ends_with("raw-image") => Base::Image,
        _ => Base::Other,
    }
}

/// The type by file extension, else by the type identifier.
fn base_of(f: &FileFeatures) -> Base {
    match base_by_ext(&f.name) {
        Base::Other => base_by_type(&f.meta.content_type),
        b => b,
    }
}

/// The kind group of a file. A screen capture is a screenshot (image) or a
/// screen recording (movie); an image is an AI image when its metadata or
/// its name says so, a camera photo when it has a camera make, else other.
pub fn kind_of(f: &FileFeatures) -> KindGroup {
    let base = base_of(f);
    match base {
        Base::Image if f.meta.is_screen_capture => KindGroup::Screenshots,
        Base::Movie if f.meta.is_screen_capture => KindGroup::ScreenRecordings,
        Base::Image if f.meta.ai_source || ai_name(&f.name) => KindGroup::AiImages,
        Base::Image if has_camera(f) => KindGroup::CameraPhotos,
        Base::Image => KindGroup::OtherImages,
        Base::Movie => KindGroup::Videos,
        Base::Document => KindGroup::Documents,
        Base::Spreadsheet => KindGroup::Spreadsheets,
        Base::Presentation => KindGroup::Presentations,
        Base::Archive => KindGroup::Archives,
        Base::Installer => KindGroup::Installers,
        Base::Audio => KindGroup::Audio,
        Base::Other => KindGroup::Other,
    }
}

fn has_camera(f: &FileFeatures) -> bool {
    f.meta
        .camera_make
        .as_deref()
        .is_some_and(|m| !m.trim().is_empty())
}

/// The names AI image tools give their downloads.
fn ai_name(name: &str) -> bool {
    name.starts_with("ChatGPT Image ")
        || name.starts_with("DALL·E ")
        || name.starts_with("DALL-E ")
        || name.starts_with("Gemini_Generated_Image_")
}

/// `IMG_` and four digits: a phone or camera's own name.
fn camera_name(name: &str) -> bool {
    name.strip_prefix("IMG_")
        .is_some_and(|rest| rest.len() >= 4 && rest.as_bytes()[..4].iter().all(u8::is_ascii_digit))
}

/// The name a file was given where it was made: macOS's screenshot and
/// screen recording names, a camera's `IMG_####`, AI tools' names, or the
/// file name at the end of its download URL.
pub fn has_default_name(f: &FileFeatures) -> bool {
    let name = f.name.as_str();
    name.starts_with("Screenshot ")
        || name.starts_with("Screen Shot ")
        || name.starts_with("Screen Recording ")
        || camera_name(name)
        || ai_name(name)
        || url_name(f).is_some_and(|u| same_download_name(&u, name))
}

/// Whether the file is of a kind with a known default name and no longer
/// has it: the user renamed it (ruling F5). Files of other kinds are never
/// "renamed": there is nothing to compare with.
pub fn is_renamed(f: &FileFeatures) -> bool {
    let known = matches!(
        kind_of(f),
        KindGroup::Screenshots
            | KindGroup::ScreenRecordings
            | KindGroup::AiImages
            | KindGroup::CameraPhotos
    ) || url_name(f).is_some();
    known && !has_default_name(f)
}

/// The file name at the end of the download URL, percent-decoded, when it
/// looks like a file name (has an extension). A URL ending in `download` or
/// `?id=3` names no file, so the download's default name is unknown.
/// What Grain keeps of a download URL (final review M4): its scheme, host
/// and last path component, without the query, fragment or the rest of the
/// path, where signed URLs carry tokens. Only "is there a source" and the
/// file name are ever used.
pub fn trimmed_source(url: &str) -> String {
    let url = url.trim();
    let url = url.split(['?', '#']).next().unwrap_or("");
    let Some((scheme, rest)) = url.split_once("://").filter(|(s, _)| !s.contains(':')) else {
        // `blob:…`, `data:…` or a bare string: only that there is one.
        return url.split(':').next().unwrap_or("").to_string() + ":";
    };
    match rest.split_once('/') {
        Some((host, path)) => {
            let last = path.rsplit('/').next().unwrap_or("");
            format!("{scheme}://{host}/{last}")
        }
        None => format!("{scheme}://{rest}"),
    }
}

fn url_name(f: &FileFeatures) -> Option<String> {
    let url = f.usage.where_from.as_deref()?;
    let url = url.split(['?', '#']).next()?;
    let after_scheme = url.split_once("://").map_or(url, |(_, rest)| rest);
    // A bare host ("example.com") is no file name.
    let (_, path) = after_scheme.split_once('/')?;
    let last = path.rsplit('/').next()?;
    let name = percent_decode(last)?;
    let (stem, ext) = name.rsplit_once('.')?;
    (!stem.is_empty() && !ext.is_empty()).then_some(name)
}

fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3]).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// `name` is the URL's file name, allowing the ` (2)` or `-2` browsers add
/// when the name is taken. Case-insensitive, as the disk is.
fn same_download_name(url_name: &str, name: &str) -> bool {
    let norm = |s: &str| s.to_lowercase();
    if norm(url_name) == norm(name) {
        return true;
    }
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    let base = strip_copy_suffix(stem);
    let rebuilt = if ext.is_empty() {
        base.to_string()
    } else {
        format!("{base}.{ext}")
    };
    base != stem && norm(url_name) == norm(&rebuilt)
}

/// `stem` without a trailing ` (N)` or `-N`.
fn strip_copy_suffix(stem: &str) -> &str {
    if let Some(open) = stem
        .strip_suffix(')')
        .and_then(|s| s.rfind(" (").map(|i| (s, i)))
    {
        let (s, i) = open;
        if !s[i + 2..].is_empty() && s[i + 2..].bytes().all(|c| c.is_ascii_digit()) {
            return &s[..i];
        }
    }
    if let Some(i) = stem.rfind('-') {
        let digits = &stem[i + 1..];
        if i > 0 && !digits.is_empty() && digits.bytes().all(|c| c.is_ascii_digit()) {
            return &stem[..i];
        }
    }
    stem
}

/// The standard folders right under home: files land in them by default, so
/// they are not "filing".
const STANDARD: [&str; 6] = [
    "Desktop",
    "Documents",
    "Downloads",
    "Pictures",
    "Movies",
    "Music",
];

/// The marker folders of notes vaults.
const VAULT_MARKERS: [&[u8]; 2] = [b".obsidian", b".logseq"];

/// Which files smart suggestions look at, and which of those the user filed.
#[derive(Debug, Clone)]
pub struct Scope {
    /// The home folder, no trailing `/`.
    home: String,
    screenshot_dir: String,
    download_dirs: Vec<String>,
    /// Code projects and notes vaults: out of scope with everything below.
    excluded: HashSet<String>,
    /// Packages: out of scope below (the package itself is a file).
    packages: HashSet<String>,
    protection: Protection,
}

impl Scope {
    /// The scope of `home` in `index`. `screenshot_dir` and `download_dirs`
    /// may start with `~`. The project roots, vaults and packages are read
    /// from `index` once, and protection is read once (ruling F4).
    pub fn new(home: &str, screenshot_dir: &str, download_dirs: &[String], index: &Index) -> Scope {
        let home = home.trim_end_matches('/').to_string();
        let protection = Protection::for_home(Some(&home));
        let expand = |p: &str| -> String {
            let p = match p.strip_prefix('~') {
                Some(rest) => format!("{home}{rest}"),
                None => p.to_string(),
            };
            let t = p.trim_end_matches('/');
            if t.is_empty() {
                "/".to_string()
            } else {
                t.to_string()
            }
        };
        let screenshot_dir = expand(screenshot_dir);
        let download_dirs = download_dirs.iter().map(|d| expand(d)).collect();
        let below_home = |p: &str| {
            p.len() > home.len() + 1 && p.starts_with(&home) && p.as_bytes()[home.len()] == b'/'
        };
        let mut excluded = HashSet::new();
        let mut packages = HashSet::new();
        for id in index.ids() {
            let n = index.node(id);
            if !n.is_dir() || n.has(flags::REMOVED) {
                continue;
            }
            // Classify's project roots, with or without git (ruling F3).
            let project = n.part == 0 && index.builtin_category(id) == Category::Projects as u8;
            let vault = VAULT_MARKERS.contains(&index.name(id));
            let package = n.has(flags::PACKAGE);
            if !(project || vault || package) || !index.is_live(id) {
                continue;
            }
            if vault {
                let parent = crate::index::NodeId(n.parent);
                if index.is_live(parent) {
                    let p = index.display_path(parent);
                    if below_home(&p) {
                        excluded.insert(p);
                    }
                }
            }
            if project || package {
                let p = index.display_path(id);
                if below_home(&p) {
                    if project {
                        excluded.insert(p);
                    } else {
                        packages.insert(p);
                    }
                }
            }
        }
        Scope {
            home,
            screenshot_dir,
            download_dirs,
            excluded,
            packages,
            protection,
        }
    }

    /// The home folder.
    pub fn home(&self) -> &str {
        &self.home
    }

    /// The download folders, `~` expanded.
    pub fn download_dirs(&self) -> &[String] {
        &self.download_dirs
    }

    /// The screenshot folder, `~` expanded.
    pub fn screenshot_dir(&self) -> &str {
        &self.screenshot_dir
    }

    /// Whether `path` is directly in one of the download folders.
    pub fn in_download_dir(&self, path: &str) -> bool {
        parent(path).is_some_and(|p| self.download_dirs.iter().any(|d| d == p))
    }

    /// The project and vault roots left out with everything below them,
    /// sorted (for the collector, which needn't query inside them).
    pub fn excluded_roots(&self) -> Vec<String> {
        let mut v: Vec<String> = self.excluded.iter().cloned().collect();
        v.sort();
        v
    }

    /// Whether `path` (a display path) is one of the user's own files that
    /// smart suggestions look at.
    pub fn contains(&self, path: &str) -> bool {
        let Some(rel) = path
            .strip_prefix(self.home.as_str())
            .and_then(|r| r.strip_prefix('/'))
            .filter(|r| !r.is_empty())
        else {
            return false;
        };
        let mut comps = rel.split('/');
        if comps.clone().next() == Some("Library") {
            return false;
        }
        if comps.any(|c| c.is_empty() || c.starts_with('.') || c.ends_with(".photoslibrary")) {
            return false;
        }
        // Every folder from home down to `path`, then `path` itself.
        let mut end = self.home.len();
        while let Some(i) = path[end + 1..].find('/') {
            end += 1 + i;
            let dir = &path[..end];
            if self.excluded.contains(dir) || self.packages.contains(dir) {
                return false;
            }
        }
        if self.excluded.contains(path) {
            return false;
        }
        !self.protection.is_protected(path.as_bytes())
    }

    /// Whether the user put `path` in a folder they made: its folder is not
    /// home, a standard folder, the screenshot folder or a download folder,
    /// where files land by themselves.
    pub fn is_filed(&self, path: &str) -> bool {
        is_filed_in(&self.home, &self.screenshot_dir, &self.download_dirs, path)
    }
}

/// [`Scope::is_filed`] without a [`Scope`], for callers outside smart
/// suggestions' scope (duplicates rank copies by it). `home`,
/// `screenshot_dir` and `download_dirs` are absolute, with no trailing `/`.
pub(crate) fn is_filed_in(
    home: &str,
    screenshot_dir: &str,
    download_dirs: &[String],
    path: &str,
) -> bool {
    let Some(dir) = parent(path) else {
        return false;
    };
    if dir == home || dir == screenshot_dir {
        return false;
    }
    if download_dirs.iter().any(|d| d == dir) {
        return false;
    }
    let standard = dir
        .strip_prefix(home)
        .and_then(|r| r.strip_prefix('/'))
        .is_some_and(|r| STANDARD.contains(&r));
    !standard
}

fn parent(path: &str) -> Option<&str> {
    path.rsplit_once('/')
        .map(|(p, _)| if p.is_empty() { "/" } else { p })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::relevance::features::{FileKey, Meta, Usage};
    use crate::testkit::{VirtualTree, VIRTUAL_HOME};

    pub(crate) fn file(path: &str) -> FileFeatures {
        FileFeatures {
            key: FileKey {
                dev: 1,
                inode: 1,
                mtime: 0,
                size: 1,
            },
            path: path.to_string(),
            name: path.rsplit('/').next().unwrap().to_string(),
            usage: Usage::default(),
            meta: Meta::default(),
            content: None,
        }
    }

    fn capture(name: &str) -> FileFeatures {
        let mut f = file(&format!("/Users/me/Documents/{name}"));
        f.meta.is_screen_capture = true;
        f
    }

    #[test]
    fn screenshots_and_recordings_split() {
        assert_eq!(
            kind_of(&capture("Screenshot 2026-11-01 at 10.00.00.png")),
            KindGroup::Screenshots
        );
        assert_eq!(
            kind_of(&capture("Screen Recording 2026-11-01 at 10.00.00.mov")),
            KindGroup::ScreenRecordings
        );
        // By type identifier when the name has no extension.
        let mut f = capture("capture");
        f.meta.content_type = "com.apple.quicktime-movie".into();
        assert_eq!(kind_of(&f), KindGroup::ScreenRecordings);
        f.meta.content_type = "public.png".into();
        assert_eq!(kind_of(&f), KindGroup::Screenshots);
        // Without the flag a screenshot-looking name is an ordinary image.
        let plain = file("/Users/me/Documents/Screenshot 2026-11-01 at 10.00.00.png");
        assert_eq!(kind_of(&plain), KindGroup::OtherImages);
        // A screen capture that isn't an image or movie is just its type.
        assert_eq!(kind_of(&capture("notes.pdf")), KindGroup::Documents);
    }

    #[test]
    fn ai_images_by_metadata_or_name() {
        let mut f = file("/Users/me/Downloads/sunset.png");
        assert_eq!(kind_of(&f), KindGroup::OtherImages);
        f.meta.ai_source = true;
        assert_eq!(kind_of(&f), KindGroup::AiImages);
        for name in [
            "ChatGPT Image Nov 1, 2026, 10_00_00 AM.png",
            "DALL·E 2024-01-01 10.00.00 - a cat.webp",
            "DALL-E 2024-01-01 a cat.png",
            "Gemini_Generated_Image_abc123.jpeg",
        ] {
            assert_eq!(
                kind_of(&file(&format!("/Users/me/Downloads/{name}"))),
                KindGroup::AiImages,
                "{name}"
            );
        }
        // The name alone doesn't make a PDF an image.
        assert_eq!(
            kind_of(&file("/Users/me/Downloads/ChatGPT Image notes.pdf")),
            KindGroup::Documents
        );
    }

    #[test]
    fn camera_photo_needs_make() {
        let mut f = file("/Users/me/Pictures/IMG_1234.HEIC");
        assert_eq!(kind_of(&f), KindGroup::OtherImages);
        f.meta.camera_make = Some("  ".into());
        assert_eq!(kind_of(&f), KindGroup::OtherImages);
        f.meta.camera_make = Some("Apple".into());
        assert_eq!(kind_of(&f), KindGroup::CameraPhotos);
        // A video with a make is still a video (its sensitivity is judged
        // elsewhere).
        let mut v = file("/Users/me/Movies/IMG_1234.MOV");
        v.meta.camera_make = Some("Apple".into());
        assert_eq!(kind_of(&v), KindGroup::Videos);
    }

    #[test]
    fn other_kinds_by_extension_or_type() {
        for (name, kind) in [
            ("a.pdf", KindGroup::Documents),
            ("a.DOCX", KindGroup::Documents),
            ("a.numbers", KindGroup::Spreadsheets),
            ("a.key", KindGroup::Presentations),
            ("a.zip", KindGroup::Archives),
            ("a.dmg", KindGroup::Installers),
            ("a.pkg", KindGroup::Installers),
            ("a.m4a", KindGroup::Audio),
            ("a.mp4", KindGroup::Videos),
            ("a.swift", KindGroup::Other),
            (".pdf", KindGroup::Other),
        ] {
            assert_eq!(
                kind_of(&file(&format!("/Users/me/Documents/{name}"))),
                kind,
                "{name}"
            );
        }
        let mut f = file("/Users/me/Documents/noext");
        f.meta.content_type = "com.adobe.pdf".into();
        assert_eq!(kind_of(&f), KindGroup::Documents);
    }

    fn download(name: &str, url: &str) -> FileFeatures {
        let mut f = file(&format!("/Users/me/Downloads/{name}"));
        f.usage.where_from = Some(url.into());
        f
    }

    #[test]
    fn default_names() {
        for name in [
            "Screenshot 2026-11-01 at 10.00.00.png",
            "Screen Shot 2019-01-01 at 10.00.00.png",
            "Screen Recording 2026-11-01 at 10.00.00.mov",
            "IMG_0001.JPG",
            "IMG_1234 2.HEIC",
            "ChatGPT Image Nov 1, 2026.png",
            "DALL·E 2024-01-01.webp",
            "DALL-E 2024-01-01.png",
            "Gemini_Generated_Image_x.png",
        ] {
            assert!(
                has_default_name(&file(&format!("/Users/me/Documents/{name}"))),
                "{name}"
            );
        }
        for name in [
            "IMG_12.JPG",
            "IMG_abcd.JPG",
            "Trip to Goa.png",
            "screenshot.png",
            "My Screenshot 1.png",
        ] {
            assert!(
                !has_default_name(&file(&format!("/Users/me/Documents/{name}"))),
                "{name}"
            );
        }
        // The download URL's file name, decoded, with browsers' copy suffixes.
        assert!(has_default_name(&download(
            "report.pdf",
            "https://example.com/files/report.pdf?x=1#p"
        )));
        assert!(has_default_name(&download(
            "Annual Report.pdf",
            "https://example.com/Annual%20Report.pdf"
        )));
        assert!(has_default_name(&download(
            "report (1).pdf",
            "https://example.com/report.pdf"
        )));
        assert!(has_default_name(&download(
            "REPORT.PDF",
            "https://example.com/report.pdf"
        )));
        assert!(!has_default_name(&download(
            "taxes 2025.pdf",
            "https://example.com/report.pdf"
        )));
        // A renamed screenshot.
        let mut renamed = capture("Passport scan.png");
        assert!(!has_default_name(&renamed));
        assert!(is_renamed(&renamed));
        renamed.name = "Screenshot 2026-11-01 at 10.00.00.png".into();
        assert!(!is_renamed(&renamed));
    }

    #[test]
    fn renamed_needs_a_known_default() {
        // A document with no download source has nothing to compare with.
        assert!(!is_renamed(&file("/Users/me/Documents/notes.pdf")));
        // A download whose URL names no file: the default is unknown.
        assert!(!is_renamed(&download(
            "invoice.pdf",
            "https://example.com/download?id=3"
        )));
        assert!(!is_renamed(&download("invoice.pdf", "https://example.com")));
        // A download whose URL names another file was renamed.
        assert!(is_renamed(&download(
            "my taxes.pdf",
            "https://example.com/f/1040.pdf"
        )));
        // A camera photo with a name of its own was renamed.
        let mut p = file("/Users/me/Pictures/Goa beach.jpg");
        p.meta.camera_make = Some("Apple".into());
        assert!(is_renamed(&p));
    }

    fn scope_tree() -> Index {
        let mut t = VirtualTree::new(1_800_000_000);
        t.file("~/Documents/a.png", 1, 0)
            .file("~/Documents/Trips/x.png", 1, 0)
            .file("~/Library/Caches/x.png", 1, 0)
            .file("~/.hidden/x.png", 1, 0)
            .file("~/Documents/.secret/x.png", 1, 0)
            .file(
                "~/Pictures/Photos Library.photoslibrary/originals/x.heic",
                1,
                0,
            )
            .file("~/code/app/.git/HEAD", 1, 0)
            .file("~/code/app/src/main.rs", 1, 0)
            .file("~/code/web/package.json", 1, 0)
            .file("~/code/web/logo.png", 1, 0)
            .file("~/Notes/.obsidian/app.json", 1, 0)
            .file("~/Notes/Daily/2026-11-01.md", 1, 0)
            .file("~/Notes2/.logseq/config.edn", 1, 0)
            .file("~/Notes2/pages/x.md", 1, 0)
            .file("~/Pictures/Old.photoslibrary/x.jpg", 1, 0)
            .file("/Users/other/Documents/a.png", 1, 0);
        t.package("~/Documents/Report.pages");
        t.file("~/Documents/Report.pages/Data/img.png", 1, 0);
        t.finish()
    }

    fn scope(screenshot_dir: &str) -> Scope {
        Scope::new(
            VIRTUAL_HOME,
            screenshot_dir,
            &["~/Downloads".to_string()],
            &scope_tree(),
        )
    }

    #[test]
    fn scope_excludes_library_hidden_photos_projects_vaults_protected() {
        let s = scope("~/Desktop");
        assert!(s.contains("/Users/me/Documents/a.png"));
        assert!(s.contains("/Users/me/Documents/Trips/x.png"));
        assert!(s.contains("/Users/me/Notes3/x.md"));
        // The package is a file; what is inside it isn't.
        assert!(s.contains("/Users/me/Documents/Report.pages"));
        for out in [
            "/Users/me",
            "/Users/me/",
            "/Users/me/Library/Caches/x.png",
            "/Users/me/Library",
            "/Users/me/.hidden/x.png",
            "/Users/me/Documents/.secret/x.png",
            "/Users/me/Documents/.DS_Store",
            "/Users/me/Pictures/Photos Library.photoslibrary/originals/x.heic",
            "/Users/me/Pictures/Old.photoslibrary/x.jpg",
            // A git project and a marker-only project (ruling F3).
            "/Users/me/code/app",
            "/Users/me/code/app/src/main.rs",
            "/Users/me/code/web/logo.png",
            // Notes vaults.
            "/Users/me/Notes/Daily/2026-11-01.md",
            "/Users/me/Notes2/pages/x.md",
            "/Users/me/Documents/Report.pages/Data/img.png",
            // Other users, system places.
            "/Users/other/Documents/a.png",
            "/Users/meow/a.png",
            "/System/Library/x.png",
        ] {
            assert!(!s.contains(out), "{out}");
        }
        assert_eq!(
            s.excluded_roots(),
            vec![
                "/Users/me/Notes",
                "/Users/me/Notes2",
                "/Users/me/code/app",
                "/Users/me/code/web"
            ]
        );
    }

    #[test]
    fn scope_excludes_protected_places() {
        // Every protected place below a home is under `~/Library`, hidden or
        // a `.photoslibrary`, so take the one that is none of those: the
        // running program (protected as "the running app").
        let exe = std::fs::canonicalize(std::env::current_exe().unwrap()).unwrap();
        let exe = exe.to_str().unwrap().to_string();
        let home = exe.rsplitn(3, '/').nth(2).unwrap().to_string();
        let s = Scope::new(&home, "~/Desktop", &[], &VirtualTree::new(0).finish());
        assert!(Protection::for_home(Some(&home)).is_protected(exe.as_bytes()));
        assert!(!s.contains(&exe));
        // Its neighbour is an ordinary file.
        assert!(s.contains(&format!("{home}/x.png")));
    }

    #[test]
    fn screenshot_dir_and_downloads_are_not_filing() {
        let s = scope("~/Documents");
        assert!(!s.is_filed("/Users/me/Documents/x.png"));
        assert!(s.is_filed("/Users/me/Documents/Trips/x.png"));
        assert!(!s.is_filed("/Users/me/x.png"));
        assert!(!s.is_filed("/Users/me/Downloads/x.png"));
        assert!(!s.is_filed("/Users/me/Desktop/x.png"));
        assert!(!s.is_filed("/Users/me/Pictures/x.png"));
        assert!(s.is_filed("/Users/me/Downloads/Taxes/x.pdf"));
        assert!(s.is_filed("/Users/me/Projects2/x.pdf"));
        // A screenshot folder of its own is not filing either.
        let s = Scope::new(
            VIRTUAL_HOME,
            "~/Pictures/Screenshots/",
            &["/Users/me/Downloads/".to_string()],
            &scope_tree(),
        );
        assert!(!s.is_filed("/Users/me/Pictures/Screenshots/x.png"));
        assert!(!s.is_filed("/Users/me/Downloads/x.png"));
        assert!(s.in_download_dir("/Users/me/Downloads/x.png"));
        assert!(!s.in_download_dir("/Users/me/Downloads/Sub/x.png"));
    }

    #[test]
    fn download_sources_keep_no_tokens() {
        assert_eq!(
            trimmed_source("https://dl.example.com/a/b/c/Tool%201.dmg?sig=SECRET#x"),
            "https://dl.example.com/Tool%201.dmg"
        );
        assert_eq!(trimmed_source("https://example.com"), "https://example.com");
        assert_eq!(trimmed_source("blob:https://web.whatsapp.com/123"), "blob:");
        // The file name still reads as the default name.
        let f = download(
            "Tool 1.dmg",
            &trimmed_source("https://x.com/p/q/Tool%201.dmg?t=1"),
        );
        assert!(has_default_name(&f));
    }
}
