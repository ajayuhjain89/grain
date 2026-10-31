import AppKit
import SwiftUI
import Testing

/// Draws views offscreen, as AppKit would on screen, and keeps a PNG of each
/// in build.noindex/renders/ for a look by eye.
@MainActor
enum Offscreen {
    struct NoBitmap: Error {}

    static func render<V: View>(_ view: V, size: CGSize, appearance: NSAppearance.Name,
                                savingAs name: String) throws -> NSBitmapImageRep {
        let host = NSHostingView(rootView: view)
        host.frame = CGRect(origin: .zero, size: size)
        host.appearance = NSAppearance(named: appearance)
        host.layoutSubtreeIfNeeded()
        guard let rep = host.bitmapImageRepForCachingDisplay(in: host.bounds) else { throw NoBitmap() }
        host.cacheDisplay(in: host.bounds, to: rep)
        let out = TestDirs.buildDir.appending(path: "renders", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
        try rep.representation(using: .png, properties: [:])?.write(to: out.appending(path: "\(name).png"))
        return rep
    }
}
