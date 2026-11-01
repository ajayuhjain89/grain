import CoreGraphics
import Foundation
@preconcurrency import GrainFFI
@testable import Grain

/// Map layouts for the renderer tests: the mockup's disk laid out by the real
/// Rust engine, and a synthetic 2,000-block canvas for timing.
enum MapFixtures {
    /// The mockup's 17 Type-root categories (`TREE`), in GB, in Rust's
    /// discriminant order (Videos = 1 … Unattributed = 17).
    static let mockupGB: [Double] = [151, 217.4, 106.7, 82.9, 54.2, 50.9, 40.8, 40.1, 39.2,
                                     22.6, 20.6, 19.9, 14, 13.3, 9, 6.3, 1.2]
    /// The mockup's disk (`TOTAL`, `PURGE`).
    static let capacity: UInt64 = 994_000_000_000
    static let purgeable: UInt64 = 21_000_000_000

    /// The map canvas (the layout size, inside the `.tm` margins) of a
    /// window: the window minus the 228 pt sidebar, the inspector (300 pt,
    /// 340 pt above 1500 pt, an overlay below 1100 pt), the 56 pt toolbar
    /// and the map margins.
    static func canvasSize(window: CGSize) -> CGSize {
        let inspector: CGFloat = window.width < 1100 ? 0 : window.width > 1500 ? 340 : 300
        let detail = window.width - 228 - inspector
        return CGSize(width: detail - MapGeometry.inset.left - MapGeometry.inset.right,
                      height: window.height - 56 - MapGeometry.inset.top - MapGeometry.inset.bottom)
    }

    /// The mockup's root through the real `Engine.liveLayout`, with the
    /// unread strip shown as Free (the same strip a finished root reserves
    /// for free space).
    static func mockupRoot(canvas: CGSize) throws -> [MapBlock] {
        let engine = try Engine(config: EngineConfig(dataDir: TestDirs.temp().path, fixtureRoot: nil))
        let bytes = mockupGB.map { UInt64(($0 * 1e9).rounded()) }
        return try engine.liveLayout(categoryBytes: bytes, capacity: capacity,
                                     w: Float(canvas.width), h: Float(canvas.height))
            .map { block in
                var b = block
                if b.kind == .unscanned {
                    b.kind = .free
                    b.name = "Free"
                }
                return b
            }
    }

    /// `blocks` as the renderer draws them, in canvas coordinates.
    static func render(_ blocks: [MapBlock], hovered: Bool = false) -> [RenderBlock] {
        let total = blocks.reduce(UInt64(0)) { $0 + $1.bytes }
        return blocks.map { b in
            let paint: BlockPaint = b.kind.opens ? .category(GrainCategory(rawValue: b.category), tone: Int(b.tone))
                : .hatched
            var r = RenderBlock(b, paint: paint, total: total, parent: nil, purgeable: purgeable, binary: false)
            r.hovered = hovered
            return r
        }
    }

    /// 2,000 blocks filling a `size` canvas by binary splits of a long-tailed
    /// size distribution (a few large labelled blocks, many small ones),
    /// with names and sizes like a real folder's.
    static func blocks2000(size: CGSize) -> [RenderBlock] {
        let values = (1...2000).map { 1.0 / pow(Double($0), 0.9) }
        var out: [RenderBlock] = []
        out.reserveCapacity(values.count)
        func split(_ range: Range<Int>, _ rect: CGRect) {
            if range.count == 1 {
                let i = range.lowerBound
                let r = rect.insetBy(dx: 4, dy: 4)
                let cat = GrainCategory(rawValue: UInt8(i % 14 + 1))
                out.append(RenderBlock(key: UInt64(i), rect: r, name: "Item \(i) holding files",
                                       context: i % 5 == 0 ? "~/Library/Caches" : nil,
                                       sizeText: ByteFormat.string(UInt64(values[i] * 1e11)),
                                       percentText: "\(Int(values[i] * 10))% of disk",
                                       paint: .category(cat, tone: i % 3)))
                return
            }
            let total = values[range].reduce(0, +)
            // The mockup's `bs`: the first split point closest to half.
            var acc = values[range.lowerBound], mid = range.lowerBound + 1
            while mid < range.upperBound - 1, abs(acc + values[mid] - total / 2) < abs(acc - total / 2) {
                acc += values[mid]
                mid += 1
            }
            let f = acc / total
            if rect.width >= rect.height {
                let w = rect.width * f
                split(range.lowerBound..<mid, CGRect(x: rect.minX, y: rect.minY, width: w, height: rect.height))
                split(mid..<range.upperBound, CGRect(x: rect.minX + w, y: rect.minY,
                                                     width: rect.width - w, height: rect.height))
            } else {
                let h = rect.height * f
                split(range.lowerBound..<mid, CGRect(x: rect.minX, y: rect.minY, width: rect.width, height: h))
                split(mid..<range.upperBound, CGRect(x: rect.minX, y: rect.minY + h,
                                                     width: rect.width, height: rect.height - h))
            }
        }
        split(0..<values.count, CGRect(origin: .zero, size: size))
        return out
    }

