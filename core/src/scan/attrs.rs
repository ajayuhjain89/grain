#![allow(unsafe_code)]

//! Low-level macOS file attribute access. All FFI for the scanner lives here.
//!
//! [`read_dir`] lists one directory and returns the attributes of every
//! entry. On macOS it uses `getattrlistbulk(2)`, which returns the entries and
//! their attributes in bulk without a `stat` per entry and without following
//! symlinks or opening children (so iCloud dataless placeholders are never
//! materialised). Elsewhere a portable `std::fs` fallback with the same
//! signature keeps the crate buildable and testable.

use std::io;
use std::path::Path;

#[cfg(target_os = "macos")]
use std::ffi::CString;
#[cfg(target_os = "macos")]
use std::os::unix::ffi::OsStrExt;

/// `SF_DATALESS` from `sys/stat.h`: the object is an iCloud placeholder whose
/// data is not on disk.
pub(crate) const SF_DATALESS: u32 = 0x40000000;

/// Object type of a directory entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjType {
    File,
    Dir,
    Symlink,
    /// Anything else (fifo, socket, device, ...).
    Other,
}

/// Attributes of one directory entry, as read from the file system.
#[derive(Debug, Clone)]
pub struct RawEntry {
    /// Entry name without the trailing NUL (raw bytes, not necessarily UTF-8).
    pub name: Vec<u8>,
    pub kind: ObjType,
    /// Device id (`dev_t`) of the volume holding the entry.
    pub dev: i32,
    /// File id (inode number).
    pub inode: u64,
    /// Hard link count. Meaningful for files only: for directories it is 1 on
    /// macOS (file attributes are not valid there) and `st_nlink` elsewhere.
    pub link_count: u32,
    /// Logical length in bytes. 0 for directories.
    pub logical: u64,
    /// Allocated (on-disk) bytes. 0 for directories.
    pub allocated: u64,
    /// APFS private (unshared) size, when the file system reports it.
    pub private_size: Option<u64>,
    /// APFS clone id, when the file system reports it.
    pub clone_id: Option<u64>,
    /// Modification time, whole seconds since the Unix epoch.
    pub mtime: i64,
    /// BSD flags (`st_flags`). 0 on the non-macOS fallback.
    pub flags: u32,
    /// The directory is a mount point (another file system is mounted on
    /// it). Its `dev` is the covered directory's, i.e. the parent's, so a
    /// `dev` comparison alone does not detect it. Always `false` for
    /// non-directories and on the non-macOS fallback.
    pub mount_point: bool,
}

/// Result of listing one directory: the readable entries plus the entries
/// the file system reported a per-entry error for.
#[derive(Debug, Clone, Default)]
pub struct DirListing {
    pub entries: Vec<RawEntry>,
    /// Entries whose attributes could not be read: raw name bytes and errno.
    pub errored: Vec<(Vec<u8>, i32)>,
}

/// List `dir` and return the attributes of every readable entry, in
/// unspecified order. `.` and `..` are not returned. Entries with a per-entry
/// error are omitted; use [`read_dir_detailed`] to learn about them.
pub fn read_dir(dir: &Path) -> io::Result<Vec<RawEntry>> {
    read_dir_detailed(dir).map(|listing| listing.entries)
}

/// True when `flags` (`st_flags`) mark an iCloud dataless placeholder.
pub fn is_dataless(flags: u32) -> bool {
    flags & SF_DATALESS != 0
}

// ---------------------------------------------------------------------------
// getattrlistbulk record parsing (safe code over a byte slice).
//
// Compiled on macOS, and under `cfg(test)` everywhere so the parser is unit
// tested on any host with hand-built record buffers.
// ---------------------------------------------------------------------------

#[cfg(any(target_os = "macos", test))]
mod bulk {
    use super::{DirListing, ObjType, RawEntry};
    use std::io;

    // Attribute bits, from `sys/attr.h`.
    pub(super) const ATTR_CMN_RETURNED_ATTRS: u32 = 0x80000000;
    pub(super) const ATTR_CMN_NAME: u32 = 0x00000001;
    pub(super) const ATTR_CMN_DEVID: u32 = 0x00000002;
    pub(super) const ATTR_CMN_OBJTYPE: u32 = 0x00000008;
    pub(super) const ATTR_CMN_MODTIME: u32 = 0x00000400;
    pub(super) const ATTR_CMN_FLAGS: u32 = 0x00040000;
    pub(super) const ATTR_CMN_FILEID: u32 = 0x02000000;
    pub(super) const ATTR_CMN_ERROR: u32 = 0x20000000;
    pub(super) const ATTR_DIR_MOUNTSTATUS: u32 = 0x00000004;
    /// `ATTR_DIR_MOUNTSTATUS` value bit: the directory is a mount point.
    pub(super) const DIR_MNTSTATUS_MNTPOINT: u32 = 0x00000001;
    pub(super) const ATTR_FILE_LINKCOUNT: u32 = 0x00000001;
    pub(super) const ATTR_FILE_ALLOCSIZE: u32 = 0x00000004;
    pub(super) const ATTR_FILE_DATALENGTH: u32 = 0x00000200;
    pub(super) const ATTR_CMNEXT_PRIVATESIZE: u32 = 0x00000008;
    pub(super) const ATTR_CMNEXT_CLONEID: u32 = 0x00000100;

    /// The attributes requested from `getattrlistbulk`, per group.
    pub(super) const REQ_COMMON: u32 = ATTR_CMN_RETURNED_ATTRS
        | ATTR_CMN_NAME
        | ATTR_CMN_DEVID
        | ATTR_CMN_OBJTYPE
        | ATTR_CMN_MODTIME
        | ATTR_CMN_FLAGS
        | ATTR_CMN_FILEID
        | ATTR_CMN_ERROR;
    pub(super) const REQ_DIR: u32 = ATTR_DIR_MOUNTSTATUS;
    pub(super) const REQ_FILE: u32 =
        ATTR_FILE_LINKCOUNT | ATTR_FILE_ALLOCSIZE | ATTR_FILE_DATALENGTH;
    pub(super) const REQ_CMNEXT: u32 = ATTR_CMNEXT_PRIVATESIZE | ATTR_CMNEXT_CLONEID;

