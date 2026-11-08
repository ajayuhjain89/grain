//! What each top-level `.app` bundle says about itself: its
//! `Contents/Info.plist`'s `CFBundleIdentifier`, `CFBundleName` and
//! `CFBundleDisplayName` ([`BundleInfo`]), read once after a scan, so the
//! lenses can match an app's data to the app by bundle id
//! (`crate::lens::apps`).
//!
//! Only bundles that are not inside another package are read (an Electron
//! app holds dozens of helper apps), a few hundred small files on a whole
//! disk. Read-only and best effort: a missing, unreadable, oversized,
//! dataless or malformed plist is skipped, never an error.

use super::attrs::is_dataless;
use crate::classify::ends_with_ci;
use crate::index::{flags, BundleInfo, Index, NodeId};
use rayon::prelude::*;
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// An Info.plist larger than this (1 MiB) is not read.
const MAX_PLIST_BYTES: u64 = 1 << 20;

/// Whether `id` is a bundle whose Info.plist is read: a live, readable `.app`
/// package folder not inside another package.
fn is_top_level_app(index: &Index, id: NodeId) -> bool {
    let Some(n) = index.try_node(id) else {
        return false;
    };
    n.is_dir()
        && n.has(flags::PACKAGE)
        && n.flags & (flags::IN_PACKAGE | flags::DATALESS | flags::SKIPPED | flags::REMOVED) == 0
        && ends_with_ci(index.name(id), b".app")
}

/// The child of `parent` named `name`, if live.
fn child_named(index: &Index, parent: NodeId, name: &[u8]) -> Option<NodeId> {
    index.children(parent).find(|&c| index.name(c) == name)
}

/// The path of bundle `app`'s `Contents/Info.plist` when the index holds it
/// as a plain file, on disk and not too large.
fn info_plist(index: &Index, app: NodeId) -> Option<PathBuf> {
    let contents = child_named(index, app, b"Contents").filter(|&c| index.node(c).is_dir())?;
    let plist = child_named(index, contents, b"Info.plist")?;
    let n = index.node(plist);
    (n.is_file() && !n.has(flags::DATALESS) && n.logical <= MAX_PLIST_BYTES)
        .then(|| index.try_path(plist))
        .flatten()
}

/// Read the Info.plist at `path`: not following a symlink, not a dataless
/// file, at most [`MAX_PLIST_BYTES`]. `None` when anything is off or it
/// names nothing.
pub(crate) fn read_info_plist(path: &Path) -> Option<BundleInfo> {
    let file: File = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_PLIST_BYTES || is_dataless(st_flags(&meta)) {
        return None;
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_PLIST_BYTES).read_to_end(&mut bytes).ok()?;
    let value = plist::Value::from_reader(std::io::Cursor::new(bytes)).ok()?;
    let dict = value.as_dictionary()?;
    let get = |key: &str| {
        dict.get(key)
            .and_then(plist::Value::as_string)
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    };
    let info = BundleInfo {
        id: get("CFBundleIdentifier"),
        name: get("CFBundleName"),
        display_name: get("CFBundleDisplayName"),
    };
    (!info.id.is_empty() || !info.name.is_empty() || !info.display_name.is_empty()).then_some(info)
}

#[cfg(target_os = "macos")]
fn st_flags(meta: &std::fs::Metadata) -> u32 {
    std::os::macos::fs::MetadataExt::st_flags(meta)
}

#[cfg(not(target_os = "macos"))]
fn st_flags(_meta: &std::fs::Metadata) -> u32 {
    0
}

