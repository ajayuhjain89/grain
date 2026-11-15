//! The quality-of-service class of the calling thread (macOS), so work it
//! hands to helper threads runs at the same priority: a new thread starts
//! at the default class whatever its creator's, and right after a load the
//! name index builds on every core at that default class.
//!
//! The two system calls live in [`crate::scan::attrs`], one of the three
//! files allowed `unsafe` code (constraints, "Rust").

/// A thread's QoS class; nothing off Apple platforms.
#[derive(Debug, Clone, Copy)]
pub struct Qos(#[cfg(target_vendor = "apple")] libc::qos_class_t);

impl PartialEq for Qos {
    fn eq(&self, other: &Qos) -> bool {
        #[cfg(target_vendor = "apple")]
        return self.0 as u32 == other.0 as u32;
        #[cfg(not(target_vendor = "apple"))]
        true
    }
}

impl Eq for Qos {}

/// The calling thread's QoS class.
pub fn current() -> Qos {
    #[cfg(target_vendor = "apple")]
    return Qos(crate::scan::attrs::thread_qos_class());
    #[cfg(not(target_vendor = "apple"))]
    Qos()
}

impl Qos {
    /// The class the app's interactive engine queue runs at
    /// (`.userInitiated`).
    pub fn user_initiated() -> Qos {
        #[cfg(target_vendor = "apple")]
        return Qos(libc::qos_class_t::QOS_CLASS_USER_INITIATED);
        #[cfg(not(target_vendor = "apple"))]
        Qos()
    }

    /// The class for work the user may soon wait on (`.utility`): warming
    /// Suggestions after a load.
    pub fn utility() -> Qos {
        #[cfg(target_vendor = "apple")]
        return Qos(libc::qos_class_t::QOS_CLASS_UTILITY);
        #[cfg(not(target_vendor = "apple"))]
        Qos()
    }

    /// The lowest class (`.background`), for work nobody waits on: hashing
    /// duplicate candidates. macOS also throttles the disk I/O of threads
    /// at this class.
    pub fn background() -> Qos {
        #[cfg(target_vendor = "apple")]
        return Qos(libc::qos_class_t::QOS_CLASS_BACKGROUND);
        #[cfg(not(target_vendor = "apple"))]
        Qos()
    }

    /// Run the calling thread at this class (unspecified: left as it is).
    /// False when the system refused it.
    pub fn apply(self) -> bool {
        #[cfg(target_vendor = "apple")]
        if self.0 as u32 != libc::qos_class_t::QOS_CLASS_UNSPECIFIED as u32 {
            return crate::scan::attrs::set_thread_qos_class(self.0);
        }
        true
    }
}

#[cfg(all(test, target_vendor = "apple"))]
mod tests {
    use super::*;

    #[test]
    fn a_helper_runs_at_its_creators_class() {
        std::thread::spawn(|| {
            let initiated = Qos::user_initiated();
            assert!(initiated.apply());
            assert_eq!(current(), initiated);
            let mine = current();
            let (plain, applied) = std::thread::scope(|s| {
                let plain = s.spawn(current).join().unwrap();
                let applied = s
                    .spawn(move || {
                        mine.apply();
                        current()
                    })
                    .join()
                    .unwrap();
                (plain, applied)
            });
            // A new thread doesn't inherit it; applying it does.
            assert_ne!(plain, initiated);
            assert_eq!(applied, initiated);
            let low = std::thread::spawn(|| {
                assert!(Qos::utility().apply());
                current()
            })
            .join()
            .unwrap();
            assert_eq!(low, Qos::utility());
            let lowest = std::thread::spawn(|| {
                assert!(Qos::background().apply());
                current()
            })
            .join()
            .unwrap();
            assert_eq!(lowest, Qos::background());
            assert_ne!(Qos::background(), Qos::utility());
        })
        .join()
        .unwrap();
    }
}