    // `enum vtype` values from `sys/vnode.h`.
    const VREG: u32 = 1;
    const VDIR: u32 = 2;
    const VLNK: u32 = 5;

    // Record layout, as observed on APFS (macOS 27, arm64) and documented in
    // `getattrlist(2)` / `getattrlistbulk(2)`:
    //
    //   u32 length
    //   attribute_set_t returned   (5 x u32: common, vol, dir, file, fork)
    //   then, for each bit set in `returned`, in this order, packed back to
    //   back with no padding (so 8-byte values may be unaligned):
    //     common:   ERROR u32, NAME attrreference_t (i32 offset, u32 length),
    //               DEVID i32, OBJTYPE u32, MODTIME timespec (i64 sec, i64
    //               nsec), FLAGS u32, FILEID u64
    //     dir:      MOUNTSTATUS u32 (directories only)
    //     file:     LINKCOUNT u32, ALLOCSIZE off_t, DATALENGTH off_t
    //     extended: PRIVATESIZE off_t, CLONEID u64
    //   then the variable-length data (the NUL-terminated name).
    //
    // The kernel returns the dir group only for directories and the file
    // group only for non-directories, so the two record kinds differ in
    // length. The parser therefore
    // never assumes fixed offsets: it walks the returned bitmap and reads only
    // what was returned.
    //
    // `FSOPT_PACK_INVAL_ATTRS` is deliberately NOT passed. With it, non-APFS
    // volumes (HFS+, FAT, ExFAT) report every requested bit as returned
    // (`file=0x205 fork=0x108`) and pack default zeros for what they do not
    // support, so a returned bit would not mean the value is real. Without
    // it, the kernel reports only what the file system supports (FAT:
    // `file=0x201 fork=0`) and leaves the rest out of the record layout. A
    // returned bit therefore means "present and packed", and the walk stays
    // correct. APFS returns the same bits either way.
    pub(super) const OFF_RETURNED: usize = 4;
    /// `attribute_set_t` is five `u32`s.
    const RETURNED_LEN: usize = 20;

    // Indices into the returned attribute_set_t.
    const SET_COMMON: usize = 0;
    const SET_VOL: usize = 1;
    const SET_DIR: usize = 2;
    const SET_FILE: usize = 3;
    const SET_CMNEXT: usize = 4; // forkattr carries ATTR_CMNEXT_* bits

