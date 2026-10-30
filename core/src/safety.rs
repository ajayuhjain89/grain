//! Safety levels and cleanup planning.
//!
//! Every node gets one of four [`Safety`] levels; [`apply`] writes it to
//! `Node.safety`. [`plan_cleanup`] turns a set of nodes into a [`Plan`] and
//! refuses anything protected, and [`recheck`] confirms that a node still
//! matches the disk before an action touches it. Nothing here writes, moves
//! or deletes a file.
//!
//! [`safety_for`] decides in this order, first match wins:
//!
//! 1. [`is_protected`] path: Protected.
//! 2. Category Other accounts or macOS: Protected.
//! 3. Final Cut render, proxy and optimized media inside a `*.fcpbundle`:
//!    Safe, although the files are inside a package.
//! 4. Inside a package (`IN_PACKAGE`): Protected.
//! 5. Swap and sleep image, Spotlight index, FSEvents history, Apple
//!    Intelligence and speech assets: Managed (the system owns them).
//! 6. The Safe list: Xcode DerivedData, package manager caches, project
//!    dependencies and build output, app caches, logs and diagnostics, iOS
//!    software updates: Safe.
//! 7. Everything else: Review.
//!
//! The stored level is never trusted for a decision: [`plan_cleanup`] works
//! out protection again, and it refuses everything inside a package, so Final
//! Cut media is Safe to look at but is not planned.

use crate::classify::{
    ends_with_ci, group_name, home_from_env, home_rest, matches_prefix, normalize_home, strip_dir,
    Category, Classification, ProjectPart,
};
use crate::error::{GrainError, Result};
use crate::index::{flags, Index, NodeId};
use crate::scan::attrs::ObjType;
use std::collections::HashSet;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;

/// How safe it is to remove a node. The discriminant is stored in
/// `Node.safety`; 0 there means "not computed", so a node that was never
/// processed cannot read as [`Safety::Safe`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum Safety {
    /// Regenerated on demand; removing it costs nothing but time.
    Safe = 1,
    /// Might matter to the user; needs a look first.
    Review = 2,
    /// Owned and cleaned by the system; Grain only reports it.
    Managed = 3,
    /// Never touched.
    Protected = 4,
}

impl Safety {
    /// The level stored in `Node.safety`, or `None` for 0 ("not computed")
    /// and unknown values.
    pub fn from_u8(v: u8) -> Option<Safety> {
        match v {
            1 => Some(Safety::Safe),
            2 => Some(Safety::Review),
            3 => Some(Safety::Managed),
            4 => Some(Safety::Protected),
            _ => None,
        }
    }
}

/// Path prefixes that are protected with everything below them.
const PROTECTED_PREFIXES: [&[u8]; 6] = [
    b"/System",
    b"/bin",
    b"/sbin",
    b"/private/etc",
    b"/private/var/db",
    b"/Library/Apple",
];

/// Grain's data directory, relative to a home.
const DATA_DIR: &[u8] = b"Library/Application Support/Grain";

/// Folder names that hold regenerable media inside a `*.fcpbundle`.
const FCP_MEDIA: [&[u8]; 4] = [
    b"Render Files",
    b"Proxy Media",
    b"High Quality Media",
    b"Optimized Media",
];

/// `path` without trailing slashes, but never empty: `/` stays `/`.
fn trim_slashes(path: &[u8]) -> &[u8] {
    let end = path.iter().rposition(|&b| b != b'/').map_or(0, |i| i + 1);
    if end == 0 && !path.is_empty() {
        &path[..1]
    } else {
        &path[..end]
    }
}

/// True for `path` itself and anything below it when a component of `path`
/// is a `*.photoslibrary`.
fn in_photos_library(path: &[u8]) -> bool {
    path.split(|&b| b == b'/')
        .any(|comp| ends_with_ci(comp, b".photoslibrary"))
}

/// Whether `display_path` must never be touched. Protected are `/`, `/System`,
/// `/bin`, `/sbin`, `/usr` (but not `/usr/local`), `/private/etc`,
/// `/private/var/db` and `/Library/Apple` with everything below them; the
/// exact paths `$HOME`, `$HOME/Library` and `$HOME/Library/Mobile Documents`;
/// Grain's own data directory; and every `*.photoslibrary`, inside and out.
///
/// Prefixes match whole path components (`/usrx` is not `/usr`). `IN_PACKAGE`
/// is a node flag rather than a path property and is checked by
/// [`safety_for`] and [`plan_cleanup`]. With `$HOME` unset the three
/// home-relative entries and the data directory are not recognised.
pub fn is_protected(display_path: &str) -> bool {
    let home = home_from_env();
    is_protected_in(display_path.as_bytes(), normalize_home(home.as_deref()))
}

fn is_protected_in(path: &[u8], home: Option<&str>) -> bool {
    let path = trim_slashes(path);
    if path == b"/" || in_photos_library(path) {
        return true;
    }
    if PROTECTED_PREFIXES.iter().any(|p| matches_prefix(path, p)) {
        return true;
    }
    if matches_prefix(path, b"/usr") && !matches_prefix(path, b"/usr/local") {
        return true;
    }
    let Some(rest) = home.and_then(|h| strip_dir(path, h.as_bytes())) else {
        return false;
    };
    rest.is_empty()
        || rest == b"Library"
        || rest == b"Library/Mobile Documents"
        || strip_dir(rest, DATA_DIR).is_some()
}

