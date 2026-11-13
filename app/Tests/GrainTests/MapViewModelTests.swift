import AppKit
import Foundation
import SwiftUI
import Testing
@preconcurrency import GrainFFI
@testable import Grain

/// A canvas whose layout area is 1000 × 700 pt.
private let canvasSize = CGSize(width: 1000 + MapGeometry.inset.left + MapGeometry.inset.right,
                                height: 700 + MapGeometry.inset.top + MapGeometry.inset.bottom)

private let typeRoot: [MapBlock] = [
    mapBlock(1001, view: 100, 0, 0, 500, 400, name: "Videos", category: 1),
    mapBlock(1002, view: 101, 500, 0, 380, 400, name: "Developer", category: 2),
    mapBlock(1003, view: 102, 0, 400, 880, 300, name: "Photos", category: 3),
    mapBlock(1, view: 1, 880, 0, 120, 700, name: "Free", kind: .free, category: 0),
]
private let appRoot: [MapBlock] = [
    mapBlock(300, view: 300, 0, 0, 700, 700, name: "You", category: 1),
    mapBlock(1, view: 1, 700, 0, 300, 700, name: "Free", kind: .free, category: 0),
]
private let videos: [MapBlock] = [
    mapBlock(500, view: 500, 0, 0, 600, 700, name: "Screen recordings", category: 1, tone: 0),
    mapBlock(501, view: 501, 600, 0, 400, 700, name: "Camera footage", category: 1, tone: 1),
]

/// Hands out layouts per view; `gate`, when set, holds every layout call
/// until signalled. Read on the engine's queue and set by the test on the
/// main actor, so its state sits behind a lock. It records each layout's
/// view and width, and counts the calls held at the gate.
private final class Script: @unchecked Sendable {
    private let lock = NSLock()
    private var _layouts: [UInt64: [MapBlock]] = [10: typeRoot, 11: appRoot, 100: videos]
    private var _gate: DispatchSemaphore?
    private var _requests: [(view: UInt64, width: Float)] = []
    private var _held = 0

    var layouts: [UInt64: [MapBlock]] {
        get { lock.withLock { _layouts } }
        set { lock.withLock { _layouts = newValue } }
    }
    var gate: DispatchSemaphore? {
        get { lock.withLock { _gate } }
        set { lock.withLock { _gate = newValue } }
    }
    /// Every layout request so far: its view and width.
    var requests: [(view: UInt64, width: Float)] { lock.withLock { _requests } }
    /// Layout calls that have reached the gate (held or released).
    var held: Int { lock.withLock { _held } }

    func answer(_ req: LayoutRequest) -> [MapBlock] {
        let gate: DispatchSemaphore? = lock.withLock {
            _requests.append((req.view, req.w))
            if _gate != nil { _held += 1 }
            return _gate
        }
        gate?.wait()
        return layouts[req.view] ?? []
    }

    /// Wait (2 s at most) until `n` layout calls have reached the gate.
    func waitUntilHeld(_ n: Int) async -> Bool {
        let deadline = ContinuousClock.now + .seconds(2)
        while held < n {
            guard ContinuousClock.now < deadline else { return false }
            try? await Task.sleep(for: .milliseconds(1))
        }
        return true
    }
}

@MainActor
private func model(reduceMotion: Bool = false, script: Script = Script()) async -> (MapViewModel, FakeEngine) {
    let fake = FakeEngine()
    fake.rootViewHandler = { lens in
        switch lens {
        case .type: 10
        case .app: 11
        case .age: 12
        }
    }
    fake.layoutHandler = { req in
        script.answer(req)
    }
    let vm = MapViewModel(engine: EngineClient(engine: fake), reduceMotion: reduceMotion)
    await vm.setCanvasSize(canvasSize)
    return (vm, fake)
}

private func layoutCalls(_ fake: FakeEngine) -> Int {
    fake.calls.filter { $0.method == "layout" }.count
}

/// The canvas point at layout point (x, y).
private func point(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
    CGPoint(x: x + MapGeometry.inset.left, y: y + MapGeometry.inset.top)
}

private func canvasRect(_ b: MapBlock) -> CGRect {
    CGRect(x: CGFloat(b.x) + MapGeometry.inset.left, y: CGFloat(b.y) + MapGeometry.inset.top,
           width: CGFloat(b.w), height: CGFloat(b.h))
}

