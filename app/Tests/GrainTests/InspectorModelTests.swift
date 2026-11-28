import AppKit
import Foundation
import SwiftUI
import Testing
@preconcurrency import GrainFFI
@testable import Grain

private func disk() -> DiskInfo {
    var bytes = [UInt64](repeating: 0, count: 17)
    bytes[0] = 151_000_000_000 // Videos
    bytes[1] = 217_400_000_000 // Developer
    bytes[2] = 106_700_000_000 // Photos
    bytes[9] = 22_600_000_000 // macOS
    bytes[16] = 1_200_000_000 // Unattributed
    return DiskInfo(name: "Macintosh HD", capacity: 994_000_000_000, free: 104_000_000_000, purgeable: 21_000_000_000,
                    used: 890_000_000_000, unattributed: 1_200_000_000, macos: 22_600_000_000,
                    systemData: 98_400_000_000, everythingElse: 769_000_000_000, categoryBytes: bytes, files: 2_275_343)
}

private func detail(view: UInt64 = 100, node: NodeRef? = nil, title: String = "Videos", bytes: UInt64 = 151_000_000_000,
                    reclaimable: UInt64 = 151_000_000_000, safety: UInt8 = 2, showAge: Bool = true,
                    inside: Int = 3, biggest: Int = 4, onlyItself: Bool = false) -> Detail {
    Detail(view: view, node: node, title: title, path: "Category", bytes: bytes, reclaimable: reclaimable,
           percentOfDisk: Double(bytes) / 994e9 * 100, items: 4_812, category: 1, safety: safety,
           safetyLine: "Look before removing",
           inside: (0..<inside).map { Part(view: UInt64(200 + $0), node: nil, name: "Part \($0)", context: "Movies",
                                           bytes: UInt64(20 - $0) * 1_000_000_000, category: 1, tone: UInt8($0 % 3)) },
           biggest: (0..<biggest).map { Part(view: 0, node: NodeRef(generation: 1, id: UInt32($0)), name: "File \($0).mov",
                                             context: "Camera footage", bytes: 3_000_000_000, category: 1, tone: 2) },
           ageHistogram: [1, 2, 3, 4, 5].map { UInt64($0) * 1_000_000_000 }, showAge: showAge, canTrash: true,
           trashBlock: nil, protectsOnlyItself: onlyItself)
}

private let file = NodeRef(generation: 1, id: 77)

private func blocks() -> (videos: MapBlock, photos: MapBlock, clip: MapBlock, free: MapBlock) {
    (mapBlock(1001, view: 100, 0, 0, 500, 400, name: "Videos", bytes: 151_000_000_000, category: 1),
     mapBlock(1003, view: 102, 0, 400, 500, 300, name: "Photos", bytes: 106_700_000_000, category: 3),
     MapBlock(key: (1 << 40) + 77, view: 0, node: file, kind: .item, x: 500, y: 0, w: 300, h: 700,
              bytes: 4_000_000_000, name: "Clip.mov", context: nil, category: 1, tone: 0, ageBucket: 0, safety: 1,
              matches: true, locked: false, opensFiles: false, hasChildren: false, fixedPath: nil),
     mapBlock(1, view: 1, 800, 0, 200, 700, name: "Free", kind: .free, category: 0))
}

@Test func diskSummaryRowsComeFromDiskInfo() {
    let s = DiskSummary(disk: disk())
    #expect(s.title == "Whole disk")
    #expect(s.used == "890 GB")
    #expect(s.usedOf == "used of 994 GB")
    #expect(s.freeLine == "104 GB free · +21 GB purgeable")
    #expect(s.unattributedLine == "1.2 GB unattributed")
    #expect(s.rows.map(\.name) == ["macOS", "System Data", "Your files and apps"])
    #expect(s.rows.map(\.bytes) == [22_600_000_000, 98_400_000_000, 769_000_000_000])
    #expect(s.rows.map(\.swatch) == [.ramp(.gray), .ramp(.stone), .line2])
    // The legend: the 3 largest categories, then the rest as "2 more".
    #expect(s.legend.map(\.name) == ["Developer", "Videos", "Photos", "2 more"])
    #expect(s.legend.last?.bytes == 23_800_000_000)
    #expect(s.accessibilityLabel == "890 GB used of 994 GB, 104 GB free, Developer 217 GB, Videos 151 GB, "
        + "Photos 107 GB")
}