/// A path inside a `*.fcpbundle` that has a render, proxy or optimized media
/// folder at or above it.
fn is_fcp_media(path: &[u8]) -> bool {
    let mut in_bundle = false;
    for comp in path.split(|&b| b == b'/') {
        if in_bundle && FCP_MEDIA.iter().any(|m| comp.eq_ignore_ascii_case(m)) {
            return true;
        }
        in_bundle |= ends_with_ci(comp, b".fcpbundle");
    }
    false
}

/// `path` is at or below `~/Library/Developer/Xcode/DerivedData`.
fn is_derived_data(path: &[u8], home: Option<&str>) -> bool {
    home_rest(path, home)
        .and_then(|rest| strip_dir(rest, b"Library/Developer/Xcode/DerivedData"))
        .is_some()
}

/// The safety level for a node with classification `c`, display path
/// `display_path` and `Node.flags` `flags`. See the module docs for the
/// decision order.
pub fn safety_for(c: &Classification, display_path: &str, flags: u16) -> Safety {
    let home = home_from_env();
    safety_for_in(
        c,
        display_path.as_bytes(),
        flags,
        normalize_home(home.as_deref()),
    )
}

fn safety_for_in(c: &Classification, path: &[u8], node_flags: u16, home: Option<&str>) -> Safety {
    if is_protected_in(path, home)
        || matches!(c.category, Category::OtherAccounts | Category::MacOS)
    {
        return Safety::Protected;
    }
    if is_fcp_media(path) {
        return Safety::Safe;
    }
    if node_flags & flags::IN_PACKAGE != 0 {
        return Safety::Protected;
    }
    match c.group {
        Some(
            "Swap and sleep image"
            | "Spotlight index"
            | "FSEvents history"
            | "Apple Intelligence and speech",
        ) => return Safety::Managed,
        Some(
            "Package managers" | "App caches" | "Logs and diagnostics" | "iOS software updates",
        ) => return Safety::Safe,
        Some("Xcode") if is_derived_data(path, home) => return Safety::Safe,
        _ => {}
    }
    match c.project_part {
        Some(ProjectPart::Dependencies | ProjectPart::BuildOutput) => Safety::Safe,
        _ => Safety::Review,
    }
}

/// Write `Node.safety` for every node. Run [`crate::classify::apply`] first: the
/// level is derived from `Node.category`, `Node.group` and `Node.part`.
///
/// One pre-order pass builds each display path from its parent's, like
/// [`crate::classify::apply`]; `$HOME` is read once.
pub fn apply(index: &mut Index) {
    let home = home_from_env();
    apply_in(index, normalize_home(home.as_deref()));
}

fn apply_in(index: &mut Index, home: Option<&str>) {
    let root_display = index.display_path(index.root()).into_bytes();
    // Display path of the node being visited, built from its parent's.
    let mut path: Vec<u8> = Vec::new();
    // `lens[d]` is the length of `path` for the ancestor at depth `d`.
    let mut lens: Vec<usize> = Vec::new();
    let mut stack = vec![(index.root(), 0usize)];
    while let Some((id, depth)) = stack.pop() {
        match depth.checked_sub(1) {
            None => {
                path.clear();
                path.extend_from_slice(&root_display);
            }
            Some(up) => {
                path.truncate(lens.get(up).copied().unwrap_or(0));
                if path.last() != Some(&b'/') {
                    path.push(b'/');
                }
                path.extend_from_slice(index.name(id));
            }
        }
        lens.truncate(depth);
        lens.push(path.len());

        let node = index.node(id);
        let class = Classification {
            category: Category::from_u8(node.category).unwrap_or(Category::Other),
            group: group_name(node.group),
            owner: None,
            project_part: ProjectPart::from_u8(node.part),
        };
        let safety = safety_for_in(&class, &path, node.flags, home);
        stack.extend(index.children(id).map(|c| (c, depth + 1)));
        index.node_mut(id).safety = safety as u8;
    }
}

/// What a cleanup would do, worked out before anything is touched.
#[derive(Debug, Default)]
pub struct Plan {
    /// The nodes to act on, in the caller's order. Duplicates and nodes
    /// inside another target are left out: their bytes are already counted.
    pub targets: Vec<NodeId>,
    /// Allocated bytes of the targets.
    pub bytes: u64,
    /// Bytes that would actually come back: the targets' private sizes, so a
    /// clone that shares all its blocks counts 0.
    pub reclaimable: u64,
    /// Targets that were turned down, with the reason: `Protected` for a
    /// protected item, `NotFound` for an id that is not in the index.
    pub refused: Vec<(NodeId, GrainError)>,
}

/// The reason `id` must not be planned, if any. Protection is worked out
/// here again from the path and the flags, not read from `Node.safety` alone.
fn refusal(index: &Index, id: NodeId, home: Option<&str>) -> Option<GrainError> {
    let node = index.node(id);
    let protected = node.flags & (flags::IN_PACKAGE | flags::PROTECTED) != 0
        || Safety::from_u8(node.safety) == Some(Safety::Protected)
        || matches!(
            Category::from_u8(node.category),
            Some(Category::OtherAccounts | Category::MacOS)
        )
        || is_protected_in(index.display_path(id).as_bytes(), home);
    protected.then(|| GrainError::Protected(index.path(id)))
}

