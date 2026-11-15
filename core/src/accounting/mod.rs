//! Whole-disk accounting: the APFS container, its volumes, local snapshots and
//! purgeable space. This is what lets Grain reconcile its totals against
//! System Settings.

pub mod purgeable;
pub mod snapshots;
pub mod system_data;

use std::io::{self, Read};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::classify::{self, Category};
use crate::index::Index;
use crate::{GrainError, Result};

pub use purgeable::purgeable_bytes;
pub use snapshots::local_snapshots;

const DISKUTIL: &str = "/usr/sbin/diskutil";

/// How long one `diskutil` call (`apfs list`, `info`, `apfs listVolumeGroups`)
/// may take before it is killed.
const DISKUTIL_TIMEOUT: Duration = Duration::from_secs(10);

/// How often [`run_with_timeout`] checks whether the child has exited.
const POLL: Duration = Duration::from_millis(20);

/// The least time [`run_with_timeout`] gives the output drains once the
/// child has exited, so a child that exits just before the deadline still
/// has its output read.
const DRAIN_GRACE: Duration = Duration::from_millis(250);

/// Runs `cmd` to completion, killing it if it takes longer than `timeout`.
///
/// stdin is closed; stdout and stderr are piped and drained on two threads, so
/// a child that fills a pipe can't deadlock against us. On a timeout the child
/// is killed and reaped and the error is `Io` with kind `TimedOut`; a
/// non-zero exit is `Io` whose message has the exit status and the trimmed
/// stderr. Once the child has exited, the drain threads are waited for the
/// rest of the timeout or [`DRAIN_GRACE`], whichever is longer, and no more:
/// a grandchild that keeps a pipe open can't hold the caller past that.
pub(crate) fn run_with_timeout(cmd: &mut Command, timeout: Duration) -> Result<Output> {
    let program = PathBuf::from(cmd.get_program());
    let io_err = |source: io::Error| GrainError::Io {
        path: program.clone(),
        source,
    };
    let timed_out = || {
        io_err(io::Error::new(
            io::ErrorKind::TimedOut,
            format!(
                "{} did not finish in {} s",
                program.display(),
                timeout.as_secs_f64()
            ),
        ))
    };
    let deadline = Instant::now() + timeout;
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(io_err)?;
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());
    let status = loop {
        if let Some(status) = child.try_wait().map_err(io_err)? {
            break status;
        }
        let now = Instant::now();
        if now >= deadline {
            // The child may have exited between `try_wait` and `kill`; either
            // way it is reaped here.
            let _ = child.kill();
            let _ = child.wait();
            return Err(timed_out());
        }
        thread::sleep(POLL.min(deadline - now));
    };
    let drained_by = deadline.max(Instant::now() + DRAIN_GRACE);
    let collect = |rx: mpsc::Receiver<Vec<u8>>| {
        rx.recv_timeout(drained_by.saturating_duration_since(Instant::now()))
            .map_err(|_| timed_out())
    };
    let stdout = collect(stdout)?;
    let stderr = collect(stderr)?;
    if !status.success() {
        return Err(io_err(io::Error::other(format!(
            "{} exited with {status}: {}",
            program.display(),
            String::from_utf8_lossy(&stderr).trim()
        ))));
    }
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

/// Reads `pipe` to its end on a new thread; the bytes arrive on the returned
/// channel (empty if there is no pipe or reading fails).
fn drain(pipe: Option<impl Read + Send + 'static>) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        let _ = tx.send(buf);
    });
    rx
}

/// One APFS volume, as reported by `diskutil apfs list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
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
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Container {
    /// `CapacityCeiling`: total bytes of the container.
    pub capacity: u64,
    /// `CapacityFree`: unallocated bytes in the container.
    pub free: u64,
    pub volumes: Vec<Volume>,
    /// `APFSVolumeUUID` of the running system's Data volume, when known and
    /// in this container. [`read_container`] sets it; the parsers do not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub booted_data_uuid: Option<String>,
    /// `APFSVolumeUUID` of the running system's System volume, when known and
    /// in this container. On a Mac with several installs in one container it
    /// tells the booted System volume from the others.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub booted_system_uuid: Option<String>,
}

impl Volume {
    /// Whether the volume carries the given APFS role.
    pub fn has_role(&self, role: &str) -> bool {
        self.roles.iter().any(|r| r == role)
    }
}