    /// No filter.
    static let everything = FilterSpec(minBytes: 0, notModifiedMonths: 0, safetyMask: 0, categoryMask: 0,
                                       hideProtected: false)

    /// The fixture tree, built once per test process (off the main actor)
    /// and shared by every test that only reads it. One tree per test
    /// meant several 2,000-file trees written and deleted at once, and the
    /// deletes (and, before, the builds) ran on the main actor, holding up
    /// every other @MainActor test for seconds. Earlier runs' trees are
    /// removed on first use.
    private static let sharedBuild = Task.detached(priority: .userInitiated) { () throws -> URL in
        let base = TestDirs.buildDir.appending(path: "test-fixtures", directoryHint: .isDirectory)
        let mine = "shared-\(ProcessInfo.processInfo.processIdentifier)"
        for name in (try? FileManager.default.contentsOfDirectory(atPath: base.path)) ?? []
            where name.hasPrefix("shared-") && name != mine {
            TestDirs.remove(base.appending(path: name))
        }
        let root = base.appending(path: mine, directoryHint: .isDirectory)
        try FixtureBuilder.buildIfMissing(at: root)
        return root
    }

    /// The shared fixture tree (see `sharedBuild`). Read-only: tests that
    /// change files build their own.
    static func sharedFixture() async throws -> URL {
        try await sharedBuild.value
    }

    /// Scan the shared fixture tree with the real engine (data in `data`);
    /// returns once the index is loaded.
    @MainActor static func scanFixture(data: URL) async throws -> (EngineClient, DiskInfo) {
        let root = try await sharedFixture()
        let client = try EngineClient(config: EngineConfig(dataDir: data.path, fixtureRoot: root.path))
        let done = AsyncStream<ScanSummary?>.makeStream()
        let bridge = ScanBridge(onProgress: { _ in }, onFinished: { done.continuation.yield($0) },
                                onFailed: { _ in done.continuation.yield(nil) })
        let task = try await client.startScan(req: ScanRequest(root: nil, excluded: []), listener: bridge)
        var summary: ScanSummary?
        for await s in done.stream {
            summary = s
            break
        }
        withExtendedLifetime(task) {}
        struct ScanFailed: Error {}
        guard let summary else { throw ScanFailed() }
        return (client, summary.disk)
    }

    /// A top-left-origin (y down) bitmap context, as the map canvas draws;
    /// filled with `sheet`'s sheet colour (inside `RenderLock`, like every
    /// test drawing) when one is given.
    static func bitmap(_ size: CGSize, scale: CGFloat = 2, sheet: ThemeID? = nil) -> CGContext {
        let ctx = CGContext(data: nil, width: Int(size.width * scale), height: Int(size.height * scale),
                            bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                            bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue)!
        ctx.translateBy(x: 0, y: size.height * scale)
        ctx.scaleBy(x: scale, y: -scale)
        if let sheet {
            RenderLock.run {
                ctx.setFillColor(Tokens.rgba(.sheet, theme: sheet).cgColor)
                ctx.fill(CGRect(origin: .zero, size: size))
            }
        }
        return ctx
    }
}
