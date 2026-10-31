import AppKit
import SwiftUI

/// The motion tokens (design §9). Motion explains what changed and where it
/// went. With Reduce Motion, each becomes a 150 ms opacity crossfade.
enum Motion {
    /// Hover, press, toggles: 120 ms ease-out.
    static let snap = Animation.easeOut(duration: snapDuration)
    static let snapDuration: TimeInterval = 0.12
    /// Rects changing size or position (re-layout, lens change).
    static let move = Spring(response: 0.38, dampingRatio: 0.88)
    /// Entering and leaving a level.
    static let zoom = Spring(response: 0.46, dampingRatio: 0.86)

    /// Children appearing after a zoom.
    enum Reveal {
        static let duration: TimeInterval = 0.26
        static let stagger: TimeInterval = 0.024
        /// Items past this one start with the 12th.
        static let maxStaggered = 12
        static let fromScale: CGFloat = 0.96
        static let fromOpacity: Double = 0
    }

    /// The clicked block rising before it grows.
    enum Lift {
        static let duration: TimeInterval = 0.08
        static let scale: CGFloat = 1.01
    }

    /// The other blocks leaving as one grows.
    enum SiblingsOut {
        static let duration: TimeInterval = 0.12
        /// How far they drift from the clicked block, in points.
        static let drift: CGFloat = 8
    }

    /// Search fly-to: the zoom per level.
    static let flyStep: TimeInterval = 0.22

    /// The highlight ring at the end of a fly-to: two 1.1 s ease-out rings
    /// growing from 0 to 10 pt.
    enum Pulse {
        static let count = 2
        static let duration: TimeInterval = 1.1
        static let radius: ClosedRange<CGFloat> = 0...10
    }

    /// Reduce Motion's replacement for every token.
    static let reducedDuration: TimeInterval = 0.15
    static let reduced = Animation.easeInOut(duration: reducedDuration)

    /// `animation`, or the 150 ms crossfade under Reduce Motion.
    static func animation(_ animation: Animation, reduceMotion: Bool) -> Animation {
        reduceMotion ? reduced : animation
    }

    /// Whether to reduce motion: the system setting or `-GrainReduceMotion`.
    /// (Settings › Appearance › Animations joins in Task 39.)
    @MainActor static var reduceMotion: Bool {
        NSWorkspace.shared.accessibilityDisplayShouldReduceMotion || LaunchArgs.current.reduceMotion
    }
}