impl Container {
    /// The volume with `role` whose UUID is `uuid`.
    fn volume_with(&self, role: &str, uuid: Option<&str>) -> Option<&Volume> {
        let uuid = uuid?;
        self.volumes
            .iter()
            .find(|v| v.uuid == uuid && v.has_role(role))
    }

    /// The Data volume: the booted one ([`Container::booted_data_uuid`])
    /// when known, otherwise the first volume with the `Data` role.
    pub fn data_volume(&self) -> Option<&Volume> {
        self.volume_with("Data", self.booted_data_uuid.as_deref())
            .or_else(|| self.volumes.iter().find(|v| v.has_role("Data")))
    }

    /// The booted System volume, when [`Container::booted_system_uuid`] names
    /// a System volume of this container.
    pub fn booted_system_volume(&self) -> Option<&Volume> {
        self.volume_with("System", self.booted_system_uuid.as_deref())
    }

    /// The volumes System Settings shows as "macOS": those with a role in
    /// [`MACOS_ROLES`], each once, without a System volume other than the
    /// booted one (when that is known), which belongs to another install.
    pub fn macos_volumes(&self) -> impl Iterator<Item = &Volume> {
        let booted_system = self.booted_system_volume().map(|v| v.uuid.as_str());
        self.volumes.iter().filter(move |v| {
            has_any_role(v, &MACOS_ROLES)
                && !(v.has_role("System") && booted_system.is_some_and(|u| u != v.uuid))
        })
    }

    /// The swap volumes (a role in [`SYSTEM_DATA_ROLES`]); one that also
    /// carries a macOS role is in [`Container::macos_volumes`] instead.
    pub fn vm_volumes(&self) -> impl Iterator<Item = &Volume> {
        self.volumes
            .iter()
            .filter(|v| has_any_role(v, &SYSTEM_DATA_ROLES) && !has_any_role(v, &MACOS_ROLES))
    }
}

fn has_any_role(v: &Volume, roles: &[&str]) -> bool {
    roles.iter().any(|r| v.has_role(r))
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
        booted_data_uuid: None,
        booted_system_uuid: None,
    })
}

/// The running system, as `diskutil` reports it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Running {
    /// `APFSContainerReference` of the container (for example `"disk3"`).
    container_ref: Option<String>,
    /// `VolumeUUID` of the booted Data volume.
    data_uuid: Option<String>,
    /// `APFSVolumeUUID` of the booted System volume.
    system_uuid: Option<String>,
}

/// Runs `diskutil <args>` and parses its plist output; `None` on any failure,
/// a timeout included.
fn diskutil_plist(args: &[&str]) -> Option<plist::Value> {
    let out = run_with_timeout(Command::new(DISKUTIL).args(args), DISKUTIL_TIMEOUT).ok()?;
    plist::Value::from_reader(io::Cursor::new(out.stdout)).ok()
}

/// The System volume's UUID in the volume group `group_id`, from the output
/// of `diskutil apfs listVolumeGroups -plist`.
fn parse_group_system(plist_bytes: &[u8], group_id: &str) -> Option<String> {
    let root = plist::Value::from_reader(io::Cursor::new(plist_bytes)).ok()?;
    let containers = root.as_dictionary()?.get("Containers")?.as_array()?;
    containers
        .iter()
        .filter_map(plist::Value::as_dictionary)
        .filter_map(|c| c.get("VolumeGroups")?.as_array())
        .flatten()
        .filter_map(plist::Value::as_dictionary)
        .filter(|g| get_str(g, "APFSVolumeGroupUUID").as_deref() == Some(group_id))
        .filter_map(|g| g.get("Volumes")?.as_array())
        .flatten()
        .filter_map(plist::Value::as_dictionary)
        .find(|v| get_str(v, "Role").as_deref() == Some("System"))
        .and_then(|v| get_str(v, "DiskUUID"))
}

