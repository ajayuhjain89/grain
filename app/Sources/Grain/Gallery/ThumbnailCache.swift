import AppKit
@preconcurrency import QuickLookThumbnailing

/// The gallery's Quick Look thumbnails (design §7): made by
/// `QLThumbnailGenerator` at 168 × 126 pt and the screen's scale off the
/// main thread, kept in an `NSCache` keyed by the file's inode, mtime and
/// size (so an edited or replaced file gets a new one), at most 600 of them
/// and 48 MB. A card that scrolls out cancels its request (its task is
/// cancelled, and the generator with it).
final class ThumbnailCache: @unchecked Sendable {
    static let shared = ThumbnailCache()

    /// The thumbnail's size in points (a 4:3 card).
    static let size = CGSize(width: 168, height: 126)
    static let countLimit = 600
    static let totalCostLimit = 48 * 1024 * 1024

    let cache = NSCache<NSString, NSImage>()

    init() {
        cache.countLimit = Self.countLimit
        cache.totalCostLimit = Self.totalCostLimit
    }

    /// The cache key: the file's identity and version.
    static func key(inode: UInt64, mtime: Int64, size: UInt64) -> String {
        "\(inode)-\(mtime)-\(size)"
    }

    /// An image's cost: its pixels, 4 bytes each.
    static func cost(of image: NSImage) -> Int {
        let pixels = image.representations.map { $0.pixelsWide * $0.pixelsHigh }.max() ?? 0
        return max(pixels, 1) * 4
    }

    /// The cached thumbnail for `key`, if any.
    func cached(_ key: String) -> NSImage? {
        cache.object(forKey: key as NSString)
    }

    func store(_ image: NSImage, for key: String) {
        cache.setObject(image, forKey: key as NSString, cost: Self.cost(of: image))
    }

    /// The thumbnail of the file at `path` (modified `mtime`, `size` bytes),
    /// from the cache or made now. `nil` when Quick Look has none or the
    /// task was cancelled (the card scrolled out).
    func thumbnail(path: String, mtime: Int64, size: UInt64, scale: CGFloat) async -> NSImage? {
        var st = stat()
        guard lstat(path, &st) == 0 else { return nil }
        let key = Self.key(inode: UInt64(st.st_ino), mtime: mtime, size: size)
        if let hit = cached(key) { return hit }
        // The generator and its requests are thread-safe (Quick Look's own
        // queues run them), but carry no Sendable conformance.
        nonisolated(unsafe) let request = QLThumbnailGenerator.Request(
            fileAt: URL(filePath: path), size: Self.size, scale: scale, representationTypes: .thumbnail)
        nonisolated(unsafe) let generator = QLThumbnailGenerator.shared
        let image: NSImage? = await withTaskCancellationHandler {
            await withCheckedContinuation { (c: CheckedContinuation<NSImage?, Never>) in
                generator.generateBestRepresentation(for: request) { rep, _ in
                    c.resume(returning: rep?.nsImage)
                }
            }
        } onCancel: {
            generator.cancel(request)
        }
        guard let image, !Task.isCancelled else { return nil }
        store(image, for: key)
        return image
    }
}