@Test @MainActor func modelLoadsTheTypeRoot() async {
    let (vm, fake) = await model()
    #expect(vm.blocks.map(\.key) == typeRoot.map(\.key))
    #expect(vm.lens == .type && vm.path.isEmpty)
    let req = fake.calls.filter { $0.method == "layout" }
    #expect(req.count == 1)
    #expect(!req[0].onMain)
}

@Test @MainActor func clickStartsLiftSynchronouslyWithACachedLayout() async {
    let (vm, fake) = await model()
    vm.layoutCache[vm.layoutKey(view: 100, root: false)] = videos
    let before = layoutCalls(fake)
    let click = Task { @MainActor in await vm.click(at: point(100, 100)) }
    #expect(vm.animator.lastTransition == .crossfade)
    // One turn of the main actor: the click runs up to its first suspension.
    await Task.yield()
    #expect(vm.animator.lastTransition == .zoomIn(from: canvasRect(typeRoot[0])))
    #expect(vm.path.map(\.name) == ["Videos"])
    #expect(vm.blocks.map(\.key) == videos.map(\.key))
    await click.value
    #expect(layoutCalls(fake) == before)
}

@Test @MainActor func clickWithACacheMissStillLiftsThenLoads() async {
    let script = Script()
    let (vm, fake) = await model(script: script)
    script.gate = DispatchSemaphore(value: 0)
    let click = Task { @MainActor in await vm.click(at: point(100, 100)) }
    await Task.yield()
    // The lift has started; the layout is still being fetched.
    #expect(vm.animator.liftedKey == 1001)
    #expect(vm.animator.lastTransition == .crossfade)
    #expect(vm.path.isEmpty)
    script.gate?.signal()
    await click.value
    #expect(vm.animator.lastTransition == .zoomIn(from: canvasRect(typeRoot[0])))
    #expect(vm.path.map(\.view) == [100])
    #expect(layoutCalls(fake) == 2)
    // Cached now: going back and in again doesn't call the engine.
    script.gate = nil
    await vm.back()
    await vm.click(at: point(100, 100))
    #expect(layoutCalls(fake) == 2)
}

@Test @MainActor func aResizeDuringAZoomNeverShowsTheParentUnderTheChild() async {
    let script = Script()
    let (vm, fake) = await model(script: script)
    script.gate = DispatchSemaphore(value: 0)
    // The zoom's layout is held in the engine; then the window is resized,
    // whose layout of the root queues behind it. Either may reach the main
    // actor first once both are released.
    let zoom = Task { @MainActor in await vm.zoom(into: typeRoot[0]) }
    guard await script.waitUntilHeld(1) else {
        Issue.record("the zoom's layout never reached the engine")
        script.gate?.signal()
        return
    }
    let wider = CGSize(width: canvasSize.width + 200, height: canvasSize.height)
    let resize = Task { @MainActor in await vm.setCanvasSize(wider) }
    // The resize has begun (it sets the size before its layout).
    for _ in 0..<100 where vm.canvasSize != wider { await Task.yield() }
    #expect(vm.canvasSize == wider)
    let gate = script.gate
    script.gate = nil
    gate?.signal()
    await zoom.value
    await resize.value
    // The child level shows, with its own blocks, laid out again at the
    // new size; the root's late layout was dropped.
    #expect(vm.path.map(\.view) == [100])
    #expect(vm.blocks.map(\.key) == videos.map(\.key))
    #expect(fake.calls.filter { $0.method == "layout" }.count == 4, "\(script.requests)")
    let widerWidth = Float(MapGeometry.layoutSize(canvas: wider).width.rounded())
    #expect(script.requests.last.map { [$0.view == 100, $0.width == widerWidth] } == [true, true])
}

/// The resize lands while the zoom's layout is in flight and finishes
/// first (its root layout is cached, so it never waits): the child level
/// that arrives afterwards was laid out at the old size and is laid out
/// again at the new one.
@Test @MainActor func aZoomFetchedBeforeAResizeIsLaidOutAgainAtTheNewSize() async {
    let script = Script()
    let (vm, _) = await model(script: script)
    let wider = CGSize(width: canvasSize.width + 200, height: canvasSize.height)
    // Both root sizes cached.
    await vm.setCanvasSize(wider)
    await vm.setCanvasSize(canvasSize)
    script.gate = DispatchSemaphore(value: 0)
    let zoom = Task { @MainActor in await vm.zoom(into: typeRoot[0]) }
    guard await script.waitUntilHeld(1) else {
        Issue.record("the zoom's layout never reached the engine")
        script.gate?.signal()
        return
    }
    await vm.setCanvasSize(wider)
    let gate = script.gate
    script.gate = nil
    gate?.signal()
    await zoom.value
    #expect(vm.path.map(\.view) == [100])
    #expect(vm.blocks.map(\.key) == videos.map(\.key))
    let widerWidth = Float(MapGeometry.layoutSize(canvas: wider).width.rounded())
    let childWidths = script.requests.filter { $0.view == 100 }.map(\.width)
    #expect(childWidths.last == widerWidth, "\(childWidths)")
}