/// The container and the booted Data and System volumes of the running
/// system.
///
/// `diskutil info -plist /System/Volumes/Data` gives the container reference,
/// the Data volume's `VolumeUUID` and its `APFSVolumeGroupID`. The System
/// volume is the System member of that volume group in `diskutil apfs
/// listVolumeGroups -plist`. (`diskutil info -plist /` is no help here: on a
/// sealed system `/` is a snapshot, and its `VolumeUUID` is the snapshot's,
/// not the System volume's.)
fn running_system() -> Running {
    let Some(info) = diskutil_plist(&["info", "-plist", "/System/Volumes/Data"]) else {
        return Running::default();
    };
    let Some(info) = info.as_dictionary() else {
        return Running::default();
    };
    let system_uuid = get_str(info, "APFSVolumeGroupID").and_then(|group| {
        let out = run_with_timeout(
            Command::new(DISKUTIL).args(["apfs", "listVolumeGroups", "-plist"]),
            DISKUTIL_TIMEOUT,
        )
        .ok()?;
        parse_group_system(&out.stdout, &group)
    });
    Running {
        container_ref: get_str(info, "APFSContainerReference"),
        data_uuid: get_str(info, "VolumeUUID"),
        system_uuid,
    }
}

/// Runs `diskutil apfs list -plist` and parses the system container.
///
/// Selection rule: the container of the running system, found from
/// `diskutil info -plist /System/Volumes/Data` (`APFSContainerReference`). If
/// that lookup fails, falls back to the first container with a System volume
/// (see [`parse_container`]).
///
/// It also records the booted Data and System volumes
/// ([`Container::booted_data_uuid`], [`Container::booted_system_uuid`]) when
/// `diskutil` names them and they are in the chosen container.
pub fn read_container() -> Result<Container> {
    let out = run_with_timeout(
        Command::new(DISKUTIL).args(["apfs", "list", "-plist"]),
        DISKUTIL_TIMEOUT,
    )?;
    let running = running_system();
    let mut c = parse_container_ref(&out.stdout, running.container_ref.as_deref())?;
    c.booted_data_uuid = running.data_uuid;
    c.booted_system_uuid = running.system_uuid;
    // Keep only UUIDs that name a volume of this container.
    if c.volume_with("Data", c.booted_data_uuid.as_deref())
        .is_none()
    {
        c.booted_data_uuid = None;
    }
    if c.booted_system_volume().is_none() {
        c.booted_system_uuid = None;
    }
    Ok(c)
}

/// APFS roles whose volumes System Settings shows as "macOS".
///
/// System Settings counts VM (swap) as System Data, so `VM` is in
/// [`SYSTEM_DATA_ROLES`] instead.
pub const MACOS_ROLES: [&str; 4] = ["System", "Preboot", "Recovery", "Update"];

/// APFS roles whose volumes System Settings counts as System Data.
pub const SYSTEM_DATA_ROLES: [&str; 1] = ["VM"];

/// The System internals group that System Settings shows in macOS: the
/// Data-volume part of Apple Intelligence (`/System/Library/AssetsV2`). The
/// rest of Apple Intelligence (model cryptexes) lives on Preboot, which is
/// already counted in full.
pub const MACOS_GROUP: &str = "Apple Intelligence and speech";

/// Developer groups that System Settings counts as System Data.
///
/// This is the mapping reconciled with System Settings (docs/m1-results.md);
/// other Developer groups, such as Xcode, count as everything else.
pub const SYSTEM_DATA_DEVELOPER_GROUPS: [&str; 6] = [
    "Docker",
    "AI models",
    "Package managers",
    "Toolchains",
    "Simulators",
    "Editors and tools",
];

/// The whole-disk picture as System Settings labels it, in allocated bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SettingsView {
    /// `in_use` of the volumes with a role in [`MACOS_ROLES`], each counted
    /// once, plus the [`MACOS_GROUP`] bytes. When the booted System volume is
    /// known, other System volumes are left out.
    pub macos: u64,
    /// System internals without [`MACOS_GROUP`], Caches and temp without the
    /// Trash, the [`SYSTEM_DATA_DEVELOPER_GROUPS`], Apps › App data, Other,
    /// Other accounts, the
    /// VM volume (roles in [`SYSTEM_DATA_ROLES`]), and everything on the Data
    /// volume the scan did not see.
    pub system_data: u64,
    /// The rest of the used space: `capacity - free - macos - system_data`,
    /// never below 0.
    pub everything_else: u64,
}

