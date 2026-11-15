//! Which indexed files the duplicate finder looks at, and how "home" each
//! copy's place is (spec §A1, §A3).
//!
//! - [`candidates`]: files of at least the minimum size in the user's areas
//!   (the home folder and `/Users/Shared`; `/Applications` only as whole
//!   `.app` copies, which the folder pass compares, so no file there is a
//!   candidate). Left out: managed nodes, anything inside a package,
//!   `~/Library`, hidden components, other users, a project's dependency,
//!   build output and git parts, dataless files, the Trash, user exclusions,
//!   empty files and second sightings of a hard link. Build output also
//!   covers what classify doesn't name, for duplicates only
//!   ([`is_build_output`]): anything in a `*.noindex` folder, and folders
//!   inside a project named like build output at any depth. A protected copy is
//!   only ever a keeper ([`Role::KeeperOnly`]), and so is a file in iCloud
//!   Drive, the one place under `~/Library` that is looked at.
//! - [`place_rank`]: the keeper order of spec §A3, 0 (most "home") to 4.

use crate::classify::{group_name, ProjectPart};
use crate::index::{flags, Index, NodeId};
use crate::relevance::kind::is_filed_in;
use crate::safety::{Protection, Safety};
use crate::scan::CancelToken;
use std::collections::HashSet;
use std::path::PathBuf;

/// The shared folder every user of the Mac can write to.
const SHARED: &str = "/Users/Shared";

/// iCloud Drive, relative to the home folder.
const ICLOUD_DRIVE: &str = "Library/Mobile Documents/com~apple~CloudDocs";

/// The standard folders that rank just below filed ones (spec §A3).
const MEDIA_AND_DOCUMENTS: [&str; 4] = ["Documents", "Pictures", "Movies", "Music"];

/// The flags that rule a file out: inside a package, not on disk, a second
/// sighting of a hard link, not scanned, or taken out of the tree.
pub(super) const OUT_FLAGS: u16 =
    flags::IN_PACKAGE | flags::DATALESS | flags::HARDLINK_DUP | flags::SKIPPED | flags::REMOVED;

/// What the duplicate finder looks at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DupeScope {
    /// The user's home folder (display path).
    pub home: String,
    /// Smallest file looked at, in bytes (inclusive).
    pub min_size: u64,
    /// The user's exclusions: nothing at or below them is looked at.
    pub excluded: Vec<PathBuf>,
    /// The screenshot folder, when known; may start with `~`.
    pub screenshot_dir: Option<String>,
}

/// How a candidate may take part in a group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    /// May be kept or removed.
    Candidate,
    /// Protected: hashed, but only ever a group's keeper.
    KeeperOnly,
}

impl DupeScope {
    /// The home folder with no trailing `/`.
    pub(super) fn home(&self) -> &str {
        self.home.trim_end_matches('/')
    }

    /// The screenshot folder, `~` expanded, with no trailing `/`.
    fn screenshot_dir(&self) -> Option<String> {
        let dir = self.screenshot_dir.as_deref()?;
        let dir = match dir.strip_prefix('~') {
            Some(rest) => format!("{}{rest}", self.home()),
            None => dir.to_string(),
        };
        let dir = dir.trim_end_matches('/');
        (!dir.is_empty()).then(|| dir.to_string())
    }
}

/// Build output folder names (case-insensitive) below a project root, at
/// any depth, besides classify's own (`rules::BUILD_DIRS`, direct children
/// of a root only): what Xcode, CMake, SwiftPM and other tools write.
const BUILD_NAMES: [&str; 2] = ["build", "out"];

/// Whether the folder name `name` is build output when inside a project.
fn is_build_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    crate::classify::build_dirs()
        .iter()
        .any(|d| d.eq_ignore_ascii_case(&lower))
        || BUILD_NAMES.contains(&lower.as_str())
        || lower.starts_with("cmake-build-")
}