/// The whole-disk ring: one arc per category, largest first (Unattributed
/// too), each its share of the capacity; the arcs and the free space cover
/// the circle.
@Test func diskSummaryRingIsTheCategoriesAsSharesOfTheDisk() {
    var bytes = [UInt64](repeating: 0, count: 17)
    bytes[0] = 300_000_000_000 // Videos
    bytes[1] = 400_000_000_000 // Developer
    bytes[9] = 100_000_000_000 // macOS
    bytes[16] = 50_000_000_000 // Unattributed
    let disk = DiskInfo(name: "Macintosh HD", capacity: 1_000_000_000_000, free: 150_000_000_000, purgeable: 0,
                        used: 850_000_000_000, unattributed: 50_000_000_000, macos: 100_000_000_000,
                        systemData: 0, everythingElse: 750_000_000_000, categoryBytes: bytes, files: 1)
    let ring = DiskSummary(disk: disk).ring
    let style = Ring.Style.donut
    let gap = 2 / (2 * Double.pi * 54)
    #expect(ring.map(\.category) == [.developer, .videos, .macOS, .unattributed])
    for (arc, (start, share)) in zip(ring, [(0.0, 0.4), (0.4, 0.3), (0.7, 0.1), (0.8, 0.05)]) {
        #expect(abs(arc.start - start) < 1e-12)
        #expect(abs(arc.length - (share - gap)) < 1e-12)
        #expect(arc.filled == arc.length)
    }
    // Used, then free as the bare track: the whole circle.
    let last = ring[ring.count - 1]
    let free = Double(disk.free) / Double(disk.capacity)
    #expect(abs(last.start + last.share(style) + free - 1) < 1e-12)
    #expect(abs(ring.map { $0.share(style) }.reduce(0, +) - Double(disk.used) / Double(disk.capacity)) < 1e-12)
}

/// "What's inside": a full ring of the parts, largest first, each its
/// share of their sum, in its own tone; the centre counts them.
@Test func insideRingIsAFullRingOfTheParts() {
    let header = DetailHeader(block: blocks().videos, capacity: 994_000_000_000, path: "Category")
    let layout = DetailLayout(header: header, detail: detail(inside: 3))
    let ring = layout.insideRing
    let style = Ring.Style.donut
    // Parts of 20, 19 and 18 GB, tones 0, 1, 2.
    #expect(ring.map(\.key) == [0, 1, 2])
    #expect(ring.map(\.tone) == [0, 1, 2])
    #expect(ring.allSatisfy { $0.category == .videos && $0.filled == $0.length })
    for (arc, bytes) in zip(ring, [20.0, 19, 18]) {
        #expect(abs(arc.share(style) - bytes / 57) < 1e-12)
    }
    let last = ring[ring.count - 1]
    #expect(abs(last.start + last.share(style) - 1) < 1e-12)
    #expect(layout.insideCount == ("3", "parts"))
    #expect(layout.insideLegend.map(\.name) == ["Part 0", "Part 1", "Part 2"])
    #expect(layout.insideAccessibilityLabel == "What's inside: Part 0 20 GB, Part 1 19 GB, Part 2 18 GB")
    // Nothing inside, or only one part: no ring.
    #expect(DetailLayout(header: header, detail: detail(inside: 1)).insideRing.isEmpty)
}