@Test @MainActor func zoomOutReturnsTheBlockToItsOriginalRect() async {
    let (vm, _) = await model()
    let before = vm.renderBlocks(at: MapAnimator.now() + 10).first { $0.key == 1001 }!.rect
    await vm.zoom(into: typeRoot[0])
    #expect(vm.path.count == 1)
    await vm.back()
    #expect(vm.path.isEmpty)
    #expect(vm.animator.lastTransition == .zoomOut(to: before))
    let settled = vm.renderBlocks(at: MapAnimator.now() + 10)
    #expect(settled.first { $0.key == 1001 }!.rect == before)
    #expect(settled.count == typeRoot.count)
    #expect(settled.allSatisfy { $0.isAtRest })
}

@Test @MainActor func reduceMotionCrossfadesIn150ms() async {
    let (vm, _) = await model(reduceMotion: true)
    await vm.zoom(into: typeRoot[0])
    // Read after the zoom: under load the layout call may take a while,
    // and the crossfade starts when it returns.
    let t0 = MapAnimator.now()
    #expect(vm.animator.lastTransition == .crossfade)
    let mid = vm.renderBlocks(at: t0 + 0.075)
    // Opacity only: every block sits at its own rect, unscaled.
    let incoming = mid.filter { b in videos.contains { $0.key == b.key } }
    #expect(incoming.count == 2)
    #expect(incoming.allSatisfy { $0.opacity > 0 && $0.opacity < 1 && $0.scale == 1 })
    for b in incoming {
        #expect(b.rect == canvasRect(videos.first { $0.key == b.key }!))
    }
    let end = MapAnimator.now() + 0.16
    #expect(vm.animator.isSettled(at: end))
    #expect(Set(vm.renderBlocks(at: end).map(\.key)) == Set(videos.map(\.key)))
}

@Test @MainActor func lensSwitchMorphsSharedKeys() async {
    let (vm, _) = await model()
    vm.setColorMode(.age)
    await vm.setLens(.app)
    let t0 = MapAnimator.now()
    #expect(vm.lens == .app)
    #expect(vm.colorMode == .type)
    #expect(vm.animator.lastTransition == .move)
    let mid = vm.renderBlocks(at: t0 + 0.1)
    // Free (key 1) is in both: it moves from its Type rect to its App rect.
    let free = mid.last { $0.key == 1 }!.rect
    #expect(free.minX < canvasRect(typeRoot[3]).minX && free.minX > canvasRect(appRoot[1]).minX)
    // The rest crossfade in place.
    let you = mid.last { $0.key == 300 }!
    #expect(you.rect == canvasRect(appRoot[0]) && you.opacity > 0 && you.opacity < 1)
    let gone = mid.last { $0.key == 1001 }!
    #expect(gone.opacity < 1)
    // Not inside a level.
    await vm.zoom(into: appRoot[0])
    let path = vm.path
    await vm.setLens(.type)
    #expect(vm.lens == .app && vm.path == path)
}

@Test func breadcrumbDisambiguatesSameNames() {
    let crumbs = [
        Crumb(view: 101, key: 101, name: "Developer", context: nil, rect: .zero),
        Crumb(view: 200, key: 200, name: "Xcode", context: "~/Library", rect: .zero),
        Crumb(view: 201, key: 201, name: "Xcode", context: "~/Library/Developer", rect: .zero),
        Crumb(view: 202, key: 202, name: "2026", context: nil, rect: .zero),
        Crumb(view: 203, key: 203, name: "2026", context: nil, rect: .zero),
    ]
    #expect(Breadcrumbs.titles(root: "Macintosh HD", path: crumbs)
        == ["Macintosh HD", "Developer", "Xcode", "Xcode · Developer", "2026", "2026"])
    #expect(Breadcrumbs.titles(root: "Macintosh HD", path: []) == ["Macintosh HD"])
    let root = [Crumb(view: 1, key: 1, name: "Macintosh HD", context: "/Volumes", rect: .zero)]
    #expect(Breadcrumbs.titles(root: "Macintosh HD", path: root) == ["Macintosh HD", "Macintosh HD · Volumes"])
}

