import AppKit
import SwiftUI
import Testing
@testable import Grain

/// Draws views offscreen, as AppKit would on screen, and keeps a PNG of each
/// in build.noindex/renders/ for a look by eye. Every render runs inside
/// `RenderLock`, like `MapRenderer.draw`: no other test's drawing can tint
/// its pixels (the CoreGraphics cross-thread antialiasing bug). Tests draw
/// offscreen only through here or `MapRenderer.draw`.
@MainActor
enum Offscreen {
    struct NoBitmap: Error {}

    static func render<V: View>(_ view: V, size: CGSize, appearance: NSAppearance.Name,
                                savingAs name: String) throws -> NSBitmapImageRep {
        let rep = try RenderLock.run { () throws -> NSBitmapImageRep in
            let host = NSHostingView(rootView: view)
            host.frame = CGRect(origin: .zero, size: size)
            host.appearance = NSAppearance(named: appearance)
            host.layoutSubtreeIfNeeded()
            guard let rep = host.bitmapImageRepForCachingDisplay(in: host.bounds) else { throw NoBitmap() }
            host.cacheDisplay(in: host.bounds, to: rep)
            return rep
        }
        try save(rep, name)
        return rep
    }

    /// Views that build their content lazily (a `Table`'s rows, a lazy
    /// grid) draw nothing until they are in a window and the run loop has
    /// turned: this hosts `view` in an offscreen window, waits `settle`
    /// for SwiftUI's updates, then draws it. The window stays alive until
    /// the bitmap is taken.
    static func renderInWindow<V: View>(_ view: V, size: CGSize, appearance: NSAppearance.Name,
                                        settle: Duration = .milliseconds(250),
                                        savingAs name: String) async throws -> NSBitmapImageRep {
        let host = NSHostingView(rootView: view)
        host.frame = CGRect(origin: .zero, size: size)
        let window = NSWindow(contentRect: host.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.appearance = NSAppearance(named: appearance)
        window.contentView = host
        window.setFrameOrigin(CGPoint(x: -10_000, y: -10_000))
        window.orderBack(nil)
        defer { window.orderOut(nil) }
        host.layoutSubtreeIfNeeded()
        try await Task.sleep(for: settle)
        let rep = try RenderLock.run { () throws -> NSBitmapImageRep in
            host.layoutSubtreeIfNeeded()
            host.displayIfNeeded()
            guard let rep = host.bitmapImageRepForCachingDisplay(in: host.bounds) else { throw NoBitmap() }
            host.cacheDisplay(in: host.bounds, to: rep)
            return rep
        }
        try save(rep, name)
        return rep
    }

    private static func save(_ rep: NSBitmapImageRep, _ name: String) throws {
        let out = TestDirs.buildDir.appending(path: "renders", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
        try rep.representation(using: .png, properties: [:])?.write(to: out.appending(path: "\(name).png"))
    }
}

extension NSBitmapImageRep {
    /// How many pixels, sampled every `step` points inside `rect` (points,
    /// top-left origin, `nil`: everywhere), differ from the pixel at the top
    /// left corner: whether something was drawn over the background there.
    func drawnSamples(in rect: CGRect? = nil, pointWidth: CGFloat, step: CGFloat = 8) -> Int {
        let scale = CGFloat(pixelsWide) / pointWidth
        let area = rect ?? CGRect(x: 0, y: 0, width: pointWidth, height: CGFloat(pixelsHigh) / scale)
        guard let bg = colorAt(x: 2, y: 2)?.usingColorSpace(.deviceRGB) else { return 0 }
        var drawn = 0
        for y in stride(from: area.minY, to: area.maxY, by: step) {
            for x in stride(from: area.minX, to: area.maxX, by: step) {
                guard let c = colorAt(x: Int(x * scale), y: Int(y * scale))?.usingColorSpace(.deviceRGB) else {
                    continue
                }
                let d = abs(c.redComponent - bg.redComponent) + abs(c.greenComponent - bg.greenComponent)
                    + abs(c.blueComponent - bg.blueComponent)
                if d > 0.06 { drawn += 1 }
            }
        }
        return drawn
    }
}
