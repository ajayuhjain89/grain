import AppKit
import SwiftUI
@testable import Grain

/// An 8-bit colour sampled from a snapshot, 0…255 per channel.
struct RGBA8: Equatable, CustomStringConvertible {
    var r: Int, g: Int, b: Int, a: Int

    /// Within `tolerance` of `colour` on every colour channel.
    func matches(_ colour: RGBA, within tolerance: Int = 3) -> Bool {
        abs(r - Int((colour.r * 255).rounded())) <= tolerance && abs(g - Int((colour.g * 255).rounded())) <= tolerance
            && abs(b - Int((colour.b * 255).rounded())) <= tolerance
    }

    /// On the line from `a` to `b` (antialiasing between them), within
    /// `tolerance` per channel.
    func isBlend(of a: RGBA, and b: RGBA, within tolerance: Int = 3) -> Bool {
        let c = asRGBA
        let d = (b.r - a.r) * (b.r - a.r) + (b.g - a.g) * (b.g - a.g) + (b.b - a.b) * (b.b - a.b)
        guard d > 0 else { return matches(a, within: tolerance) }
        let t = max(0, min(1, ((c.r - a.r) * (b.r - a.r) + (c.g - a.g) * (b.g - a.g) + (c.b - a.b) * (b.b - a.b)) / d))
        return matches(RGBA(r: a.r + (b.r - a.r) * t, g: a.g + (b.g - a.g) * t, b: a.b + (b.b - a.b) * t),
                       within: tolerance)
    }

    var asRGBA: RGBA { RGBA(r: Double(r) / 255, g: Double(g) / 255, b: Double(b) / 255, a: Double(a) / 255) }
    var description: String { "(\(r), \(g), \(b))" }
}

/// One view in a borderless offscreen window (Task 40), as the app shows
/// it: the same `NSHostingView` through every theme switch, so whatever it
/// caches survives a switch the way it does in the app. Every snapshot is
/// drawn inside `RenderLock` (the CoreGraphics cross-thread antialiasing
/// bug), so no other drawing can tint its pixels.
@MainActor
final class OffscreenHost<V: View> {
    let window: NSWindow
    let host: NSHostingView<V>
    private(set) var last: NSBitmapImageRep?

    init(_ view: V, size: CGSize) {
        _ = NSApplication.shared
        host = NSHostingView(rootView: view)
        host.frame = CGRect(origin: .zero, size: size)
        window = NSWindow(contentRect: host.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        // Pixels as drawn. With an sRGB (or P3) window, `cacheDisplay`
        // reads the backing back with the wrong transfer curve (#232220
        // comes back as #2F2D2B, white stays white); a device RGB window's
        // backing comes back exactly as the sRGB colours drawn.
        window.colorSpace = .deviceRGB
        window.contentView = host
        window.setFrameOrigin(CGPoint(x: -20_000, y: -20_000))
        window.orderBack(nil)
    }

    /// Take the window down (the tests' `defer`).
    func close() {
        // The state's views go first: a hosting view outlives its window
        // while its tasks finish, and a map in it would go on drawing.
        (host as? NSHostingView<AnyView>)?.rootView = AnyView(EmptyView())
        window.orderOut(nil)
        window.contentView = nil
        window.close()
    }

    /// Switch the window between Aqua and Dark Aqua.
    func setAppearance(_ t: ThemeID) {
        window.appearance = NSAppearance(named: t == .light ? .aqua : .darkAqua)
    }

    /// Let SwiftUI apply its pending updates (tasks, geometry callbacks,
    /// a `Table`'s rows): lay out, wait `wait`, lay out again.
    func settle(_ wait: Duration = .milliseconds(120)) async {
        host.layoutSubtreeIfNeeded()
        try? await Task.sleep(for: wait)
        host.layoutSubtreeIfNeeded()
        await Task.yield()
    }

    /// Lay out and draw the window's content into a bitmap.
    @discardableResult
    func snapshot() -> NSBitmapImageRep {
        let rep = RenderLock.run { () -> NSBitmapImageRep in
            host.layoutSubtreeIfNeeded()
            host.displayIfNeeded()
            let rep = host.bitmapImageRepForCachingDisplay(in: host.bounds)!
            host.cacheDisplay(in: host.bounds, to: rep)
            return rep
        }
        last = rep
        return rep
    }

    /// The pixel at `at` (points, top-left origin) of the last snapshot.
    func pixel(at p: CGPoint) -> RGBA8 {
        let rep = last ?? snapshot()
        let scale = CGFloat(rep.pixelsWide) / host.bounds.width
        let c = rep.colorAt(x: Int(p.x * scale), y: Int(p.y * scale))?.usingColorSpace(.sRGB)
        func v(_ x: CGFloat?) -> Int { Int(((x ?? 0) * 255).rounded()) }
        return RGBA8(r: v(c?.redComponent), g: v(c?.greenComponent), b: v(c?.blueComponent), a: v(c?.alphaComponent))
    }

    /// Keep the last snapshot as a PNG in build.noindex/renders/.
    func save(_ name: String) {
        guard let last, let png = last.representation(using: .png, properties: [:]) else { return }
        let out = TestDirs.buildDir.appending(path: "renders/audit", directoryHint: .isDirectory)
        try? FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
        try? png.write(to: out.appending(path: "\(name).png"))
    }
}
