#![allow(unsafe_code)]

//! Purgeable space: what macOS would free on demand (local snapshots, caches
//! it can evict), reported by Foundation as the gap between the "important
//! usage" capacity and the plain available capacity.

use std::path::Path;

/// Purgeable bytes on the volume holding `path`:
/// `NSURLVolumeAvailableCapacityForImportantUsageKey` minus
/// `NSURLVolumeAvailableCapacityKey`. `None` on any failure, and off macOS.
#[cfg(target_os = "macos")]
pub fn purgeable_bytes(path: &Path) -> Option<u64> {
    use objc2::rc::{autoreleasepool, Retained};
    use objc2::runtime::AnyObject;
    use objc2::{msg_send, ClassType};
    use objc2_foundation::{
        NSNumber, NSString, NSURLVolumeAvailableCapacityForImportantUsageKey,
        NSURLVolumeAvailableCapacityKey, NSURL,
    };

    // Reads one NSNumber-valued resource key from `url` as a non-negative i64.
    fn capacity(url: &NSURL, key: &NSString) -> Option<u64> {
        let mut value: Option<Retained<AnyObject>> = None;
        // SAFETY: `url` and `key` are valid, retained Foundation objects for the
        // duration of the call; `value` is a valid out-parameter that the callee
        // fills with an (autoreleased) object on success, which objc2's
        // writeback shim retains into `value`. Errors come back as `Err`.
        unsafe { url.getResourceValue_forKey_error(&mut value, key) }.ok()?;
        let value = value?;
        // SAFETY: `isKindOfClass:` takes a class and returns BOOL; every
        // Objective-C object responds to it.
        let is_number: bool = unsafe { msg_send![&*value, isKindOfClass: NSNumber::class()] };
        if !is_number {
            return None;
        }
        // SAFETY: `value` was just checked to be an NSNumber instance.
        let number = unsafe { Retained::cast::<NSNumber>(value) }.longLongValue();
        u64::try_from(number).ok()
    }

    autoreleasepool(|_| {
        let path = NSString::from_str(path.to_str()?);
        // SAFETY: `path` is a valid NSString; the constructor has no other
        // preconditions and returns a retained NSURL.
        let url = unsafe { NSURL::fileURLWithPath(&path) };
        // SAFETY: these are Foundation's immutable, process-lifetime key constants.
        let (important_key, available_key) = unsafe {
            (
                NSURLVolumeAvailableCapacityForImportantUsageKey,
                NSURLVolumeAvailableCapacityKey,
            )
        };
        let important = capacity(&url, important_key)?;
        let available = capacity(&url, available_key)?;
        Some(important.saturating_sub(available))
    })
}

#[cfg(not(target_os = "macos"))]
pub fn purgeable_bytes(_path: &Path) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nonexistent_path_is_none() {
        assert_eq!(
            purgeable_bytes(Path::new("/definitely/not/a/real/path")),
            None
        );
    }

    #[test]
    #[ignore = "queries the live volume"]
    fn live_purgeable_is_some() {
        let p = purgeable_bytes(Path::new("/"));
        println!("purgeable: {:?} ({:.2} GB)", p, p.unwrap_or(0) as f64 / 1e9);
        assert!(p.is_some());
    }
}
