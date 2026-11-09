import AppKit
import SwiftUI
import Testing
@preconcurrency import GrainFFI
@testable import Grain

/// A seeded generator, so random tests repeat.
struct SplitMix64: RandomNumberGenerator {
    var state: UInt64
    mutating func next() -> UInt64 {
        state &+= 0x9E37_79B9_7F4A_7C15
        var z = state
        z = (z ^ (z >> 30)) &* 0xBF58_476D_1CE4_E5B9
        z = (z ^ (z >> 27)) &* 0x94D0_49BB_1331_11EB
        return z ^ (z >> 31)
    }
}

@Test func hitGridFindsTheBlockUnderAPoint() {
    var rng = SplitMix64(state: 27)
    let rects = (0..<2_000).map { _ in
        CGRect(x: .random(in: -20...1000, using: &rng), y: .random(in: -20...800, using: &rng),
               width: .random(in: 1...160, using: &rng), height: .random(in: 1...120, using: &rng))
    }
    let blocks = rects.enumerated().map { i, r in
        RenderBlock(key: UInt64(i), rect: r, name: "\(i)", sizeText: "1 GB", paint: .hatched)
    }
    let grid = HitGrid(blocks: blocks)
    for _ in 0..<10_000 {
        let p = CGPoint(x: .random(in: -40...1040, using: &rng), y: .random(in: -40...840, using: &rng))
        let brute = rects.lastIndex { $0.contains(p) }
        #expect(grid.block(at: p) == brute, "\(p)")
    }
    #expect(HitGrid(blocks: []).block(at: .zero) == nil)
}

@Test func accessibilityLabel() {
    let label = MapAccessibility.label(name: "Videos", bytes: 148_000_000_000, kind: .item,
                                       capacity: 994_000_000_000, binary: false)
    #expect(label == "Videos, 148 gigabytes, 15 percent of disk")
    #expect(MapAccessibility.label(name: "Free", bytes: 104_000_000_000, kind: .free,
                                   capacity: 994_000_000_000, binary: false) == "Free space, 104 gigabytes")
    #expect(MapAccessibility.spokenSize(1_500_000_000, binary: false) == "1.5 gigabytes")
    #expect(MapAccessibility.spokenSize(1_000_000, binary: false) == "1 megabyte")
    #expect(MapAccessibility.spokenSize(3_000_000, binary: true) == "2.9 mebibytes"
        || MapAccessibility.spokenSize(3_000_000, binary: true) == "3 mebibytes")
    #expect(MapAccessibility.label(name: "Tiny", bytes: 1_000_000, kind: .item, capacity: 994_000_000_000,
                                   binary: false) == "Tiny, 1 megabyte, less than 1 percent of disk")
}

@Test func accessibilityElementsCoverEveryBlock() throws {
    let blocks = try MapFixtures.mockupRoot(canvas: CGSize(width: 712, height: 718))
    let elements = MapAccessibility.elements(for: MapFixtures.render(blocks), blocks: blocks,
                                             capacity: MapFixtures.capacity, binary: false)
    #expect(elements.count == blocks.count)
    #expect(elements.first?.label.hasPrefix("Developer, 217 gigabytes, 22 percent of disk") == true)
    #expect(elements.last?.label == "Free space, 104 gigabytes")
    #expect(elements.allSatisfy { $0.rect.width > 0 && $0.rect.height > 0 })
}

extension PerfBudgetTests {
    @Test func render2000BlocksUnder6ms() {
        let size = CGSize(width: 1024, height: 700)
        let blocks2000 = MapFixtures.blocks2000(size: size)
        #expect(blocks2000.count == 2_000)
        let bitmap = MapFixtures.bitmap(size)
        let p95 = Perf.p95(runs: 50, attempts: 3, budget: .milliseconds(6)) {
            _ = MapRenderer.draw(blocks2000, in: bitmap, theme: .light, size: size)
        }
        print("render2000 p95: \(p95)")
        #expect(p95 < .milliseconds(6))
    }
}

@Test func frameRecordHasEveryLabelInTheThemeDrawn() throws {
    let canvas = CGSize(width: 712, height: 718)
    let blocks = MapFixtures.render(try MapFixtures.mockupRoot(canvas: canvas), hovered: true)
    for theme in ThemeID.allCases {
        let record = MapRenderer.draw(blocks, in: MapFixtures.bitmap(canvas), theme: theme, size: canvas)
        #expect(record.theme == theme)
        #expect(record.labels.count == blocks.count)
        for entry in record.labels where !entry.dimmed {
            // Every line, the secondary ones (context, percentage) in the
            // colour they were drawn in.
            for line in entry.label.lines {
                let ink = FrameRecord.ink(of: line, in: entry)
                for background in record.backgrounds(of: entry) {
                    #expect(Contrast.ratio(background, ink) >= 4.5,
                            "\(theme) \(line.text) \(background) \(ink)")
                }
            }
        }
    }
}

