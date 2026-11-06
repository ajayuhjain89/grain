import Observation
import SwiftUI
@preconcurrency import GrainFFI

/// Moves the map between layouts (design §9): springs per rect keyed by
/// `MapBlock.key`, timed fades and scales, all evaluated for any time by
/// `frame(at:)`. A `TimelineView(.animation)` drives it while
/// `isAnimating`, and stops once everything has settled.
@MainActor
@Observable
final class MapAnimator {
    /// How the map gets from what it shows to a new layout.
    enum Transition: Equatable, Sendable {
        /// Shared keys spring to their new rects (`move`); the rest
        /// crossfade in place.
        case move
        /// The block at `from` lifts, grows to fill the canvas, the others
        /// fade and drift away, then the new blocks reveal in a stagger.
        case zoomIn(from: CGRect)
        /// The reverse: the canvas shrinks back into the block at `to` as
        /// the level's blocks fade in.
        case zoomOut(to: CGRect)
        /// Everything fades out and in over 150 ms (Reduce Motion).
        case crossfade
        /// Shared keys take their new rects at once; the rest crossfade
        /// over 150 ms. The live scan's re-layout under Reduce Motion: a
        /// whole-map crossfade every 150 ms would flicker.
        case cut
        /// The live scan's first blocks growing out of its empty outline
        /// `from`: like `move`, but the unread strip shrinks out of the
        /// outline, and arriving blocks scale up from 0.96 as they fade in.
        case grow(from: CGRect)
        /// The end of the first scan: like `move`, and blocks that weren't
        /// shown (Free) fade in last, once the counter has faded.
        case scanFinish
    }

    /// The area a zoomed block grows to fill: the layout area, in canvas
    /// coordinates.
    @ObservationIgnored var canvas: CGRect = .zero
    /// How a Rust block looks on the canvas (paint, texts); set by the map
    /// model, called again by `restyle()`.
    @ObservationIgnored var decorate: (MapBlock) -> RenderBlock = { b in
        RenderBlock(b, paint: MapPaint.paint(for: b, mode: .type, ageRoot: false), total: 0, parent: nil,
                    purgeable: nil, binary: false)
    }
    /// Something is still moving; observed by the timeline that redraws.
    private(set) var isAnimating = false
    @ObservationIgnored private(set) var lastTransition: Transition?
    /// The block lifted ahead of a zoom whose layout is still loading.
    @ObservationIgnored private(set) var liftedKey: UInt64?
    /// How fast a zoom in plays, as a fraction of its usual length: 1, or
    /// shorter for the fly-to's levels (`flyStep` over the `zoom` spring's
    /// response). Every timing of the zoom scales with it.
    @ObservationIgnored var pace: Double = 1

    /// The zoom spring at the current pace.
    var zoomSpring: Spring {
        pace == 1 ? Motion.zoom
            : Spring(response: Motion.zoom.response * pace, dampingRatio: Motion.zoom.dampingRatio)
    }

    /// The fly-to's pace: the `zoom` spring shortened to `flyStep`.
    static let flyPace = Motion.flyStep / Motion.zoom.response

    /// When the zoom's children start to reveal, after the target arrives
    /// (when nothing was lifted before): the lift, then most of the growth.
    static let revealDelay: TimeInterval = Motion.Lift.duration + growthBeforeReveal
    private static let growthBeforeReveal: TimeInterval = 0.32
    /// How long the zoomed block takes to fade over the revealed children.
    private static let overlayFade: TimeInterval = 0.22
    /// Zoom out: the level's blocks fade in over this (the mockup's 380 ms).
    private static let zoomOutFadeIn: TimeInterval = 0.38

    /// The clock `frame(at:)` takes: seconds since the reference date, as
    /// `TimelineView`'s `context.date` gives.
    static func now() -> TimeInterval { Date().timeIntervalSinceReferenceDate }

    @ObservationIgnored private var tracks: [Track] = []
    @ObservationIgnored private var settleTime: TimeInterval = 0
    @ObservationIgnored private var settleTask: Task<Void, Never>?