/// Whether `id` is (or lies inside) build output that classify doesn't name,
/// for duplicates only (Junk, safety and classify stay as they are): a
/// folder (`id` itself or an ancestor) whose name ends in `.noindex`
/// anywhere (macOS's "not user content" mark, as in `build.noindex`), or
/// one inside a project (its part is source) named like build output
/// ([`BUILD_NAMES`], classify's build folder names, `cmake-build-*`).
pub fn is_build_output(index: &Index, id: NodeId) -> bool {
    let mut cur = id;
    loop {
        let n = index.node(cur);
        if n.is_dir() {
            let name = String::from_utf8_lossy(index.name(cur));
            if name.len() > ".noindex".len() && name.to_ascii_lowercase().ends_with(".noindex") {
                return true;
            }
            if ProjectPart::from_u8(n.part) == Some(ProjectPart::Source) && is_build_name(&name) {
                return true;
            }
        }
        if n.parent == u32::MAX {
            return false;
        }
        cur = NodeId(n.parent);
    }
}

/// The files the duplicate finder looks at, in id order: see the module
/// docs. Cheap node checks run first, so only files of the minimum size pay
/// for a path. Empty when `cancel` fires (checked every few thousand nodes).
pub fn candidates(index: &Index, scope: &DupeScope, cancel: &CancelToken) -> Vec<(NodeId, Role)> {
    let home = scope.home();
    let protection = Protection::for_home(Some(home));
    let excluded: HashSet<NodeId> = scope
        .excluded
        .iter()
        .filter_map(|p| index.find(p))
        .collect();
    let mut out = Vec::new();
    for id in index.ids() {
        if super::stop_at(id, cancel) {
            return Vec::new();
        }
        let n = index.node(id);
        if !n.is_file()
            || n.allocated == 0
            || n.logical == 0
            || n.logical < scope.min_size
            || n.flags & OUT_FLAGS != 0
            || Safety::from_u8(n.safety) == Some(Safety::Managed)
            || !matches!(
                ProjectPart::from_u8(n.part),
                None | Some(ProjectPart::Source)
            )
            || !index.is_live(id)
        {
            continue;
        }
        let path = index.display_path(id);
        let icloud = in_icloud_drive(&path, home);
        if !icloud && !in_user_area(&path, home) {
            continue;
        }
        if is_build_output(index, id) {
            continue;
        }
        if !excluded.is_empty() && index.lineage(id).iter().any(|a| excluded.contains(a)) {
            continue;
        }
        let role = if icloud || is_protected(index, id, &path, &protection) {
            Role::KeeperOnly
        } else {
            Role::Candidate
        };
        out.push((id, role));
    }
    out
}

/// Whether the display path `path` is a file the duplicate finder may look
/// at by place alone: below `home` or `/Users/Shared`, outside `~/Library`,
/// with no hidden component (the Trash is `~/.Trash`) and no Photos library
/// on the way. `/Applications` holds only whole `.app` copies, which the
/// folder pass compares, so nothing in it is a file candidate.
pub(super) fn in_user_area(path: &str, home: &str) -> bool {
    let rel = [home, SHARED].into_iter().find_map(|area| {
        path.strip_prefix(area)
            .and_then(|r| r.strip_prefix('/'))
            .filter(|r| !r.is_empty())
            .map(|r| (area, r))
    });
    let Some((area, rel)) = rel else {
        return false;
    };
    let mut comps = rel.split('/');
    if area == home && comps.clone().next() == Some("Library") {
        return false;
    }
    !comps.any(is_hidden_or_library)
}

/// Whether one path component rules a file out: empty, hidden or a Photos
/// library.
fn is_hidden_or_library(c: &str) -> bool {
    c.is_empty() || c.starts_with('.') || c.ends_with(".photoslibrary")
}