/// Some proper ancestor of `id` is in `set`.
fn has_ancestor_in(index: &Index, id: NodeId, set: &HashSet<NodeId>) -> bool {
    let mut cur = index.node(id).parent;
    // A valid index has no cycles; the bound keeps a corrupt one finite.
    for _ in 0..index.len() {
        if cur as usize >= index.len() {
            break;
        }
        let parent = NodeId(cur);
        if set.contains(&parent) {
            return true;
        }
        cur = index.node(parent).parent;
    }
    false
}

/// Plan removing `targets`. Protected targets (see [`is_protected`], plus
/// anything inside a package, other accounts and macOS) are refused with
/// [`GrainError::Protected`], and ids outside the index with
/// [`GrainError::NotFound`]. A symlink is planned as the link itself, never
/// its target. A hard-link duplicate adds no bytes, as in the folder rollups.
///
/// The plan only describes; run [`recheck`] on each target right before
/// acting on it.
pub fn plan_cleanup(index: &Index, targets: &[NodeId]) -> Plan {
    let home = home_from_env();
    plan_cleanup_in(index, targets, normalize_home(home.as_deref()))
}

fn plan_cleanup_in(index: &Index, targets: &[NodeId], home: Option<&str>) -> Plan {
    let mut plan = Plan::default();
    let mut seen = HashSet::new();
    let mut accepted = Vec::new();
    for &id in targets {
        if !seen.insert(id) {
            continue;
        }
        if id.index() >= index.len() {
            plan.refused
                .push((id, GrainError::NotFound(PathBuf::new())));
        } else if let Some(err) = refusal(index, id, home) {
            plan.refused.push((id, err));
        } else {
            accepted.push(id);
        }
    }
    let accepted_set: HashSet<NodeId> = accepted.iter().copied().collect();
    for id in accepted {
        if has_ancestor_in(index, id, &accepted_set) {
            continue;
        }
        let node = index.node(id);
        if node.flags & flags::HARDLINK_DUP == 0 {
            plan.bytes = plan.bytes.saturating_add(node.allocated);
            plan.reclaimable = plan.reclaimable.saturating_add(node.private);
        }
        plan.targets.push(id);
    }
    plan
}

fn obj_type(file_type: std::fs::FileType) -> ObjType {
    if file_type.is_dir() {
        ObjType::Dir
    } else if file_type.is_symlink() {
        ObjType::Symlink
    } else if file_type.is_file() {
        ObjType::File
    } else {
        ObjType::Other
    }
}

