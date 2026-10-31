//! Every record and enum the FFI exports.
//!
//! Conventions:
//! - `category: u8` is the `Category` discriminant as the core stores it
//!   (Videos = 1 … Unattributed = 17), 0 for none.
//! - `safety: u8` is the `Safety` discriminant (Safe = 1, Review = 2,
//!   Managed = 3, Protected = 4), 0 for none.
//! - A `category_bytes` list has 17 entries indexed by `Category::index`,
//!   that is the discriminant minus one.
//! - Sizes are allocated bytes.

#![deny(unsafe_code)]

/// A node of one generation of the index. A ref from another generation is
/// refused with `FfiError::Changed`, a ref to a node that is gone with
/// `FfiError::NotFound`.
#[derive(uniffi::Record, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeRef {
    pub generation: u64,
    pub id: u32,
}

/// How the engine starts.
#[derive(uniffi::Record, Debug, Clone, Default, PartialEq, Eq)]
pub struct EngineConfig {
    /// Grain's folder; `None` for `~/Library/Application Support/Grain`.
    /// Snapshots go in `<data_dir>/snapshots/`, the action log in
    /// `<data_dir>/history.jsonl`.
    pub data_dir: Option<String>,
    /// Fixture mode: scan this folder instead of the Data volume, with a
    /// synthetic disk (twice the scan, half of it free), and never save a
    /// snapshot. The snapshot it loads is `<data_dir>/snapshots/fixture.bin`
    /// (none without a `data_dir`).
    pub fixture_root: Option<String>,
}

/// The whole disk.
#[derive(uniffi::Record, Debug, Clone, Default, PartialEq, Eq)]
pub struct DiskInfo {
    /// The startup disk's name, as Finder shows it.
    pub name: String,
    pub capacity: u64,
    pub free: u64,
    pub purgeable: Option<u64>,
    /// `capacity − free`.
    pub used: u64,
    /// What nothing accounts for, container overhead included (the Type
    /// root's Unattributed block).
    pub unattributed: u64,
    /// System Settings' "macOS".
    pub macos: u64,
    /// System Settings' "System Data".
    pub system_data: u64,
    /// The rest of the used space, as System Settings shows it.
    pub everything_else: u64,
    /// 17 entries (see the module docs): the Type root's blocks, so macOS
    /// holds the macOS volumes, System internals the swap volume and
    /// Unattributed [`DiskInfo::unattributed`]. They sum to `used`.
    pub category_bytes: Vec<u64>,
    /// Files in the index (hard links counted once).
    pub files: u64,
}

/// What [`crate::Engine::load_snapshot`] loaded.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct LoadInfo {
    pub generation: u64,
    /// Nodes in the index, the root included.
    pub nodes: u64,
    /// How old the snapshot file is; 0 when unknown.
    pub age_secs: u64,
    pub disk: DiskInfo,
}
