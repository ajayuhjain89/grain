import AppKit
import Foundation
import SwiftUI
import Testing
@preconcurrency import GrainFFI
@testable import Grain

/// A UserDefaults of its own, emptied, for one test.
private func freshStore() -> UserDefaults {
    let name = "grain-tests-\(UUID().uuidString)"
    let store = UserDefaults(suiteName: name)!
    store.removePersistentDomain(forName: name)
    return store
}

@Test func specFromChoices() {
    let f = FilterModel()
    #expect(f.spec == MapFixtures.everything)
    f.minBytes = 1_000_000_000
    f.notModifiedMonths = 12
    f.safety = [.safe, .protected]
    f.categories = [.videos, .developer, .unattributed]
    f.hideProtected = true
    let spec = f.spec
    #expect(spec.minBytes == 1_000_000_000)
    #expect(spec.notModifiedMonths == 12)
    // Bit `1 << level`: Safe 1, and Protected 4 brings Managed 3 with it.
    #expect(spec.safetyMask == 1 << 1 | 1 << 3 | 1 << 4)
    // Bit `Category::index`: the discriminant − 1.
    #expect(spec.categoryMask == 1 << 0 | 1 << 1 | 1 << 16)
    #expect(spec.hideProtected)
    f.safety = [.review]
    #expect(f.spec.safetyMask == 1 << 2)
}

@Test func countAndChipTexts() {
    let f = FilterModel()
    #expect(f.count == 0 && !f.isActive && f.chips.isEmpty)
    f.minBytes = 100_000_000
    f.notModifiedMonths = 3
    f.hideProtected = true
    f.categories = [.photos, .videos]
    f.safety = [.protected, .safe]
    #expect(f.count == 7)
    #expect(f.chips.map(\.text) == ["Size ≥ 100 MB", "Not modified in 3 mo", "Hiding system items", "Videos",
                                    "Photos", "Safe", "Protected"])
    f.notModifiedMonths = 12
    #expect(f.chips[1].text == "Not modified in 1 yr")
    f.notModifiedMonths = 24
    #expect(f.chips[1].text == "Not modified in 2 yr")
    f.minBytes = 10_000_000_000
    #expect(f.chips[0].text == "Size ≥ 10 GB")
    // Removing a chip removes its condition only.
    f.remove(.category(.videos))
    f.remove(.age)
    #expect(f.chips.map(\.text) == ["Size ≥ 10 GB", "Hiding system items", "Photos", "Safe", "Protected"])
    #expect(f.count == 5)
}

@Test func clearResets() {
    let store = freshStore()
    let f = FilterModel(store: store)
    f.minBytes = 1_000_000_000
    f.notModifiedMonths = 24
    f.safety = [.review]
    f.categories = [.archives]
    f.hideProtected = true
    #expect(store.data(forKey: FilterModel.key(.root)) != nil)
    f.clear()
    #expect(f.spec == MapFixtures.everything)
    #expect(f.count == 0 && f.safety.isEmpty && f.categories.isEmpty && !f.hideProtected)
    // Nothing is left remembered for the kind.
    #expect(store.data(forKey: FilterModel.key(.root)) == nil)
    #expect(FilterModel(store: store).spec == MapFixtures.everything)
}

@Test func filtersAreRememberedPerLevelKind() {
    let store = freshStore()
    let f = FilterModel(store: store)
    f.minBytes = 1_000_000_000
    f.setLevelKind(.files)
    #expect(f.levelKind == .files)
    #expect(f.count == 0, "a new kind starts empty")
    f.notModifiedMonths = 12
    f.setLevelKind(.folder)
    #expect(f.count == 0)
    f.setLevelKind(.root)
    #expect(f.minBytes == 1_000_000_000 && f.notModifiedMonths == 0)
    #expect(f.spec(for: .files).notModifiedMonths == 12)
    #expect(f.spec(for: .category) == MapFixtures.everything)
    // A new model (the next launch) reads them back.
    let again = FilterModel(store: store)
    #expect(again.levelKind == .root && again.minBytes == 1_000_000_000)
    again.setLevelKind(.files)
    #expect(again.notModifiedMonths == 12 && again.minBytes == 0)
    // Without a store they are remembered in memory.
    let memory = FilterModel()
    memory.categories = [.videos]
    memory.setLevelKind(.category)
    #expect(memory.categories.isEmpty)
    memory.setLevelKind(.root)
    #expect(memory.categories == [.videos])
}

