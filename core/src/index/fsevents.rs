#![allow(unsafe_code)]

//! The FSEvents event counter, used to stamp snapshots.
//!
//! A snapshot stores the counter value from just before its scan began. A
//! later run can replay file system events since that value to bring the
//! snapshot up to date instead of rescanning.

#[cfg(target_os = "macos")]
#[link(name = "CoreServices", kind = "framework")]
extern "C" {
    /// `FSEventStreamEventId FSEventsGetCurrentEventId(void)`.
    fn FSEventsGetCurrentEventId() -> u64;
}

/// The id of the most recent FSEvents event on this machine. It only grows
/// (across reboots too), so it orders snapshots against later changes.
///
/// Returns 0 on platforms without FSEvents.
pub fn current_fsevents_id() -> u64 {
    #[cfg(target_os = "macos")]
    {
        // SAFETY: the function takes no arguments, has no preconditions and
        // only reads a counter inside the system framework.
        unsafe { FSEventsGetCurrentEventId() }
    }
    #[cfg(not(target_os = "macos"))]
    {
        0
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn current_fsevents_id_is_nonzero_and_monotonic() {
        let tmp = tempfile::tempdir().unwrap();
        let a = current_fsevents_id();
        std::fs::write(tmp.path().join("x"), b"1").unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let b = current_fsevents_id();
        assert!(a > 0, "event id should be non-zero");
        assert!(b >= a, "event id went backwards: {a} -> {b}");
    }
}
