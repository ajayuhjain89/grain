#![allow(unsafe_code)]

//! Spotlight's last-used date and use count for an item (spec §3.4).
//!
//! `MDItemCreate` on the item's path, then `MDItemCopyAttribute` for
//! `kMDItemLastUsedDate` and `kMDItemUseCount`. A null item or a missing date
//! is `None` (Spotlight off, the volume not indexed, never opened). Every
//! Core Foundation object created or copied here is released before
//! returning. This is one of the files `scripts/unsafe-lint.sh` allows.

use super::SpotlightSource;

/// The real [`SpotlightSource`]: asks Spotlight's metadata store.
#[derive(Debug, Clone, Copy, Default)]
pub struct MdItemSource;

impl SpotlightSource for MdItemSource {
    fn last_used(&self, path: &str) -> Option<(i64, u32)> {
        imp::last_used(path)
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::c_void;
    use std::os::raw::c_long;

    type CFTypeRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFAllocatorRef = *const c_void;
    type MDItemRef = *const c_void;
    type CFTypeID = usize;
    type CFIndex = c_long;

    /// `kCFStringEncodingUTF8`.
    const UTF8: u32 = 0x0800_0100;
    /// `kCFNumberSInt64Type`.
    const SINT64: CFIndex = 4;
    /// Seconds from the Unix epoch to the Core Foundation epoch (2001-01-01).
    const CF_EPOCH: f64 = 978_307_200.0;

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFStringCreateWithBytes(
            alloc: CFAllocatorRef,
            bytes: *const u8,
            len: CFIndex,
            encoding: u32,
            external: u8,
        ) -> CFStringRef;
        fn CFRelease(cf: CFTypeRef);
        fn CFGetTypeID(cf: CFTypeRef) -> CFTypeID;
        fn CFDateGetTypeID() -> CFTypeID;
        fn CFNumberGetTypeID() -> CFTypeID;
        fn CFDateGetAbsoluteTime(date: CFTypeRef) -> f64;
        fn CFNumberGetValue(number: CFTypeRef, kind: CFIndex, out: *mut c_void) -> u8;
    }

    #[link(name = "CoreServices", kind = "framework")]
    extern "C" {
        fn MDItemCreate(alloc: CFAllocatorRef, path: CFStringRef) -> MDItemRef;
        fn MDItemCopyAttribute(item: MDItemRef, name: CFStringRef) -> CFTypeRef;
        static kMDItemLastUsedDate: CFStringRef;
    }

    /// Releases a Core Foundation object (non-null) when dropped.
    struct Owned(CFTypeRef);

    impl Owned {
        fn new(cf: CFTypeRef) -> Option<Owned> {
            // `then`, not `then_some`: an `Owned` built for a null pointer would
            // release it when dropped.
            (!cf.is_null()).then(|| Owned(cf))
        }
    }

    impl Drop for Owned {
        fn drop(&mut self) {
            // SAFETY: `self.0` is non-null and came from a Create or Copy
            // function, so this owns one reference, released once.
            unsafe { CFRelease(self.0) }
        }
    }

    /// A new CFString holding `s`.
    fn cf_string(s: &str) -> Option<Owned> {
        let len = CFIndex::try_from(s.len()).ok()?;
        // SAFETY: `s` is valid UTF-8 of `len` bytes, read during the call; a
        // null allocator is the default allocator.
        Owned::new(unsafe { CFStringCreateWithBytes(std::ptr::null(), s.as_ptr(), len, UTF8, 0) })
    }

    pub(super) fn last_used(path: &str) -> Option<(i64, u32)> {
        let cf_path = cf_string(path)?;
        // SAFETY: `cf_path.0` is a live CFString; null is the default allocator.
        let item = Owned::new(unsafe { MDItemCreate(std::ptr::null(), cf_path.0) })?;
        // SAFETY: `item.0` is a live MDItem and the attribute names are
        // constants the framework exports.
        let date = Owned::new(unsafe { MDItemCopyAttribute(item.0, kMDItemLastUsedDate) })?;
        // SAFETY: `date.0` is a live CF object; its type is checked before use.
        let secs = unsafe {
            if CFGetTypeID(date.0) != CFDateGetTypeID() {
                return None;
            }
            CFDateGetAbsoluteTime(date.0)
        };
        if !secs.is_finite() {
            return None;
        }
        let when = (secs + CF_EPOCH).floor() as i64;
        // The framework doesn't export `kMDItemUseCount`; the attribute's
        // name is its own spelling.
        let count = cf_string("kMDItemUseCount")
            // SAFETY: `item.0` is a live MDItem and `name.0` a live CFString.
            .and_then(|name| Owned::new(unsafe { MDItemCopyAttribute(item.0, name.0) }))
            .and_then(|n| {
                let mut v: i64 = 0;
                // SAFETY: `n.0` is a live CF object whose type is checked;
                // `v` is an i64, the size `kCFNumberSInt64Type` writes.
                let ok = unsafe {
                    CFGetTypeID(n.0) == CFNumberGetTypeID()
                        && CFNumberGetValue(n.0, SINT64, (&mut v as *mut i64).cast()) != 0
                };
                ok.then(|| u32::try_from(v.max(0)).unwrap_or(u32::MAX))
            })
            .unwrap_or(0);
        Some((when, count))
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    pub(super) fn last_used(_path: &str) -> Option<(i64, u32)> {
        None
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    #[ignore = "reads Spotlight on this Mac; run with GRAIN_REAL_DISK=1 and --ignored"]
    fn real_spotlight_reads_an_app_date() {
        if std::env::var("GRAIN_REAL_DISK").as_deref() != Ok("1") {
            eprintln!("skipped: set GRAIN_REAL_DISK=1");
            return;
        }
        // The brief named Calculator, but Spotlight records a date only for
        // apps that were opened, and Calculator never was on this Mac
        // (`mdls` agrees). Any built-in app with a date proves the reading.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let mut dated = 0;
        for entry in std::fs::read_dir("/System/Applications").unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|x| x != "app") {
                continue;
            }
            if let Some((when, _count)) = MdItemSource.last_used(&path.display().to_string()) {
                // After 2001 and not in the future.
                assert!(
                    when > 978_307_200 && when <= now + 86_400,
                    "{path:?}: {when}"
                );
                dated += 1;
            }
        }
        assert!(
            dated > 0,
            "no app in /System/Applications has a last-used date"
        );
    }

    #[test]
    fn a_path_spotlight_does_not_know_is_none() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("nothing-here.app");
        assert_eq!(MdItemSource.last_used(&p.display().to_string()), None);
    }
}
