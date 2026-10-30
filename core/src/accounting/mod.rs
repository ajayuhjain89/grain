//! Whole-disk accounting: the APFS container, its volumes, local snapshots and
//! purgeable space. This is what lets Grain reconcile its totals against
//! System Settings.

pub mod purgeable;
pub mod snapshots;

use std::io;
use std::path::PathBuf;
use std::process::Command;

use crate::{GrainError, Result};

pub use purgeable::purgeable_bytes;
pub use snapshots::local_snapshots;

const DISKUTIL: &str = "/usr/sbin/diskutil";

/// One APFS volume, as reported by `diskutil apfs list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Volume {
    /// Volume name; empty for volumes `diskutil` does not name.
    pub name: String,
    /// `APFSVolumeUUID`.
    pub uuid: String,
    /// APFS roles (`System`, `Data`, `Preboot`, ...); may be empty.
    pub roles: Vec<String>,
    /// `CapacityInUse`: bytes the volume uses within the container.
    pub in_use: u64,
}

/// The APFS container holding the system volume group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Container {
    /// `CapacityCeiling`: total bytes of the container.
    pub capacity: u64,
    /// `CapacityFree`: unallocated bytes in the container.
    pub free: u64,
    pub volumes: Vec<Volume>,
}

impl Volume {
    /// Whether the volume carries the given APFS role.
    pub fn has_role(&self, role: &str) -> bool {
        self.roles.iter().any(|r| r == role)
    }
}

impl Container {
    /// The volume with the `Data` role.
    pub fn data_volume(&self) -> Option<&Volume> {
        self.volumes.iter().find(|v| v.has_role("Data"))
    }
}

fn invalid(what: impl Into<String>) -> GrainError {
    GrainError::Io {
        path: PathBuf::from(DISKUTIL),
        source: io::Error::new(io::ErrorKind::InvalidData, what.into()),
    }
}

fn get_u64(d: &plist::Dictionary, key: &str) -> Result<u64> {
    d.get(key)
        .and_then(plist::Value::as_unsigned_integer)
        .ok_or_else(|| invalid(format!("missing or invalid `{key}`")))
}

fn get_str(d: &plist::Dictionary, key: &str) -> Option<String> {
    d.get(key)
        .and_then(plist::Value::as_string)
        .map(str::to_owned)
}

fn roles_of(vol: &plist::Dictionary) -> Vec<String> {
    vol.get("Roles")
        .and_then(plist::Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|r| r.as_string().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn volume_dicts(container: &plist::Dictionary) -> impl Iterator<Item = &plist::Dictionary> {
    container
        .get("Volumes")
        .and_then(plist::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(plist::Value::as_dictionary)
}

/// Parses the output of `diskutil apfs list -plist` and returns the container
/// that has a volume with the `System` role.
///
/// Other containers (recovery, iSCPreboot, disk images) are ignored without
/// being validated. A missing key in the chosen container, malformed plist, or
/// no System container at all is an `Io` error of kind `InvalidData`.
pub fn parse_container(plist_bytes: &[u8]) -> Result<Container> {
    let root: plist::Value = plist::Value::from_reader(io::Cursor::new(plist_bytes))
        .map_err(|e| invalid(format!("unreadable plist: {e}")))?;
    let containers = root
        .as_dictionary()
        .and_then(|d| d.get("Containers"))
        .and_then(plist::Value::as_array)
        .ok_or_else(|| invalid("missing `Containers`"))?;

    let system = containers
        .iter()
        .filter_map(plist::Value::as_dictionary)
        .find(|c| volume_dicts(c).any(|v| roles_of(v).iter().any(|r| r == "System")))
        .ok_or_else(|| invalid("no container with a System volume"))?;

    let volumes = volume_dicts(system)
        .map(|v| {
            Ok(Volume {
                name: get_str(v, "Name").unwrap_or_default(),
                uuid: get_str(v, "APFSVolumeUUID")
                    .ok_or_else(|| invalid("missing `APFSVolumeUUID`"))?,
                roles: roles_of(v),
                in_use: get_u64(v, "CapacityInUse")?,
            })
        })
        .collect::<Result<Vec<_>>>()?;

    Ok(Container {
        capacity: get_u64(system, "CapacityCeiling")?,
        free: get_u64(system, "CapacityFree")?,
        volumes,
    })
}

/// Runs `diskutil apfs list -plist` and parses the system container.
pub fn read_container() -> Result<Container> {
    let out = Command::new(DISKUTIL)
        .args(["apfs", "list", "-plist"])
        .output()
        .map_err(|source| GrainError::Io {
            path: PathBuf::from(DISKUTIL),
            source,
        })?;
    if !out.status.success() {
        return Err(GrainError::Io {
            path: PathBuf::from(DISKUTIL),
            source: io::Error::other(format!("diskutil exited with {}", out.status)),
        });
    }
    parse_container(&out.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &[u8] = include_bytes!("../../tests/data/apfs-list.plist");

    fn is_invalid_data(e: GrainError) -> bool {
        matches!(e, GrainError::Io { source, .. } if source.kind() == io::ErrorKind::InvalidData)
    }

    #[test]
    fn parses_system_container() {
        let c = parse_container(FIXTURE).unwrap();
        assert!(c.volumes.iter().any(|v| v.roles.contains(&"System".into())));
        assert!(c.volumes.iter().any(|v| v.roles.contains(&"Data".into())));
        assert!(c.capacity > c.free);
        let data = c.data_volume().unwrap();
        assert!(data.has_role("Data"));
        assert!(!data.uuid.is_empty());
        assert!(data.in_use > 0);
    }

    #[test]
    fn garbage_is_invalid_data_not_a_panic() {
        assert!(is_invalid_data(
            parse_container(b"not a plist").unwrap_err()
        ));
    }

    #[test]
    fn container_without_system_volume_is_invalid_data() {
        let xml = br#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>Containers</key><array><dict>
<key>CapacityCeiling</key><integer>10</integer><key>CapacityFree</key><integer>5</integer>
<key>Volumes</key><array><dict><key>APFSVolumeUUID</key><string>u</string>
<key>CapacityInUse</key><integer>1</integer><key>Roles</key><array/></dict></array>
</dict></array></dict></plist>"#;
        assert!(is_invalid_data(parse_container(xml).unwrap_err()));
    }

    #[test]
    fn missing_key_in_system_container_is_invalid_data() {
        let xml = br#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>Containers</key><array><dict>
<key>CapacityCeiling</key><integer>10</integer>
<key>Volumes</key><array><dict><key>APFSVolumeUUID</key><string>u</string>
<key>CapacityInUse</key><integer>1</integer><key>Roles</key><array><string>System</string></array></dict></array>
</dict></array></dict></plist>"#;
        assert!(is_invalid_data(parse_container(xml).unwrap_err()));
    }

    #[test]
    #[ignore = "reads the live APFS layout via diskutil"]
    fn live_read_container_has_data_volume() {
        let c = read_container().unwrap();
        assert!(c.data_volume().is_some());
        let gb = |b: u64| b as f64 / 1e9;
        println!(
            "capacity {:.2} GB, free {:.2} GB",
            gb(c.capacity),
            gb(c.free)
        );
        for v in &c.volumes {
            println!(
                "  {:?} roles={:?} in_use={:.2} GB",
                v.name,
                v.roles,
                gb(v.in_use)
            );
        }
    }
}