@Test @MainActor func headerIsSynchronousAndDetailFillsIn() async {
    let fake = FakeEngine()
    let gate = DispatchSemaphore(value: 0)
    fake.inspectHandler = { view in
        gate.wait()
        return detail(view: view)
    }
    let inspector = InspectorModel(engine: EngineClient(engine: fake))
    inspector.disk = disk()
    guard case .diskSummary = inspector.content else {
        Issue.record("expected the disk summary at rest")
        return
    }
    let b = blocks()
    inspector.hover(b.videos)
    // At once: the header from the block, no detail yet.
    guard case let .detail(header, nil) = inspector.content else {
        Issue.record("expected a header without detail, got \(inspector.content)")
        return
    }
    #expect(header.name == "Videos" && header.bytes == 151_000_000_000)
    #expect(abs(header.percent - 15.19) < 0.01)
    #expect(header.path == "Category" && header.opens)
    gate.signal()
    await inspector.idle()
    guard case let .detail(_, filled?) = inspector.content else {
        Issue.record("expected the detail to fill in")
        return
    }
    #expect(filled.view == 100)
    // Cached: hovering away and back doesn't ask again.
    inspector.hover(b.free)
    guard case .diskSummary = inspector.content else {
        Issue.record("Free shows the summary")
        return
    }
    gate.signal()
    inspector.hover(b.videos)
    await inspector.idle()
    #expect(fake.calls.filter { $0.method == "inspect" }.count == 1)
    #expect(fake.calls.allSatisfy { !$0.onMain })
    // Leaving the map at the root: the summary.
    inspector.leaveMap()
    guard case .diskSummary = inspector.content else {
        Issue.record("expected the summary after leaving the map")
        return
    }
    // Prefetch fills the level's blocks ahead, one at a time.
    for _ in 0..<4 { gate.signal() }
    inspector.prefetch([b.videos, b.photos, b.free])
    await inspector.idle()
    #expect(inspector.details[.view(102)] != nil)
    #expect(fake.calls.filter { $0.method == "inspect" }.count == 2)
}

@Test func protectedDetailHasNoModifiedSection() {
    var b = blocks().videos
    b.safety = 4
    let header = DetailHeader(block: b, capacity: 994_000_000_000, path: "Category")
    let open = DetailLayout(header: header, detail: detail(safety: 2))
    #expect(open.sections == [.title, .size, .safety, .inside, .biggest, .modified, .actions])
    let shut = DetailLayout(header: header, detail: detail(safety: 4, showAge: false))
    #expect(!shut.sections.contains(.modified))
    #expect(shut.icon == "lock")
    #expect(shut.tag == "protected")
    // Hand check bug 9: a folder protected only as itself (the home
    // folder) shows no lock; its line says the items inside can go.
    let home = DetailLayout(header: header, detail: detail(safety: 4, onlyItself: true))
    #expect(home.icon != "lock")
    #expect(home.tag == "protected")
    // Before the detail: what the header knows.
    let bare = DetailLayout(header: header, detail: nil)
    #expect(bare.sections == [.title, .size, .safety, .actions])
    #expect(bare.percentLine == "15% of disk")
    // One decimal below 1 %; items once known; the frees line only when
    // less than the size.
    let small = DetailLayout(header: header, detail: detail(bytes: 4_000_000_000, reclaimable: 1_000_000_000))
    #expect(small.percentLine == "0.4% of disk · 5K items")
    #expect(small.freesLine == "Frees 1.0 GB if removed")
    #expect(open.freesLine == nil)
    // At most 4 rows inside and 3 biggest beside them (4 when nothing is
    // inside).
    let many = DetailLayout(header: header, detail: detail(inside: 12, biggest: 4))
    #expect(many.insideParts.count == 12 && many.biggestRows.count == 3)
    // The legend: the 3 largest and the other 9 folded into "9 more".
    #expect(many.insideLegend.map(\.name) == ["Part 0", "Part 1", "Part 2", "9 more"])
    #expect(many.insideLegend.last?.isRest == true)
    let folded: UInt64 = 17 + 16 + 15 + 14 + 13 + 12 + 11 + 10 + 9
    #expect(many.insideLegend.last?.bytes == folded * 1_000_000_000)
    #expect(many.insideCount == ("12", "largest parts"))
    #expect(DetailLayout(header: header, detail: detail(inside: 0)).biggestRows.count == 4)
    // The icon: the category's, a clock in the Age lens.
    let videos = DetailHeader(block: blocks().videos, capacity: 994_000_000_000, path: "Category")
    #expect(DetailLayout(header: videos, detail: nil).icon == "film")
    var age = videos
    age.ageGroup = true
    #expect(DetailLayout(header: age, detail: nil).icon == "clock")
    // Open for levels, Reveal for items with a node, Add to selection never
    // (until the gallery's selection exists).
    #expect(DetailLayout(header: videos, detail: nil).showsOpen)
    #expect(!DetailLayout(header: videos, detail: nil).showsReveal)
    let clip = DetailHeader(block: blocks().clip, capacity: 994_000_000_000, path: "Videos")
    #expect(!DetailLayout(header: clip, detail: nil).showsOpen)
    #expect(DetailLayout(header: clip, detail: nil).showsReveal)
}

