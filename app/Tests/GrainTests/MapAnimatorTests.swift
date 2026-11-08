import SwiftUI
import Testing
@preconcurrency import GrainFFI
@testable import Grain

/// A Rust-like block in layout coordinates.
func mapBlock(_ key: UInt64, view: UInt64? = nil, _ x: Float, _ y: Float, _ w: Float, _ h: Float,
              name: String? = nil, kind: MapBlockKind = .item, bytes: UInt64 = 1_000_000_000,
              category: UInt8 = 1, tone: UInt8 = 0, age: UInt8 = 0, safety: UInt8 = 0,
              context: String? = nil) -> MapBlock {
    MapBlock(key: key, view: view ?? key, node: nil, kind: kind, x: x, y: y, w: w, h: h, bytes: bytes,
             name: name ?? "Block \(key)", context: context, category: category, tone: tone, ageBucket: age,
             safety: safety, matches: true, locked: false, opensFiles: false, hasChildren: true, fixedPath: nil)
}

@MainActor
private func animator() -> MapAnimator {
    let a = MapAnimator()
    a.canvas = CGRect(x: MapGeometry.inset.left, y: MapGeometry.inset.top, width: 1000, height: 700)
    return a
}

private func rect(_ frame: [RenderBlock], _ key: UInt64) -> CGRect? {
    frame.last { $0.key == key }?.rect
}

private func canvas(_ x: CGFloat, _ y: CGFloat, _ w: CGFloat, _ h: CGFloat) -> CGRect {
    CGRect(x: x + MapGeometry.inset.left, y: y + MapGeometry.inset.top, width: w, height: h)
}

@Test func motionTokensAreTheDesignValues() {
    #expect(Motion.move == Spring(response: 0.38, dampingRatio: 0.88))
    #expect(Motion.zoom == Spring(response: 0.46, dampingRatio: 0.86))
    #expect(Motion.Reveal.duration == 0.26 && Motion.Reveal.stagger == 0.024 && Motion.Reveal.maxStaggered == 12)
    #expect(Motion.Reveal.fromScale == 0.96 && Motion.Reveal.fromOpacity == 0)
    #expect(Motion.Lift.duration == 0.08 && Motion.Lift.scale == 1.01)
    #expect(Motion.SiblingsOut.duration == 0.12 && Motion.SiblingsOut.drift == 8)
    #expect(Motion.flyStep == 0.22)
    #expect(Motion.Pulse.count == 2 && Motion.Pulse.duration == 1.1 && Motion.Pulse.radius == 0...10)
    #expect(Motion.reducedDuration == 0.15)
    #expect(Motion.snapDuration == 0.12)
}

@Test @MainActor func moveSpringsSharedKeysToTheirNewRects() {
    let a = animator()
    a.target([mapBlock(1, 0, 0, 200, 100), mapBlock(2, 200, 0, 200, 100)], style: .crossfade, at: 0)
    #expect(a.isSettled(at: 1))
    a.target([mapBlock(1, 0, 0, 400, 300), mapBlock(3, 400, 0, 200, 100)], style: .move, at: 10)
    #expect(a.lastTransition == .move)
    let start = a.frame(at: 10)
    #expect(rect(start, 1) == canvas(0, 0, 200, 100))
    let mid = a.frame(at: 10.1)
    let r = try! #require(rect(mid, 1))
    #expect(r.width > 200 && r.width < 400)
    // A new key fades in at its place; a gone one fades out.
    let three = try! #require(mid.last { $0.key == 3 })
    #expect(three.rect == canvas(400, 0, 200, 100))
    #expect(three.opacity > 0 && three.opacity < 1)
    let two = try! #require(mid.last { $0.key == 2 })
    #expect(two.opacity < 1)
    #expect(!a.isSettled(at: 10.1))
    let end = a.frame(at: 15)
    #expect(a.isSettled(at: 15))
    #expect(rect(end, 1) == canvas(0, 0, 400, 300))
    #expect(Set(end.map(\.key)) == [1, 3])
    #expect(end.allSatisfy { $0.opacity == 1 && $0.scale == 1 && $0.lift == 0 })
}

