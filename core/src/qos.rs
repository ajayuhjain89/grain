#![allow(unsafe_code)]

//! The quality-of-service class of the calling thread (macOS), so work it
//! hands to helper threads runs at the same priority: a new thread starts
//! at the default class whatever its creator's, and right after a load the
//! name index builds on every core at that default class.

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
    {
        let mut class = libc::qos_class_t::QOS_CLASS_UNSPECIFIED;
        let mut priority = 0;
        // SAFETY: both out-pointers point at live locals; the thread is the
        // calling one.
        unsafe { libc::pthread_get_qos_class_np(libc::pthread_self(), &mut class, &mut priority) };
        Qos(class)
    }
    #[cfg(not(target_vendor = "apple"))]
    Qos()
}

impl Qos {
    /// Run the calling thread at this class (unspecified: left as it is).
    pub fn apply(self) {
        #[cfg(target_vendor = "apple")]
        if self.0 as u32 != libc::qos_class_t::QOS_CLASS_UNSPECIFIED as u32 {
            // SAFETY: changes only the calling thread's own class.
            unsafe { libc::pthread_set_qos_class_self_np(self.0, 0) };
        }
    }
}

#[cfg(all(test, target_vendor = "apple"))]
mod tests {
    use super::*;

    #[test]
    fn a_helper_runs_at_its_creators_class() {
        std::thread::spawn(|| {
            let initiated = Qos(libc::qos_class_t::QOS_CLASS_USER_INITIATED);
            initiated.apply();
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
        })
        .join()
        .unwrap();
    }
}