@Test func emptyContentHidesThePanelAndTheToggle() {
    let empty = InspectorContent.empty
    #expect(empty.isEmpty)
    #expect(!empty.showsToggle)
    #expect(!empty.showsPanel(userHidden: false))
    let summary = InspectorContent.diskSummary(disk())
    #expect(summary.showsToggle)
    #expect(summary.showsPanel(userHidden: false))
    #expect(!summary.showsPanel(userHidden: true))
    #expect(InspectorContent.scanning.showsToggle)
}

@Test func widthBreakpoints() {
    #expect(InspectorPlacement(windowWidth: 1000) == .overlay(width: 300))
    #expect(InspectorPlacement(windowWidth: 1099) == .overlay(width: 300))
    #expect(InspectorPlacement(windowWidth: 1100) == .docked(width: 300))
    #expect(InspectorPlacement(windowWidth: 1280) == .docked(width: 300))
    #expect(InspectorPlacement(windowWidth: 1500) == .docked(width: 300))
    #expect(InspectorPlacement(windowWidth: 1600) == .docked(width: 340))
}

@Test @MainActor func clickLocksUntilEscape() async {
    let fake = FakeEngine()
    fake.inspectHandler = { detail(view: $0) }
    fake.inspectNodeHandler = { detail(view: 0, node: $0, title: "Clip.mov", bytes: 4_000_000_000) }
    let inspector = InspectorModel(engine: EngineClient(engine: fake))
    inspector.disk = disk()
    let b = blocks()
    inspector.hover(b.clip)
    // A file doesn't zoom: the click locks the inspector to it.
    #expect(inspector.click(b.clip))
    #expect(inspector.isLocked)
    inspector.hover(b.videos)
    inspector.leaveMap()
    guard case let .detail(locked, _) = inspector.content else {
        Issue.record("expected the locked detail")
        return
    }
    #expect(locked.name == "Clip.mov" && locked.isFile)
    // Esc releases it, and goes no further.
    #expect(inspector.escape())
    #expect(!inspector.isLocked)
    guard case .diskSummary = inspector.content else {
        Issue.record("expected the summary once unlocked off the map")
        return
    }
    #expect(!inspector.escape())
    // The next click releases it too: on the same block, or on one that
    // zooms (which the map then opens).
    inspector.click(b.clip)
    #expect(!inspector.click(b.videos))
    #expect(!inspector.isLocked)
    inspector.click(b.clip)
    #expect(inspector.click(b.clip))
    #expect(!inspector.isLocked)
    // A new level releases it as well, and shows the level at rest.
    inspector.click(b.clip)
    inspector.setLevel(path: [Crumb(view: 100, key: 1001, name: "Videos", context: nil, rect: .zero,
                                    block: b.videos)], lens: .type)
    #expect(!inspector.isLocked)
    guard case let .detail(level, _) = inspector.content else {
        Issue.record("expected the level's detail")
        return
    }
    #expect(level.name == "Videos" && level.path == "Category")
    await inspector.idle()
    // During a scan the root shows the ring, inside a level the level.
    inspector.scanning = true
    #expect(!inspector.content.isScanning)
    inspector.setLevel(path: [], lens: .type)
    #expect(inspector.content.isScanning)
}