    init() {}

    // MARK: - targets

    /// Animate from what is shown at `now` to `blocks`.
    func target(_ blocks: [MapBlock], style: Transition, at now: TimeInterval = MapAnimator.now()) {
        let current = tracks.filter { $0.isVisible(at: now) }.map { $0.frozen(at: now) }
        lastTransition = style
        var out: [Track] = []
        switch style {
        case .crossfade:
            out += current.map { $0.fading(at: now, over: Motion.reducedDuration, curve: .easeInOut) }
            out += blocks.map { b in
                Track(incoming: b, block: decorate(b), at: now,
                      opacity: Tween(0, 1, start: now, duration: Motion.reducedDuration, curve: .easeInOut))
            }
        case .move:
            out += morph(blocks, current: current, at: now)
        case .cut:
            out += morph(blocks, current: current, at: now, springs: false, fade: Motion.reducedDuration)
        case let .grow(from):
            out += morph(blocks, current: current, at: now, growFrom: from)
        case .scanFinish:
            out += morph(blocks, current: current, at: now, appearAfter: Motion.Scan.counterFade,
                         fade: Motion.Scan.freeIn)
        case let .zoomIn(from):
            out += zoomIn(blocks, from: from, current: current, at: now)
        case let .zoomOut(to):
            out += current.map { $0.fading(at: now, over: Motion.SiblingsOut.duration, curve: .easeOut) }
            var overlay: Track?
            for b in blocks {
                let block = decorate(b)
                out.append(Track(incoming: b, block: block, at: now,
                                 opacity: Tween(0, 1, start: now, duration: Self.zoomOutFadeIn, curve: .easeOut)))
                if overlay == nil, block.rect.isClose(to: to) {
                    var o = Track(overlayOf: block, at: now)
                    o.rect = .spring(from: canvas, to: to, start: now, spring: Motion.zoom)
                    o.opacity = Tween(1, 0, start: now, duration: Motion.zoom.settlingDuration, curve: .easeIn)
                    o.labelUntil = now
                    overlay = o
                }
            }
            if let overlay { out.append(overlay) }
        }
        liftedKey = nil
        // Order: leaving blocks underneath, then the level, then the
        // zooming block on top.
        tracks = out.filter { $0.role == .outgoing } + out.filter { $0.role == .incoming }
            + out.filter { $0.role == .overlay }
        settle(after: now)
    }

    /// Start the zoom's lift on `key` now, before its layout has arrived
    /// (Task 28: the lift never waits for the engine).
    func lift(key: UInt64, at now: TimeInterval = MapAnimator.now()) {
        guard let i = tracks.lastIndex(where: { $0.role == .incoming && $0.key == key }) else { return }
        tracks[i].lift = Tween(tracks[i].lift.value(at: now), 1, start: now, duration: Motion.Lift.duration,
                               curve: .easeOut)
        tracks[i].scale = Tween(tracks[i].scale.value(at: now), Motion.Lift.scale, start: now,
                                duration: Motion.Lift.duration, curve: .easeOut)
        liftedKey = key
        settle(after: now)
    }

    /// Decorate every shown block again (a new colour mode), in place.
    func restyle() {
        for i in tracks.indices {
            guard let source = tracks[i].source else { continue }
            tracks[i].block = decorate(source)
        }
    }

    // MARK: - frames

    /// What to draw at time `t`.
    func frame(at t: TimeInterval) -> [RenderBlock] {
        var out: [RenderBlock] = []
        out.reserveCapacity(tracks.count)
        for track in tracks where track.isVisible(at: t) {
            out.append(track.render(at: t))
        }
        return out
    }

    /// Nothing moves after `t`.
    func isSettled(at t: TimeInterval) -> Bool { t >= settleTime }

    /// Nothing moves now.
    var isSettled: Bool { isSettled(at: Self.now()) }

    // MARK: - private

