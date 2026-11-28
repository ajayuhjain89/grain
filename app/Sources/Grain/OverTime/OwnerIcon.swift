import AppKit
import SwiftUI

/// The real icon of an owner or folder on the Over time screens: the app's
/// icon when `bundleId` resolves to an installed app, else the icon Finder
/// shows for `path` (the app that owns a support or cache folder, else the
/// folder's own icon), else `nil` and the row keeps its symbol. Icons come
/// from `NSWorkspace` only; no file is read. Cached by key.
@MainActor
enum OwnerIcon {
    private static let cache = NSCache<NSString, NSImage>()
    /// Keys known to have no icon.
    private static var misses: Set<String> = []

    static func image(bundleId: String?, path: String?) -> NSImage? {
        let key = "\(bundleId ?? "")\u{0}\(path ?? "")"
        if misses.contains(key) { return nil }
        if let hit = cache.object(forKey: key as NSString) { return hit }
        guard let image = resolve(bundleId: bundleId, path: path) else {
            if misses.count > 2_000 { misses.removeAll() }
            misses.insert(key)
            return nil
        }
        cache.setObject(image, forKey: key as NSString)
        return image
    }

    private static func resolve(bundleId: String?, path: String?) -> NSImage? {
        let ws = NSWorkspace.shared
        if let bundleId, !bundleId.isEmpty, let app = ws.urlForApplication(withBundleIdentifier: bundleId) {
            return ws.icon(forFile: app.path)
        }
        guard let path = path.map(expand), path.hasPrefix("/") else { return nil }
        if let specific = ItemIcon.image(path: path) { return specific }
        return FileManager.default.fileExists(atPath: path) ? ws.icon(forFile: path) : nil
    }

    /// "~/Library/…" as a full path.
    nonisolated static func expand(_ path: String) -> String {
        if path == "~" { return NSHomeDirectory() }
        return path.hasPrefix("~/") ? NSHomeDirectory() + path.dropFirst(1) : path
    }
}

/// A row's 32 pt icon: the real one when there is one, else `fallback`.
struct OwnerIconView<Fallback: View>: View {
    var bundleId: String?
    var path: String?
    var size: CGFloat = 32
    @ViewBuilder var fallback: () -> Fallback

    var body: some View {
        if let image = OwnerIcon.image(bundleId: bundleId, path: path) {
            Image(nsImage: image)
                .resizable()
                .interpolation(.high)
                .frame(width: size, height: size)
                .accessibilityHidden(true)
        } else {
            fallback()
        }
    }
}