/// The level kinds as the map moves: root, a category below it, a folder,
/// and a level of files.
@Test func levelKindsFollowThePath() {
    func crumb(_ view: UInt64, files: Bool = false) -> Crumb {
        var b = MapBlock(key: view, view: view, node: nil, kind: .item, x: 0, y: 0, w: 1, h: 1, bytes: 1,
                         name: "x", context: nil, category: 1, tone: 0, ageBucket: 0, safety: 0, matches: true,
                         locked: false, opensFiles: false)
        b.opensFiles = files
        return Crumb(view: view, key: view, name: "x", context: nil, rect: .zero, block: b)
    }
    #expect(MapViewModel.levelKind(path: []) == .root)
    #expect(MapViewModel.levelKind(path: [crumb(1)]) == .category)
    #expect(MapViewModel.levelKind(path: [crumb(1), crumb(2)]) == .folder)
    #expect(MapViewModel.levelKind(path: [crumb(1), crumb(2), crumb(3, files: true)]) == .files)
    #expect(MapViewModel.levelKind(path: [crumb(1, files: true)]) == .files)
}

/// Layout requests, recorded on the engine's queue.
private final class Recorder: @unchecked Sendable {
    private let lock = NSLock()
    private var requests: [LayoutRequest] = []
    func add(_ r: LayoutRequest) { lock.withLock { requests.append(r) } }
    var last: LayoutRequest? { lock.withLock { requests.last } }
}

/// Zooming lays the new level out with that level kind's remembered
/// filter, and going back restores the parent's.
@Test @MainActor func zoomUsesTheLevelKindsFilter() async throws {
    let fake = FakeEngine()
    fake.rootViewHandler = { _ in 10 }
    let root = [MapBlock(key: 1001, view: 100, node: nil, kind: .item, x: 0, y: 0, w: 500, h: 400,
                         bytes: 5, name: "Videos", context: nil, category: 1, tone: 0, ageBucket: 0, safety: 0,
                         matches: true, locked: false, opensFiles: false)]
    let recorder = Recorder()
    fake.layoutHandler = { [recorder] req in
        recorder.add(req)
        return req.view == 10 ? root : []
    }
    let filters = FilterModel()
    filters.setLevelKind(.category)
    filters.minBytes = 10_000_000_000
    filters.setLevelKind(.root)
    filters.hideProtected = true
    let vm = MapViewModel(engine: EngineClient(engine: fake), reduceMotion: true, filters: filters)
    await vm.setCanvasSize(CGSize(width: 800, height: 600))
    #expect(recorder.last?.filter.hideProtected == true)
    await vm.zoom(into: root[0])
    #expect(vm.levelKind == .category && filters.levelKind == .category)
    let zoomed = try #require(recorder.last)
    #expect(zoomed.view == 100 && zoomed.filter.minBytes == 10_000_000_000 && !zoomed.filter.hideProtected)
    await vm.back()
    #expect(filters.levelKind == .root && filters.hideProtected && filters.minBytes == 0)
}