@Test func colorModeMapsAgeAndSafety() {
    let b = mapBlock(7, 0, 0, 200, 200, category: 3, tone: 1, age: 4, safety: 2)
    #expect(MapPaint.paint(for: b, mode: .type, ageRoot: false) == .category(.photos, tone: 1))
    #expect(MapPaint.paint(for: b, mode: .age, ageRoot: false) == .age(4))
    #expect(MapPaint.paint(for: b, mode: .safety, ageRoot: false) == .safety(.review))
    // The Age lens's root always shows age colours.
    #expect(MapPaint.paint(for: b, mode: .type, ageRoot: true) == .age(4))
    #expect(MapPaint.paint(for: b, mode: .safety, ageRoot: true) == .age(4))
    // Free stays hatched in every mode.
    let free = mapBlock(1, 0, 0, 100, 100, kind: .free, category: 0)
    for mode in ColorMode.allCases {
        #expect(MapPaint.paint(for: free, mode: mode, ageRoot: false) == .hatched)
    }
    // The fills are the palette's.
    for theme in ThemeID.allCases {
        func fill(_ p: BlockPaint) -> RGBA {
            MapRenderer.style(for: RenderBlock(key: 1, rect: .zero, name: "", sizeText: "", paint: p), theme: theme).fill
        }
        #expect(fill(.age(4)) == Palette.age(4, theme: theme).fill)
        #expect(fill(.safety(.review)) == Palette.safety(.review, theme: theme).fill)
        #expect(fill(.category(.photos, tone: 1)) == Palette.fill(.photos, tone: 1, theme: theme))
    }
    #expect(ColorMode.allCases.map(\.title) == ["Type", "Age", "Safety"])
    #expect(ColorMode.allCases.map(\.subtitle)
        == ["What the files are", "Darker means untouched longer", "Safe, review, managed or protected"])
}

@Test @MainActor func colorModeRepaintsWithoutMoving() async {
    let (vm, _) = await model()
    vm.setColorMode(.safety)
    let f = vm.renderBlocks(at: MapAnimator.now() + 5)
    #expect(f.first { $0.key == 1001 }!.paint == .safety(nil))
    #expect(f.first { $0.key == 1001 }!.rect == canvasRect(typeRoot[0]))
}

@Test @MainActor func backIsDisabledAtTheRoot() async {
    let (vm, _) = await model()
    #expect(!vm.canGoBack)
    await vm.back()
    #expect(vm.path.isEmpty)
    await vm.zoom(into: typeRoot[0])
    #expect(vm.canGoBack)
    await vm.go(toCrumb: 0)
    #expect(!vm.canGoBack)
    // Free doesn't zoom.
    await vm.click(at: point(950, 300))
    #expect(vm.path.isEmpty)
}

@Test @MainActor func hoverHighlightsTheBlockUnderThePointer() async {
    let (vm, _) = await model()
    vm.hover(at: point(100, 100))
    #expect(vm.hoveredBlock?.key == 1001)
    let f = vm.renderBlocks(at: MapAnimator.now() + 5)
    #expect(f.first { $0.key == 1001 }!.hovered)
    #expect(!f.first { $0.key == 1002 }!.hovered)
    vm.hover(at: CGPoint(x: -50, y: -50))
    #expect(vm.hovered == nil)
    vm.hover(at: point(600, 100))
    vm.endHover()
    #expect(vm.hovered == nil)
}

extension PerfBudgetTests {
    @Test @MainActor func hoverHandlerUnder1msWith2000Blocks() async {
        let script = Script()
        let many = MapFixtures.blocks2000(size: CGSize(width: 1000, height: 700)).enumerated().map { i, r in
            mapBlock(UInt64(10_000 + i), Float(r.rect.minX - 4), Float(r.rect.minY - 4), Float(r.rect.width + 8),
                     Float(r.rect.height + 8))
        }
        script.layouts[10] = many
        let (vm, _) = await model(script: script)
        #expect(vm.blocks.count == 2_000)
        var rng = SplitMix64(state: 28)
        func randomPoint() -> CGPoint { point(.random(in: 0..<1000, using: &rng), .random(in: 0..<700, using: &rng)) }
        let p95 = Perf.p95(runs: 200, attempts: 3, budget: .milliseconds(1)) { vm.hover(at: randomPoint()) }
        print("hover p95: \(p95)")
        #expect(p95 < .milliseconds(1))
    }
}