/// Visual check: the disk summary and a detail (with and without its
/// detail, protected), light and dark, at the inspector's width.
@Test @MainActor func rendersTheInspector() throws {
    let header = DetailHeader(block: blocks().videos, capacity: 994_000_000_000, path: "Category")
    var protectedBlock = blocks().photos
    protectedBlock.safety = 4
    protectedBlock.name = "Photos Library.photoslibrary"
    let protectedHeader = DetailHeader(block: protectedBlock, capacity: 994_000_000_000, path: "Photos")
    let full = detail(inside: 6, biggest: 4)
    let shut = detail(view: 102, title: "Photos Library.photoslibrary", bytes: 98_000_000_000,
                      reclaimable: 0, safety: 4, showAge: false, inside: 0, biggest: 4)
    let size = CGSize(width: 300, height: 900)
    for theme in ThemeID.allCases {
        let appearance: NSAppearance.Name = theme == .light ? .aqua : .darkAqua
        func panel<V: View>(_ v: V) -> some View {
            ScrollView { v.padding(EdgeInsets(top: 26, leading: 26, bottom: 30, trailing: 26)) }
                .frame(width: size.width, height: size.height).background(Tokens.sheet)
        }
        _ = try Offscreen.render(panel(DiskSummaryView(summary: DiskSummary(disk: disk()))), size: size,
                                 appearance: appearance, savingAs: "inspector-summary-\(theme)")
        _ = try Offscreen.render(panel(DetailView(layout: DetailLayout(header: header, detail: full))), size: size,
                                 appearance: appearance, savingAs: "inspector-detail-\(theme)")
        _ = try Offscreen.render(panel(DetailView(layout: DetailLayout(header: header, detail: nil))), size: size,
                                 appearance: appearance, savingAs: "inspector-header-\(theme)")
        _ = try Offscreen.render(panel(DetailView(layout: DetailLayout(header: protectedHeader, detail: shut))),
                                 size: size, appearance: appearance, savingAs: "inspector-protected-\(theme)")
        _ = try Offscreen.render(panel(DetailView(layout: DetailLayout(header: unattributed.header,
                                                                       detail: unattributed.detail))),
                                 size: size, appearance: appearance, savingAs: "inspector-unattributed-\(theme)")
    }
}

/// Unattributed's header and the engine's detail of it (GUI pass 3).
private var unattributed: (header: DetailHeader, detail: Detail) {
    var block = mapBlock(1017, view: 117, 0, 0, 90, 300, name: "Unattributed", bytes: 12_000_000_000, category: 17,
                         tone: 2, safety: GrainSafety.managed.rawValue)
    block.hasChildren = false
    var d = detail(view: 117, title: "Unattributed", bytes: 12_000_000_000, safety: 0, showAge: false, inside: 0,
                   biggest: 0)
    d.path = DetailHeader.unattributedPath
    d.category = 17
    d.safetyLine = DetailHeader.unattributedLine
    d.canTrash = false
    d.items = 0
    return (DetailHeader(block: block, capacity: 994_000_000_000, path: "Category"), d)
}

/// Reveal in Finder asks the engine for the path with `nodePath` (read-only)
/// and never with `verifyTarget`, the pre-trash recheck.
@Test @MainActor func revealUsesNodePathNotVerifyTarget() async throws {
    let dir = TestDirs.temp()
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    defer { TestDirs.remove(dir) }
    let file = dir.appending(path: "clip.mov")
    try Data("x".utf8).write(to: file)
    let fake = FakeEngine()
    let node = NodeRef(generation: 3, id: 7)
    fake.nodePathHandler = { asked in
        guard asked == node else { throw FfiError.Changed(path: "") }
        return file.path(percentEncoded: false)
    }
    let model = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: fake), settings: .scratch())
    var selected: [URL] = []
    await model.reveal(node, name: "clip.mov") { selected = $0 }
    #expect(selected.map(\.standardizedFileURL) == [file.standardizedFileURL])
    #expect(model.toasts.current?.text == "Revealed clip.mov in Finder")
    #expect(fake.calls.map(\.method) == ["nodePath"])
    #expect(fake.calls.allSatisfy { !$0.onMain })

    // A stale ref: no Finder window, a toast instead.
    selected = []
    await model.reveal(NodeRef(generation: 2, id: 7), name: "clip.mov") { selected = $0 }
    #expect(selected.isEmpty)
    #expect(model.toasts.current?.text == "Couldn't find clip.mov. It may have changed since the scan.")
    // Gone from disk since the scan: the same.
    try FileManager.default.removeItem(at: file)
    await model.reveal(node, name: "clip.mov") { selected = $0 }
    #expect(selected.isEmpty)
    #expect(model.toasts.current?.text == "Couldn't find clip.mov. It may have changed since the scan.")
    #expect(!fake.calls.contains { $0.method == "verifyTarget" })
}