/// Read the Info.plist of every top-level `.app` bundle of `index` (see the
/// module docs) into [`Index::set_bundle`], in parallel. Returns how many
/// were read.
pub fn read_bundle_infos(index: &mut Index) -> usize {
    let wanted: Vec<(NodeId, PathBuf)> = index
        .ids()
        .filter(|&id| is_top_level_app(index, id))
        .filter_map(|id| info_plist(index, id).map(|p| (id, p)))
        .collect();
    let read: Vec<(NodeId, BundleInfo)> = wanted
        .into_par_iter()
        .filter_map(|(id, path)| read_info_plist(&path).map(|info| (id, info)))
        .collect();
    let n = read.len();
    for (id, info) in read {
        index.set_bundle(id, info);
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{scan, CancelToken, NoProgress, ScanOptions};
    use crate::testkit::Fixture;

    fn xml_plist(id: &str, name: &str, display: Option<&str>) -> String {
        let display = display
            .map(|d| format!("<key>CFBundleDisplayName</key><string>{d}</string>"))
            .unwrap_or_default();
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>{id}</string>
<key>CFBundleName</key><string>{name}</string>{display}
<key>CFBundleVersion</key><string>1</string>
</dict></plist>"#
        )
    }

    fn write(f: &Fixture, rel: &str, bytes: &[u8]) {
        let p = f.root().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }

    #[test]
    fn a_scan_reads_top_level_bundles_only() {
        let mut f = Fixture::new();
        f.file("Applications/Code.app/Contents/MacOS/Electron", 1000);
        write(
            &f,
            "Applications/Visual Studio Code.app/Contents/Info.plist",
            xml_plist("com.microsoft.VSCode", "Code", Some("Code")).as_bytes(),
        );
        // A helper app inside the bundle is not read.
        write(
            &f,
            "Applications/Visual Studio Code.app/Contents/Frameworks/Code Helper.app/Contents/Info.plist",
            xml_plist("com.microsoft.VSCode.helper", "Code Helper", None).as_bytes(),
        );
        // A binary plist is read too.
        let mut binary = Vec::new();
        let mut dict = plist::Dictionary::new();
        dict.insert("CFBundleIdentifier".into(), "com.example.Bin".into());
        plist::Value::Dictionary(dict)
            .to_writer_binary(&mut binary)
            .unwrap();
        write(&f, "Downloads/Bin.app/Contents/Info.plist", &binary);
        // Malformed, or a symlink: skipped.
        write(
            &f,
            "Applications/Bad.app/Contents/Info.plist",
            b"not a plist",
        );
        write(
            &f,
            "elsewhere/Info.plist",
            xml_plist("com.example.Linked", "Linked", None).as_bytes(),
        );
        std::fs::create_dir_all(f.root().join("Applications/Linked.app/Contents")).unwrap();
        std::os::unix::fs::symlink(
            f.root().join("elsewhere/Info.plist"),
            f.root().join("Applications/Linked.app/Contents/Info.plist"),
        )
        .unwrap();
        // Another package type: only a `.app` is read.
        write(
            &f,
            "Applications/Thing.bundle/Contents/Info.plist",
            xml_plist("com.example.Thing", "Thing", None).as_bytes(),
        );

        let index = scan(
            &ScanOptions::new(f.root()),
            &NoProgress,
            &CancelToken::new(),
        )
        .unwrap()
        .index;
        let root = index.root_path();
        let info = |rel: &str| index.bundle(index.find(&root.join(rel)).unwrap()).cloned();
        assert_eq!(
            info("Applications/Visual Studio Code.app"),
            Some(BundleInfo {
                id: "com.microsoft.VSCode".into(),
                name: "Code".into(),
                display_name: "Code".into(),
            })
        );
        assert_eq!(
            info("Downloads/Bin.app").map(|b| b.id),
            Some("com.example.Bin".into())
        );
        for none in [
            "Applications/Code.app",
            "Applications/Bad.app",
            "Applications/Linked.app",
            "Applications/Thing.bundle",
            "Applications/Visual Studio Code.app/Contents/Frameworks/Code Helper.app",
        ] {
            assert_eq!(info(none), None, "{none}");
        }
        assert_eq!(index.bundles().count(), 2);
    }
}