/// Visual check: the toolbar at the root and inside a level, the Arrange
/// menu, and frames of a zoom on the fixture's real map, light and dark.
@Test @MainActor func rendersTheToolbarAndAZoom() async throws {
    let data = TestDirs.temp()
    defer { TestDirs.remove(data) }
    let (client, disk) = try await MapFixtures.scanFixture(data: data)
    let vm = MapViewModel(engine: client, reduceMotion: false)
    vm.disk = disk
    await vm.setCanvasSize(canvasSize)
    #expect(vm.blocks.contains { $0.name == "Videos" })
    for theme in ThemeID.allCases {
        let appearance: NSAppearance.Name = theme == .light ? .aqua : .darkAqua
        _ = try Offscreen.render(ToolbarView(map: vm).frame(width: 1000)
            .overlay(alignment: .bottom) { ScanProgressLine(progress: 0.42) }.background(Tokens.sheet),
                                 size: CGSize(width: 1000, height: 56), appearance: appearance,
                                 savingAs: "toolbar-root-\(theme)")
        _ = try Offscreen.render(ArrangeMenuContent(selected: .age) { _ in }.background(Tokens.pop),
                                 size: CGSize(width: 260, height: 210), appearance: appearance,
                                 savingAs: "arrange-menu-\(theme)")
    }
    let videos = try #require(vm.blocks.first { $0.name == "Videos" })
    let t0 = MapAnimator.now()
    await vm.zoom(into: videos)
    #expect(vm.path.map(\.name) == ["Videos"])
    let full = CGSize(width: canvasSize.width, height: canvasSize.height)
    for (i, dt) in [0.04, 0.2, 0.45, 0.6, 2.0].enumerated() {
        let ctx = MapFixtures.bitmap(full, scale: 1, sheet: .light)
        MapRenderer.draw(vm.renderBlocks(at: t0 + dt), in: ctx, theme: .light, size: full, scale: 1)
        let rep = NSBitmapImageRep(cgImage: ctx.makeImage()!)
        let out = TestDirs.buildDir.appending(path: "renders/zoom-\(i)-\(Int(dt * 1000))ms.png")
        try rep.representation(using: .png, properties: [:])?.write(to: out)
    }
    for theme in ThemeID.allCases {
        _ = try Offscreen.render(ToolbarView(map: vm).frame(width: 1000).background(Tokens.sheet),
                                 size: CGSize(width: 1000, height: 56),
                                 appearance: theme == .light ? .aqua : .darkAqua, savingAs: "toolbar-level-\(theme)")
    }
}

/// Hand check bug 2: after a trash the levels on the path report their new
/// size (the gallery header's "{size} · {n} items in {name}" and the
/// inspector's level header read the last crumb's block).
@Test @MainActor func indexChangedRefreshesThePathsSizes() async {
    let (vm, fake) = await model()
    await vm.zoom(into: typeRoot[0])
    await vm.zoom(into: videos[0])
    #expect(vm.path.map(\.view) == [100, 500])
    fake.inspectHandler = { view in
        Detail(view: view, node: nil, title: "", path: "", bytes: view == 100 ? 4_000 : 1_500, reclaimable: 0,
               percentOfDisk: 0, items: view == 100 ? 9 : 1, category: 1, safety: 0, safetyLine: "", inside: [],
               biggest: [], ageHistogram: [], showAge: false, canTrash: true, trashBlock: nil,
               protectsOnlyItself: false)
    }
    await vm.indexChanged()
    #expect(vm.path.map { $0.block?.bytes } == [4_000, 1_500])
    #expect(vm.path.map(\.name) == ["Videos", "Screen recordings"])
}

private func folderRow(_ name: String, view: UInt64, category: UInt8 = 1) -> ChildRow {
    ChildRow(view: view, node: nil, name: name, context: nil, bytes: 1_000, reclaimable: 0, items: 1, modified: 0,
             category: category, safety: 0, isDir: true, hasChildren: true, locked: false, lockReason: nil)
}

