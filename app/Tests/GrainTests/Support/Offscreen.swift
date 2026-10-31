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
        let out = TestDirs.buildDir.appending(path: "renders", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
        try rep.representation(using: .png, properties: [:])?.write(to: out.appending(path: "\(name).png"))
        return rep
    }
}