@Test @MainActor func zoomInLiftsGrowsThenRevealsTheChildren() {
    let a = animator()
    let parent = mapBlock(100, 0, 0, 400, 300)
    a.target([parent, mapBlock(200, 400, 0, 600, 700)], style: .crossfade, at: 0)
    let from = canvas(0, 0, 400, 300)
    let children = (0..<20).map { i in mapBlock(1_000 + UInt64(i), Float(i % 5) * 200, Float(i / 5) * 175, 200, 175) }
    a.target(children, style: .zoomIn(from: from), at: 10)
    // Lift: the block rises over 80 ms.
    let lift = a.frame(at: 10.04)
    let overlay = try! #require(lift.last { $0.key == 100 })
    #expect(overlay.lift > 0 && overlay.lift < 1)
    #expect(overlay.scale > 1 && overlay.scale < 1.01)
    // Siblings fade and drift away from the clicked block.
    let sibling = try! #require(lift.last { $0.key == 200 })
    #expect(sibling.opacity < 1)
    #expect(sibling.rect.minX > canvas(400, 0, 600, 700).minX)
    // Then it grows towards the whole canvas, label hidden.
    let grow = a.frame(at: 10.3)
    let big = try! #require(grow.last { $0.key == 100 })
    #expect(big.rect.width > from.width && !big.showsLabel)
    #expect(grow.allSatisfy { $0.key != 1_000 || $0.opacity == 0 })
    // The children reveal in a stagger, from scale 0.96.
    let revealStart = MapAnimator.revealDelay
    let first = a.frame(at: 10 + revealStart + 0.1).last { $0.key == 1_000 }!
    let fifth = a.frame(at: 10 + revealStart + 0.1).last { $0.key == 1_004 }!
    #expect(first.opacity > fifth.opacity)
    #expect(first.scale > 0.96 && first.scale < 1)
    // The stagger stops growing after 12 items.
    let at = 10 + revealStart + 12 * Motion.Reveal.stagger + 0.05
    let twelfth = a.frame(at: at).last { $0.key == 1_012 }!
    let last = a.frame(at: at).last { $0.key == 1_019 }!
    #expect(twelfth.opacity == last.opacity)
    // Settled: only the children, at rest.
    let end = a.frame(at: 20)
    #expect(a.isSettled(at: 20))
    #expect(Set(end.map(\.key)) == Set(children.map(\.key)))
    #expect(end.allSatisfy { $0.isAtRest })
}

@Test @MainActor func zoomOutShrinksBackIntoTheBlock() {
    let a = animator()
    a.target([mapBlock(1_000, 0, 0, 1000, 700)], style: .crossfade, at: 0)
    let parent = [mapBlock(100, 0, 0, 400, 300), mapBlock(200, 400, 0, 600, 700)]
    let to = canvas(0, 0, 400, 300)
    a.target(parent, style: .zoomOut(to: to), at: 10)
    let start = a.frame(at: 10.01)
    // An overlay in the block's colour starts at the whole canvas.
    let overlay = try! #require(start.last { $0.rect.width > 900 && !$0.showsLabel })
    #expect(overlay.key == 100)
    let mid = a.frame(at: 10.2)
    let shrinking = try! #require(mid.last { !$0.showsLabel })
    #expect(shrinking.rect.width < 1000 && shrinking.rect.width > 400)
    let end = a.frame(at: 20)
    #expect(end.count == 2)
    #expect(rect(end, 100) == to)
    #expect(end.allSatisfy { $0.isAtRest })
}

@Test @MainActor func liftHoldsUntilTheZoomArrives() {
    let a = animator()
    a.target([mapBlock(100, 0, 0, 400, 300)], style: .crossfade, at: 0)
    a.lift(key: 100, at: 10)
    #expect(a.liftedKey == 100)
    #expect(!a.isSettled(at: 10.04))
    let held = a.frame(at: 11).last { $0.key == 100 }!
    #expect(held.lift == 1 && held.scale == Motion.Lift.scale)
    a.target([mapBlock(1_000, 0, 0, 1000, 700)], style: .zoomIn(from: canvas(0, 0, 400, 300)), at: 11)
    // Already lifted: it grows at once.
    let growing = a.frame(at: 11.1).last { $0.key == 100 }!
    #expect(growing.rect.width > 400)
    #expect(a.liftedKey == nil)
}

@Test @MainActor func restyleRedecoratesWithoutMoving() {
    let a = animator()
    a.target([mapBlock(1, 0, 0, 200, 100)], style: .crossfade, at: 0)
    a.decorate = { b in
        RenderBlock(b, paint: .age(3), total: 1, parent: nil, purgeable: nil, binary: false)
    }
    a.restyle()
    let f = a.frame(at: 5)
    #expect(f[0].paint == .age(3))
    #expect(f[0].rect == canvas(0, 0, 200, 100))
}
