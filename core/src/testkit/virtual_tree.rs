//! An in-memory tree at real-looking paths (`/Users/me/...`,
//! `/Library/...`), for tests that need places a temporary folder can't be,
//! such as `/Library/Application Support` or a home at `/Users/me`.
//!
//! Test support, not engine API. Paths are absolute display paths; missing
//! parent folders are made. Every node gets its own inode. A node below a
//! package ([`VirtualTree::package`]) is marked inside it, as a scan would.

use crate::index::{flags, BundleInfo, Index, IndexBuilder, NodeId};
use crate::scan::attrs::{ObjType, RawEntry};
use std::collections::HashMap;
use std::path::Path;

/// The home folder of the user a [`VirtualTree`] is classified as.
pub const VIRTUAL_HOME: &str = "/Users/me";

const DAY: i64 = 86_400;

/// A tree built in memory, classified as the user [`VIRTUAL_HOME`].
pub struct VirtualTree {
    builder: IndexBuilder,
    ids: HashMap<String, NodeId>,
    flags: HashMap<NodeId, u16>,
    bundles: Vec<(NodeId, BundleInfo)>,
    now: i64,
    next_inode: u64,
}

impl VirtualTree {
    /// An empty tree whose ages are counted back from `now` (Unix seconds).
    pub fn new(now: i64) -> VirtualTree {
        let builder = IndexBuilder::new(Path::new("/System/Volumes/Data"));
        let mut ids = HashMap::new();
        ids.insert(String::new(), builder.root());
        VirtualTree {
            builder,
            ids,
            flags: HashMap::new(),
            bundles: Vec::new(),
            now,
            next_inode: 2,
        }
    }

    /// `path` with a leading `~` made [`VIRTUAL_HOME`], without the leading
    /// and trailing `/`.
    fn key(path: &str) -> String {
        let full = match path.strip_prefix('~') {
            Some(rest) => format!("{VIRTUAL_HOME}{rest}"),
            None => path.to_string(),
        };
        full.trim_matches('/').to_string()
    }

    fn add(&mut self, path: &str, kind: ObjType, bytes: u64, days_old: u32, bits: u16) -> NodeId {
        let key = Self::key(path);
        if let Some(&id) = self.ids.get(&key) {
            return id;
        }
        let (parent, name) = key.rsplit_once('/').unwrap_or(("", &key));
        let parent_id = match self.ids.get(parent) {
            Some(&id) => id,
            None => self.add(&format!("/{parent}"), ObjType::Dir, 0, days_old, 0),
        };
        let parent_flags = self.flags.get(&parent_id).copied().unwrap_or(0);
        let inherited = if parent_flags & (flags::PACKAGE | flags::IN_PACKAGE) != 0 {
            flags::IN_PACKAGE
        } else {
            0
        };
        let bits = bits | inherited;
        self.next_inode += 1;
        let e = RawEntry {
            name: name.as_bytes().to_vec(),
            kind,
            dev: 1,
            inode: self.next_inode,
            link_count: 1,
            logical: bytes,
            allocated: bytes,
            private_size: None,
            clone_id: None,
            mtime: self.now - i64::from(days_old) * DAY,
            flags: 0,
            mount_point: false,
        };
        let id = self.builder.add(parent_id, &e, bits);
        self.flags.insert(id, bits);
        self.ids.insert(key, id);
        id
    }

    /// A file of `bytes`, modified `days_old` days ago. `~` is the home.
    pub fn file(&mut self, path: &str, bytes: u64, days_old: u32) -> &mut Self {
        self.add(path, ObjType::File, bytes, days_old, 0);
        self
    }

    /// An empty folder (or nothing, when it exists).
    pub fn dir(&mut self, path: &str) -> &mut Self {
        self.add(path, ObjType::Dir, 0, 0, 0);
        self
    }

    /// A package folder (`*.app`, `*.utm`): what is added below it is inside
    /// a package.
    pub fn package(&mut self, path: &str) -> &mut Self {
        self.add(path, ObjType::Dir, 0, 0, flags::PACKAGE);
        self
    }

    /// An `.app` package at `path` with a bundle id, holding a `bytes` file.
    pub fn app(&mut self, path: &str, bundle_id: &str, bytes: u64) -> &mut Self {
        let id = self.add(path, ObjType::Dir, 0, 0, flags::PACKAGE);
        let name = path
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .trim_end_matches(".app")
            .to_string();
        self.bundles.push((
            id,
            BundleInfo {
                id: bundle_id.to_string(),
                name: name.clone(),
                display_name: name,
            },
        ));
        self.file(&format!("{path}/Contents/MacOS/main"), bytes, 0)
    }

    /// Roll up, then classify and apply safety as the user [`VIRTUAL_HOME`].
    pub fn finish(self) -> Index {
        let mut index = self.builder.finish();
        for (id, info) in self.bundles {
            index.set_bundle(id, info);
        }
        crate::classify::apply_with_home(&mut index, Some(VIRTUAL_HOME));
        crate::safety::apply_with_home(&mut index, Some(VIRTUAL_HOME));
        index
    }
}
