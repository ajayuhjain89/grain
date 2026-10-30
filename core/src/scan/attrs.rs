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
const SF_DATALESS: u32 = 0x40000000;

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
    use super::{ObjType, RawEntry};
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
    pub(super) const REQ_FILE: u32 =
        ATTR_FILE_LINKCOUNT | ATTR_FILE_ALLOCSIZE | ATTR_FILE_DATALENGTH;
    pub(super) const REQ_CMNEXT: u32 = ATTR_CMNEXT_PRIVATESIZE | ATTR_CMNEXT_CLONEID;

    // `enum vtype` values from `sys/vnode.h`.
    const VREG: u32 = 1;
    const VDIR: u32 = 2;
    const VLNK: u32 = 5;

    // Byte offsets inside one record. With FSOPT_PACK_INVAL_ATTRS every
    // requested attribute is packed (invalid ones zero-filled), so the fixed
    // part of a record has this layout; the returned bitmap says which values
    // are valid. Attributes are packed back to back on 4-byte boundaries, so
    // 8-byte values may be unaligned.
    pub(super) const OFF_RETURNED: usize = 4; // attribute_set_t: 5 x u32
    pub(super) const OFF_ERROR: usize = 24; // ATTR_CMN_ERROR packs first
    pub(super) const OFF_NAME: usize = 28; // attrreference_t
    pub(super) const OFF_DEVID: usize = 36; // dev_t (i32)
    pub(super) const OFF_OBJTYPE: usize = 40; // fsobj_type_t (u32)
    pub(super) const OFF_MODTIME: usize = 44; // timespec: i64 sec, i64 nsec
    pub(super) const OFF_FLAGS: usize = 60; // u32
    pub(super) const OFF_FILEID: usize = 64; // u64
    pub(super) const OFF_LINKCOUNT: usize = 72; // u32
    pub(super) const OFF_ALLOCSIZE: usize = 76; // off_t
    pub(super) const OFF_DATALENGTH: usize = 84; // off_t
    pub(super) const OFF_PRIVATESIZE: usize = 92; // off_t
    pub(super) const OFF_CLONEID: usize = 100; // u64
    /// End of the fixed part; variable data (the name) follows it.
    pub(super) const FIXED_LEN: usize = 108;

    // Indices into the returned attribute_set_t.
    const SET_COMMON: usize = 0;
    const SET_FILE: usize = 3;
    const SET_CMNEXT: usize = 4; // forkattr carries ATTR_CMNEXT_* bits

    fn malformed(what: &str) -> io::Error {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("malformed getattrlistbulk record: {what}"),
        )
    }

    fn bytes<const N: usize>(rec: &[u8], off: usize, what: &str) -> io::Result<[u8; N]> {
        off.checked_add(N)
            .and_then(|end| rec.get(off..end))
            .and_then(|s| s.try_into().ok())
            .ok_or_else(|| malformed(what))
    }

    fn u32_at(rec: &[u8], off: usize, what: &str) -> io::Result<u32> {
        bytes(rec, off, what).map(u32::from_ne_bytes)
    }

    fn i32_at(rec: &[u8], off: usize, what: &str) -> io::Result<i32> {
        bytes(rec, off, what).map(i32::from_ne_bytes)
    }

    fn u64_at(rec: &[u8], off: usize, what: &str) -> io::Result<u64> {
        bytes(rec, off, what).map(u64::from_ne_bytes)
    }

    fn i64_at(rec: &[u8], off: usize, what: &str) -> io::Result<i64> {
        bytes(rec, off, what).map(i64::from_ne_bytes)
    }

    /// Non-negative `off_t` as `u64`.
    fn size_at(rec: &[u8], off: usize, what: &str) -> io::Result<u64> {
        u64::try_from(i64_at(rec, off, what)?).map_err(|_| malformed(what))
    }

    fn returned(rec: &[u8], idx: usize) -> io::Result<u32> {
        u32_at(rec, OFF_RETURNED + 4 * idx, "returned attributes")
    }

    /// Parse the first `count` records of a `getattrlistbulk` result buffer.
    ///
    /// Records with a nonzero `ATTR_CMN_ERROR` are skipped. Any record that
    /// does not fit the buffer or the expected layout yields `InvalidData`.
    pub(crate) fn parse_records(buf: &[u8], count: usize) -> io::Result<Vec<RawEntry>> {
        let mut out = Vec::with_capacity(count);
        let mut rest = buf;
        for _ in 0..count {
            let len = u32_at(rest, 0, "record length")? as usize;
            if len < OFF_ERROR + 4 || len > rest.len() {
                return Err(malformed("record length out of bounds"));
            }
            let (rec, tail) = rest.split_at(len);
            rest = tail;
            if returned(rec, SET_COMMON)? & ATTR_CMN_ERROR != 0
                && u32_at(rec, OFF_ERROR, "error")? != 0
            {
                continue;
            }
            out.push(parse_record(rec)?);
        }
        Ok(out)
    }

    fn parse_record(rec: &[u8]) -> io::Result<RawEntry> {
        if rec.len() < FIXED_LEN {
            return Err(malformed("record shorter than its fixed attributes"));
        }
        let common = returned(rec, SET_COMMON)?;
        let file = returned(rec, SET_FILE)?;
        let cmnext = returned(rec, SET_CMNEXT)?;

        if common & ATTR_CMN_NAME == 0 {
            return Err(malformed("name not returned"));
        }
        let name_off = i32_at(rec, OFF_NAME, "name offset")?;
        let name_len = u32_at(rec, OFF_NAME + 4, "name length")? as usize;
        // The name lives in the variable part, after every fixed attribute.
        // A name inside the fixed part means the layout is not what we expect.
        let start = isize::try_from(name_off)
            .ok()
            .and_then(|off| OFF_NAME.checked_add_signed(off))
            .filter(|&s| s >= FIXED_LEN)
            .ok_or_else(|| malformed("name offset"))?;
        let mut name = start
            .checked_add(name_len)
            .and_then(|end| rec.get(start..end))
            .ok_or_else(|| malformed("name out of bounds"))?;
        if let [head @ .., 0] = name {
            name = head;
        }
        if name.is_empty() {
            return Err(malformed("empty name"));
        }

        let kind = if common & ATTR_CMN_OBJTYPE != 0 {
            match u32_at(rec, OFF_OBJTYPE, "object type")? {
                VREG => ObjType::File,
                VDIR => ObjType::Dir,
                VLNK => ObjType::Symlink,
                _ => ObjType::Other,
            }
        } else {
            ObjType::Other
        };
        let valid = |set: u32, bit: u32| set & bit != 0;
        let is_file_like = kind != ObjType::Dir;

        Ok(RawEntry {
            name: name.to_vec(),
            kind,
            dev: if valid(common, ATTR_CMN_DEVID) {
                i32_at(rec, OFF_DEVID, "devid")?
            } else {
                0
            },
            inode: if valid(common, ATTR_CMN_FILEID) {
                u64_at(rec, OFF_FILEID, "fileid")?
            } else {
                0
            },
            link_count: if valid(file, ATTR_FILE_LINKCOUNT) {
                u32_at(rec, OFF_LINKCOUNT, "linkcount")?
            } else {
                1
            },
            logical: if is_file_like && valid(file, ATTR_FILE_DATALENGTH) {
                size_at(rec, OFF_DATALENGTH, "datalength")?
            } else {
                0
            },
            allocated: if is_file_like && valid(file, ATTR_FILE_ALLOCSIZE) {
                size_at(rec, OFF_ALLOCSIZE, "allocsize")?
            } else {
                0
            },
            private_size: if valid(cmnext, ATTR_CMNEXT_PRIVATESIZE) {
                Some(size_at(rec, OFF_PRIVATESIZE, "privatesize")?)
            } else {
                None
            },
            clone_id: if valid(cmnext, ATTR_CMNEXT_CLONEID) {
                Some(u64_at(rec, OFF_CLONEID, "cloneid")?)
            } else {
                None
            },
            mtime: if valid(common, ATTR_CMN_MODTIME) {
                i64_at(rec, OFF_MODTIME, "modtime")?
            } else {
                0
            },
            flags: if valid(common, ATTR_CMN_FLAGS) {
                u32_at(rec, OFF_FLAGS, "flags")?
            } else {
                0
            },
        })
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
/// attributes of every entry, in unspecified order. `.` and `..` are not
/// returned. Entries the kernel reports with a per-entry error are skipped.
#[cfg(target_os = "macos")]
pub fn read_dir(dir: &Path) -> io::Result<Vec<RawEntry>> {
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
        dirattr: 0,
        fileattr: bulk::REQ_FILE,
        forkattr: bulk::REQ_CMNEXT,
    };
    let options = FSOPT_NOFOLLOW | FSOPT_PACK_INVAL_ATTRS | FSOPT_ATTR_CMN_EXTENDED;
    let mut buf = vec![0u8; BULK_BUF_SIZE];
    let mut out = Vec::new();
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
            n if n > 0 => out.extend(bulk::parse_records(&buf, n as usize)?),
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
/// `lstat` are skipped.
///
/// Portable fallback: `flags` is always 0 and `private_size` / `clone_id` are
/// always `None`.
#[cfg(not(target_os = "macos"))]
pub fn read_dir(dir: &Path) -> io::Result<Vec<RawEntry>> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        // `DirEntry::metadata` does not traverse symlinks (lstat semantics).
        let md = match entry.metadata() {
            Ok(md) => md,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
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
        out.push(RawEntry {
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
        });
    }
    Ok(out)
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

    #[test]
    fn empty_directory_returns_empty() {
        let mut f = Fixture::new();
        f.dir("empty");
        assert!(read_dir(&f.root().join("empty")).unwrap().is_empty());
    }

    #[test]
    fn dataless_flag_detection() {
        assert!(is_dataless(0x40000000));
        assert!(!is_dataless(0x20));
    }

    /// Hand-built `getattrlistbulk` records, so the macOS parser is tested on
    /// every host.
    mod parser {
        use super::super::bulk::*;
        use super::super::{ObjType, RawEntry};
        use std::io;

        #[derive(Clone)]
        struct Rec {
            common: u32,
            file: u32,
            cmnext: u32,
            error: u32,
            devid: i32,
            objtype: u32,
            mtime: i64,
            flags: u32,
            fileid: u64,
            linkcount: u32,
            alloc: i64,
            datalen: i64,
            private: i64,
            clone: u64,
            name: &'static [u8],
        }

        const ALL_COMMON: u32 = REQ_COMMON;

        fn file_rec(name: &'static [u8]) -> Rec {
            Rec {
                common: ALL_COMMON,
                file: REQ_FILE,
                cmnext: REQ_CMNEXT,
                error: 0,
                devid: 0x0100_0004,
                objtype: 1,
                mtime: 1_700_000_123,
                flags: 0x20,
                fileid: 0x0123_4567_89ab_cdef,
                linkcount: 3,
                alloc: 12_288,
                datalen: 10_000,
                private: 8_192,
                clone: 0xfeed_beef_0000_0001,
                name,
            }
        }

        fn put(b: &mut [u8], off: usize, v: &[u8]) {
            b[off..off + v.len()].copy_from_slice(v);
        }

        fn encode(r: &Rec) -> Vec<u8> {
            let mut b = vec![0u8; FIXED_LEN];
            put(&mut b, OFF_RETURNED, &r.common.to_ne_bytes());
            put(&mut b, OFF_RETURNED + 12, &r.file.to_ne_bytes());
            put(&mut b, OFF_RETURNED + 16, &r.cmnext.to_ne_bytes());
            put(&mut b, OFF_ERROR, &r.error.to_ne_bytes());
            put(
                &mut b,
                OFF_NAME,
                &((FIXED_LEN - OFF_NAME) as i32).to_ne_bytes(),
            );
            put(
                &mut b,
                OFF_NAME + 4,
                &(r.name.len() as u32 + 1).to_ne_bytes(),
            );
            put(&mut b, OFF_DEVID, &r.devid.to_ne_bytes());
            put(&mut b, OFF_OBJTYPE, &r.objtype.to_ne_bytes());
            put(&mut b, OFF_MODTIME, &r.mtime.to_ne_bytes());
            put(&mut b, OFF_MODTIME + 8, &999_999_999i64.to_ne_bytes());
            put(&mut b, OFF_FLAGS, &r.flags.to_ne_bytes());
            put(&mut b, OFF_FILEID, &r.fileid.to_ne_bytes());
            put(&mut b, OFF_LINKCOUNT, &r.linkcount.to_ne_bytes());
            put(&mut b, OFF_ALLOCSIZE, &r.alloc.to_ne_bytes());
            put(&mut b, OFF_DATALENGTH, &r.datalen.to_ne_bytes());
            put(&mut b, OFF_PRIVATESIZE, &r.private.to_ne_bytes());
            put(&mut b, OFF_CLONEID, &r.clone.to_ne_bytes());
            b.extend_from_slice(r.name);
            b.push(0);
            finish(b)
        }

        /// Pad to 8 bytes and write the record length.
        fn finish(mut b: Vec<u8>) -> Vec<u8> {
            while !b.len().is_multiple_of(8) {
                b.push(0);
            }
            let len = b.len() as u32;
            put(&mut b, 0, &len.to_ne_bytes());
            b
        }

        /// The short record the kernel emits for an entry it cannot read:
        /// returned set, error, name.
        fn error_rec(name: &[u8], errno: u32) -> Vec<u8> {
            let mut b = vec![0u8; OFF_NAME + 8];
            let common = ATTR_CMN_RETURNED_ATTRS | ATTR_CMN_ERROR | ATTR_CMN_NAME;
            put(&mut b, OFF_RETURNED, &common.to_ne_bytes());
            put(&mut b, OFF_ERROR, &errno.to_ne_bytes());
            put(&mut b, OFF_NAME, &8i32.to_ne_bytes());
            put(&mut b, OFF_NAME + 4, &(name.len() as u32 + 1).to_ne_bytes());
            b.extend_from_slice(name);
            b.push(0);
            finish(b)
        }

        fn parse(records: &[Vec<u8>], count: usize) -> io::Result<Vec<RawEntry>> {
            parse_records(&records.concat(), count)
        }

        fn invalid(records: &[Vec<u8>], count: usize) {
            let err = parse(records, count).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{err}");
        }

        #[test]
        fn parses_file_dir_and_symlink_records() {
            let file = file_rec(b"report.pdf");
            // Directory: file attributes not returned (garbage in their
            // slots must be ignored), no private size.
            let dir = Rec {
                objtype: 2,
                file: 0,
                cmnext: ATTR_CMNEXT_CLONEID,
                name: b"Documents",
                ..file.clone()
            };
            let link = Rec {
                objtype: 5,
                cmnext: 0,
                datalen: 42,
                alloc: 0,
                name: b"latest",
                ..file.clone()
            };
            // Stale bytes after the last record must not be read.
            let stale = vec![0xffu8; 64];
            let got = parse(&[encode(&file), encode(&dir), encode(&link), stale], 3).unwrap();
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
            assert_eq!((d.logical, d.allocated, d.link_count), (0, 0, 1));
            assert_eq!(d.private_size, None);
            assert_eq!(d.clone_id, Some(0xfeed_beef_0000_0001));

            let l = &got[2];
            assert_eq!(l.kind, ObjType::Symlink);
            assert_eq!(l.logical, 42);
            assert_eq!((l.private_size, l.clone_id), (None, None));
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
        fn skips_records_with_a_per_entry_error() {
            let ok = encode(&file_rec(b"fine.txt"));
            let got = parse(&[error_rec(b"locked", 13), ok], 2).unwrap();
            assert_eq!(got.len(), 1);
            assert_eq!(got[0].name, b"fine.txt");

            // ATTR_CMN_ERROR returned with value 0 is a normal entry.
            let zero_err = Rec {
                error: 0,
                ..file_rec(b"zero")
            };
            assert_eq!(parse(&[encode(&zero_err)], 1).unwrap().len(), 1);
        }

        #[test]
        fn malformed_records_are_invalid_data() {
            let good = encode(&file_rec(b"a"));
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
            // Too short for the fixed attributes (and not an error record).
            invalid(&[with_len(64)], 1);

            let patch = |off: usize, v: &[u8]| {
                let mut b = good.clone();
                put(&mut b, off, v);
                b
            };
            // Name pointing before the record, into the fixed part, or past
            // its end.
            invalid(&[patch(OFF_NAME, &(-100i32).to_ne_bytes())], 1);
            invalid(&[patch(OFF_NAME, &i32::MIN.to_ne_bytes())], 1);
            invalid(&[patch(OFF_NAME, &8i32.to_ne_bytes())], 1);
            invalid(&[patch(OFF_NAME, &i32::MAX.to_ne_bytes())], 1);
            invalid(&[patch(OFF_NAME + 4, &1000u32.to_ne_bytes())], 1);
            invalid(&[patch(OFF_NAME + 4, &u32::MAX.to_ne_bytes())], 1);
            // Empty name.
            invalid(&[patch(OFF_NAME + 4, &0u32.to_ne_bytes())], 1);
            // Name not returned.
            let no_name = Rec {
                common: ALL_COMMON & !ATTR_CMN_NAME,
                ..file_rec(b"a")
            };
            invalid(&[encode(&no_name)], 1);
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