    /// Shared keys move to their new rects (on `move`, or at once without
    /// `springs`); the others leave and arrive with a fade of `fade`,
    /// starting `appearAfter` seconds from now. With `growFrom`, arriving
    /// blocks also scale up, and the unread strip shrinks out of it.
    private func morph(_ blocks: [MapBlock], current: [Track], at now: TimeInterval, springs: Bool = true,
                       growFrom: CGRect? = nil, appearAfter: TimeInterval = 0,
                       fade: TimeInterval = Motion.Reveal.duration) -> [Track] {
        var out: [Track] = []
        let shown = Dictionary(current.filter { $0.role == .incoming }.map { ($0.key, $0) },
                               uniquingKeysWith: { a, _ in a })
        let keys = Set(blocks.map(\.key))
        out += current.filter { $0.role != .incoming || !keys.contains($0.key) }
            .map { $0.fading(at: now, over: fade, curve: .easeInOut) }
        for b in blocks {
            var t = Track(incoming: b, block: decorate(b), at: now,
                          opacity: Tween(0, 1, start: now + appearAfter, duration: fade, curve: .easeOut))
            if let was = shown[b.key] {
                if springs {
                    t.rect = .spring(from: was.rect.value(at: now), to: t.block.rect, start: now, spring: Motion.move)
                }
                t.opacity = Tween(was.opacity.value(at: now), 1, start: now, duration: Motion.snapDuration,
                                  curve: .easeOut)
                t.scale = Tween(was.scale.value(at: now), 1, start: now, duration: Motion.snapDuration,
                                curve: .easeOut)
                t.lift = Tween(was.lift.value(at: now), 0, start: now, duration: Motion.snapDuration,
                               curve: .easeOut)
            } else if let growFrom {
                if b.kind.opens {
                    t.scale = Tween(Motion.Reveal.fromScale, 1, start: now + appearAfter, duration: fade,
                                    curve: .easeOut)
                } else {
                    // The outline itself, becoming the strip: no fade.
                    t.rect = .spring(from: growFrom, to: t.block.rect, start: now, spring: Motion.move)
                    t.opacity = .constant(1)
                }
            }
            out.append(t)
        }
        return out
    }

