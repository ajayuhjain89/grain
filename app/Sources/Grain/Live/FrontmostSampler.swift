import AppKit
import CoreGraphics

/// The frontmost app and the apps with windows, as bundle ids (spec §5.3:
/// background writers). Sampled once a minute by `LiveController`.
struct FrontmostSample: Equatable, Sendable {
    var frontmost: String?
    var withWindows: [String]
}

/// Where the samples come from: the real `FrontmostSampler`, or a fake.
@MainActor
protocol FrontmostSampling: AnyObject {
    func sample() -> FrontmostSample
}

/// `NSWorkspace.shared.frontmostApplication`, and the owners of the
/// on-screen, normal-layer windows (`CGWindowListCopyWindowInfo`; owner PIDs
/// need no Screen Recording permission, only window titles would).
@MainActor
final class FrontmostSampler: FrontmostSampling {
    func sample() -> FrontmostSample {
        let frontmost = NSWorkspace.shared.frontmostApplication?.bundleIdentifier
        let options: CGWindowListOption = [.optionOnScreenOnly, .excludeDesktopElements]
        let info = CGWindowListCopyWindowInfo(options, kCGNullWindowID) as? [[String: Any]] ?? []
        var pids = Set<pid_t>()
        for window in info {
            // Layer 0: ordinary app windows (not the menu bar, the Dock…).
            guard (window[kCGWindowLayer as String] as? Int) == 0,
                  let pid = window[kCGWindowOwnerPID as String] as? Int else { continue }
            pids.insert(pid_t(pid))
        }
        let ids = Set(pids.compactMap { NSRunningApplication(processIdentifier: $0)?.bundleIdentifier })
        return FrontmostSample(frontmost: frontmost, withWindows: ids.sorted())
    }
}
