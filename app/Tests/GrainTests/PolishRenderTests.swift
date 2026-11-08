import AppKit
import SwiftUI
import Testing
@preconcurrency import GrainFFI
@testable import Grain

/// Visual check of the real-disk states the UI polish pass fixed (labels,
/// the Free block, ring legends, biggest items), drawn offscreen at the
/// three audited window sizes in both themes, into
/// build.noindex/renders/polish/ (looked at by eye). The names are a real
/// disk's: long app names, one-word names wider than a narrow block, a
/// nearly full disk whose Free strip is at its narrowest.
@MainActor
struct PolishRenderTests {
    static let windows = AuditState.windowSizes

    /// A nearly full 494 GB disk: 19 GB free, 3.7 GB purgeable, 9 GB
    /// unattributed.
    static let capacity: UInt64 = 494_000_000_000
    static let purgeable: UInt64 = 3_700_000_000
    static let rootGB: [Double] = [38, 96, 31, 22, 18, 74, 6, 41, 9, 21, 17, 5, 12, 8, 39, 0, 9]

    /// The App lens's root on such a disk.
    static let apps: [(String, Double, GrainCategory)] = [
        ("macOS and system", 96, .macOS), ("Developer tools", 74, .developer), ("Caches and temp", 41, .cachesTemp),
        ("Visual Studio Code", 26, .apps), ("DaVinci Resolve", 22, .apps), ("MATLAB_R2026b", 18, .apps),
        ("Antigravity IDE", 14, .apps), ("Docker", 12, .apps), ("Xcode", 11, .apps),
        ("Google Chrome", 7, .apps), ("Adobe Photoshop 2026", 6, .apps), ("Microsoft Word", 4, .apps),
        ("Unattributed", 9, .unattributed), ("Slack", 3, .apps), ("zoom.us", 2, .apps),
        ("Other apps", 5, .apps), ("Messages", 4, .messages),
    ]

    @Test func rendersRealDiskMapStates() throws {
        for window in Self.windows {
            let canvas = MapFixtures.canvasSize(window: window)
            let full = CGSize(width: canvas.width + MapGeometry.inset.left + MapGeometry.inset.right,
                              height: canvas.height + MapGeometry.inset.top + MapGeometry.inset.bottom)
            let root = try Self.typeRoot(canvas: canvas)
            let apps = Self.appRoot(canvas: canvas)
            for theme in ThemeID.allCases {
                for (name, blocks) in [("type-root", root), ("app-root", apps)] {
                    let ctx = MapFixtures.bitmap(full, sheet: theme)
                    let record = MapRenderer.draw(blocks, in: ctx, theme: theme, size: full)
                    let bad = record.labels.filter { $0.label.clipped || $0.label.splitWord }
                    #expect(bad.isEmpty, "\(name) \(window) \(theme): \(bad.map { ($0.label.lines.map(\.text), $0.rect) })")
                    try Self.save(ctx, "map-\(name)-\(Int(window.width))-\(theme)")
                }
            }
        }
    }

    @Test func rendersRealDiskInspector() throws {
        for window in Self.windows {
            let placement = InspectorPlacement(windowWidth: window.width)
            let size = CGSize(width: placement.width, height: window.height)
            for theme in ThemeID.allCases {
                let appearance: NSAppearance.Name = theme == .light ? .aqua : .darkAqua
                let detail = InspectorPanel(placement: placement) {
                    ScrollView {
                        DetailView(layout: Self.appDetail())
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(EdgeInsets(top: 26, leading: 26, bottom: 30, trailing: 26))
                    }
                }
                _ = try Offscreen.render(detail, size: size, appearance: appearance,
                                         savingAs: "polish/inspector-detail-\(Int(window.width))-\(theme)")
                let summary = InspectorPanel(placement: placement) {
                    DiskSummaryView(summary: DiskSummary(disk: Self.disk()))
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(EdgeInsets(top: 26, leading: 26, bottom: 30, trailing: 26))
                        .frame(maxHeight: .infinity, alignment: .top)
                }
                _ = try Offscreen.render(summary, size: size, appearance: appearance,
                                         savingAs: "polish/inspector-summary-\(Int(window.width))-\(theme)")
            }
        }
    }

    // MARK: - the states

    static func disk() -> DiskInfo {
        let bytes = rootGB.map { UInt64($0 * 1e9) }
        let used = bytes.reduce(0, +)
        return DiskInfo(name: "Macintosh HD", capacity: capacity, free: capacity - used, purgeable: purgeable,
                        used: used, unattributed: bytes[16], macos: bytes[9], systemData: 61_000_000_000,
                        everythingElse: used - bytes[9] - 61_000_000_000, categoryBytes: bytes, files: 1_904_331)
    }