/// Hand check bug 5: in the 300 pt inspector (248 pt inside its margins)
/// a file's Reveal in Finder and Remove from selection never wrap: the
/// buttons keep one line and stack when they don't fit side by side.
@Test @MainActor func inspectorActionsNeverWrapAtTheInspectorsWidth() {
    var b = blocks().videos
    b.view = 0
    b.node = NodeRef(generation: 1, id: 9)
    b.safety = 1
    let header = DetailHeader(block: b, capacity: 994_000_000_000, path: "Videos")
    let layout = DetailLayout(header: header, detail: detail(view: 0, node: b.node, safety: 1), selectable: true,
                              selected: true)
    #expect(layout.showsReveal && layout.showsAddToSelection)
    func size(_ view: some View, width: CGFloat) -> CGSize {
        NSHostingController(rootView: view).sizeThatFits(in: CGSize(width: width, height: 1_000))
    }
    let oneLine = size(Button("Open") {}.buttonStyle(InspectorButtonStyle()), width: 248).height
    // Squeezed, the title neither wraps nor truncates: the button keeps
    // its whole one-line size.
    let remove = Button("Remove from selection") {}.buttonStyle(InspectorButtonStyle())
    let squeezed = size(remove, width: 90), whole = size(remove, width: 1_000)
    #expect(squeezed == whole, "squeezed to \(squeezed), whole \(whole)")
    #expect(whole.height == oneLine)
    let actions = size(InspectorActions(layout: layout), width: 248)
    #expect(actions.width <= 248, "\(actions)")
    // Two buttons, one under the other (8 pt apart), never a wrapped title.
    #expect(actions.height == oneLine * 2 + 8, "\(actions) vs one line \(oneLine)")
}

/// The donut and its legend are centred on each other (mockup `P.donut`:
/// a flex row, `align-items: center`): the drawn ring's middle and the
/// drawn legend's middle are at the same height, and the legend overhangs
/// the ring by no more than a row's gap above and below.
@Test @MainActor func theDonutAndItsLegendAreCentredOnEachOther() throws {
    let summary = DiskSummary(disk: disk())
    let width: CGFloat = 248
    let size = CGSize(width: width, height: 260)
    let view = DonutChart(arcs: summary.ring, value: summary.used, caption: summary.usedOf,
                          legend: summary.legend, accessibilityLabel: "")
        .frame(width: width, height: size.height)
        .background(Tokens.sheet)
    let rep = try Offscreen.render(view, size: size, appearance: .aqua, savingAs: "donut-centred")
    let scale = CGFloat(rep.pixelsWide) / width
    guard let bg = rep.colorAt(x: 2, y: 2)?.usingColorSpace(.deviceRGB) else { Issue.record("no pixels"); return }
    /// The first and last rows (points) with something drawn between `x0`
    /// and `x1` points.
    func extent(_ x0: CGFloat, _ x1: CGFloat) -> (CGFloat, CGFloat)? {
        var rows: [CGFloat] = []
        for py in 0..<rep.pixelsHigh {
            for px in stride(from: Int(x0 * scale), to: Int(x1 * scale), by: 1) {
                guard let c = rep.colorAt(x: px, y: py)?.usingColorSpace(.deviceRGB) else { continue }
                let d = abs(c.redComponent - bg.redComponent) + abs(c.greenComponent - bg.greenComponent)
                    + abs(c.blueComponent - bg.blueComponent)
                if d > 0.06 { rows.append(CGFloat(py) / scale); break }
            }
        }
        guard let first = rows.first, let last = rows.last else { return nil }
        return (first, last)
    }
    // The 300 pt inspector's 248 pt column takes the compact ring.
    let geometry = DonutChart.geometry(forWidth: width)
    #expect(geometry == .compact)
    let ring = try #require(extent(0, geometry.style.frame))
    let legend = try #require(extent(geometry.style.frame + geometry.spacing, width))
    // The drawn chart is the compact one: nothing between the ring and the
    // legend (the regular ring would reach 122 pt).
    #expect(extent(geometry.style.frame + 0.5, geometry.style.frame + geometry.spacing - 0.5) == nil)
    let ringMid = (ring.0 + ring.1) / 2, legendMid = (legend.0 + legend.1) / 2
    #expect(abs(ringMid - legendMid) <= 2, "ring middle \(ringMid), legend middle \(legendMid)")
    // Four rows (142 pt) beside the compact ring (112 pt): at most 16 pt
    // above and below it.
    #expect(ring.0 - legend.0 <= 16 && legend.1 - ring.1 <= 16, "ring \(ring), legend \(legend)")
}