/// Labels drawn on the sheet itself (Free and the unread area are hatched,
/// with no fill) meet 4.5:1 too, on the sheet and on a hatch line, in both
/// themes, hovered or not.
@Test func sheetLabelsMeet4_5InBothThemes() {
    let size = CGSize(width: 300, height: 600)
    var free = RenderBlock(key: 1, rect: CGRect(x: 0, y: 0, width: 140, height: 600), name: "Free",
                           sizeText: "104 GB", paint: .hatched)
    free.subLines = ["available", "+21 GB purgeable"]
    var unscanned = free
    unscanned.key = 2
    unscanned.rect.origin.x = 150
    unscanned.name = "Scanning…"
    unscanned.subLines = ["not yet read"]
    for theme in ThemeID.allCases {
        for hovered in [false, true] {
            var blocks = [free, unscanned]
            for i in blocks.indices { blocks[i].hovered = hovered }
            let record = MapRenderer.draw(blocks, in: MapFixtures.bitmap(size), theme: theme, size: size)
            #expect(record.labels.count == 2)
            for entry in record.labels {
                #expect(entry.fill.a == 0 && !entry.label.lines.isEmpty)
                #expect(entry.label.lines.contains { $0.role == .sub })
                let backgrounds = record.backgrounds(of: entry)
                #expect(backgrounds.count == 2)
                for line in entry.label.lines {
                    let ink = FrameRecord.ink(of: line, in: entry)
                    for background in backgrounds {
                        let ratio = Contrast.ratio(background, ink)
                        #expect(ratio >= 4.5, "\(theme) hovered \(hovered) \(line.text): \(ratio)")
                    }
                }
            }
        }
    }
}

/// The secondary lines (context, percentage, sub) meet 4.5:1 on every fill
/// a block can have, in both themes, hovered or not, and stay secondary:
/// never stronger than the primary ink.
@Test func secondaryLinesMeet4_5OnEveryFill() {
    var paints: [BlockPaint] = [.hatched, .safety(nil), .category(nil, tone: 0)]
    for c in GrainCategory.allCases { for tone in 0..<3 { paints.append(.category(c, tone: tone)) } }
    for bucket in 0..<5 { paints.append(.age(bucket)) }
    for s in GrainSafety.allCases { paints.append(.safety(s)) }
    var weakest = Double.infinity
    for theme in ThemeID.allCases {
        for paint in paints {
            for hovered in [false, true] {
                var r = RenderBlock(key: 1, rect: CGRect(x: 0, y: 0, width: 300, height: 300), name: "A",
                                    sizeText: "1 GB", paint: paint)
                r.hovered = hovered
                let style = MapRenderer.style(for: r, theme: theme)
                #expect(style.secondaryInk.a == 1)
                for background in FrameRecord.backgrounds(fill: style.fill, theme: theme) {
                    let secondary = Contrast.ratio(style.secondaryInk, background)
                    weakest = min(weakest, secondary)
                    #expect(secondary >= 4.5, "\(theme) \(paint) hovered \(hovered): \(secondary)")
                    #expect(secondary <= Contrast.ratio(style.ink, background) + 0.001)
                }
            }
        }
    }
    #expect(weakest < 5, "the search should land near 4.5:1 somewhere, not just use the full ink")
}

@Test func hoverBrightensUnlessThatLosesContrast() {
    let r = RenderBlock(key: 1, rect: CGRect(x: 0, y: 0, width: 200, height: 200), name: "Videos",
                        sizeText: "1 GB", paint: .category(.videos, tone: 0))
    var hovered = r
    hovered.hovered = true
    let rest = MapRenderer.style(for: r, theme: .light), lit = MapRenderer.style(for: hovered, theme: .light)
    #expect(lit.fill == rest.fill.brightened(by: 1.04))
    #expect(lit.hovered && !rest.hovered)
    // The light "1–2 years" age stop drops under 4.5:1 when brightened: it
    // keeps its fill and shows the hover with the arrow alone.
    var age = r
    age.paint = .age(3)
    age.hovered = true
    let ageStyle = MapRenderer.style(for: age, theme: .light)
    #expect(ageStyle.fill == Palette.age(3, theme: .light).fill)
    #expect(Contrast.ratio(ageStyle.fill, ageStyle.ink) >= 4.5)
    var free = r
    free.paint = .hatched
    let freeStyle = MapRenderer.style(for: free, theme: .dark)
    #expect(freeStyle.hatched && freeStyle.fill.a == 0)
    var dim = r
    dim.dimmed = true
    #expect(MapRenderer.style(for: dim, theme: .light).dimmed)
}