/// The real engine over the fixture: a filter keeps every rect and only
/// changes which blocks match (and so which are drawn dimmed).
@Test @MainActor func mapDimsButKeepsRects() async throws {
    let dir = TestDirs.fixture()
    defer { TestDirs.remove(dir) }
    let data = TestDirs.temp()
    defer { TestDirs.remove(data) }
    let (client, _) = try await MapFixtures.scanFixture(root: dir, data: data)
    let vm = MapViewModel(engine: client, reduceMotion: true)
    await vm.setCanvasSize(CGSize(width: 1000, height: 700))
    let before = vm.blocks
    #expect(before.count >= 5)
    #expect(before.allSatisfy { $0.matches })
    // Above the smallest categories' size, below the largest's.
    let sizes = before.filter(\.kind.opens).map(\.bytes).sorted()
    vm.filters.minBytes = sizes[sizes.count / 2]
    await vm.applyFilters()
    let after = vm.blocks
    #expect(after.map(\.key) == before.map(\.key))
    for (a, b) in zip(after, before) {
        #expect(a.x == b.x && a.y == b.y && a.w == b.w && a.h == b.h, "\(a.name) moved")
    }
    #expect(after.contains { !$0.matches } && after.contains { $0.matches && $0.kind.opens })
    for b in after where b.kind == .item {
        #expect(b.matches == (b.bytes >= sizes[sizes.count / 2]), "\(b.name)")
    }
    // Drawn: the non-matching ones dimmed, at their old rects.
    let frame = vm.renderBlocks(at: MapAnimator.now() + 10)
    for b in after where b.kind.opens {
        let drawn = try #require(frame.first { $0.key == b.key })
        #expect(drawn.dimmed == !b.matches)
    }
    // A category filter dims the others the same way; clearing undims.
    vm.filters.clear()
    vm.filters.categories = [.videos]
    await vm.applyFilters()
    #expect(vm.blocks.map(\.key) == before.map(\.key))
    for b in vm.blocks where b.kind == .item {
        #expect(b.matches == (b.category == GrainCategory.videos.rawValue), "\(b.name)")
    }
    vm.filters.clear()
    await vm.applyFilters()
    #expect(vm.blocks.allSatisfy { $0.matches })
}

/// Visual check: the toolbar with an active filter (badge), the popover,
/// the chips, and the fixture's map dimmed by the filter, light and dark.
@Test @MainActor func rendersTheFilterUI() async throws {
    let dir = TestDirs.fixture()
    defer { TestDirs.remove(dir) }
    let data = TestDirs.temp()
    defer { TestDirs.remove(data) }
    let (client, disk) = try await MapFixtures.scanFixture(root: dir, data: data)
    let canvas = CGSize(width: 1000, height: 640)
    let vm = MapViewModel(engine: client, reduceMotion: true)
    vm.disk = disk
    await vm.setCanvasSize(canvas)
    vm.filters.minBytes = 1_000_000_000
    vm.filters.notModifiedMonths = 12
    vm.filters.safety = [.safe]
    vm.filters.categories = [.videos]
    vm.filters.hideProtected = true
    await vm.applyFilters()
    for theme in ThemeID.allCases {
        let appearance: NSAppearance.Name = theme == .light ? .aqua : .darkAqua
        _ = try Offscreen.render(VStack(alignment: .leading, spacing: 0) {
            ToolbarView(map: vm).frame(width: 1000)
            FilterChips(model: vm.filters, dimsInPlace: true)
                .padding(EdgeInsets(top: 0, leading: 16, bottom: 6, trailing: 16))
            Spacer(minLength: 0)
        }.background(Tokens.sheet), size: CGSize(width: 1000, height: 96), appearance: appearance,
        savingAs: "filter-toolbar-\(theme)")
        _ = try Offscreen.render(FilterPopover(model: vm.filters, present: vm.presentCategories)
            .background(Tokens.pop), size: CGSize(width: 280, height: 380), appearance: appearance,
            savingAs: "filter-popover-\(theme)")
        let ctx = MapFixtures.bitmap(canvas, sheet: theme)
        MapRenderer.draw(vm.renderBlocks(at: MapAnimator.now() + 10), in: ctx, theme: theme, size: canvas)
        let rep = NSBitmapImageRep(cgImage: ctx.makeImage()!)
        let out = TestDirs.buildDir.appending(path: "renders/filter-map-\(theme).png")
        try rep.representation(using: .png, properties: [:])?.write(to: out)
    }
}
