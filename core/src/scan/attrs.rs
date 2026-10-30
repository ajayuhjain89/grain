#![allow(unsafe_code)]

//! Low-level macOS file attribute access. All FFI for the scanner lives here.

#[cfg(all(target_os = "macos", any(test, feature = "testkit")))]
use std::ffi::CString;
#[cfg(all(target_os = "macos", any(test, feature = "testkit")))]
use std::os::unix::ffi::OsStrExt;
#[cfg(all(target_os = "macos", any(test, feature = "testkit")))]
use std::path::Path;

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