/// Whether the display path `path` is a file in iCloud Drive
/// (`~/Library/Mobile Documents/com~apple~CloudDocs`) with no hidden
/// component. The one place under `~/Library` that is looked at, and only
/// for keepers: a copy there may be the one kept, never the one trashed.
pub(super) fn in_icloud_drive(path: &str, home: &str) -> bool {
    path.strip_prefix(home)
        .and_then(|r| r.strip_prefix('/'))
        .and_then(|r| r.strip_prefix(ICLOUD_DRIVE))
        .and_then(|r| r.strip_prefix('/'))
        .filter(|r| !r.is_empty())
        .is_some_and(|r| !r.split('/').any(is_hidden_or_library))
}

/// Whether `id` at `path` is protected: by its stored level, its scan flag
/// or the protection rules worked out again (the stored level is never the
/// only word, as in `safety::plan_cleanup`).
pub(super) fn is_protected(index: &Index, id: NodeId, path: &str, protection: &Protection) -> bool {
    let n = index.node(id);
    Safety::from_u8(n.safety) == Some(Safety::Protected)
        || n.has(flags::PROTECTED)
        || protection.is_protected(path.as_bytes())
}

/// How "home" `id`'s place is, 0 (keep first) to 4 (spec §A3):
///
/// 0. protected;
/// 1. a whole installed `.app` (in `/Applications` or `~/Applications`), so
///    it never loses to its Downloads copy; filed (3b's rule: its folder is not home, a standard folder, the
///    screenshot folder or Downloads) or project source;
/// 2. directly in Documents, Pictures, Movies, Music or iCloud Drive;
/// 3. directly on the Desktop or in the home folder itself;
/// 4. directly in Downloads, temporary files or the screenshot folder.
///
/// A standard folder that is also the screenshot folder (macOS saves to the
/// Desktop by default) keeps its own rank.
pub fn place_rank(index: &Index, id: NodeId, scope: &DupeScope) -> u8 {
    let home = scope.home();
    let path = index.display_path(id);
    if is_protected(index, id, &path, &Protection::for_home(Some(home))) {
        return 0;
    }
    let n = index.node(id);
    let installed =
        path.starts_with("/Applications/") || path.starts_with(&format!("{home}/Applications/"));
    if installed && n.has(flags::PACKAGE) && path.to_ascii_lowercase().ends_with(".app") {
        return 1;
    }
    if group_name(index.builtin_group(id)) == Some("Temporary files") {
        return 4;
    }
    let screenshots = scope.screenshot_dir().unwrap_or_default();
    let downloads = [format!("{home}/Downloads")];
    if ProjectPart::from_u8(n.part) == Some(ProjectPart::Source) {
        return 1;
    }
    let dir = path.rsplit_once('/').map_or("", |(d, _)| d);
    let rel = dir.strip_prefix(home).and_then(|r| r.strip_prefix('/'));
    if rel == Some(ICLOUD_DRIVE) || rel.is_some_and(|r| MEDIA_AND_DOCUMENTS.contains(&r)) {
        return 2;
    }
    if rel == Some("Desktop") || dir == home {
        return 3;
    }
    if rel == Some("Downloads") || (!screenshots.is_empty() && dir == screenshots) {
        return 4;
    }
    if is_filed_in(home, &screenshots, &downloads, &path) {
        return 1;
    }
    4
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classify::ProjectPart;
    use crate::index::flags;
    use crate::safety::Safety;
    use crate::testkit::{VirtualTree, VIRTUAL_HOME};
    use std::path::Path;

    const MB: u64 = 1_000_000;

    fn scope() -> DupeScope {
        DupeScope {
            home: VIRTUAL_HOME.to_string(),
            min_size: MB,
            excluded: Vec::new(),
            screenshot_dir: None,
        }
    }

    fn id(index: &Index, path: &str) -> NodeId {
        index
            .find(Path::new(path))
            .unwrap_or_else(|| panic!("{path} not in the index"))
    }

    /// The display paths of the candidates, with their roles.
    fn picked(index: &Index, scope: &DupeScope) -> Vec<(String, Role)> {
        let mut v: Vec<(String, Role)> = candidates(index, scope, &CancelToken::new())
            .into_iter()
            .map(|(id, role)| (index.display_path(id), role))
            .collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    }

    fn paths(index: &Index, scope: &DupeScope) -> Vec<String> {
        picked(index, scope).into_iter().map(|(p, _)| p).collect()
    }

    #[test]
    fn only_user_areas_are_candidates() {
        let mut t = VirtualTree::new(1_800_000_000);
        t.file("~/Documents/a.bin", 2 * MB, 0)
            .file("/Users/Shared/b.bin", 2 * MB, 0)
            .file("/opt/homebrew/Cellar/x/big.bin", 2 * MB, 0)
            .file("/usr/local/lib/big.bin", 2 * MB, 0)
            .file("/Library/Application Support/x/big.bin", 2 * MB, 0)
            .file("/private/tmp/big.bin", 2 * MB, 0)
            .file("/Users/other/Documents/a.bin", 2 * MB, 0)
            .file("/Users/meow/a.bin", 2 * MB, 0)
            .file("/Applications/loose.dmg", 2 * MB, 0)
            .app("/Applications/Foo.app", "com.example.foo", 2 * MB);
        let index = t.finish();
        assert_eq!(
            paths(&index, &scope()),
            vec!["/Users/Shared/b.bin", "/Users/me/Documents/a.bin"]
        );
    }

    #[test]
    fn library_hidden_packages_deps_git_dataless_trash_excluded() {
        let mut t = VirtualTree::new(1_800_000_000);
        t.file("~/Documents/kept.bin", 2 * MB, 0)
            .file("~/Library/Caches/x.bin", 2 * MB, 0)
            .file(
                "~/Library/Mobile Documents/com~apple~TextEdit/x.bin",
                2 * MB,
                0,
            )
            .file("~/.hidden/x.bin", 2 * MB, 0)
            .file("~/Documents/.secret/x.bin", 2 * MB, 0)
            .file("~/Documents/.x.bin", 2 * MB, 0)
            .file("/Users/Shared/.cache/x.bin", 2 * MB, 0)
            .file("~/.Trash/x.bin", 2 * MB, 0)
            .file(
                "~/Pictures/Photos Library.photoslibrary/originals/x.heic",
                2 * MB,
                0,
            )
            .file("~/code/web/package.json", 10, 0)
            .file("~/code/web/node_modules/dep/big.bin", 2 * MB, 0)
            .file("~/code/web/.git/objects/pack/p.pack", 2 * MB, 0)
            .file("~/Documents/cloud.bin", 2 * MB, 0)
            .file("~/Documents/managed.bin", 2 * MB, 0)
            .file("~/Documents/skipped.bin", 2 * MB, 0)
            .file("~/Documents/empty.bin", 0, 0);
        t.package("~/Documents/Report.pages");
        t.file("~/Documents/Report.pages/Data/img.png", 2 * MB, 0);
        let mut index = t.finish();
        assert_eq!(
            index
                .node(id(&index, "/Users/me/code/web/node_modules/dep/big.bin"))
                .part,
            ProjectPart::Dependencies as u8
        );
        let cloud = id(&index, "/Users/me/Documents/cloud.bin");
        index.node_mut(cloud).flags |= flags::DATALESS;
        let managed = id(&index, "/Users/me/Documents/managed.bin");
        index.node_mut(managed).safety = Safety::Managed as u8;
        let skipped = id(&index, "/Users/me/Documents/skipped.bin");
        index.node_mut(skipped).flags |= flags::SKIPPED;
        assert_eq!(
            paths(&index, &scope()),
            vec!["/Users/me/Documents/kept.bin"]
        );
    }

    #[test]
    fn project_source_is_in_scope() {
        let mut t = VirtualTree::new(1_800_000_000);
        t.file("~/code/app/Cargo.toml", 10, 0)
            .file("~/code/app/src/model.bin", 2 * MB, 0)
            .file("~/code/app/assets/video.mov", 2 * MB, 0)
            .file("~/code/app/target/debug/app", 2 * MB, 0);
        let index = t.finish();
        assert_eq!(
            index
                .node(id(&index, "/Users/me/code/app/src/model.bin"))
                .part,
            ProjectPart::Source as u8
        );
        assert_eq!(
            index
                .node(id(&index, "/Users/me/code/app/target/debug/app"))
                .part,
            ProjectPart::BuildOutput as u8
        );
        assert_eq!(
            picked(&index, &scope()),
            vec![
                (
                    "/Users/me/code/app/assets/video.mov".to_string(),
                    Role::Candidate
                ),
                (
                    "/Users/me/code/app/src/model.bin".to_string(),
                    Role::Candidate
                ),
            ]
        );
    }

    #[test]
    fn build_noindex_and_nested_build_dirs_are_out_of_scope() {
        let mut t = VirtualTree::new(1_800_000_000);
        t.file("~/code/grain/Cargo.toml", 10, 0)
            .file("~/code/grain/src/model.bin", 2 * MB, 0)
            // Grain's own: a direct child of the root classify doesn't name.
            .file("~/code/grain/build.noindex/ffi/libgrain.a", 2 * MB, 0)
            .file("~/code/grain/build.noindex/Grain-1.0.dmg", 2 * MB, 0)
            // Build folders below the root, where `app/` has no marker.
            .file("~/code/grain/app/build/out.bin", 2 * MB, 0)
            .file("~/code/grain/app/Build/Products/x.bin", 2 * MB, 0)
            .file("~/code/grain/native/out/lib.bin", 2 * MB, 0)
            .file("~/code/grain/native/cmake-build-debug/a.bin", 2 * MB, 0)
            .file("~/code/grain/web/dist/bundle.bin", 2 * MB, 0)
            // A *.noindex folder outside any project.
            .file("~/Documents/cache.noindex/blob.bin", 2 * MB, 0)
            // Outside a project, a folder called build is the user's.
            .file("~/Documents/build/plan.bin", 2 * MB, 0);
        let index = t.finish();
        assert_eq!(
            paths(&index, &scope()),
            vec![
                "/Users/me/Documents/build/plan.bin".to_string(),
                "/Users/me/code/grain/src/model.bin".to_string(),
            ]
        );
        // Classify itself (Junk, safety) is unchanged: still project source.
        assert_eq!(
            index
                .node(id(
                    &index,
                    "/Users/me/code/grain/build.noindex/Grain-1.0.dmg"
                ))
                .part,
            ProjectPart::Source as u8
        );
        assert!(is_build_output(
            &index,
            id(&index, "/Users/me/code/grain/build.noindex")
        ));
        assert!(!is_build_output(
            &index,
            id(&index, "/Users/me/code/grain/src")
        ));
    }

    #[test]
    fn min_size_is_inclusive() {
        let mut t = VirtualTree::new(1_800_000_000);
        t.file("~/Documents/exact.bin", 1_000_000, 0)
            .file("~/Documents/under.bin", 999_999, 0);
        let index = t.finish();
        assert_eq!(
            paths(&index, &scope()),
            vec!["/Users/me/Documents/exact.bin"]
        );
        // The larger choices behave the same way.
        let big = DupeScope {
            min_size: 10_000_000,
            ..scope()
        };
        assert!(paths(&index, &big).is_empty());
    }

    #[test]
    fn hard_link_second_sighting_is_skipped() {
        let mut t = VirtualTree::new(1_800_000_000);
        t.file("~/Documents/first.bin", 2 * MB, 0)
            .file("~/Desktop/second.bin", 2 * MB, 0);
        let mut index = t.finish();
        let first = id(&index, "/Users/me/Documents/first.bin");
        let second = id(&index, "/Users/me/Desktop/second.bin");
        let inode = index.node(first).inode;
        index.node_mut(first).flags |= flags::HARDLINKED;
        let n = index.node_mut(second);
        n.inode = inode;
        n.flags |= flags::HARDLINKED | flags::HARDLINK_DUP;
        assert_eq!(
            paths(&index, &scope()),
            vec!["/Users/me/Documents/first.bin"]
        );
    }

    #[test]
    fn protected_is_keeper_only() {
        let mut t = VirtualTree::new(1_800_000_000);
        t.file("~/Documents/a.bin", 2 * MB, 0)
            .file("~/Documents/locked.bin", 2 * MB, 0)
            .file("~/Documents/system.bin", 2 * MB, 0);
        let mut index = t.finish();
        let locked = id(&index, "/Users/me/Documents/locked.bin");
        index.node_mut(locked).safety = Safety::Protected as u8;
        let system = id(&index, "/Users/me/Documents/system.bin");
        index.node_mut(system).flags |= flags::PROTECTED;
        assert_eq!(
            picked(&index, &scope()),
            vec![
                ("/Users/me/Documents/a.bin".to_string(), Role::Candidate),
                (
                    "/Users/me/Documents/locked.bin".to_string(),
                    Role::KeeperOnly
                ),
                (
                    "/Users/me/Documents/system.bin".to_string(),
                    Role::KeeperOnly
                ),
            ]
        );
    }

    #[test]
    fn user_exclusions_apply() {
        let mut t = VirtualTree::new(1_800_000_000);
        t.file("~/Documents/a.bin", 2 * MB, 0)
            .file("~/Movies/Raw/clip.mov", 2 * MB, 0)
            .file("~/Movies/Raw/Day 2/clip.mov", 2 * MB, 0)
            .file("~/Movies/RawCut.mov", 2 * MB, 0)
            .file("/Users/Shared/one.bin", 2 * MB, 0);
        let index = t.finish();
        let s = DupeScope {
            excluded: vec![
                PathBuf::from("/Users/me/Movies/Raw"),
                PathBuf::from("/Users/Shared/one.bin"),
                PathBuf::from("/Users/me/Gone"),
            ],
            ..scope()
        };
        assert_eq!(
            paths(&index, &s),
            vec!["/Users/me/Documents/a.bin", "/Users/me/Movies/RawCut.mov"]
        );
    }

    #[test]
    fn icloud_drive_files_are_keeper_only() {
        const DRIVE: &str = "~/Library/Mobile Documents/com~apple~CloudDocs";
        let mut t = VirtualTree::new(1_800_000_000);
        t.file(&format!("{DRIVE}/a.bin"), 2 * MB, 0)
            .file(&format!("{DRIVE}/Trips/b.bin"), 2 * MB, 0)
            .file(&format!("{DRIVE}/cloud.bin"), 2 * MB, 0)
            .file(&format!("{DRIVE}/.hidden/c.bin"), 2 * MB, 0)
            .file(&format!("{DRIVE}/small.bin"), MB - 1, 0)
            .file(
                "~/Library/Mobile Documents/com~apple~Pages/d.bin",
                2 * MB,
                0,
            )
            .file("~/Library/Mobile Documents/x.bin", 2 * MB, 0)
            .file("~/Library/Caches/e.bin", 2 * MB, 0)
            .file("~/Documents/f.bin", 2 * MB, 0);
        let mut index = t.finish();
        let cloud = id(
            &index,
            "/Users/me/Library/Mobile Documents/com~apple~CloudDocs/cloud.bin",
        );
        index.node_mut(cloud).flags |= flags::DATALESS;
        let drive = "/Users/me/Library/Mobile Documents/com~apple~CloudDocs";
        assert_eq!(
            picked(&index, &scope()),
            vec![
                ("/Users/me/Documents/f.bin".to_string(), Role::Candidate),
                (format!("{drive}/Trips/b.bin"), Role::KeeperOnly),
                (format!("{drive}/a.bin"), Role::KeeperOnly),
            ]
        );
    }

    #[test]
    fn place_rank_order() {
        let mut t = VirtualTree::new(1_800_000_000);
        t.file("~/Documents/locked.bin", MB, 0)
            .file("~/Documents/Trips/a.bin", MB, 0)
            .file("~/code/app/Cargo.toml", 10, 0)
            .file("~/code/app/src/a.bin", MB, 0)
            .file("~/Documents/a.bin", MB, 0)
            .file("~/Pictures/a.bin", MB, 0)
            .file("~/Movies/a.bin", MB, 0)
            .file("~/Music/a.bin", MB, 0)
            .file(
                "~/Library/Mobile Documents/com~apple~CloudDocs/a.bin",
                MB,
                0,
            )
            .file(
                "~/Library/Mobile Documents/com~apple~CloudDocs/Notes/a.bin",
                MB,
                0,
            )
            .file("~/Desktop/a.bin", MB, 0)
            .file("~/a.bin", MB, 0)
            .file("~/Downloads/a.bin", MB, 0)
            .file("~/Downloads/Taxes/a.bin", MB, 0)
            .file("~/Pictures/Screenshots/a.png", MB, 0);
        let mut index = t.finish();
        let locked = id(&index, "/Users/me/Documents/locked.bin");
        index.node_mut(locked).safety = Safety::Protected as u8;
        let s = DupeScope {
            screenshot_dir: Some("~/Pictures/Screenshots/".to_string()),
            ..scope()
        };
        let rank = |p: &str| place_rank(&index, id(&index, p), &s);
        assert_eq!(rank("/Users/me/Documents/locked.bin"), 0);
        assert_eq!(rank("/Users/me/Documents/Trips/a.bin"), 1);
        assert_eq!(rank("/Users/me/code/app/src/a.bin"), 1);
        assert_eq!(rank("/Users/me/Downloads/Taxes/a.bin"), 1);
        assert_eq!(rank("/Users/me/Documents/a.bin"), 2);
        assert_eq!(rank("/Users/me/Pictures/a.bin"), 2);
        assert_eq!(rank("/Users/me/Movies/a.bin"), 2);
        assert_eq!(rank("/Users/me/Music/a.bin"), 2);
        assert_eq!(
            rank("/Users/me/Library/Mobile Documents/com~apple~CloudDocs/a.bin"),
            2
        );
        // A folder of one's own in iCloud Drive is filing.
        assert_eq!(
            rank("/Users/me/Library/Mobile Documents/com~apple~CloudDocs/Notes/a.bin"),
            1
        );
        assert_eq!(rank("/Users/me/Desktop/a.bin"), 3);
        assert_eq!(rank("/Users/me/a.bin"), 3);
        assert_eq!(rank("/Users/me/Downloads/a.bin"), 4);
        assert_eq!(rank("/Users/me/Pictures/Screenshots/a.png"), 4);
        // An installed app ranks with filed copies: its Downloads copy is
        // the one ticked, however new.
        let mut t = VirtualTree::new(1_800_000_000);
        t.package("/Applications/Foo.app")
            .package("~/Applications/Bar.app")
            .package("~/Downloads/Foo.app");
        let apps = t.finish();
        let r = |p: &str| place_rank(&apps, id(&apps, p), &scope());
        assert_eq!(r("/Applications/Foo.app"), 1);
        assert_eq!(r("/Users/me/Applications/Bar.app"), 1);
        assert_eq!(r("/Users/me/Downloads/Foo.app"), 4);
        // Screenshots saved to the Desktop (macOS's default) leave the
        // Desktop at its own rank.
        let desk = DupeScope {
            screenshot_dir: Some("~/Desktop".to_string()),
            ..scope()
        };
        assert_eq!(
            place_rank(&index, id(&index, "/Users/me/Desktop/a.bin"), &desk),
            3
        );
    }
}