@Test func freeAndUnscannedLabels() {
    let free = MapBlock(key: 1, view: 1, node: nil, kind: .free, x: 0, y: 0, w: 140, h: 600,
                        bytes: 104_000_000_000, name: "Free", context: nil, category: 0, tone: 0,
                        ageBucket: 0, safety: 0, matches: true, locked: false, opensFiles: false, hasChildren: true, fixedPath: nil)
    let r = RenderBlock(free, paint: .hatched, total: 994_000_000_000, parent: nil,
                        purgeable: 21_000_000_000, binary: false)
    #expect(r.name == "Free" && r.subLines == ["available", "+21 GB purgeable"] && r.percentText == nil)
    #expect(r.rect.origin == CGPoint(x: MapGeometry.inset.left, y: MapGeometry.inset.top))
    var un = free
    un.kind = .unscanned
    let u = RenderBlock(un, paint: .hatched, total: 1, parent: nil, purgeable: nil, binary: false)
    #expect(u.name == "Scanning…" && u.subLines == ["not yet read"])
    var item = free
    item.kind = .item
    item.name = "Videos"
    let inside = RenderBlock(item, paint: .hatched, total: 520_000_000_000, parent: "Videos", purgeable: nil,
                             binary: false)
    #expect(inside.percentText == "20% of Videos")
}

/// Visual check: the mockup's root and the fixture's real root, light and
/// dark, into build.noindex/renders/ (looked at by eye).
@Test @MainActor func rendersTheMapInBothThemes() async throws {
    let window = CGSize(width: 1280, height: 800)
    let canvas = MapFixtures.canvasSize(window: window)
    let full = CGSize(width: canvas.width + MapGeometry.inset.left + MapGeometry.inset.right,
                      height: canvas.height + MapGeometry.inset.top + MapGeometry.inset.bottom)
    let mockup = MapFixtures.render(try MapFixtures.mockupRoot(canvas: canvas))
    var hoveredMockup = mockup
    hoveredMockup[0].hovered = true
    hoveredMockup[1].focused = true

    // The fixture tree through the real engine.
    let data = TestDirs.temp()
    defer { TestDirs.remove(data) }
    let (client, disk) = try await MapFixtures.scanFixture(data: data)
    let root = try await client.rootView(lens: .type)
    let fixtureBlocks = try await client.layout(req: LayoutRequest(view: root, w: Float(canvas.width),
                                                                   h: Float(canvas.height), showFree: true,
                                                                   filter: MapFixtures.everything))
    let total = fixtureBlocks.reduce(UInt64(0)) { $0 + $1.bytes }
    let fixture = fixtureBlocks.map {
        RenderBlock($0, paint: $0.kind == .free ? .hatched
                        : .category(GrainCategory(rawValue: $0.category), tone: Int($0.tone)),
                    total: total, parent: nil, purgeable: disk.purgeable, binary: false)
    }
    #expect(fixture.count >= 5)

    for theme in ThemeID.allCases {
        for (name, blocks) in [("mockup", hoveredMockup), ("fixture", fixture)] {
            let ctx = MapFixtures.bitmap(full, sheet: theme)
            let record = MapRenderer.draw(blocks, in: ctx, theme: theme, size: full)
            #expect(record.labels.allSatisfy { !$0.label.clipped }, "\(name) \(theme)")
            try savePNG(ctx, "map-\(name)-\(theme)")
        }
        // The SwiftUI canvas itself draws the same frame.
        let view = MapCanvas(blocks: hoveredMockup)
            .frame(width: full.width, height: full.height)
            .background(Tokens.sheet)
        let rep = try Offscreen.render(view, size: full, appearance: theme == .light ? .aqua : .darkAqua,
                                       savingAs: "map-canvas-\(theme)")
        #expect(MapCanvas.lastFrame?.theme == theme)
        // The Videos block's top-left padding holds its fill.
        let videos = try #require(hoveredMockup.first { $0.name == "Videos" })
        let p = CGPoint(x: videos.rect.minX + 6, y: videos.rect.minY + 6)
        let px = try #require(rep.colorAt(x: Int(p.x * CGFloat(rep.pixelsWide) / full.width),
                                          y: Int(p.y * CGFloat(rep.pixelsHigh) / full.height))?
            .usingColorSpace(.sRGB))
        let want = Palette.fill(.videos, tone: 0, theme: theme)
        #expect(abs(px.redComponent - want.r) < 3 / 255 && abs(px.greenComponent - want.g) < 3 / 255
            && abs(px.blueComponent - want.b) < 3 / 255, "\(theme) \(px) vs \(want)")
    }
}