/// GUI pass 3: Unattributed's detail says what it is, not "Category", and
/// carries no "macOS manages" tag (it doesn't free itself): before the
/// engine's detail arrives and after.
@Test func unattributedSaysWhatItIsWithoutASafetyTag() {
    let (header, d) = unattributed
    let before = DetailLayout(header: header, detail: nil)
    #expect(before.path == "Not attributed")
    #expect(before.tag == nil)
    #expect(!before.showsOpen)
    let after = DetailLayout(header: header, detail: d)
    #expect(after.path == "Not attributed")
    #expect(after.tag == nil)
    #expect(after.safetyLine?.hasPrefix("Space in use that the scan couldn't attribute to files") == true)
    #expect(!after.safetyLine!.contains("Frees itself"))
    #expect(after.percentLine == "1% of disk")
    // The line shows without a tag; no age, no actions.
    #expect(after.sections == [.title, .size, .safety])
}

/// GUI pass 3: an app block's subtitle is the engine's "App" (at Type ›
/// Apps and at the App root), not "Category"; "N more" keeps "Grouped
/// because each is small".
@Test func appBlocksReadAppNotCategory() {
    let claude = mapBlock(900, view: 900, 0, 0, 300, 300, name: "Claude", category: 6)
    let header = DetailHeader(block: claude, capacity: 994_000_000_000, path: "Apps")
    // UI polish 5b: with the engine's `fixedPath`, the header reads "App"
    // before the detail arrives (no "Apps" / "Category" flicker).
    var app = claude
    app.fixedPath = "App"
    #expect(DetailLayout(header: DetailHeader(block: app, capacity: 1, path: "Apps"), detail: nil).path == "App")
    var d = detail(view: 900, title: "Claude", inside: 2, biggest: 2)
    d.path = "App"
    #expect(DetailLayout(header: header, detail: d).path == "App")
    var more = d
    more.path = "Grouped because each is small"
    #expect(DetailLayout(header: header, detail: more).path == "Grouped because each is small")
}

/// UI polish: a legend name and a biggest item's name and path never wrap:
/// one line each, ending in "…" (the path cut in the middle), every row the
/// same height, the size on the name's line.
@Test @MainActor func legendAndBiggestItemsStayOnOneLine() throws {
    let layout = PolishRenderTests.appDetail()
    for width in [CGFloat(248), 288] {
        let biggest = layout.biggestRows
        var heights: Set<CGFloat> = []
        for part in biggest {
            let row = InspectorFileRow(name: part.name, path: part.context, value: "4.4 GB") {
                Color.clear.frame(width: 22, height: 22)
            }
            let host = NSHostingView(rootView: row.frame(width: width))
            heights.insert(host.fittingSize.height.rounded())
        }
        #expect(heights.count == 1, "\(width): \(heights)")
        let one = NSHostingView(rootView: InspectorFileRow(name: "a", path: nil, value: "1 GB") {
            Color.clear.frame(width: 22, height: 22)
        }.frame(width: width))
        #expect(heights.first == one.fittingSize.height.rounded())
        let donut = NSHostingView(rootView: DonutChart(arcs: layout.insideRing, value: "6", caption: "parts",
                                                       legend: layout.insideLegend, accessibilityLabel: "")
            .frame(width: width))
        // Four legend rows of one name line and one size line: no taller
        // than the ring with the rows' overhang.
        #expect(donut.fittingSize.height <= Ring.Style.donut.frame + 6 + 24, "\(donut.fittingSize)")
    }
}