    private func zoomIn(_ blocks: [MapBlock], from: CGRect, current: [Track], at now: TimeInterval) -> [Track] {
        var out: [Track] = []
        let incoming = current.filter { $0.role == .incoming }
        let clicked = incoming.last { $0.key == liftedKey }
            ?? incoming.min { $0.rect.value(at: now).distance(to: from) < $1.rect.value(at: now).distance(to: from) }
        // When a lift already running ends (read before it was frozen).
        let liftEnd = tracks.last { $0.role == .incoming && $0.key == liftedKey }?.lift.end
        // Already lifted: grow once the lift is done; otherwise lift first.
        var growStart = now + Motion.Lift.duration * pace
        if var o = clicked.map({ Track(overlayOf: $0.render(at: now), at: now, source: $0) }) {
            if let lifted = clicked, lifted.key == liftedKey, let liftEnd {
                growStart = max(now, liftEnd)
                o.lift = Tween(lifted.lift.value(at: now), 1, start: now, duration: max(0, growStart - now),
                               curve: .easeOut)
                o.scale = Tween(lifted.scale.value(at: now), Motion.Lift.scale, start: now,
                                duration: max(0, growStart - now), curve: .easeOut)
            } else {
                o.lift = Tween(0, 1, start: now, duration: Motion.Lift.duration * pace, curve: .easeOut)
                o.scale = Tween(1, Motion.Lift.scale, start: now, duration: Motion.Lift.duration * pace,
                                curve: .easeOut)
            }
            // Then grow, settling the lift back as it fills the canvas.
            o.lift.then(0, start: growStart, duration: Motion.SiblingsOut.duration * pace * 2, curve: .easeOut)
            o.scale.then(1, start: growStart, duration: Motion.SiblingsOut.duration * pace * 2, curve: .easeOut)
            o.rect = .spring(from: from, to: canvas, start: growStart, spring: zoomSpring)
            o.labelUntil = growStart
            let reveal = growStart + Self.growthBeforeReveal * pace
            o.opacity = Tween(1, 1, start: now, duration: 0, curve: .linear)
            o.opacity.then(0, start: reveal, duration: Self.overlayFade * pace, curve: .easeOut)
            out.append(o)
        }
        // The others fade and drift away from the clicked block.
        let centre = CGPoint(x: from.midX, y: from.midY)
        for t in current where !(t.role == .incoming && t.key == clicked?.key) {
            var leaving = t.fading(at: now, over: Motion.SiblingsOut.duration * pace, curve: .easeOut)
            let r = t.rect.value(at: now)
            let dx = r.midX - centre.x, dy = r.midY - centre.y
            let length = max((dx * dx + dy * dy).squareRoot(), 0.001)
            leaving.drift = CGVector(dx: dx / length * Motion.SiblingsOut.drift,
                                     dy: dy / length * Motion.SiblingsOut.drift)
            leaving.driftTween = Tween(0, 1, start: now, duration: Motion.SiblingsOut.duration * pace,
                                       curve: .easeOut)
            out.append(leaving)
        }
        // The children reveal inside the final rect.
        let reveal = growStart + Self.growthBeforeReveal * pace
        for (i, b) in blocks.enumerated() {
            let start = reveal + Double(min(i, Motion.Reveal.maxStaggered)) * Motion.Reveal.stagger * pace
            var t = Track(incoming: b, block: decorate(b), at: now,
                          opacity: Tween(Motion.Reveal.fromOpacity, 1, start: start,
                                         duration: Motion.Reveal.duration * pace, curve: .easeOut))
            t.scale = Tween(Motion.Reveal.fromScale, 1, start: start, duration: Motion.Reveal.duration * pace,
                            curve: .easeOut)
            out.append(t)
        }
        return out
    }

    /// Note when everything settles; the timeline runs until then.
    private func settle(after now: TimeInterval) {
        settleTime = tracks.map(\.end).max() ?? now
        settleTask?.cancel()
        isAnimating = settleTime > now
        guard isAnimating else { return }
        let wait = settleTime - now + 0.05
        settleTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(wait))
            guard !Task.isCancelled, let self else { return }
            self.isAnimating = false
        }
    }
}

// MARK: - tracks

/// A value moving between two numbers over a time span, in one or more
/// segments.
private struct Tween {
    struct Segment {
        var from, to: Double
        var start, duration: TimeInterval
        var curve: UnitCurve
    }

    var segments: [Segment]

    init(_ from: Double, _ to: Double, start: TimeInterval, duration: TimeInterval, curve: UnitCurve) {
        segments = [Segment(from: from, to: to, start: start, duration: duration, curve: curve)]
    }

    static func constant(_ v: Double) -> Tween { Tween(v, v, start: 0, duration: 0, curve: .linear) }

    /// Then from wherever it is at `start` to `to`.
    mutating func then(_ to: Double, start: TimeInterval, duration: TimeInterval, curve: UnitCurve) {
        segments.append(Segment(from: value(at: start), to: to, start: start, duration: duration, curve: curve))
    }

    var end: TimeInterval { segments.map { $0.start + $0.duration }.max() ?? 0 }
    var final: Double { segments.last?.to ?? 0 }

    func value(at t: TimeInterval) -> Double {
        guard let s = segments.last(where: { $0.start <= t }) ?? segments.first else { return 0 }
        if t <= s.start { return s.from }
        if s.duration <= 0 || t >= s.start + s.duration { return s.to }
        let p = s.curve.value(at: (t - s.start) / s.duration)
        return s.from + (s.to - s.from) * p
    }
}

private enum RectMotion {
    case fixed(CGRect)
    case spring(from: CGRect, to: CGRect, start: TimeInterval, spring: Spring)

    var target: CGRect {
        switch self {
        case let .fixed(r): r
        case let .spring(_, to, _, _): to
        }
    }