    fn malformed(what: &str) -> io::Error {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("malformed getattrlistbulk record: {what}"),
        )
    }

    /// Forward-only reader over one record.
    struct Cursor<'a> {
        rec: &'a [u8],
        pos: usize,
    }

    impl Cursor<'_> {
        fn take<const N: usize>(&mut self, what: &str) -> io::Result<[u8; N]> {
            let end = self.pos.checked_add(N).ok_or_else(|| malformed(what))?;
            let out = self
                .rec
                .get(self.pos..end)
                .and_then(|s| s.try_into().ok())
                .ok_or_else(|| malformed(what))?;
            self.pos = end;
            Ok(out)
        }

        fn u32(&mut self, what: &str) -> io::Result<u32> {
            self.take(what).map(u32::from_ne_bytes)
        }

        fn i32(&mut self, what: &str) -> io::Result<i32> {
            self.take(what).map(i32::from_ne_bytes)
        }

        fn u64(&mut self, what: &str) -> io::Result<u64> {
            self.take(what).map(u64::from_ne_bytes)
        }

        fn i64(&mut self, what: &str) -> io::Result<i64> {
            self.take(what).map(i64::from_ne_bytes)
        }

        /// Non-negative `off_t` as `u64`.
        fn size(&mut self, what: &str) -> io::Result<u64> {
            u64::try_from(self.i64(what)?).map_err(|_| malformed(what))
        }
    }

    /// Parse the first `count` records of a `getattrlistbulk` result buffer.
    ///
    /// Parsed entries are appended to `out.entries`. A record with a nonzero
    /// `ATTR_CMN_ERROR` goes to `out.errored` with its name and errno. Any
    /// record that does not fit the buffer or the expected layout yields
    /// `InvalidData`.
    pub(crate) fn parse_records(buf: &[u8], count: usize, out: &mut DirListing) -> io::Result<()> {
        let mut rest = buf;
        for _ in 0..count {
            let len = Cursor { rec: rest, pos: 0 }.u32("record length")? as usize;
            if len < OFF_RETURNED + RETURNED_LEN || len > rest.len() {
                return Err(malformed("record length out of bounds"));
            }
            let (rec, tail) = rest.split_at(len);
            rest = tail;
            match parse_record(rec)? {
                Parsed::Entry(entry) => out.entries.push(entry),
                Parsed::Errored(name, errno) => out.errored.push((name, errno)),
            }
        }
        Ok(())
    }

    enum Parsed {
        Entry(RawEntry),
        Errored(Vec<u8>, i32),
    }

    /// Resolve the name `attrreference_t` read at `at` against `rec`. The
    /// name must start at or after `min_start` (the end of the fixed part).
    fn name_from_ref(
        rec: &[u8],
        name_ref: Option<(usize, i32, usize)>,
        min_start: usize,
    ) -> io::Result<&[u8]> {
        let (at, off, len) = name_ref.ok_or_else(|| malformed("name not returned"))?;
        let start = isize::try_from(off)
            .ok()
            .and_then(|off| at.checked_add_signed(off))
            .filter(|&s| s >= min_start)
            .ok_or_else(|| malformed("name offset"))?;
        let mut name = start
            .checked_add(len)
            .and_then(|end| rec.get(start..end))
            .ok_or_else(|| malformed("name out of bounds"))?;
        if let [head @ .., 0] = name {
            name = head;
        }
        if name.is_empty() {
            return Err(malformed("empty name"));
        }
        Ok(name)
    }

    /// Parse one record by walking its returned-attributes bitmap.
    fn parse_record(rec: &[u8]) -> io::Result<Parsed> {
        let mut c = Cursor {
            rec,
            pos: OFF_RETURNED,
        };
        let mut set = [0u32; 5];
        for slot in &mut set {
            *slot = c.u32("returned attributes")?;
        }
        let (common, dir, file, cmnext) = (
            set[SET_COMMON],
            set[SET_DIR],
            set[SET_FILE],
            set[SET_CMNEXT],
        );
        // A bit we did not ask for has an unknown size: the rest of the record
        // cannot be walked.
        if common & !REQ_COMMON != 0
            || set[SET_VOL] != 0
            || dir & !REQ_DIR != 0
            || file & !REQ_FILE != 0
            || cmnext & !REQ_CMNEXT != 0
        {
            return Err(malformed("unrequested attributes returned"));
        }
        let valid = |set: u32, bit: u32| set & bit != 0;

        // Common group, in documented order.
        let error = if valid(common, ATTR_CMN_ERROR) {
            c.u32("error")?
        } else {
            0
        };
        let name_ref = if valid(common, ATTR_CMN_NAME) {
            let at = c.pos;
            Some((at, c.i32("name offset")?, c.u32("name length")? as usize))
        } else {
            None
        };
        if error != 0 {
            // A failed entry carries only its error and name.
            let name = name_from_ref(rec, name_ref, c.pos)?;
            return Ok(Parsed::Errored(name.to_vec(), error as i32));
        }
        let dev = if valid(common, ATTR_CMN_DEVID) {
            c.i32("devid")?
        } else {
            0
        };
        let kind = if valid(common, ATTR_CMN_OBJTYPE) {
            match c.u32("object type")? {
                VREG => ObjType::File,
                VDIR => ObjType::Dir,
                VLNK => ObjType::Symlink,
                _ => ObjType::Other,
            }
        } else {
            ObjType::Other
        };
        let mtime = if valid(common, ATTR_CMN_MODTIME) {
            let secs = c.i64("modtime")?;
            c.i64("modtime nsec")?;
            secs
        } else {
            0
        };
        let flags = if valid(common, ATTR_CMN_FLAGS) {
            c.u32("flags")?
        } else {
            0
        };
        let inode = if valid(common, ATTR_CMN_FILEID) {
            c.u64("fileid")?
        } else {
            0
        };

        // Dir group (directories only).
        let mount_status = if valid(dir, ATTR_DIR_MOUNTSTATUS) {
            c.u32("mount status")?
        } else {
            0
        };

        // File group (absent for directories).
        let link_count = if valid(file, ATTR_FILE_LINKCOUNT) {
            c.u32("linkcount")?
        } else {
            1
        };
        let allocated = if valid(file, ATTR_FILE_ALLOCSIZE) {
            c.size("allocsize")?
        } else {
            0
        };
        let logical = if valid(file, ATTR_FILE_DATALENGTH) {
            c.size("datalength")?
        } else {
            0
        };

        // Extended common group.
        let private_size = if valid(cmnext, ATTR_CMNEXT_PRIVATESIZE) {
            Some(c.size("privatesize")?)
        } else {
            None
        };
        // A clone id of 0 means "none" (some file systems pack a default).
        let clone_id = if valid(cmnext, ATTR_CMNEXT_CLONEID) {
            Some(c.u64("cloneid")?).filter(|&id| id != 0)
        } else {
            None
        };

        // The name lives in the variable part, after every fixed attribute.
        let name = name_from_ref(rec, name_ref, c.pos)?;

        // Directories have no data fork: size and allocation are 0.
        let (logical, allocated) = if kind == ObjType::Dir {
            (0, 0)
        } else {
            (logical, allocated)
        };
        Ok(Parsed::Entry(RawEntry {
            name: name.to_vec(),
            kind,
            dev,
            inode,
            link_count,
            logical,
            allocated,
            private_size,
            clone_id,
            mtime,
            flags,
            mount_point: kind == ObjType::Dir && mount_status & DIR_MNTSTATUS_MNTPOINT != 0,
        }))
    }
}

// ---------------------------------------------------------------------------
// macOS: getattrlistbulk
// ---------------------------------------------------------------------------

#[cfg(target_os = "macos")]
const ATTR_BIT_MAP_COUNT: u16 = 5;
#[cfg(target_os = "macos")]
const FSOPT_NOFOLLOW: u64 = 0x00000001;
#[cfg(target_os = "macos")]
#[allow(dead_code)] // deliberately not used: see the `bulk` layout notes
const FSOPT_PACK_INVAL_ATTRS: u64 = 0x00000008;
#[cfg(target_os = "macos")]
const FSOPT_ATTR_CMN_EXTENDED: u64 = 0x00000020;
#[cfg(target_os = "macos")]
const BULK_BUF_SIZE: usize = 256 * 1024;

/// `struct attrlist` from `sys/attr.h`. With `FSOPT_ATTR_CMN_EXTENDED` the
/// `forkattr` field carries `ATTR_CMNEXT_*` bits.
#[cfg(target_os = "macos")]
#[repr(C)]
struct AttrList {
    bitmapcount: u16,
    reserved: u16,
    commonattr: u32,
    volattr: u32,
    dirattr: u32,
    fileattr: u32,
    forkattr: u32,
}

