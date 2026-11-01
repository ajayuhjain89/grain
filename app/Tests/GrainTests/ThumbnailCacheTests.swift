import AppKit
import Foundation
import Testing
@testable import Grain

@Test func thumbnailCacheKeyAndLimits() async throws {
    #expect(ThumbnailCache.key(inode: 12_345, mtime: 1_700_000_000, size: 4_096) == "12345-1700000000-4096")
    // Another version of the same file is another entry.
    #expect(ThumbnailCache.key(inode: 1, mtime: 2, size: 3) != ThumbnailCache.key(inode: 1, mtime: 2, size: 4))
    let cache = ThumbnailCache()
    #expect(cache.cache.countLimit == 600)
    #expect(cache.cache.totalCostLimit == 48 * 1024 * 1024)
    #expect(ThumbnailCache.size == CGSize(width: 168, height: 126))
    // The cost is the image's pixels at 4 bytes each.
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 336, pixelsHigh: 252, bitsPerSample: 8,
                               samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
                               bytesPerRow: 0, bitsPerPixel: 0)!
    let image = NSImage(size: ThumbnailCache.size)
    image.addRepresentation(rep)
    #expect(ThumbnailCache.cost(of: image) == 336 * 252 * 4)
    cache.store(image, for: "k")
    #expect(cache.cached("k") === image)
    #expect(cache.cached("other") == nil)

    // A real file: the key comes from its inode, mtime and size; a second
    // ask is the cached image. A missing file has none.
    let dir = TestDirs.temp()
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    defer { TestDirs.remove(dir) }
    let png = dir.appending(path: "shot.png")
    try rep.representation(using: .png, properties: [:])!.write(to: png)
    #expect(await cache.thumbnail(path: dir.appending(path: "gone.png").path, mtime: 1, size: 1, scale: 2) == nil)
    if let first = await cache.thumbnail(path: png.path, mtime: 7, size: 9, scale: 2) {
        // Quick Look made one (it can decline in a headless test run).
        let again = await cache.thumbnail(path: png.path, mtime: 7, size: 9, scale: 2)
        #expect(again === first)
        var st = stat()
        #expect(lstat(png.path, &st) == 0)
        #expect(cache.cached(ThumbnailCache.key(inode: UInt64(st.st_ino), mtime: 7, size: 9)) === first)
    }
    // A cancelled request (the card scrolled out) gives nothing and stores
    // nothing.
    let other = dir.appending(path: "other.png")
    try rep.representation(using: .png, properties: [:])!.write(to: other)
    let task = Task { await cache.thumbnail(path: other.path, mtime: 1, size: 2, scale: 2) }
    task.cancel()
    #expect(await task.value == nil)
}
