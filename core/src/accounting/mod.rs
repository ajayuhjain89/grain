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

/// Parses the output of `diskutil apfs list -plist`.
///
/// Selection rule: the first container (in `diskutil` order) that has a volume
/// with the `System` role. On a Mac with several such containers (external boot
/// disk, installer, VM images) that may not be the running system; use
/// [`parse_container_ref`] to pick one explicitly, as [`read_container`] does.
///
/// Other containers are ignored without being validated. A missing key in the
/// chosen container, malformed plist, or no System container is an `Io` error
/// of kind `InvalidData`.
pub fn parse_container(plist_bytes: &[u8]) -> Result<Container> {
    parse_container_ref(plist_bytes, None)
}

/// Like [`parse_container`], but with an explicit container choice.
///
/// Selection rule: with `Some(r)`, the container whose `ContainerReference`
/// equals `r` (for example `"disk3"`), which must also have a `System` volume;
/// otherwise `Io` with `InvalidData`. With `None`, the first container that has
/// a `System` volume.
pub fn parse_container_ref(plist_bytes: &[u8], container_ref: Option<&str>) -> Result<Container> {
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
        .filter(|c| match container_ref {
            Some(r) => get_str(c, "ContainerReference").as_deref() == Some(r),
            None => true,
        })
        .find(|c| volume_dicts(c).any(|v| roles_of(v).iter().any(|r| r == "System")))
        .ok_or_else(|| match container_ref {
            Some(r) => invalid(format!("no container `{r}` with a System volume")),
            None => invalid("no container with a System volume"),
        })?;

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

/// The `APFSContainerReference` (for example `"disk3"`) of the container
/// holding the running system's Data volume, via `diskutil info -plist`.
fn running_container_ref() -> Option<String> {
    let out = Command::new(DISKUTIL)
        .args(["info", "-plist", "/System/Volumes/Data"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let info = plist::Value::from_reader(io::Cursor::new(out.stdout)).ok()?;
    get_str(info.as_dictionary()?, "APFSContainerReference")
}

/// Runs `diskutil apfs list -plist` and parses the system container.
///
/// Selection rule: the container of the running system, found from
/// `diskutil info -plist /System/Volumes/Data` (`APFSContainerReference`). If
/// that lookup fails, falls back to the first container with a System volume
/// (see [`parse_container`]).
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
    parse_container_ref(&out.stdout, running_container_ref().as_deref())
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
        assert_eq!(c.capacity, 245_107_195_904);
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

    /// Two containers that both have a System volume.
    fn two_system_containers() -> Vec<u8> {
        fn container(r: &str, cap: u32, uuid: &str) -> String {
            format!(
                "<dict><key>ContainerReference</key><string>{r}</string>\
<key>CapacityCeiling</key><integer>{cap}</integer><key>CapacityFree</key><integer>5</integer>\
<key>Volumes</key><array><dict><key>APFSVolumeUUID</key><string>{uuid}</string>\
<key>CapacityInUse</key><integer>1</integer>\
<key>Roles</key><array><string>System</string></array></dict></array></dict>"
            )
        }
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict>\
<key>Containers</key><array>{}{}</array></dict></plist>",
            container("disk3", 100, "first"),
            container("disk9", 200, "second")
        )
        .into_bytes()
    }

    #[test]
    fn container_ref_selects_the_named_container() {
        let xml = two_system_containers();
        assert_eq!(
            parse_container_ref(&xml, Some("disk9")).unwrap().capacity,
            200
        );
        assert_eq!(
            parse_container_ref(&xml, Some("disk3")).unwrap().capacity,
            100
        );
        // Without a reference, the first System container wins.
        assert_eq!(parse_container(&xml).unwrap().capacity, 100);
    }

    #[test]
    fn unknown_container_ref_is_invalid_data() {
        let xml = two_system_containers();
        assert!(is_invalid_data(
            parse_container_ref(&xml, Some("disk42")).unwrap_err()
        ));
        // The fixture's non-System containers do not qualify either.
        assert!(is_invalid_data(
            parse_container_ref(FIXTURE, Some("disk1")).unwrap_err()
        ));
    }

    #[test]
    #[ignore = "reads the live APFS layout via diskutil"]
    fn live_read_container_has_data_volume() {
        let c = read_container().unwrap();
        assert!(c.data_volume().is_some());
        println!("running container ref: {:?}", running_container_ref());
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