/// List `dir` (not following a symlink at `dir` itself) and return the
/// attributes of every entry, in unspecified order, plus the entries the
/// kernel reported with a per-entry error. `.` and `..` are not returned.
#[cfg(target_os = "macos")]
pub fn read_dir_detailed(dir: &Path) -> io::Result<DirListing> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    let path = CString::new(dir.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains NUL"))?;
    let raw = loop {
        // SAFETY: `path` is a live NUL-terminated C string for the duration of
        // the call; `open` does not retain the pointer.
        let fd = unsafe {
            libc::open(
                path.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd >= 0 {
            break fd;
        }
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::Interrupted {
            return Err(err);
        }
    };
    // SAFETY: `raw` is a valid descriptor just returned by `open`, owned by
    // nobody else; `OwnedFd` takes sole ownership and closes it on drop.
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };

    let mut list = AttrList {
        bitmapcount: ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: bulk::REQ_COMMON,
        volattr: 0,
        dirattr: bulk::REQ_DIR,
        fileattr: bulk::REQ_FILE,
        forkattr: bulk::REQ_CMNEXT,
    };
    // FSOPT_PACK_INVAL_ATTRS is intentionally absent; see the `bulk` layout notes.
    let options = FSOPT_NOFOLLOW | FSOPT_ATTR_CMN_EXTENDED;
    let mut buf = vec![0u8; BULK_BUF_SIZE];
    let mut out = DirListing::default();
    loop {
        // SAFETY: `fd` is an open directory descriptor; `list` is a valid
        // `struct attrlist` and `buf` is a writable allocation of exactly
        // `buf.len()` bytes, both live for the call. The kernel writes at most
        // `buf.len()` bytes into `buf` and retains neither pointer.
        let n = unsafe {
            libc::getattrlistbulk(
                fd.as_raw_fd(),
                (&mut list as *mut AttrList).cast(),
                buf.as_mut_ptr().cast(),
                buf.len(),
                options,
            )
        };
        match n {
            0 => break,
            n if n > 0 => bulk::parse_records(&buf, n as usize, &mut out)?,
            _ => {
                let err = io::Error::last_os_error();
                if err.kind() != io::ErrorKind::Interrupted {
                    return Err(err);
                }
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Portable fallback (non-macOS): std::fs, never follows symlinks.
// ---------------------------------------------------------------------------

/// List `dir` and return the attributes of every entry, in unspecified order.
/// `.` and `..` are not returned. Entries that vanish between listing and
/// `lstat` are skipped; other per-entry `lstat` failures go to `errored`.
///
/// Portable fallback: `flags` is always 0 and `private_size` / `clone_id` are
/// always `None`.
#[cfg(not(target_os = "macos"))]
pub fn read_dir_detailed(dir: &Path) -> io::Result<DirListing> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    let mut out = DirListing::default();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        // `DirEntry::metadata` does not traverse symlinks (lstat semantics).
        let md = match entry.metadata() {
            Ok(md) => md,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => {
                let errno = e.raw_os_error().unwrap_or(libc::EIO);
                out.errored
                    .push((entry.file_name().as_bytes().to_vec(), errno));
                continue;
            }
        };
        let ft = md.file_type();
        let kind = if ft.is_symlink() {
            ObjType::Symlink
        } else if ft.is_dir() {
            ObjType::Dir
        } else if ft.is_file() {
            ObjType::File
        } else {
            ObjType::Other
        };
        let (logical, allocated) = if kind == ObjType::Dir {
            (0, 0)
        } else {
            (md.len(), md.blocks().saturating_mul(512))
        };
        out.entries.push(RawEntry {
            name: entry.file_name().as_bytes().to_vec(),
            kind,
            dev: md.dev() as i32,
            inode: md.ino(),
            link_count: u32::try_from(md.nlink()).unwrap_or(u32::MAX),
            logical,
            allocated,
            private_size: None,
            clone_id: None,
            mtime: md.mtime(),
            flags: 0,
            mount_point: false,
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Dataless materialization policy
// ---------------------------------------------------------------------------

/// Constants from the macOS SDK's `sys/resource.h` (checked against
/// `MacOSX.sdk` on the build Mac); `libc` has no binding for them.
#[cfg(target_os = "macos")]
mod iopolicy {
    use libc::c_int;

    pub(super) const IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES: c_int = 3;
    pub(super) const IOPOL_SCOPE_PROCESS: c_int = 0;
    pub(super) const IOPOL_MATERIALIZE_DATALESS_FILES_OFF: c_int = 1;

    extern "C" {
        /// `int setiopolicy_np(int iotype, int scope, int policy)`, from
        /// `sys/resource.h`; returns 0, or -1 with `errno` set.
        pub(super) fn setiopolicy_np(iotype: c_int, scope: c_int, policy: c_int) -> c_int;
    }
}

/// Turn off the materialization of dataless (iCloud placeholder) files and
/// directories for the whole process: an access that would download one fails
/// instead. The scan never opens a dataless object anyway; this is the second
/// line of defence. A no-op on other platforms.
pub fn disable_dataless_materialization() -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use iopolicy::*;
        // SAFETY: `setiopolicy_np` takes three integers by value and touches
        // no memory of ours; the arguments are the SDK's documented values.
        let rc = unsafe {
            setiopolicy_np(
                IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES,
                IOPOL_SCOPE_PROCESS,
                IOPOL_MATERIALIZE_DATALESS_FILES_OFF,
            )
        };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Thread QoS (for `crate::qos`, which holds no unsafe code itself)
// ---------------------------------------------------------------------------

/// The calling thread's QoS class (`pthread_get_qos_class_np`).
#[cfg(target_vendor = "apple")]
pub(crate) fn thread_qos_class() -> libc::qos_class_t {
    let mut class = libc::qos_class_t::QOS_CLASS_UNSPECIFIED;
    let mut priority = 0;
    // SAFETY: both out-pointers point at live locals; the thread is the
    // calling one.
    unsafe { libc::pthread_get_qos_class_np(libc::pthread_self(), &mut class, &mut priority) };
    class
}

/// Run the calling thread at QoS class `class`
/// (`pthread_set_qos_class_self_np`); false when the call fails.
#[cfg(target_vendor = "apple")]
pub(crate) fn set_thread_qos_class(class: libc::qos_class_t) -> bool {
    // SAFETY: changes only the calling thread's own class; no pointers.
    unsafe { libc::pthread_set_qos_class_self_np(class, 0) == 0 }
}

// ---------------------------------------------------------------------------
// clonefile (test fixture support)
// ---------------------------------------------------------------------------

/// Copy-on-write clone of `src` to `dst` (APFS `clonefile(2)`, no flags).
///
/// `dst` must not exist. Used by the test fixture to build cloned files.
#[cfg(all(target_os = "macos", any(test, feature = "testkit")))]
pub(crate) fn clonefile(src: &Path, dst: &Path) -> std::io::Result<()> {
    let to_c = |p: &Path| {
        CString::new(p.as_os_str().as_bytes())
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))
    };
    let src_c = to_c(src)?;
    let dst_c = to_c(dst)?;
    // SAFETY: both pointers come from live, NUL-terminated `CString`s that
    // outlive the call; `clonefile` only reads them and does not retain them.
    let rc = unsafe { libc::clonefile(src_c.as_ptr(), dst_c.as_ptr(), 0) };
    if rc == -1 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::Fixture;

    #[test]
    fn dataless_materialization_can_be_disabled() {
        disable_dataless_materialization().unwrap();
        // Idempotent: a second call succeeds too.
        disable_dataless_materialization().unwrap();
    }

    fn find<'a>(entries: &'a [RawEntry], name: &str) -> &'a RawEntry {
        entries
            .iter()
            .find(|e| e.name == name.as_bytes())
            .unwrap_or_else(|| panic!("entry {name} missing"))
    }

    #[test]
    fn reads_files_dirs_and_symlinks() {
        let mut f = Fixture::new();
        f.file("t/ten_kb.bin", 10_000)
            .file("t/one_mb.bin", 1_000_000)
            .file("t/empty.bin", 0)
            .dir("t/sub")
            .symlink("t/one_mb.bin", "t/link");
        let entries = read_dir(&f.root().join("t")).unwrap();
        assert_eq!(entries.len(), 5);

        for (name, size) in [
            ("ten_kb.bin", 10_000u64),
            ("one_mb.bin", 1_000_000),
            ("empty.bin", 0),
        ] {
            let e = find(&entries, name);
            assert_eq!(e.kind, ObjType::File, "{name}");
            assert_eq!(e.logical, size, "{name}");
            if size > 0 {
                assert!(e.allocated >= e.logical, "{name}: {e:?}");
            }
            assert_eq!(e.link_count, 1, "{name}");
        }
        let sub = find(&entries, "sub");
        assert_eq!(sub.kind, ObjType::Dir);
        assert_eq!(sub.allocated, 0);
        assert_eq!(find(&entries, "link").kind, ObjType::Symlink);
    }

    #[test]
    fn reports_hardlink_count() {
        let mut f = Fixture::new();
        f.file("a/x.bin", 4_096).hardlink("a/x.bin", "b/y.bin");
        let a = read_dir(&f.root().join("a")).unwrap();
        let b = read_dir(&f.root().join("b")).unwrap();
        let (x, y) = (find(&a, "x.bin"), find(&b, "y.bin"));
        assert_eq!(x.link_count, 2);
        assert_eq!(y.link_count, 2);
        assert_eq!(x.inode, y.inode);
        assert_eq!(x.dev, y.dev);
    }

    #[test]
    fn reads_all_entries_of_a_50k_directory() {
        let mut f = Fixture::new();
        f.many_files("big", 50_000, 1);
        assert_eq!(read_dir(&f.root().join("big")).unwrap().len(), 50_000);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn reports_real_mount_points() {
        let entries = read_dir_detailed(Path::new("/System/Volumes"))
            .unwrap()
            .entries;
        let data = find(&entries, "Data");
        assert_eq!(data.kind, ObjType::Dir);
        assert!(data.mount_point, "{data:?}");
        for name in ["Preboot", "VM"] {
            if let Some(e) = entries.iter().find(|e| e.name == name.as_bytes()) {
                assert!(e.mount_point, "{e:?}");
            }
        }
        // An ordinary directory is not a mount point.
        let mut f = Fixture::new();
        f.dir("d/sub");
        let sub = read_dir(&f.root().join("d")).unwrap();
        assert!(!find(&sub, "sub").mount_point);
    }

    #[test]
    fn empty_directory_returns_empty() {
        let mut f = Fixture::new();
        f.dir("empty");
        assert!(read_dir(&f.root().join("empty")).unwrap().is_empty());
    }

    #[test]
    fn detailed_listing_matches_read_dir_and_has_no_errors_for_a_clean_directory() {
        let mut f = Fixture::new();
        f.file("d/a.bin", 100).dir("d/sub");
        let listing = read_dir_detailed(&f.root().join("d")).unwrap();
        assert_eq!(listing.entries.len(), 2);
        assert!(listing.errored.is_empty());
        assert_eq!(read_dir(&f.root().join("d")).unwrap().len(), 2);
    }

    #[test]
    fn dataless_flag_detection() {
        assert!(is_dataless(0x40000000));
        assert!(!is_dataless(0x20));
    }

    /// Hand-built `getattrlistbulk` records, so the macOS parser is tested on
    /// every host. Records are encoded the way the kernel does it: only the
    /// attributes named in the returned bitmap are packed, in documented order.
    mod parser {
        use super::super::bulk::*;
        use super::super::{DirListing, ObjType, RawEntry};
        use std::io;

        /// Offset of the name `attrreference_t`: after the length and the
        /// returned set, and after the error word when that is returned.
        fn name_at(r: &Rec) -> usize {
            let error = if r.common & ATTR_CMN_ERROR != 0 { 4 } else { 0 };
            OFF_RETURNED + 20 + error
        }

        #[derive(Clone)]
        struct Rec {
            common: u32,
            dir: u32,
            file: u32,
            cmnext: u32,
            error: u32,
            devid: i32,
            objtype: u32,
            mtime: i64,
            flags: u32,
            fileid: u64,
            mountstatus: u32,
            linkcount: u32,
            alloc: i64,
            datalen: i64,
            private: i64,
            clone: u64,
            name: &'static [u8],
        }

        fn file_rec(name: &'static [u8]) -> Rec {
            Rec {
                common: REQ_COMMON,
                dir: 0,
                file: REQ_FILE,
                cmnext: REQ_CMNEXT,
                error: 0,
                devid: 0x0100_0004,
                objtype: 1,
                mtime: 1_700_000_123,
                flags: 0x20,
                fileid: 0x0123_4567_89ab_cdef,
                // Not returned for a file: must never be read.
                mountstatus: DIR_MNTSTATUS_MNTPOINT,
                linkcount: 3,
                alloc: 12_288,
                datalen: 10_000,
                private: 8_192,
                clone: 0xfeed_beef_0000_0001,
                name,
            }
        }

        /// What the kernel returns for a directory: the dir group, no file
        /// attributes.
        fn dir_rec(name: &'static [u8]) -> Rec {
            Rec {
                objtype: 2,
                dir: REQ_DIR,
                mountstatus: 0,
                file: 0,
                // Garbage in the unreturned fields must never be read.
                linkcount: 77,
                alloc: 77,
                datalen: 77,
                ..file_rec(name)
            }
        }

        fn put(b: &mut [u8], off: usize, v: &[u8]) {
            b[off..off + v.len()].copy_from_slice(v);
        }

        /// Pack the attributes named by the record's bitmaps, in the order the
        /// kernel uses, then the name, padded to 8 bytes.
        fn encode(r: &Rec) -> Vec<u8> {
            let mut b = vec![0u8; 4];
            for set in [r.common, 0, r.dir, r.file, r.cmnext] {
                b.extend_from_slice(&set.to_ne_bytes());
            }
            let has = |set: u32, bit: u32| set & bit != 0;
            if has(r.common, ATTR_CMN_ERROR) {
                b.extend_from_slice(&r.error.to_ne_bytes());
            }
            let name_at = b.len();
            assert_eq!(name_at, self::name_at(r));
            if has(r.common, ATTR_CMN_NAME) {
                b.extend_from_slice(&[0; 8]);
            }
            if has(r.common, ATTR_CMN_DEVID) {
                b.extend_from_slice(&r.devid.to_ne_bytes());
            }
            if has(r.common, ATTR_CMN_OBJTYPE) {
                b.extend_from_slice(&r.objtype.to_ne_bytes());
            }
            if has(r.common, ATTR_CMN_MODTIME) {
                b.extend_from_slice(&r.mtime.to_ne_bytes());
                b.extend_from_slice(&999_999_999i64.to_ne_bytes());
            }
            if has(r.common, ATTR_CMN_FLAGS) {
                b.extend_from_slice(&r.flags.to_ne_bytes());
            }
            if has(r.common, ATTR_CMN_FILEID) {
                b.extend_from_slice(&r.fileid.to_ne_bytes());
            }
            if has(r.dir, ATTR_DIR_MOUNTSTATUS) {
                b.extend_from_slice(&r.mountstatus.to_ne_bytes());
            }
            if has(r.file, ATTR_FILE_LINKCOUNT) {
                b.extend_from_slice(&r.linkcount.to_ne_bytes());
            }
            if has(r.file, ATTR_FILE_ALLOCSIZE) {
                b.extend_from_slice(&r.alloc.to_ne_bytes());
            }
            if has(r.file, ATTR_FILE_DATALENGTH) {
                b.extend_from_slice(&r.datalen.to_ne_bytes());
            }
            if has(r.cmnext, ATTR_CMNEXT_PRIVATESIZE) {
                b.extend_from_slice(&r.private.to_ne_bytes());
            }
            if has(r.cmnext, ATTR_CMNEXT_CLONEID) {
                b.extend_from_slice(&r.clone.to_ne_bytes());
            }
            if has(r.common, ATTR_CMN_NAME) {
                let off = (b.len() - name_at) as i32;
                put(&mut b, name_at, &off.to_ne_bytes());
                put(
                    &mut b,
                    name_at + 4,
                    &(r.name.len() as u32 + 1).to_ne_bytes(),
                );
                b.extend_from_slice(r.name);
                b.push(0);
            }
            while !b.len().is_multiple_of(8) {
                b.push(0);
            }
            let len = b.len() as u32;
            put(&mut b, 0, &len.to_ne_bytes());
            b
        }

        /// The short record the kernel emits for an entry it cannot read:
        /// returned set, error, name.
        fn error_rec(name: &'static [u8], errno: u32) -> Vec<u8> {
            encode(&Rec {
                common: ATTR_CMN_RETURNED_ATTRS | ATTR_CMN_ERROR | ATTR_CMN_NAME,
                dir: 0,
                file: 0,
                cmnext: 0,
                error: errno,
                name,
                ..file_rec(name)
            })
        }

        fn parse_listing(records: &[Vec<u8>], count: usize) -> io::Result<DirListing> {
            let mut out = DirListing::default();
            parse_records(&records.concat(), count, &mut out)?;
            Ok(out)
        }

        fn parse(records: &[Vec<u8>], count: usize) -> io::Result<Vec<RawEntry>> {
            parse_listing(records, count).map(|l| l.entries)
        }

        fn invalid(records: &[Vec<u8>], count: usize) {
            let err = parse(records, count).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{err}");
        }

        /// Records captured from a real `getattrlistbulk` call on APFS
        /// (macOS 27, arm64): the encoder must produce the same sizes.
        #[test]
        fn encoder_matches_real_kernel_record_sizes() {
            // "file.bin": 108 fixed bytes + 9 name bytes, padded to 120.
            assert_eq!(encode(&file_rec(b"file.bin")).len(), 120);
            // "sub" directory: mount status instead of the file group.
            assert_eq!(encode(&dir_rec(b"sub")).len(), 96);
        }

        /// Captured verbatim (macOS 27, arm64, APFS) with the attributes this
        /// module requests: a file and a directory from a temp dir, and the
        /// `Data` mount point from `/System/Volumes`. See the layout comment
        /// in `bulk`.
        #[test]
        fn parses_real_kernel_records() {
            let word = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|x| x.to_ne_bytes()).collect() };
            let file = word(&[
                0x78,
                0x8204_040b,
                0,
                0,
                0x205,
                0x108,
                0x54,
                9,
                0x0100_0012,
                1,
                0x6ae4_caca,
                0,
                0x2a32_e9b5,
                0,
                0,
                0x067f_1172,
                0,
                1,
                0x3000,
                0,
                0x2710,
                0,
                0x3000,
                0,
                0x067f_1172,
                0,
                0,
                0x656c_6966,
                0x6e69_622e,
                0,
            ]);
            let dir = word(&[
                0x60,
                0x8204_040b,
                0,
                4,
                0,
                0x108,
                0x44,
                4,
                0x0100_0012,
                2,
                0x6ae4_caca,
                0,
                0x2a34_6edd,
                0,
                0,
                0x067f_1173,
                0,
                0,
                0,
                0,
                0x067f_1173,
                0,
                0,
                0x0062_7573,
            ]);
            let mount = word(&[
                0x68,
                0x8204_040b,
                0,
                4,
                0,
                0x108,
                0x44,
                5,
                0x0100_0012,
                2,
                0x6ab4_cced,
                0,
                0,
                0,
                0x8_0000,
                0x000a_afb0,
                0x0fff_ffff,
                1,
                0,
                0,
                0x000a_afb0,
                0x0fff_ffff,
                0,
                0x6174_6144,
                0,
                0,
            ]);
            assert_eq!((file.len(), dir.len(), mount.len()), (120, 96, 104));

            let got = parse(&[file, dir, mount], 3).unwrap();
            let (f, d, m) = (&got[0], &got[1], &got[2]);
            assert_eq!(f.name, b"file.bin");
            assert_eq!(f.kind, ObjType::File);
            assert_eq!(f.dev, 0x0100_0012);
            assert_eq!(f.inode, 0x067f_1172);
            assert_eq!((f.link_count, f.logical, f.allocated), (1, 10_000, 0x3000));
            assert_eq!(f.private_size, Some(0x3000));
            assert_eq!(f.clone_id, Some(0x067f_1172));
            assert_eq!(f.mtime, 0x6ae4_caca);
            assert!(!f.mount_point);

            assert_eq!(d.name, b"sub");
            assert_eq!(d.kind, ObjType::Dir);
            assert_eq!((d.logical, d.allocated, d.link_count), (0, 0, 1));
            assert_eq!(d.inode, 0x067f_1173);
            assert_eq!(d.private_size, Some(0));
            assert_eq!(d.clone_id, Some(0x067f_1173));
            assert!(!d.mount_point);

            assert_eq!(m.name, b"Data");
            assert_eq!(m.kind, ObjType::Dir);
            // A mount point reports the covered directory's device.
            assert_eq!(m.dev, 0x0100_0012);
            assert_eq!(m.flags, 0x8_0000);
            assert!(m.mount_point);
        }

        #[test]
        fn mount_status_is_parsed_for_directories_only() {
            let mp = Rec {
                mountstatus: DIR_MNTSTATUS_MNTPOINT | 0x2,
                ..dir_rec(b"Volume")
            };
            let plain = dir_rec(b"plain");
            let got = parse(&[encode(&mp), encode(&plain), encode(&file_rec(b"f"))], 3).unwrap();
            assert!(got[0].mount_point);
            assert!(!got[1].mount_point);
            // A file never carries the dir group, so it is never a mount point.
            assert!(!got[2].mount_point);

            // Mount status packed before the extended group: a following
            // clone id must still be read from the right place.
            assert_eq!(got[0].clone_id, Some(0xfeed_beef_0000_0001));
            assert_eq!(got[0].private_size, Some(8_192));
        }

        #[test]
        fn parses_file_dir_and_symlink_records() {
            let file = file_rec(b"report.pdf");
            let link = Rec {
                objtype: 5,
                datalen: 42,
                alloc: 0,
                cmnext: 0,
                name: b"latest",
                ..file.clone()
            };
            // Stale bytes after the last record must not be read.
            let stale = vec![0xffu8; 64];
            let got = parse(
                &[
                    encode(&file),
                    encode(&dir_rec(b"Documents")),
                    encode(&link),
                    stale,
                ],
                3,
            )
            .unwrap();
            assert_eq!(got.len(), 3);

            let f = &got[0];
            assert_eq!(f.name, b"report.pdf");
            assert_eq!(f.kind, ObjType::File);
            assert_eq!(f.dev, 0x0100_0004);
            assert_eq!(f.inode, 0x0123_4567_89ab_cdef);
            assert_eq!(f.link_count, 3);
            assert_eq!(f.logical, 10_000);
            assert_eq!(f.allocated, 12_288);
            assert_eq!(f.private_size, Some(8_192));
            assert_eq!(f.clone_id, Some(0xfeed_beef_0000_0001));
            assert_eq!(f.mtime, 1_700_000_123);
            assert_eq!(f.flags, 0x20);

            let d = &got[1];
            assert_eq!(d.name, b"Documents");
            assert_eq!(d.kind, ObjType::Dir);
            assert_eq!(d.dev, 0x0100_0004);
            assert_eq!(d.inode, 0x0123_4567_89ab_cdef);
            assert_eq!((d.logical, d.allocated, d.link_count), (0, 0, 1));
            assert_eq!(d.private_size, Some(8_192));
            assert_eq!(d.clone_id, Some(0xfeed_beef_0000_0001));
            assert_eq!((d.mtime, d.flags), (1_700_000_123, 0x20));
            assert!(!d.mount_point);

            let l = &got[2];
            assert_eq!(l.kind, ObjType::Symlink);
            assert_eq!(l.logical, 42);
            assert_eq!((l.private_size, l.clone_id), (None, None));
        }

        #[test]
        fn directory_record_without_file_attributes_is_shorter_and_parses() {
            let dir = encode(&dir_rec(b"Library"));
            assert!(dir.len() < encode(&file_rec(b"Library")).len());
            let got = parse(std::slice::from_ref(&dir), 1).unwrap();
            assert_eq!(got[0].name, b"Library");
            assert_eq!(got[0].kind, ObjType::Dir);
            assert_eq!(
                (got[0].logical, got[0].allocated, got[0].link_count),
                (0, 0, 1)
            );

            // Also with no extended attributes at all (a file system that
            // does not report them): even shorter, same result.
            let bare = Rec {
                cmnext: 0,
                ..dir_rec(b"Library")
            };
            let got = parse(&[encode(&bare)], 1).unwrap();
            assert_eq!(got[0].name, b"Library");
            assert_eq!((got[0].private_size, got[0].clone_id), (None, None));
        }

        #[test]
        fn partially_returned_attributes_are_walked_by_bitmap() {
            // Only some file and extended attributes valid: the later ones
            // shift forward in the record.
            let r = Rec {
                file: ATTR_FILE_DATALENGTH,
                cmnext: ATTR_CMNEXT_CLONEID,
                ..file_rec(b"partial")
            };
            let got = parse(&[encode(&r)], 1).unwrap();
            assert_eq!(got[0].logical, 10_000);
            assert_eq!((got[0].allocated, got[0].link_count), (0, 1));
            assert_eq!(got[0].private_size, None);
            assert_eq!(got[0].clone_id, Some(0xfeed_beef_0000_0001));
        }

        /// Observed on FAT without `FSOPT_PACK_INVAL_ATTRS`: `file=0x201`
        /// (link count and data length, no alloc size) and no fork attributes.
        /// DATALENGTH sits where ALLOCSIZE would be on APFS.
        #[test]
        fn fat_layout_without_alloc_or_extended_attributes() {
            let fat = Rec {
                file: ATTR_FILE_LINKCOUNT | ATTR_FILE_DATALENGTH,
                cmnext: 0,
                ..file_rec(b"photo.jpg")
            };
            let got = parse(&[encode(&fat)], 1).unwrap();
            assert_eq!(got[0].name, b"photo.jpg");
            assert_eq!(got[0].logical, 10_000);
            assert_eq!(got[0].allocated, 0);
            assert_eq!(got[0].link_count, 3);
            assert_eq!((got[0].private_size, got[0].clone_id), (None, None));
        }

        #[test]
        fn zero_clone_id_means_none() {
            // HFS+ packs defaults: priv=0 clone=0.
            let hfs = Rec {
                private: 0,
                clone: 0,
                ..file_rec(b"x")
            };
            let got = parse(&[encode(&hfs)], 1).unwrap();
            assert_eq!(got[0].clone_id, None);
        }

        #[test]
        fn unknown_object_type_is_other_and_dataless_flag_survives() {
            let fifo = Rec {
                objtype: 7,
                flags: 0x4000_0000,
                ..file_rec(b"pipe")
            };
            let got = parse(&[encode(&fifo)], 1).unwrap();
            assert_eq!(got[0].kind, ObjType::Other);
            assert!(crate::scan::attrs::is_dataless(got[0].flags));
        }

        #[test]
        fn reports_records_with_a_per_entry_error_separately() {
            let ok = encode(&file_rec(b"fine.txt"));
            let listing = parse_listing(&[error_rec(b"locked", 13), ok], 2).unwrap();
            let got = &listing.entries;
            assert_eq!(got.len(), 1);
            assert_eq!(got[0].name, b"fine.txt");
            // The failed entry is reported, with its name and errno.
            assert_eq!(listing.errored, vec![(b"locked".to_vec(), 13)]);

            // ATTR_CMN_ERROR returned with value 0 is a normal entry.
            let zero_err = Rec {
                error: 0,
                ..file_rec(b"zero")
            };
            assert_eq!(parse(&[encode(&zero_err)], 1).unwrap().len(), 1);

            // Without PACK_INVAL_ATTRS the kernel may omit ATTR_CMN_ERROR.
            let no_err = Rec {
                common: REQ_COMMON & !ATTR_CMN_ERROR,
                ..file_rec(b"noerr")
            };
            assert_eq!(parse(&[encode(&no_err)], 1).unwrap()[0].name, b"noerr");
        }

        #[test]
        fn malformed_records_are_invalid_data() {
            let good_rec = file_rec(b"a");
            let good = encode(&good_rec);
            let name_at = name_at(&good_rec);
            // More records claimed than present.
            invalid(std::slice::from_ref(&good), 2);
            // Empty buffer.
            invalid(&[], 1);

            let with_len = |len: u32| {
                let mut b = good.clone();
                put(&mut b, 0, &len.to_ne_bytes());
                b
            };
            invalid(&[with_len(0)], 1);
            invalid(&[with_len(good.len() as u32 + 8)], 1);
            invalid(&[with_len(u32::MAX)], 1);
            // Too short for the attributes its bitmap promises.
            invalid(&[with_len(64)], 1);
            invalid(&[with_len(24)], 1);

            let patch = |off: usize, v: &[u8]| {
                let mut b = good.clone();
                put(&mut b, off, v);
                b
            };
            // Name pointing before the record, into the fixed part, or past
            // its end.
            invalid(&[patch(name_at, &(-100i32).to_ne_bytes())], 1);
            invalid(&[patch(name_at, &i32::MIN.to_ne_bytes())], 1);
            invalid(&[patch(name_at, &8i32.to_ne_bytes())], 1);
            invalid(&[patch(name_at, &i32::MAX.to_ne_bytes())], 1);
            invalid(&[patch(name_at + 4, &1000u32.to_ne_bytes())], 1);
            invalid(&[patch(name_at + 4, &u32::MAX.to_ne_bytes())], 1);
            // Empty name.
            invalid(&[patch(name_at + 4, &0u32.to_ne_bytes())], 1);
            // Name not returned.
            let no_name = Rec {
                common: REQ_COMMON & !ATTR_CMN_NAME,
                ..file_rec(b"a")
            };
            invalid(&[encode(&no_name)], 1);
            // Attributes returned that were never requested (unknown size).
            for (idx, bit) in [(0usize, 0x0000_0010u32), (1, 1), (2, 1), (3, 0x2), (4, 0x1)] {
                let at = OFF_RETURNED + 4 * idx;
                let cur = u32::from_ne_bytes(good[at..at + 4].try_into().unwrap());
                let mut b = good.clone();
                put(&mut b, at, &(cur | bit).to_ne_bytes());
                invalid(&[b], 1);
            }
            // Negative sizes.
            let neg = Rec {
                datalen: -1,
                ..file_rec(b"a")
            };
            invalid(&[encode(&neg)], 1);
            let neg_priv = Rec {
                private: -5,
                ..file_rec(b"a")
            };
            invalid(&[encode(&neg_priv)], 1);
        }
    }
}
