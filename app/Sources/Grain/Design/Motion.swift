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

    /// The live scan, "settling grains" (design §9.1, §27).
    enum Scan {
        /// The live layout is fetched again, and the numbers count up, once
        /// per tick.
        static let tick: TimeInterval = 0.15
        /// A category's settle once read: 0.5 s, up to `settleScale` at
        /// `settlePeak` of it, then back.
        static let settleDuration: TimeInterval = 0.5
        static let settlePeak = 0.4
        static let settleScale: CGFloat = 1.02
        /// The line along the bottom of a block still being read: 3 pt, in
        /// the block's ink at 22 %.
        static let lineHeight: CGFloat = 3
        static let lineOpacity = 0.22
        /// The inspector ring's arcs move on a 0.35 s spring per update.
        static let ring = Animation.spring(duration: 0.35)
        /// On finish: the counter fades out, then Free draws in.
        static let counterFade: TimeInterval = 0.32
        static let freeIn: TimeInterval = 0.26
        /// The toolbar's progress line fades out.
        static let progressFade: TimeInterval = 0.5
    }

    /// Reclaim lists (Suggestions, Junk files, System Data): rows arriving,
    /// leaving or replacing the placeholders fade in 220 ms and rise 6 pt;
    /// under Reduce Motion, the 150 ms crossfade alone.
    enum Rows {
        static let duration: TimeInterval = 0.22
        static let rise: CGFloat = 6

        @MainActor static var animation: Animation {
            Motion.reduceMotion ? Motion.reduced : .easeOut(duration: duration)
        }

        @MainActor static var transition: AnyTransition {
            Motion.reduceMotion ? .opacity : .opacity.combined(with: .offset(y: rise))
        }
    }

    /// The window's first screen giving way to the loaded one: the launch's
    /// placeholders (the map's grey blocks, the lists' grey rows) fade out
    /// as the content fades in, 250 ms; under Reduce Motion, the 150 ms
    /// crossfade.
    enum Launch {
        static let duration: TimeInterval = 0.25

        static func animation(reduceMotion: Bool) -> Animation {
            reduceMotion ? Motion.reduced : .easeOut(duration: duration)
        }

        @MainActor static var animation: Animation { animation(reduceMotion: Motion.reduceMotion) }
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

    /// Settings › Appearance › Animations, as the app's window applies it.
    @MainActor static var preference: AnimationPreference = .followSystem

    /// Whether to reduce motion: Animations › Reduced, or under Follow
    /// system the system setting or `-GrainReduceMotion`.
    @MainActor static var reduceMotion: Bool {
        switch preference {
        case .reduced: true
        case .full: false
        case .followSystem:
            NSWorkspace.shared.accessibilityDisplayShouldReduceMotion || LaunchArgs.current.reduceMotion
        }
    }
}