/// Visual check: one block of each tier and state (locked, dimmed, hovered,
/// focused, age and safety paints) in both themes.
@Test func rendersEveryTierAndState() throws {
    let size = CGSize(width: 760, height: 420)
    func block(_ x: CGFloat, _ y: CGFloat, _ w: CGFloat, _ h: CGFloat, _ name: String, _ paint: BlockPaint,
               context: String? = nil, locked: Bool = false, dimmed: Bool = false, hovered: Bool = false,
               focused: Bool = false) -> RenderBlock {
        RenderBlock(key: UInt64(x * 1000 + y), rect: CGRect(x: x, y: y, width: w, height: h), name: name,
                    context: context, sizeText: "78 GB", percentText: "8% of disk", paint: paint, locked: locked,
                    dimmed: dimmed, hovered: hovered, focused: focused)
    }
    let blocks = [
        block(20, 20, 300, 230, "Photos Library", .category(.photos, tone: 0), context: "~/Pictures", locked: true,
              hovered: true),
        block(330, 20, 180, 130, "Screen recordings", .category(.videos, tone: 1), context: "~/Movies", hovered: true),
        block(520, 20, 110, 100, "Docker images", .age(4), focused: true),
        block(640, 20, 100, 60, "Build cache", .safety(.safe)),
        block(330, 160, 180, 90, "Old installers", .category(.archives, tone: 2), dimmed: true),
        block(520, 130, 220, 36, "Wide and short", .safety(.review)),
        block(520, 176, 60, 40, "Tiny", .category(.cloud, tone: 0)),
        block(590, 176, 150, 74, "Swap", .safety(.managed), locked: true),
        block(20, 260, 720, 140, "Free", .hatched),
    ]
    for theme in ThemeID.allCases {
        let ctx = MapFixtures.bitmap(size, sheet: theme)
        let record = MapRenderer.draw(blocks, in: ctx, theme: theme, size: size)
        // "Build cache" (100 × 60) is M since the narrowest block (90 × 56)
        // is (UI polish).
        #expect(record.labels.map(\.label.tier) == [.xl, .l, .m, .m, .m, .s, .xs, .m, .xl])
        #expect(record.labels[0].label.lock != nil)
        #expect(record.labels.allSatisfy { !$0.label.clipped })
        try savePNG(ctx, "map-states-\(theme)")
    }
}

private func savePNG(_ ctx: CGContext, _ name: String) throws {
    let out = TestDirs.buildDir.appending(path: "renders", directoryHint: .isDirectory)
    try FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
    let rep = NSBitmapImageRep(cgImage: ctx.makeImage()!)
    try rep.representation(using: .png, properties: [:])?.write(to: out.appending(path: "\(name).png"))
}

/// CoreGraphics mixes antialiasing coverage between contexts rasterizing at
/// once on different threads; `MapRenderer.draw` takes a process-wide lock.
/// Without it, this saw thousands of tinted pixels in the hatching.
@Test func concurrentDrawsDoNotMixColours() async {
    let size = CGSize(width: 760, height: 750)
    let free = RenderBlock(key: 1, rect: CGRect(x: 380, y: 10, width: 348, height: 710), name: "Free",
                           sizeText: "4 GB", paint: .hatched)
    let done = Flag()
    let other = Task.detached {
        let canvas = CGSize(width: 1024, height: 700)
        let blocks = MapFixtures.blocks2000(size: canvas)
        let bitmap = MapFixtures.bitmap(canvas)
        while !done.isSet { MapRenderer.draw(blocks, in: bitmap, theme: .light, size: canvas) }
    }
    var tinted = 0
    for _ in 0..<20 {
        let ctx = MapFixtures.bitmap(size, sheet: .dark)
        MapRenderer.draw([free], in: ctx, theme: .dark, size: size)
        let rep = NSBitmapImageRep(cgImage: ctx.makeImage()!)
        for y in 0..<rep.pixelsHigh {
            guard let c = rep.colorAt(x: 1300, y: y)?.usingColorSpace(.sRGB) else { continue }
            let v = [c.redComponent, c.greenComponent, c.blueComponent]
            if v.max()! - v.min()! > 12 / 255 { tinted += 1 }
        }
    }
    done.set()
    await other.value
    #expect(tinted == 0)
}