/// Text nits: at the default 1280 × 800 window (a 300 pt inspector, its
/// column 248 pt) the legend shows names of about 16 characters whole,
/// beside the compact ring; at 340 pt (288) beside the regular one. The
/// full name stays in the tooltip for longer ones.
@Test @MainActor func legendShowsSixteenCharacterNamesWholeAtTheDefaultWidth() throws {
    let names = ["MATLAB_R2026b", "Microsoft Teams", "Adobe Photoshop", "Logic Pro Sounds", "Microsoft Office",
                 "CoreSimulator 16", "abcdefghijklmnop"]
    let font = NSFont.systemFont(ofSize: 12)
    let widest = names.map { NSAttributedString(string: $0, attributes: [.font: font]).size().width }.max()!
    #expect(DonutChart.geometry(forWidth: 248) == .compact)
    #expect(DonutChart.geometry(forWidth: 288) == .regular)
    for width in [CGFloat(248), 288] {
        let room = DonutChart.geometry(forWidth: width).nameWidth(in: width)
        #expect(room >= widest, "\(width): name room \(room) < \(widest)")
    }
    // The chart as drawn fits its column at each width, with the legend's
    // names as long as these.
    let legend = names.prefix(3).enumerated().map { i, n in
        Ring.LegendItem(name: n, bytes: UInt64(10 - i) * 1_000_000_000, category: .apps)
    } + [Ring.LegendItem(name: "4 more", bytes: 1_000_000_000, isRest: true)]
    for width in [CGFloat(248), 288] {
        let host = NSHostingView(rootView: DonutChart(arcs: [], value: "52 GB", caption: "6 parts", legend: legend,
                                                      accessibilityLabel: "").frame(width: width))
        #expect(host.fittingSize.width <= width + 0.5, "\(width): \(host.fittingSize)")
    }
}

/// The window-open follow-up to F5: a live change keeps every detail on
/// screen and fetches again only the one shown, only while the panel is.
@Test @MainActor func aLiveChangeRefetchesOnlyTheShownDetail() async {
    let fake = FakeEngine()
    var bytes: UInt64 = 151_000_000_000
    fake.inspectHandler = { view in detail(view: view, bytes: bytes) }
    let inspector = InspectorModel(engine: EngineClient(engine: fake))
    inspector.disk = disk()
    let b = blocks()
    let inspects = { fake.calls.filter { $0.method == "inspect" }.count }
    inspector.prefetch([b.videos, b.photos])
    await inspector.idle()
    #expect(inspects() == 2)
    inspector.hover(b.videos)
    // A live change: Videos (shown) is fetched again; Photos isn't, and
    // keeps its old detail.
    bytes = 152_000_000_000
    inspector.liveChanged()
    await inspector.idle()
    #expect(inspects() == 3)
    #expect(inspector.details[.view(100)]?.bytes == 152_000_000_000)
    #expect(inspector.details[.view(102)] != nil)
    #expect(inspector.stale == [.view(102)])
    // The map lays the level out again and prefetches: nothing old is.
    inspector.prefetch([b.videos, b.photos])
    await inspector.idle()
    #expect(inspects() == 3)
    // Hidden panel: a live change fetches nothing until it shows again.
    inspector.panelShown = false
    inspector.liveChanged()
    await inspector.idle()
    #expect(inspects() == 3)
    guard case .detail(_, _?) = inspector.content else {
        Issue.record("the old detail stays shown")
        return
    }
    inspector.panelShown = true
    await inspector.idle()
    #expect(inspects() == 4)
    // Hovering Photos (old) fetches it then.
    inspector.hover(b.photos)
    await inspector.idle()
    #expect(inspects() == 5)
    #expect(inspector.stale.isEmpty)
}