/// Hand check bug 4: Return on a row nested under an expanded one (Videos ›
/// Final Cut libraries in the root list) opens it under its parent: the
/// breadcrumbs read "Macintosh HD › Videos › Final Cut libraries" and ⌘[
/// goes back to Videos.
@Test @MainActor func openingANestedListRowKeepsItsParentOnThePath() async {
    let script = Script()
    script.layouts[600] = [mapBlock(700, 0, 0, 1000, 700, name: "Project.fcpbundle")]
    let (vm, fake) = await model(script: script)
    fake.childrenHandler = { _ in ChildPage(total: 1, rows: [], opensFiles: false) }
    await vm.open(row: folderRow("Final Cut libraries", view: 600), under: folderRow("Videos", view: 100))
    #expect(vm.path.map(\.name) == ["Videos", "Final Cut libraries"])
    #expect(vm.path.map(\.view) == [100, 600])
    // The Type root's category keeps its block key (1000 + category).
    #expect(vm.path.first?.key == 1001)
    #expect(vm.blocks.map(\.key) == [700])
    await vm.back()
    #expect(vm.path.map(\.view) == [100])
}

/// Hand check bug 11: `-GrainPerfReport`'s relayout is the re-layout the
/// 4 ms budget is for (a level the engine already listed, at a new size or
/// filter); a level's first layout since the index changed, which lists
/// its entries first, is timed apart as a level load.
@Test @MainActor func layoutTimingsTellReLayoutsFromFirstLoads() async {
    let fake = FakeEngine()
    fake.rootViewHandler = { _ in 10 }
    fake.layoutHandler = { req in req.view == 10 ? typeRoot : req.view == 100 ? videos : [] }
    let signposts = Signposts()
    let vm = MapViewModel(engine: EngineClient(engine: fake), reduceMotion: true, signposts: signposts)
    func counts() -> (relayout: Int, load: Int) {
        (signposts.samples(.relayout).count, signposts.samples(.levelLoad).count)
    }
    await vm.setCanvasSize(canvasSize)
    #expect(counts() == (0, 1), "the root's first layout is a level load")
    await vm.setCanvasSize(CGSize(width: canvasSize.width + 40, height: canvasSize.height))
    #expect(counts() == (1, 1), "a new size re-lays out the listed root")
    await vm.zoom(into: typeRoot[0])
    #expect(counts() == (1, 2), "Videos loads")
    await vm.indexChanged()
    #expect(counts() == (1, 3), "after a change the level lists again")
    await vm.setCanvasSize(canvasSize)
    #expect(counts() == (2, 3))
}

/// GUI pass 3: a block with nothing inside (Unattributed, a macOS volume,
/// swap) has a view to inspect but doesn't open: a click, Return or
/// VoiceOver's press leaves the level as it is and asks for no layout,
/// and the inspector locks to it instead.
@Test @MainActor func aBlockWithoutChildrenIsSelectedNotOpened() async {
    let script = Script()
    var unattributed = mapBlock(1017, view: 117, 880, 0, 120, 700, name: "Unattributed", category: 17, tone: 2)
    unattributed.hasChildren = false
    script.layouts[10] = Array(typeRoot.dropLast()) + [unattributed]
    let (vm, fake) = await model(script: script)
    let before = layoutCalls(fake)
    #expect(!unattributed.zooms)
    await vm.click(at: point(900, 300))
    #expect(vm.path.isEmpty)
    #expect(!(await vm.zoom(into: unattributed)))
    await vm.activate(key: 1017)
    for _ in 0..<vm.blocks.count where vm.focusedBlock?.key != 1017 { await vm.handleKey(.right) }
    #expect(vm.focusedBlock?.key == 1017)
    await vm.handleKey(.open)
    #expect(vm.path.isEmpty)
    #expect(layoutCalls(fake) == before)
    // Its accessibility element isn't a button.
    let element = vm.accessibilityElements(capacity: 1_000_000_000_000).first { $0.key == 1017 }
    #expect(element?.isButton == false)
    // The inspector takes the click: it locks to the block and shows it,
    // with no Open.
    let inspector = InspectorModel(engine: EngineClient(engine: fake))
    #expect(inspector.click(unattributed))
    #expect(inspector.isLocked)
    guard case let .detail(header, _) = inspector.content else {
        Issue.record("expected Unattributed's detail")
        return
    }
    #expect(header.name == "Unattributed" && !header.opens)
    #expect(!DetailLayout(header: header, detail: nil).showsOpen)
    // Its right-click menu offers nothing that would open it.
    let actions = ContextMenu.items(for: unattributed).compactMap { item -> ContextAction? in
        if case let .action(a, _, _) = item { return a }
        return nil
    }
    #expect(!actions.contains(.open) && !actions.contains(.showAsList))
}