    /// The Type root through the real engine, the unread strip shown as
    /// Free.
    static func typeRoot(canvas: CGSize) throws -> [RenderBlock] {
        let engine = try Engine(config: EngineConfig(dataDir: TestDirs.temp().path, fixtureRoot: nil))
        let bytes = rootGB.map { UInt64($0 * 1e9) }
        let blocks = try engine.liveLayout(categoryBytes: bytes, capacity: capacity, w: Float(canvas.width),
                                           h: Float(canvas.height))
            .map { block -> MapBlock in
                var b = block
                if b.kind == .unscanned {
                    b.kind = .free
                    b.name = "Free"
                }
                return b
            }
        let total = blocks.reduce(UInt64(0)) { $0 + $1.bytes }
        return blocks.map { b in
            RenderBlock(b, paint: b.kind.opens ? .category(GrainCategory(rawValue: b.category), tone: Int(b.tone))
                            : .hatched,
                        total: total, parent: nil, purgeable: purgeable, binary: false)
        }
    }

    /// The App root: the owners laid out by binary splits (the treemap's
    /// shape is not what is checked), the Free strip on the right at its
    /// narrowest.
    static func appRoot(canvas: CGSize) -> [RenderBlock] {
        let o = MapGeometry.origin
        let freeW: CGFloat = 112
        let area = CGRect(x: o.x, y: o.y, width: canvas.width - freeW, height: canvas.height)
        var out: [RenderBlock] = []
        func split(_ items: ArraySlice<(String, Double, GrainCategory)>, _ rect: CGRect) {
            if items.count == 1, let item = items.first {
                let b = MapBlock(key: UInt64(out.count + 10), view: UInt64(out.count + 10), node: nil, kind: .item,
                                 x: Float(rect.minX - o.x), y: Float(rect.minY - o.y), w: Float(rect.width),
                                 h: Float(rect.height), bytes: UInt64(item.1 * 1e9), name: item.0, context: nil,
                                 category: item.2.rawValue, tone: UInt8(out.count % 3), ageBucket: 0, safety: 0,
                                 matches: true, locked: false, opensFiles: false, hasChildren: true, fixedPath: nil)
                out.append(RenderBlock(b, paint: .category(item.2, tone: out.count % 3), total: 494_000_000_000,
                                       parent: nil, purgeable: purgeable, binary: false))
                return
            }
            let total = items.reduce(0) { $0 + $1.1 }
            var acc = 0.0, mid = items.startIndex
            while mid < items.endIndex - 1, acc + items[mid].1 <= total / 2 || mid == items.startIndex {
                acc += items[mid].1
                mid += 1
            }
            let f = CGFloat(acc / total)
            if rect.width >= rect.height {
                let (a, b) = rect.divided(atDistance: rect.width * f, from: .minXEdge)
                split(items[..<mid], a)
                split(items[mid...], b)
            } else {
                let (a, b) = rect.divided(atDistance: rect.height * f, from: .minYEdge)
                split(items[..<mid], a)
                split(items[mid...], b)
            }
        }
        split(apps[...], area)
        let free = MapBlock(key: 1, view: 1, node: nil, kind: .free, x: Float(canvas.width - freeW), y: 0,
                            w: Float(freeW), h: Float(canvas.height), bytes: 19_000_000_000, name: "Free",
                            context: nil, category: 0, tone: 0, ageBucket: 0, safety: 0, matches: true,
                            locked: false, opensFiles: false, hasChildren: false, fixedPath: nil)
        out.append(RenderBlock(free, paint: .hatched, total: 494_000_000_000, parent: nil, purgeable: purgeable,
                               binary: false))
        return out.map { r in
            var b = r
            b.rect = r.rect.insetBy(dx: 4, dy: 4)
            return b
        }
    }

    /// An app owner's detail with long part names and deep paths (the
    /// audit's `inspector-longNames` state).
    static func appDetail() -> DetailLayout { AuditScene.realDiskDetail() }

    private static func save(_ ctx: CGContext, _ name: String) throws {
        let out = TestDirs.buildDir.appending(path: "renders/polish", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
        let rep = NSBitmapImageRep(cgImage: ctx.makeImage()!)
        try rep.representation(using: .png, properties: [:])?.write(to: out.appending(path: "\(name).png"))
    }
}