/// Grain's scan reconciled against the APFS container.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Accounting {
    pub container: Container,
    /// Allocated bytes the scan saw: the index root's `allocated`.
    pub scanned: u64,
    /// Data volume bytes the scan did not see (`Data.in_use - scanned`, never
    /// below 0; 0 without a Data volume). Local snapshots are part of it.
    pub unattributed: u64,
    /// Purgeable bytes, when known.
    pub purgeable: Option<u64>,
    /// Local snapshot names.
    pub snapshots: Vec<String>,
    pub settings: SettingsView,
}

/// Reconciles a scanned, classified `index` against the container `c`.
///
/// The System Settings view maps Grain's numbers like this:
///
/// - `macos` = the `in_use` of the [`MACOS_ROLES`] volumes (System, Preboot,
///   Recovery, Update), each counted once, + the [`MACOS_GROUP`] bytes
///   (Apple Intelligence on the Data volume).
/// - `system_data` = System internals without [`MACOS_GROUP`] + Caches and
///   temp without the Trash + the [`SYSTEM_DATA_DEVELOPER_GROUPS`] + Apps ›
///   App data (Other before rules version 2) + Other +
///   Other accounts + the VM volume + unattributed.
/// - `everything_else` = `capacity - free - macos - system_data`.
///
/// When the booted System volume is known ([`Container::booted_system_volume`]),
/// it is the only System-role volume counted; Preboot, Recovery and Update
/// count container-wide, and the Data volume is [`Container::data_volume`].
///
/// This mapping was reconciled against System Settings on 2026-10-31 on one
/// Mac (macOS 27.0.1, 26A434; see `docs/m1-results.md`).
///
/// The numbers mean what System Settings means only when `index` is a scan of
/// the whole Data volume.
pub fn account(
    index: &Index,
    c: Container,
    purgeable: Option<u64>,
    snapshots: Vec<String>,
) -> Accounting {
    let scanned = index.node(index.root()).allocated;
    let unattributed = c
        .data_volume()
        .map_or(0, |d| d.in_use.saturating_sub(scanned));

    // Built-in categories: user rules change only where bytes are shown.
    let categories = classify::builtin_category_totals(index);
    let category = |cat: Category| -> u64 {
        categories
            .iter()
            .find(|&&(c, _)| c == cat)
            .map_or(0, |&(_, bytes)| bytes)
    };
    let groups = classify::builtin_group_totals(index);
    let group = |cat: Category, name: &str| -> u64 {
        groups
            .iter()
            .filter(|&&(c, g, _)| c == cat && g == name)
            .fold(0u64, |sum, &(_, _, bytes)| sum.saturating_add(bytes))
    };

    let role_sum = c
        .macos_volumes()
        .fold(0u64, |sum, v| sum.saturating_add(v.in_use));
    let ai = group(Category::SystemInternals, MACOS_GROUP);
    let macos = role_sum.saturating_add(ai);

    let vm = c
        .vm_volumes()
        .fold(0u64, |sum, v| sum.saturating_add(v.in_use));

    let developer = SYSTEM_DATA_DEVELOPER_GROUPS.iter().fold(0u64, |sum, g| {
        sum.saturating_add(group(Category::Developer, g))
    });
    let system_data = category(Category::SystemInternals)
        .saturating_sub(ai)
        .saturating_add(
            category(Category::CachesTemp).saturating_sub(group(Category::CachesTemp, "Trash")),
        )
        .saturating_add(developer)
        .saturating_add(group(Category::Apps, "App data"))
        .saturating_add(category(Category::Other))
        .saturating_add(category(Category::OtherAccounts))
        .saturating_add(vm)
        .saturating_add(unattributed);

    let everything_else = c
        .capacity
        .saturating_sub(c.free)
        .saturating_sub(macos)
        .saturating_sub(system_data);

    Accounting {
        container: c,
        scanned,
        unattributed,
        purgeable,
        snapshots,
        settings: SettingsView {
            macos,
            system_data,
            everything_else,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::{IndexBuilder, NodeId};
    use crate::scan::attrs::{ObjType, RawEntry};
    use crate::scan::{scan, CancelToken, NoProgress, ScanOptions};
    use std::collections::HashMap;
    use std::path::Path;
    use std::time::Instant;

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

    const GB: u64 = 1_000_000_000;

    fn vol(name: &str, roles: &[&str], in_use: u64) -> Volume {
        Volume {
            name: name.into(),
            uuid: format!("uuid-{name}"),
            roles: roles.iter().map(|&r| r.to_owned()).collect(),
            in_use,
        }
    }

    fn empty_index() -> Index {
        IndexBuilder::new(Path::new("/System/Volumes/Data")).finish()
    }

    /// An in-memory index rooted at the Data volume, so display paths are
    /// absolute macOS paths, classified as the user `/Users/me` (the same
    /// approach as the classify tests).
    struct Tree {
        builder: IndexBuilder,
        ids: HashMap<String, NodeId>,
    }

    impl Tree {
        const ME: &'static str = "/Users/me";

        fn new() -> Tree {
            let builder = IndexBuilder::new(Path::new("/System/Volumes/Data"));
            let ids = HashMap::from([(String::new(), builder.root())]);
            Tree { builder, ids }
        }

        /// Add `path` (relative to `/`), creating missing parent folders.
        fn add(&mut self, path: &str, kind: ObjType, allocated: u64) -> NodeId {
            let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
            let parent_id = match self.ids.get(parent) {
                Some(&id) => id,
                None => self.add(parent, ObjType::Dir, 0),
            };
            let e = RawEntry {
                name: name.as_bytes().to_vec(),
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
            };
            let id = self.builder.add(parent_id, &e, 0);
            self.ids.insert(path.to_owned(), id);
            id
        }

        fn file(mut self, path: &str, allocated: u64) -> Self {
            self.add(path, ObjType::File, allocated);
            self
        }

        fn classified(self) -> Index {
            let mut index = self.builder.finish();
            classify::apply_with_home(&mut index, Some(Self::ME));
            index
        }
    }

    #[test]
    fn settings_macos_is_system_preboot_recovery_update() {
        let c = Container {
            capacity: 245 * GB,
            free: 100 * GB,
            volumes: vec![
                vol("Macintosh HD", &["System"], 13_700_000_000),
                vol("Preboot", &["Preboot"], 10_800_000_000),
                vol("Recovery", &["Recovery"], 1_500_000_000),
                vol("VM", &["VM"], 6_400_000_000),
                vol("Update", &["Update"], 0),
                vol("Data", &["Data"], 80 * GB),
                vol("xART", &["xART"], 7 * GB),
            ],
            ..Default::default()
        };
        let a = account(&empty_index(), c, None, Vec::new());
        // 13.7 + 10.8 + 1.5 + 0: the VM volume is System Data.
        assert_eq!(a.settings.macos, 26_000_000_000);
        // 80 GB unattributed (empty index) + 6.4 GB VM.
        assert_eq!(a.settings.system_data, 86_400_000_000);

        // A volume holding several of the roles counts once.
        let c = Container {
            capacity: 100 * GB,
            free: 10 * GB,
            volumes: vec![
                vol("Macintosh HD", &["System", "Update"], 13 * GB),
                vol("Data", &["Data"], 50 * GB),
            ],
            ..Default::default()
        };
        let a = account(&empty_index(), c, None, Vec::new());
        assert_eq!(a.settings.macos, 13 * GB);

        // A volume with a macOS role and the VM role counts in macOS only.
        let c = Container {
            capacity: 100 * GB,
            free: 10 * GB,
            volumes: vec![
                vol("Macintosh HD", &["System", "VM"], 9 * GB),
                vol("Data", &["Data"], 50 * GB),
            ],
            ..Default::default()
        };
        let a = account(&empty_index(), c, None, Vec::new());
        assert_eq!(a.settings.macos, 9 * GB);
        assert_eq!(a.settings.system_data, 50 * GB);
        assert_eq!(a.settings.everything_else, 90 * GB - 9 * GB - 50 * GB);
    }

    #[test]
    fn booted_volumes_win_over_other_installs() {
        // Two installs in one container; the second System and Data are the
        // booted ones.
        let volumes = vec![
            vol("Old HD", &["System"], 12 * GB),
            vol("Old Data", &["Data"], 30 * GB),
            vol("Macintosh HD", &["System"], 14 * GB),
            vol("Data", &["Data"], 60 * GB),
            vol("Preboot", &["Preboot"], 10 * GB),
            vol("Recovery", &["Recovery"], GB),
            vol("VM", &["VM"], 2 * GB),
        ];
        let c = Container {
            capacity: 200 * GB,
            free: 20 * GB,
            volumes: volumes.clone(),
            booted_data_uuid: Some("uuid-Data".into()),
            booted_system_uuid: Some("uuid-Macintosh HD".into()),
        };
        assert_eq!(c.data_volume().unwrap().name, "Data");
        assert_eq!(c.booted_system_volume().unwrap().name, "Macintosh HD");
        let a = account(&empty_index(), c, None, Vec::new());
        // Only the booted System volume; Preboot and Recovery container-wide.
        assert_eq!(a.settings.macos, 14 * GB + 10 * GB + GB);
        // The booted Data volume is the one compared with the scan.
        assert_eq!(a.unattributed, 60 * GB);
        assert_eq!(a.settings.system_data, 60 * GB + 2 * GB);

        // Unknown or mismatched UUIDs fall back to the first Data volume and
        // every System volume.
        let c = Container {
            capacity: 200 * GB,
            free: 20 * GB,
            volumes,
            booted_data_uuid: Some("uuid-gone".into()),
            booted_system_uuid: Some("uuid-Data".into()),
        };
        assert_eq!(c.data_volume().unwrap().name, "Old Data");
        assert!(c.booted_system_volume().is_none());
        let a = account(&empty_index(), c, None, Vec::new());
        assert_eq!(a.settings.macos, 12 * GB + 14 * GB + 10 * GB + GB);
        assert_eq!(a.unattributed, 30 * GB);
    }

    #[test]
    fn booted_uuids_are_left_out_of_json_when_unknown() {
        let c = Container {
            capacity: 1,
            ..Default::default()
        };
        let json = serde_json::to_value(&c).unwrap();
        assert!(json.get("booted_data_uuid").is_none(), "{json}");
        let c = Container {
            booted_data_uuid: Some("u".into()),
            ..c
        };
        assert_eq!(serde_json::to_value(&c).unwrap()["booted_data_uuid"], "u");
    }

    #[test]
    fn volume_group_gives_the_system_volume() {
        let xml = br#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>Containers</key><array>
<dict><key>ContainerReference</key><string>disk1</string><key>VolumeGroups</key><array/></dict>
<dict><key>ContainerReference</key><string>disk3</string><key>VolumeGroups</key><array>
<dict><key>APFSVolumeGroupUUID</key><string>G-OLD</string><key>Volumes</key><array>
<dict><key>Role</key><string>System</string><key>DiskUUID</key><string>SYS-OLD</string></dict>
<dict><key>Role</key><string>Data</string><key>DiskUUID</key><string>G-OLD</string></dict>
</array></dict>
<dict><key>APFSVolumeGroupUUID</key><string>G-NEW</string><key>Volumes</key><array>
<dict><key>Role</key><string>Data</string><key>DiskUUID</key><string>G-NEW</string></dict>
<dict><key>Role</key><string>System</string><key>DiskUUID</key><string>SYS-NEW</string></dict>
</array></dict>
</array></dict></array></dict></plist>"#;
        assert_eq!(parse_group_system(xml, "G-NEW").as_deref(), Some("SYS-NEW"));
        assert_eq!(parse_group_system(xml, "G-OLD").as_deref(), Some("SYS-OLD"));
        assert_eq!(parse_group_system(xml, "G-NONE"), None);
        assert_eq!(parse_group_system(b"garbage", "G-NEW"), None);
    }

    #[test]
    fn unattributed_never_negative() {
        let index = Tree::new()
            .file("Users/me/Documents/big.mov", 10 * GB)
            .classified();
        let c = Container {
            capacity: 100 * GB,
            free: 90 * GB,
            volumes: vec![vol("Data", &["Data"], 5 * GB)],
            ..Default::default()
        };
        let a = account(&index, c.clone(), Some(3), vec!["snap".into()]);
        assert_eq!(a.scanned, 10 * GB);
        assert_eq!(a.unattributed, 0);
        assert_eq!(a.settings.system_data, 0);
        // capacity - free = 10 GB, all of it "everything else" here.
        assert_eq!(a.settings.everything_else, 10 * GB);
        assert_eq!(a.purgeable, Some(3));
        assert_eq!(a.snapshots, vec!["snap".to_owned()]);
        assert_eq!(a.container, c);

        // No Data volume: nothing is unattributed, and nothing underflows.
        let c = Container {
            capacity: 10,
            free: 9,
            volumes: vec![vol("Macintosh HD", &["System"], 5)],
            ..Default::default()
        };
        let a = account(&index, c, None, Vec::new());
        assert_eq!(a.unattributed, 0);
        assert_eq!(a.settings.everything_else, 0);
    }

    #[test]
    fn system_data_composition() {
        // Distinct digits per piece, so the sum shows exactly which count.
        let caches = 1;
        let trash = 20;
        let docker = 300;
        let swap = 4_000;
        let documents = 50_000;
        let other_account = 600_000;
        let xcode = 7_000_000;
        let unattributed = 80_000_000;
        let ai = 200_000_000;
        let other = 3_000_000_000;
        let vm = 40_000_000_000;
        let system = 5_000_000;
        let index = Tree::new()
            .file("Users/me/Library/Caches/com.example.app/blob", caches)
            .file("Users/me/.Trash/old.zip", trash)
            .file(
                "Users/me/Library/Containers/com.docker.docker/Data/vms/0/Docker.raw",
                docker,
            )
            .file("private/var/vm/swapfile0", swap)
            .file("Users/me/Documents/report.pdf", documents)
            .file("Users/other/Documents/notes.txt", other_account)
            // Developer, but Xcode is not one of the System Data groups.
            .file(
                "Users/me/Library/Developer/Xcode/DerivedData/App/x.o",
                xcode,
            )
            // Apple Intelligence on the Data volume: macOS.
            .file(
                "System/Library/AssetsV2/com_apple_MobileAsset_x/a.asset",
                ai,
            )
            // Other: System Data.
            .file("Users/me/Library/Application Support/Foo/blob", other)
            .classified();
        let scanned =
            caches + trash + docker + swap + documents + other_account + xcode + ai + other;
        let capacity = 100_000_000_000;
        let free = 10_000_000_000;
        let c = Container {
            capacity,
            free,
            volumes: vec![
                vol("Macintosh HD", &["System"], system),
                vol("Data", &["Data"], scanned + unattributed),
                vol("VM", &["VM"], vm),
            ],
            ..Default::default()
        };
        let a = account(&index, c, None, Vec::new());
        assert_eq!(a.scanned, scanned);
        assert_eq!(a.unattributed, unattributed);
        assert_eq!(a.settings.macos, 205_000_000);
        assert_eq!(a.settings.macos, system + ai);
        // Documents, Xcode and the Trash are outside.
        assert_eq!(a.settings.system_data, 43_080_604_301);
        assert_eq!(
            a.settings.system_data,
            caches + docker + swap + other_account + other + vm + unattributed
        );
        assert_eq!(a.settings.everything_else, 46_714_395_699);
        assert_eq!(
            a.settings.everything_else,
            capacity - free - (system + ai) - 43_080_604_301
        );
    }

    #[test]
    fn group_names_used_by_accounting_and_safety_exist_in_classify() {
        let known: Vec<&str> = (1..=255).filter_map(classify::group_name).collect();
        // The groups `safety` matches by name (see `core/src/safety.rs`).
        let safety = [
            "Swap and sleep image",
            "Spotlight index",
            "FSEvents history",
            "Apple Intelligence and speech",
            "Xcode",
            "Package managers",
            "App caches",
            "Logs and diagnostics",
            "iOS software updates",
        ];
        for name in SYSTEM_DATA_DEVELOPER_GROUPS
            .iter()
            .chain([&MACOS_GROUP, &"Trash"])
            .chain(safety.iter())
        {
            assert!(known.contains(name), "{name} is not a classify group");
        }
    }

    #[test]
    fn hung_command_is_killed() {
        let start = Instant::now();
        let e = run_with_timeout(
            Command::new("/bin/sleep").arg("10"),
            Duration::from_millis(300),
        )
        .unwrap_err();
        assert!(
            matches!(&e, GrainError::Io { source, .. } if source.kind() == io::ErrorKind::TimedOut),
            "{e}"
        );
        assert!(
            e.to_string().contains("/bin/sleep did not finish in 0.3 s"),
            "{e}"
        );
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "{:?}",
            start.elapsed()
        );
    }

    #[test]
    fn output_finished_just_after_the_deadline_is_kept() {
        // The child exits at once, well inside the timeout; its output ends
        // (a grandchild holding stdout) a little after the deadline, within
        // the drains' grace.
        let out = run_with_timeout(
            Command::new("/bin/sh").args(["-c", "(sleep 0.15; echo late) & echo early"]),
            Duration::from_millis(100),
        )
        .unwrap();
        assert_eq!(out.stdout, b"early\nlate\n");
    }

    #[test]
    fn grandchild_holding_a_pipe_times_out() {
        let start = Instant::now();
        let e = run_with_timeout(
            Command::new("/bin/sh").args(["-c", "sleep 5 & echo early"]),
            Duration::from_millis(100),
        )
        .unwrap_err();
        assert!(
            matches!(&e, GrainError::Io { source, .. } if source.kind() == io::ErrorKind::TimedOut),
            "{e}"
        );
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "{:?}",
            start.elapsed()
        );
    }

    #[test]
    fn failure_keeps_stderr() {
        let e = run_with_timeout(
            Command::new("/bin/sh").args(["-c", "echo boom >&2; exit 3"]),
            Duration::from_secs(10),
        )
        .unwrap_err();
        let text = e.to_string();
        assert!(text.contains("boom"), "{text}");
        assert!(text.contains('3'), "{text}");
    }

    #[test]
    fn success_returns_stdout() {
        let out =
            run_with_timeout(Command::new("/bin/echo").arg("hi"), Duration::from_secs(10)).unwrap();
        assert_eq!(out.stdout, b"hi\n");
    }

    #[test]
    fn large_output_does_not_deadlock() {
        let start = Instant::now();
        let out = run_with_timeout(
            Command::new("/bin/sh").args(["-c", "yes | head -c 2000000"]),
            Duration::from_secs(10),
        )
        .unwrap();
        assert_eq!(out.stdout.len(), 2_000_000);
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "{:?}",
            start.elapsed()
        );
    }

    #[test]
    #[ignore = "scans $HOME/Library and reads the live APFS layout"]
    fn live_accounting_of_home_library() {
        let home = std::env::var("HOME").expect("HOME is set");
        let root = Path::new(&home).join("Library");
        let mut index = scan(&ScanOptions::new(&root), &NoProgress, &CancelToken::new())
            .expect("scan $HOME/Library")
            .index;
        classify::apply(&mut index);
        let c = read_container().expect("read the APFS container");
        let role_sum: u64 = c
            .volumes
            .iter()
            .filter(|v| MACOS_ROLES.iter().any(|r| v.has_role(r)))
            .filter(|v| {
                !v.has_role("System") || c.booted_system_volume().is_none_or(|b| b.uuid == v.uuid)
            })
            .map(|v| v.in_use)
            .sum();
        let ai = classify::group_totals(&index)
            .iter()
            .filter(|&&(cat, g, _)| cat == Category::SystemInternals && g == MACOS_GROUP)
            .map(|&(_, _, bytes)| bytes)
            .sum::<u64>();
        let a = account(
            &index,
            c,
            purgeable_bytes(Path::new("/")),
            local_snapshots(),
        );
        assert_eq!(a.settings.macos, role_sum + ai);

        let gb = |b: u64| format!("{:.2} GB", b as f64 / 1e9);
        println!("scanned root: {}", root.display());
        println!("capacity        {}", gb(a.container.capacity));
        println!("free            {}", gb(a.container.free));
        for v in &a.container.volumes {
            println!(
                "  volume {:?} roles={:?} in_use={}",
                v.name,
                v.roles,
                gb(v.in_use)
            );
        }
        println!("scanned         {}", gb(a.scanned));
        println!("unattributed    {}", gb(a.unattributed));
        println!("purgeable       {:?}", a.purgeable.map(gb));
        println!("snapshots       {} {:?}", a.snapshots.len(), a.snapshots);
        println!("settings.macos           {}", gb(a.settings.macos));
        println!("settings.system_data     {}", gb(a.settings.system_data));
        println!(
            "settings.everything_else {}",
            gb(a.settings.everything_else)
        );
    }

    #[test]
    #[ignore = "reads the live APFS layout via diskutil"]
    fn live_read_container_has_data_volume() {
        let c = read_container().unwrap();
        assert!(c.data_volume().is_some());
        // Every Mac on the macOS floor boots a System + Data volume group.
        assert!(c.booted_data_uuid.is_some(), "{c:?}");
        assert!(c.booted_system_volume().is_some(), "{c:?}");
        println!("running system: {:?}", running_system());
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