/// One serialization point for every drawing: bodies on different threads
/// never overlap, and the same thread can take it again (an offscreen view
/// render that holds the map canvas).
@Test func renderLockSerializesAndIsRecursive() async {
    let inside = Counter()
    await withTaskGroup(of: Void.self) { group in
        for _ in 0..<8 {
            group.addTask {
                for _ in 0..<50 {
                    RenderLock.run {
                        inside.enter()
                        RenderLock.run { #expect(RenderLock.isHeldByCurrentThread) }
                        Thread.sleep(forTimeInterval: 0.0002)
                        inside.leave()
                    }
                }
            }
        }
    }
    #expect(inside.most == 1)
    #expect(!RenderLock.isHeldByCurrentThread)
}

/// `Offscreen.render` draws inside `RenderLock`: a canvas in the rendered
/// view sees the lock held on its own thread.
@Test @MainActor func offscreenRendersHoldTheRenderLock() throws {
    let seen = Counter()
    let view = Canvas { _, _ in
        if RenderLock.isHeldByCurrentThread { seen.enter() }
    }
    _ = try Offscreen.render(view, size: CGSize(width: 40, height: 40), appearance: .aqua,
                             savingAs: "render-lock-probe")
    #expect(seen.most >= 1)
    #expect(!RenderLock.isHeldByCurrentThread)
}

/// Counts bodies inside a section: `most` is the largest number at once.
private final class Counter: @unchecked Sendable {
    private let lock = NSLock()
    private var now = 0, peak = 0
    var most: Int { lock.withLock { peak } }
    func enter() { lock.withLock { now += 1; peak = max(peak, now) } }
    func leave() { lock.withLock { now -= 1 } }
}

private final class Flag: @unchecked Sendable {
    private let lock = NSLock()
    private var value = false
    var isSet: Bool { lock.withLock { value } }
    func set() { lock.withLock { value = true } }
}

/// GUI pass 3, visual check: the Type root's narrow column as the real
/// disk showed it, Unattributed (90 pt wide) beside Videos, Photos and
/// "6 more": every one of them shows its name, at the M tier's one 12 pt
/// (UI polish); "Unattributed", wider than the block's padding, shows
/// whole in the 6 pt fallback inset (text nits).
@Test func narrowRootBlocksAllShowTheirNames() throws {
    let size = CGSize(width: 120, height: 560)
    func block(_ y: CGFloat, _ h: CGFloat, _ name: String, _ category: GrainCategory, tone: Int) -> RenderBlock {
        RenderBlock(key: UInt64(y), rect: CGRect(x: 15, y: y, width: 90, height: h), name: name, context: nil,
                    sizeText: "12 GB", percentText: nil, paint: .category(category, tone: tone))
    }
    let blocks = [
        block(10, 130, "Videos", .videos, tone: 0),
        block(148, 130, "Photos", .photos, tone: 0),
        block(286, 130, "Unattributed", .unattributed, tone: 2),
        block(424, 126, "6 more", .other, tone: 2),
    ]
    for theme in ThemeID.allCases {
        let ctx = MapFixtures.bitmap(size, sheet: theme)
        let record = MapRenderer.draw(blocks, in: ctx, theme: theme, size: size)
        #expect(record.labels.map(\.label.tier) == [.m, .m, .m, .m])
        let names = record.labels.map { $0.label.lines.first { $0.role == .name }?.text ?? "" }
        #expect(names[0] == "Videos" && names[1] == "Photos" && names[3] == "6 more")
        // Text nits: "Unattributed" shows whole in its 90 pt block's 6 pt
        // fallback inset (no longer "Unattrib…"), still at 12 pt.
        #expect(names[2] == "Unattributed", "\(names)")
        #expect(record.labels[2].label.padding.left == MapLabelLayout.xsInset)
        #expect(record.labels.allSatisfy { $0.label.lines.filter { $0.role == .name }
            .allSatisfy { CTFontGetSize($0.font) == 12 } })
        #expect(record.labels.allSatisfy { !$0.label.clipped })
        try savePNG(ctx, "narrow-root-\(theme)")
    }
}