    var end: TimeInterval {
        switch self {
        case .fixed: 0
        case let .spring(_, _, start, spring): start + spring.settlingDuration
        }
    }

    func value(at t: TimeInterval) -> CGRect {
        switch self {
        case let .fixed(r):
            return r
        case let .spring(from, to, start, spring):
            let elapsed = t - start
            if elapsed <= 0 { return from }
            if elapsed >= spring.settlingDuration { return to }
            var delta = to.animatableData
            delta -= from.animatableData
            var r = CGRect.zero
            r.animatableData = from.animatableData + spring.value(target: delta, time: elapsed)
            return r
        }
    }
}

private struct Track {
    enum Role { case incoming, outgoing, overlay }

    var key: UInt64
    var role: Role
    /// The Rust block a level block came from, for `restyle()`.
    var source: MapBlock?
    var block: RenderBlock
    var rect: RectMotion
    var opacity: Tween
    var scale = Tween.constant(1)
    var lift = Tween.constant(0)
    var drift = CGVector.zero
    var driftTween: Tween?
    /// The label hides from this time on (the growing block).
    var labelUntil = TimeInterval.infinity

    init(incoming b: MapBlock, block: RenderBlock, at now: TimeInterval, opacity: Tween) {
        key = b.key
        role = .incoming
        source = b
        self.block = block
        rect = .fixed(block.rect)
        self.opacity = opacity
    }

    init(overlayOf block: RenderBlock, at now: TimeInterval, source: Track? = nil) {
        key = block.key
        role = .overlay
        self.block = block
        self.block.hovered = false
        self.block.focused = false
        rect = .fixed(block.rect)
        opacity = .constant(1)
        if let source {
            scale = source.scale
            lift = source.lift
        }
    }

    /// When it stops changing.
    var end: TimeInterval {
        [rect.end, opacity.end, scale.end, lift.end, driftTween?.end ?? 0].max() ?? 0
    }

    func isVisible(at t: TimeInterval) -> Bool {
        role == .incoming || t < end || opacity.value(at: t) > 0.001
    }

    /// This track as it stands at `t`, standing still.
    func frozen(at t: TimeInterval) -> Track {
        var f = self
        let r = render(at: t)
        f.rect = .fixed(r.rect)
        f.opacity = .constant(r.opacity)
        f.scale = .constant(Double(r.scale))
        f.lift = .constant(Double(r.lift))
        f.drift = .zero
        f.driftTween = nil
        f.labelUntil = r.showsLabel ? .infinity : t
        return f
    }

    /// Leaving: from its current look to transparent.
    func fading(at t: TimeInterval, over duration: TimeInterval, curve: UnitCurve) -> Track {
        var f = self
        f.role = .outgoing
        f.source = nil
        f.opacity = Tween(opacity.value(at: t), 0, start: t, duration: duration, curve: curve)
        return f
    }

    func render(at t: TimeInterval) -> RenderBlock {
        var b = block
        var r = rect.value(at: t)
        if let driftTween {
            let k = driftTween.value(at: t)
            r = r.offsetBy(dx: drift.dx * k, dy: drift.dy * k)
        }
        b.rect = r
        b.opacity = opacity.value(at: t)
        b.scale = CGFloat(scale.value(at: t))
        b.lift = CGFloat(lift.value(at: t))
        b.showsLabel = block.showsLabel && t < labelUntil
        // A moving block keeps the label laid out for where it is going.
        let size = rect.target.size
        b.labelSize = size == r.size ? nil : size
        return b
    }
}

private extension CGRect {
    func isClose(to other: CGRect) -> Bool {
        abs(minX - other.minX) < 0.5 && abs(minY - other.minY) < 0.5 && abs(width - other.width) < 0.5
            && abs(height - other.height) < 0.5
    }

    func distance(to other: CGRect) -> CGFloat {
        abs(minX - other.minX) + abs(minY - other.minY) + abs(width - other.width) + abs(height - other.height)
    }
}