/// Check that `id` still is what the scan saw, right before an action.
///
/// Stats the real path without following symlinks and returns
/// [`GrainError::Changed`] when the inode, the entry type or the mtime (whole
/// seconds) differ, or, for anything but a folder, the logical size. A
/// folder's stored size is the sum over its children, not its own size, so it
/// is not compared; its children are rechecked on their own. A path that is
/// gone gives [`GrainError::NotFound`], an unreadable one
/// [`GrainError::PermissionDenied`], an id outside the index
/// [`GrainError::NotFound`] with an empty path. Read-only.
pub fn recheck(index: &Index, id: NodeId) -> Result<()> {
    if id.index() >= index.len() {
        return Err(GrainError::NotFound(PathBuf::new()));
    }
    let path = index.path(id);
    let meta = match std::fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(e) => {
            return Err(match e.kind() {
                std::io::ErrorKind::NotFound => GrainError::NotFound(path),
                std::io::ErrorKind::PermissionDenied => GrainError::PermissionDenied(path),
                _ => GrainError::Io { path, source: e },
            })
        }
    };
    let node = index.node(id);
    let kind = obj_type(meta.file_type());
    let same = meta.ino() == node.inode
        && kind == node.obj_type()
        && meta.mtime() == node.mtime
        && (kind == ObjType::Dir || meta.len() == node.logical);
    if same {
        Ok(())
    } else {
        Err(GrainError::Changed(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classify::{self, group_name};
    use crate::index::IndexBuilder;
    use crate::scan::attrs::{ObjType, RawEntry};
    use crate::scan::{scan, CancelToken, NoProgress, ScanOptions};
    use crate::testkit::Fixture;
    use std::collections::HashMap;
    use std::fs::{self, File};
    use std::path::Path;
    use std::time::Duration;

    const ME: &str = "/Users/me";

    fn home() -> String {
        std::env::var("HOME").expect("HOME is set")
    }

    fn entry(name: &[u8], kind: ObjType, allocated: u64) -> RawEntry {
        RawEntry {
            name: name.to_vec(),
            kind,
            dev: 1,
            inode: 1,
            link_count: 1,
            logical: allocated,
            allocated,
            private_size: None,
            clone_id: None,
            mtime: 0,
            flags: 0,
            mount_point: false,
        }
    }

    /// An in-memory index rooted at the Data volume, so display paths are
    /// absolute macOS paths (`/Users/me/...`) on any host.
    struct Tree {
        builder: IndexBuilder,
        ids: HashMap<String, NodeId>,
    }

    impl Tree {
        fn new() -> Tree {
            let builder = IndexBuilder::new(Path::new("/System/Volumes/Data"));
            let mut ids = HashMap::new();
            ids.insert(String::new(), builder.root());
            Tree { builder, ids }
        }

        /// Add `path` (relative to `/`), creating missing parent folders.
        fn add(&mut self, path: &str, e: RawEntry, node_flags: u16) -> NodeId {
            let (parent, _) = path.rsplit_once('/').unwrap_or(("", path));
            let parent_id = match self.ids.get(parent) {
                Some(&id) => id,
                None => self.add(parent, entry(b"", ObjType::Dir, 0), 0),
            };
            let name = path.rsplit('/').next().expect("name");
            let e = RawEntry {
                name: name.as_bytes().to_vec(),
                ..e
            };
            let id = self.builder.add(parent_id, &e, node_flags);
            self.ids.insert(path.to_string(), id);
            id
        }

        fn file(&mut self, path: &str, size: u64) -> NodeId {
            self.add(path, entry(b"", ObjType::File, size), 0)
        }

        fn file_flags(&mut self, path: &str, size: u64, node_flags: u16) -> NodeId {
            self.add(path, entry(b"", ObjType::File, size), node_flags)
        }

        fn dir(&mut self, path: &str, node_flags: u16) -> NodeId {
            self.add(path, entry(b"", ObjType::Dir, 0), node_flags)
        }

        fn id(&self, path: &str) -> NodeId {
            self.ids[path]
        }

        /// Classify and apply safety as the user `/Users/me`.
        fn finish(self) -> Index {
            let mut index = self.builder.finish();
            classify::apply_with_home(&mut index, Some(ME));
            apply_in(&mut index, Some(ME));
            index
        }
    }

    fn level(index: &Index, path: &str) -> Safety {
        let id = index
            .find(Path::new(path))
            .unwrap_or_else(|| panic!("no node {path}"));
        Safety::from_u8(index.node(id).safety).unwrap_or_else(|| panic!("safety not set: {path}"))
    }

    fn class(
        category: Category,
        group: Option<&'static str>,
        part: Option<ProjectPart>,
    ) -> Classification {
        Classification {
            category,
            group,
            owner: None,
            project_part: part,
        }
    }

    fn plain(path: &str, node_flags: u16) -> Safety {
        safety_for_in(
            &class(Category::Other, None, None),
            path.as_bytes(),
            node_flags,
            Some(ME),
        )
    }

    fn grouped(group: &'static str, path: &str, node_flags: u16) -> Safety {
        safety_for_in(
            &class(Category::Developer, Some(group), None),
            path.as_bytes(),
            node_flags,
            Some(ME),
        )
    }

    fn scanned(f: &Fixture) -> Index {
        scan(
            &ScanOptions::new(f.root()),
            &NoProgress,
            &CancelToken::new(),
        )
        .expect("scan")
        .index
    }

    fn at(index: &Index, rel: &str) -> NodeId {
        index
            .find(&index.root_path().join(rel))
            .unwrap_or_else(|| panic!("no node {rel}"))
    }

    // The six tests from the brief.

    #[test]
    fn protected_paths() {
        assert!(is_protected("/System/Library/Kernels"));
        assert!(!is_protected("/usr/local/bin/x"));
        assert!(is_protected(&home()));
    }

    #[test]
    fn plan_refuses_protected_and_in_package() {
        let mut f = Fixture::new();
        f.file("Foo.app/Contents/MacOS/foo", 4096)
            .file("keep/big.bin", 8192);
        let index = scanned(&f);
        let inner = at(&index, "Foo.app/Contents/MacOS/foo");
        assert!(index.node(inner).flags & flags::IN_PACKAGE != 0);
        let keep = at(&index, "keep/big.bin");

        let plan = plan_cleanup(&index, &[inner, keep]);

        assert_eq!(plan.targets, vec![keep]);
        assert_eq!(plan.bytes, index.node(keep).allocated);
        assert_eq!(plan.refused.len(), 1);
        assert_eq!(plan.refused[0].0, inner);
        assert!(matches!(&plan.refused[0].1, GrainError::Protected(p) if p == &index.path(inner)));
    }

    #[test]
    fn plan_counts_clone_private_size_as_reclaimable() {
        let mut t = Tree::new();
        let clone = t.add(
            "Users/me/Movies/clone.mov",
            RawEntry {
                private_size: Some(0),
                ..entry(b"", ObjType::File, 1_000_000)
            },
            0,
        );
        let index = t.builder.finish();
        assert!(index.node(clone).flags & flags::CLONE != 0);

        let plan = plan_cleanup(&index, &[clone]);

        assert_eq!(plan.targets, vec![clone]);
        assert_eq!(plan.bytes, 1_000_000);
        assert_eq!(plan.reclaimable, 0);
        assert!(plan.refused.is_empty());
    }

    #[test]
    fn recheck_detects_modification() {
        let mut f = Fixture::new();
        f.file("a/data.bin", 1000);
        let index = scanned(&f);
        let id = at(&index, "a/data.bin");
        recheck(&index, id).expect("unchanged file passes");

        fs::write(f.root().join("a/data.bin"), vec![1u8; 2500]).expect("rewrite");

        assert!(matches!(recheck(&index, id), Err(GrainError::Changed(_))));
    }

    #[test]
    fn recheck_detects_replacement() {
        let mut f = Fixture::new();
        f.file("a/data.bin", 1000);
        let index = scanned(&f);
        let id = at(&index, "a/data.bin");
        let original = f.root().join("a/data.bin");
        let old = fs::metadata(&original).expect("stat");

        // Same name, size and mtime; only the inode differs.
        let beside = f.root().join("a/data.new");
        fs::write(&beside, vec![0xA5u8; 1000]).expect("write replacement");
        File::options()
            .write(true)
            .open(&beside)
            .expect("open")
            .set_modified(old.modified().expect("mtime"))
            .expect("set mtime");
        fs::rename(&beside, &original).expect("rename over original");

        assert!(matches!(recheck(&index, id), Err(GrainError::Changed(_))));
    }

    #[test]
    fn symlink_target_is_never_planned() {
        let mut f = Fixture::new();
        f.file("real/big.bin", 1_000_000)
            .symlink("real/big.bin", "links/link");
        let index = scanned(&f);
        let link = at(&index, "links/link");
        let big = at(&index, "real/big.bin");
        assert_eq!(index.node(link).obj_type(), ObjType::Symlink);

        let plan = plan_cleanup(&index, &[link]);

        assert_eq!(plan.targets, vec![link]);
        assert!(!plan.targets.contains(&big));
        assert_eq!(plan.bytes, index.node(link).allocated);
        assert!(plan.bytes < 1_000_000);
        assert!(plan.refused.is_empty());
    }

    // Rulings.

    #[test]
    fn safety_discriminants_and_from_u8() {
        assert_eq!(Safety::Safe as u8, 1);
        assert_eq!(Safety::Review as u8, 2);
        assert_eq!(Safety::Managed as u8, 3);
        assert_eq!(Safety::Protected as u8, 4);
        assert_eq!(Safety::from_u8(0), None);
        assert_eq!(Safety::from_u8(5), None);
        for s in [
            Safety::Safe,
            Safety::Review,
            Safety::Managed,
            Safety::Protected,
        ] {
            assert_eq!(Safety::from_u8(s as u8), Some(s));
        }
    }

    #[test]
    fn protected_prefixes_match_at_component_boundaries() {
        for p in [
            "/",
            "/System",
            "/System/Library/CoreServices",
            "/bin/sh",
            "/sbin",
            "/usr",
            "/usr/bin/ls",
            "/usr/localx",
            "/private/etc/hosts",
            "/private/var/db/dslocal",
            "/Library/Apple/System",
            "/Library/Apple",
        ] {
            assert!(is_protected_in(p.as_bytes(), Some(ME)), "{p}");
        }
        for p in [
            "/usrx",
            "/usrx/bin",
            "/usr/local",
            "/usr/local/bin/x",
            "/binary",
            "/sbinx",
            "/Systems",
            "/private",
            "/private/etcetera",
            "/private/var/dbx",
            "/private/var/folders/zz",
            "/Library",
            "/Library/Application Support",
            "/Library/Apples",
            "/Users",
            "/Applications/Foo.app",
        ] {
            assert!(!is_protected_in(p.as_bytes(), Some(ME)), "{p}");
        }
    }

    #[test]
    fn protected_home_entries_are_exact() {
        for p in [
            "/Users/me",
            "/Users/me/",
            "/Users/me/Library",
            "/Users/me/Library/Mobile Documents",
        ] {
            assert!(is_protected_in(p.as_bytes(), Some(ME)), "{p}");
        }
        for p in [
            "/Users/me2",
            "/Users/me/Documents",
            "/Users/me/Library/Caches",
            "/Users/me/Library/Mobile Documents/com~apple~CloudDocs/x",
            "/Users/me/Library/Application Support",
            "/Users/you",
        ] {
            assert!(!is_protected_in(p.as_bytes(), Some(ME)), "{p}");
        }
        // Without a home only the home-relative entries are off.
        assert!(!is_protected_in(b"/Users/me", None));
        assert!(!is_protected_in(b"/Users/me/Library", None));
        assert!(is_protected_in(b"/System/x", None));
        assert!(is_protected_in(b"/", None));
        // The public wrapper reads $HOME.
        let lib = format!("{}/Library", home());
        assert!(is_protected(&lib));
    }

    #[test]
    fn grain_data_dir_is_protected_with_everything_below() {
        let dir = "/Users/me/Library/Application Support/Grain";
        assert!(is_protected_in(dir.as_bytes(), Some(ME)));
        assert!(is_protected_in(
            format!("{dir}/snapshots/vol.bin").as_bytes(),
            Some(ME)
        ));
        assert!(!is_protected_in(
            b"/Users/me/Library/Application Support/GrainX/a",
            Some(ME)
        ));
        assert!(!is_protected_in(
            b"/Users/me/Library/Application Support/Other",
            Some(ME)
        ));
    }

    #[test]
    fn photoslibrary_is_one_protected_unit() {
        for p in [
            "/Users/me/Pictures/Photos Library.photoslibrary",
            "/Users/me/Pictures/Photos Library.photoslibrary/originals/A/a.heic",
            "/Volumes/X/Old.PhotosLibrary/database/Photos.sqlite",
        ] {
            assert!(is_protected_in(p.as_bytes(), Some(ME)), "{p}");
        }
        for p in [
            "/Users/me/Pictures/x.photoslibraryx/a",
            "/Users/me/Pictures/photoslibrary",
            "/Users/me/Pictures/.photoslibrary",
            "/Users/me/Pictures",
        ] {
            assert!(!is_protected_in(p.as_bytes(), Some(ME)), "{p}");
        }
    }

    #[test]
    fn decision_order() {
        let nonsense = class(Category::Developer, Some("Package managers"), None);
        // 1. Protected path beats everything, even a Safe group.
        assert_eq!(
            safety_for_in(&nonsense, b"/usr/lib/x", 0, Some(ME)),
            Safety::Protected
        );
        assert_eq!(
            safety_for_in(
                &nonsense,
                b"/System/Foo.fcpbundle/Render Files/r.mov",
                0,
                Some(ME)
            ),
            Safety::Protected
        );
        // 2. Other accounts and macOS.
        for category in [Category::OtherAccounts, Category::MacOS] {
            assert_eq!(
                safety_for_in(
                    &class(category, Some("App caches"), None),
                    b"/Users/ana/Library/Caches/x",
                    0,
                    Some(ME)
                ),
                Safety::Protected
            );
        }
        // 3. Final Cut media is Safe even inside the package ...
        let fcp = "/Users/me/Movies/Lib.fcpbundle";
        for media in [
            "Event/Render Files/r.mov",
            "Event/Transcoded Media/High Quality Media/o.mov",
            "Event/Transcoded Media/Proxy Media/p.mov",
            "Event/Optimized Media/o.mov",
            "Event/render files",
            "Event/RENDER FILES/r.mov",
        ] {
            let path = format!("{fcp}/{media}");
            assert_eq!(plain(&path, flags::IN_PACKAGE), Safety::Safe, "{path}");
        }
        // ... but originals in the same package are not (4).
        for original in [
            "Event/Original Media/a.mov",
            "Event/CurrentVersion.fcpevent",
        ] {
            let path = format!("{fcp}/{original}");
            assert_eq!(plain(&path, flags::IN_PACKAGE), Safety::Protected, "{path}");
        }
        // A "Render Files" folder outside a .fcpbundle means nothing.
        assert_eq!(
            plain("/Users/me/Movies/Render Files/r.mov", 0),
            Safety::Review
        );
        // 4. Anything else in a package is protected, whatever its group.
        assert_eq!(
            grouped(
                "App caches",
                "/Applications/Foo.app/Contents/x",
                flags::IN_PACKAGE
            ),
            Safety::Protected
        );
        // 5. Managed beats the default; 6. Safe list; 7. Review.
        assert_eq!(plain("/Users/me/Downloads/a.bin", 0), Safety::Review);
    }

    #[test]
    fn managed_groups() {
        for group in [
            "Swap and sleep image",
            "Spotlight index",
            "FSEvents history",
            "Apple Intelligence and speech",
        ] {
            assert_eq!(
                grouped(group, "/Library/Something/x", 0),
                Safety::Managed,
                "{group}"
            );
        }
        // Swap lives under /private/var/vm: not a protected prefix.
        assert_eq!(
            grouped("Swap and sleep image", "/private/var/vm/swapfile0", 0),
            Safety::Managed
        );
    }

    #[test]
    fn safe_list() {
        for (group, path) in [
            ("Package managers", "/Users/me/.npm/_cacache/x"),
            ("App caches", "/Users/me/Library/Caches/com.foo/x"),
            ("Logs and diagnostics", "/Users/me/Library/Logs/x.log"),
            (
                "iOS software updates",
                "/Users/me/Library/iTunes/iPhone Software Updates/a.ipsw",
            ),
            ("Xcode", "/Users/me/Library/Developer/Xcode/DerivedData"),
            (
                "Xcode",
                "/Users/me/Library/Developer/Xcode/DerivedData/App-abc/Build/x.o",
            ),
        ] {
            assert_eq!(grouped(group, path, 0), Safety::Safe, "{path}");
        }
        // Other Xcode data (Archives, device support) needs a look.
        for path in [
            "/Users/me/Library/Developer/Xcode/Archives/a.xcarchive",
            "/Users/me/Library/Developer/Xcode/DerivedDataX/a",
            "/Users/me/Library/Developer/Xcode",
        ] {
            assert_eq!(grouped("Xcode", path, 0), Safety::Review, "{path}");
        }
        // Everything else in Developer is Review.
        assert_eq!(
            grouped("Toolchains", "/Users/me/.rustup/toolchains/x", 0),
            Safety::Review
        );
        assert_eq!(
            grouped(
                "Docker",
                "/Users/me/Library/Containers/com.docker.docker/x",
                0
            ),
            Safety::Review
        );
    }

    #[test]
    fn project_dependencies_and_build_output_are_safe() {
        let part = |p| {
            safety_for_in(
                &class(Category::Projects, None, Some(p)),
                b"/Users/me/proj/x",
                0,
                Some(ME),
            )
        };
        assert_eq!(part(ProjectPart::Dependencies), Safety::Safe);
        assert_eq!(part(ProjectPart::BuildOutput), Safety::Safe);
        assert_eq!(part(ProjectPart::Source), Safety::Review);
        assert_eq!(part(ProjectPart::GitHistory), Safety::Review);
    }

    #[test]
    fn group_names_used_by_safety_exist_in_classify() {
        let known: Vec<&str> = (1..=u8::MAX).filter_map(group_name).collect();
        for name in [
            "Swap and sleep image",
            "Spotlight index",
            "FSEvents history",
            "Apple Intelligence and speech",
            "Xcode",
            "Package managers",
            "App caches",
            "Logs and diagnostics",
            "iOS software updates",
        ] {
            assert!(known.contains(&name), "{name}");
        }
    }

    #[test]
    fn apply_writes_node_safety_from_classification() {
        let mut t = Tree::new();
        t.file(
            "Users/me/Library/Developer/Xcode/DerivedData/App-1/Build/x.o",
            10,
        );
        t.file("Users/me/Library/Developer/Xcode/Archives/a.xcarchive", 10);
        t.file(".Spotlight-V100/Store-V2/db", 10);
        t.file("Users/me/Downloads/a.bin", 10);
        t.file("System/Library/CoreServices/x", 10);
        t.file("Users/ana/Documents/secret.pdf", 10);
        t.file("Users/me/proj/package.json", 10);
        t.file("Users/me/proj/src/main.js", 10);
        t.file("Users/me/proj/node_modules/dep/index.js", 10);
        t.file("Users/me/proj/target/out.o", 10);
        t.dir("Applications/Foo.app", flags::PACKAGE);
        t.file_flags("Applications/Foo.app/Contents/x", 10, flags::IN_PACKAGE);
        t.dir("Users/me/Movies/Lib.fcpbundle", flags::PACKAGE);
        t.file_flags(
            "Users/me/Movies/Lib.fcpbundle/Ev/Render Files/r.mov",
            10,
            flags::IN_PACKAGE,
        );
        t.file_flags(
            "Users/me/Movies/Lib.fcpbundle/Ev/Original Media/o.mov",
            10,
            flags::IN_PACKAGE,
        );
        let mut index = t.builder.finish();
        classify::apply_with_home(&mut index, Some(ME));
        assert!(index.ids().all(|id| index.node(id).safety == 0));

        apply_in(&mut index, Some(ME));

        use Safety::*;
        for (path, want) in [
            ("/Users/me/Library/Developer/Xcode/DerivedData", Safe),
            (
                "/Users/me/Library/Developer/Xcode/DerivedData/App-1/Build/x.o",
                Safe,
            ),
            (
                "/Users/me/Library/Developer/Xcode/Archives/a.xcarchive",
                Review,
            ),
            ("/.Spotlight-V100/Store-V2/db", Managed),
            ("/Users/me/Downloads/a.bin", Review),
            ("/System/Library/CoreServices/x", Protected),
            ("/Users/ana/Documents/secret.pdf", Protected),
            ("/Users/ana", Protected),
            ("/Users/me", Protected),
            ("/", Protected),
            ("/Users/me/proj/src/main.js", Review),
            ("/Users/me/proj/node_modules/dep/index.js", Safe),
            ("/Users/me/proj/target/out.o", Safe),
            ("/Applications/Foo.app/Contents/x", Protected),
            ("/Users/me/Movies/Lib.fcpbundle/Ev/Render Files/r.mov", Safe),
            (
                "/Users/me/Movies/Lib.fcpbundle/Ev/Original Media/o.mov",
                Protected,
            ),
        ] {
            assert_eq!(level(&index, path), want, "{path}");
        }
        assert!(
            index
                .ids()
                .all(|id| Safety::from_u8(index.node(id).safety).is_some()),
            "every node gets a level"
        );
    }

    #[test]
    fn apply_uses_the_public_home() {
        // The public `apply` reads $HOME: the home directory itself is Protected.
        let mut t = Tree::new();
        let h = home();
        let rel = h.trim_start_matches('/');
        let file = t.file(&format!("{rel}/notes.txt"), 10);
        let mut index = t.builder.finish();
        apply(&mut index);
        assert_eq!(index.node(file).safety, Safety::Review as u8);
        let home_id = index.find(Path::new(&h)).expect("home node");
        assert_eq!(index.node(home_id).safety, Safety::Protected as u8);
    }

    #[test]
    fn plan_drops_duplicate_and_nested_targets() {
        let mut t = Tree::new();
        t.file("Users/me/proj/a.bin", 100);
        t.file("Users/me/proj/sub/b.bin", 200);
        t.file("Users/me/other/c.bin", 400);
        let (proj, a, sub, b, c) = (
            t.id("Users/me/proj"),
            t.id("Users/me/proj/a.bin"),
            t.id("Users/me/proj/sub"),
            t.id("Users/me/proj/sub/b.bin"),
            t.id("Users/me/other/c.bin"),
        );
        let index = t.builder.finish();
        let want_bytes = index.node(proj).allocated + index.node(c).allocated;

        for targets in [vec![proj, a, sub, b, c, proj], vec![b, sub, a, c, proj]] {
            let plan = plan_cleanup_in(&index, &targets, Some(ME));
            let mut got = plan.targets.clone();
            got.sort();
            let mut want = vec![proj, c];
            want.sort();
            assert_eq!(got, want);
            assert_eq!(plan.bytes, want_bytes);
            assert_eq!(plan.reclaimable, want_bytes);
            assert!(plan.refused.is_empty());
        }
        // Targets keep the caller's order.
        let plan = plan_cleanup_in(&index, &[c, proj], Some(ME));
        assert_eq!(plan.targets, vec![c, proj]);
    }

    #[test]
    fn plan_counts_a_hardlink_duplicate_as_nothing() {
        let mut t = Tree::new();
        t.file("Users/me/a/orig.bin", 5000);
        let dup = t.file_flags("Users/me/b/dup.bin", 5000, flags::HARDLINK_DUP);
        let orig = t.id("Users/me/a/orig.bin");
        let index = t.builder.finish();

        let plan = plan_cleanup_in(&index, &[orig, dup], Some(ME));

        assert_eq!(plan.targets, vec![orig, dup]);
        assert_eq!(plan.bytes, 5000);
        assert_eq!(plan.reclaimable, 5000);
    }

    #[test]
    fn plan_rederives_protection_and_does_not_trust_stored_safety() {
        let mut t = Tree::new();
        let sys = t.file("System/Library/x", 10);
        let lib = t.file("Users/me/Pictures/L.photoslibrary/originals/a.heic", 10);
        let lib_root = t.id("Users/me/Pictures/L.photoslibrary");
        let grain = t.file("Users/me/Library/Application Support/Grain/snap.bin", 10);
        let home_dir = t.id("Users/me");
        let ana = t.file("Users/ana/a.pdf", 10);
        let stored = t.file("Users/me/Downloads/stored.bin", 10);
        let fine = t.file("Users/me/Downloads/fine.bin", 10);
        let mut index = t.builder.finish();
        // Nothing was applied: safety is 0 everywhere. Category of ana's file
        // comes from classify, which does not need safety.
        classify::apply_with_home(&mut index, Some(ME));
        index.node_mut(stored).safety = Safety::Protected as u8;

        let all = [sys, lib, lib_root, grain, home_dir, ana, stored, fine];
        let plan = plan_cleanup_in(&index, &all, Some(ME));

        assert_eq!(plan.targets, vec![fine]);
        let refused: Vec<NodeId> = plan.refused.iter().map(|(id, _)| *id).collect();
        assert_eq!(
            refused,
            vec![sys, lib, lib_root, grain, home_dir, ana, stored]
        );
        for (id, err) in &plan.refused {
            assert!(
                matches!(err, GrainError::Protected(p) if p == &index.path(*id)),
                "{err:?}"
            );
        }
    }

    #[test]
    fn plan_ignores_out_of_range_ids() {
        let mut t = Tree::new();
        let ok = t.file("Users/me/a.bin", 10);
        let index = t.builder.finish();
        let bad = NodeId(index.len() as u32 + 100);

        let plan = plan_cleanup_in(&index, &[bad, ok, bad, NodeId(u32::MAX)], Some(ME));

        assert_eq!(plan.targets, vec![ok]);
        assert_eq!(plan.refused.len(), 2);
        assert_eq!(plan.refused[0].0, bad);
        assert!(matches!(&plan.refused[0].1, GrainError::NotFound(p) if p.as_os_str().is_empty()));
        assert_eq!(plan.refused[1].0, NodeId(u32::MAX));
    }

    #[test]
    fn plan_refuses_final_cut_media_inside_the_package() {
        let mut t = Tree::new();
        t.dir("Users/me/Movies/Lib.fcpbundle", flags::PACKAGE);
        let render = t.file_flags(
            "Users/me/Movies/Lib.fcpbundle/Ev/Render Files/r.mov",
            10,
            flags::IN_PACKAGE,
        );
        let index = t.finish();
        assert_eq!(
            Safety::from_u8(index.node(render).safety),
            Some(Safety::Safe)
        );

        let plan = plan_cleanup_in(&index, &[render], Some(ME));

        assert!(plan.targets.is_empty());
        assert!(matches!(plan.refused[0].1, GrainError::Protected(_)));
    }

    #[test]
    fn recheck_passes_for_unchanged_entries_of_every_kind() {
        let mut f = Fixture::new();
        f.file("d/file.bin", 3000)
            .symlink("d/file.bin", "d/link")
            .dir("empty");
        let index = scanned(&f);
        for rel in ["d", "d/file.bin", "d/link", "empty"] {
            recheck(&index, at(&index, rel)).unwrap_or_else(|e| panic!("{rel}: {e}"));
        }
        recheck(&index, index.root()).expect("root");
    }

    #[test]
    fn recheck_reports_missing_and_out_of_range() {
        let mut f = Fixture::new();
        f.file("a/data.bin", 1000);
        let index = scanned(&f);
        let id = at(&index, "a/data.bin");
        fs::remove_file(f.root().join("a/data.bin")).expect("remove");

        assert!(matches!(
            recheck(&index, id),
            Err(GrainError::NotFound(p)) if p == index.path(id)
        ));
        assert!(matches!(
            recheck(&index, NodeId(index.len() as u32)),
            Err(GrainError::NotFound(p)) if p.as_os_str().is_empty()
        ));
    }

    #[test]
    fn recheck_detects_changed_mtime_and_type() {
        let mut f = Fixture::new();
        f.file("a/data.bin", 1000).file("a/other.bin", 1000);
        let index = scanned(&f);

        // Same size, mtime moved.
        let data = at(&index, "a/data.bin");
        let path = f.root().join("a/data.bin");
        let old = fs::metadata(&path)
            .expect("stat")
            .modified()
            .expect("mtime");
        File::options()
            .write(true)
            .open(&path)
            .expect("open")
            .set_modified(old + Duration::from_secs(120))
            .expect("set mtime");
        assert!(matches!(recheck(&index, data), Err(GrainError::Changed(_))));

        // A file replaced by a directory of the same name.
        let other = at(&index, "a/other.bin");
        fs::remove_file(f.root().join("a/other.bin")).expect("remove");
        fs::create_dir(f.root().join("a/other.bin")).expect("mkdir");
        assert!(matches!(
            recheck(&index, other),
            Err(GrainError::Changed(_))
        ));
    }
}
