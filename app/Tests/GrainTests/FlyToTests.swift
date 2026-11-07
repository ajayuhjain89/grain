import Foundation
import Testing
@preconcurrency import GrainFFI
@testable import Grain

private let canvas = CGSize(width: 1000 + MapGeometry.inset.left + MapGeometry.inset.right,
                            height: 700 + MapGeometry.inset.top + MapGeometry.inset.bottom)
private let file = NodeRef(generation: 1, id: 42)
private let fileKey: UInt64 = 900_042

/// A block for the file the fly-to looks for.
private func fileBlock(_ x: Float, _ y: Float, _ w: Float, _ h: Float) -> MapBlock {
    var b = mapBlock(fileKey, view: 0, x, y, w, h, name: "clip.mov")
    b.node = file
    return b
}

/// A map over `layouts` (view → blocks) whose Type root is view 10.
@MainActor
private func map(_ layouts: [UInt64: [MapBlock]], path: [UInt64], more: Set<[UInt64]> = [],
                 reduceMotion: Bool = false) async -> (MapViewModel, FakeEngine) {
    let fake = FakeEngine()
    fake.rootViewHandler = { lens in lens == .type ? 10 : 11 }
    fake.layoutHandler = { req in layouts[req.view] ?? [] }
    fake.pathToHandler = { node in node == file ? path : [] }
    fake.moreContainsHandler = { m, v in more.contains([m, v]) }
    let vm = MapViewModel(engine: EngineClient(engine: fake), reduceMotion: reduceMotion)
    await vm.setCanvasSize(canvas)
    return (vm, fake)
}

private let levels: [UInt64: [MapBlock]] = [
    10: [mapBlock(1001, view: 100, 0, 0, 600, 700, name: "Videos"),
         mapBlock(1, view: 1, 600, 0, 400, 700, name: "Free", kind: .free, category: 0)],
    100: [mapBlock(200, 0, 0, 1000, 400, name: "Screen recordings"), mapBlock(201, 0, 400, 1000, 300)],
    200: [mapBlock(300, 0, 0, 500, 700, name: "2025"), mapBlock(301, 500, 0, 500, 700)],
    300: [mapBlock(400, 0, 0, 700, 700), fileBlock(700, 0, 300, 700)],
]

@Test @MainActor func flyToZoomsEachLevelThenPulses() async {
    let (vm, _) = await map(levels, path: [10, 100, 200, 300])
    var steps: [FlyTo.Step] = []
    await FlyTo.run(to: file, on: vm, step: .zero) { steps.append($0) }
    #expect(steps == [.zoom(view: 100), .zoom(view: 200), .zoom(view: 300), .pulse(key: fileKey, node: nil)])
    #expect(vm.path.map(\.view) == [100, 200, 300])
    #expect(vm.pulse?.key == fileKey)
    // Each level zoomed in, at the fly-to's pace; the pace is put back.
    if case .zoomIn = vm.animator.lastTransition {} else { Issue.record("expected a zoom in") }
    #expect(vm.animator.pace == 1)
    #expect(MapAnimator.flyPace * Motion.zoom.response == Motion.flyStep)
    // The pulse rings the block in the frames that follow.
    let start = vm.pulse!.start
    #expect(vm.renderBlocks(at: start + 0.5).first { $0.key == fileKey }?.pulse != nil)
    #expect(vm.renderBlocks(at: start + MapViewModel.Pulse.duration + 0.1).first { $0.key == fileKey }?.pulse == nil)

    // From part of the way down, it carries on from there.
    await vm.go(toCrumb: 1)
    #expect(vm.path.map(\.view) == [100])
    steps = []
    await FlyTo.run(to: file, on: vm, step: .zero) { steps.append($0) }
    #expect(steps == [.zoom(view: 200), .zoom(view: 300), .pulse(key: fileKey, node: nil)])
}

@Test @MainActor func flyToGoesThroughAMoreBlock() async {
    // Videos sits inside the root's "3 more" block.
    let layouts: [UInt64: [MapBlock]] = [
        10: [mapBlock(1003, view: 102, 0, 0, 800, 700, name: "Photos"),
             mapBlock(150, view: 150, 800, 0, 200, 700, name: "3 more", kind: .more(count: 3))],
        150: [mapBlock(1001, view: 100, 0, 0, 1000, 700, name: "Videos")],
        100: [mapBlock(5, 0, 0, 500, 700), fileBlock(500, 0, 500, 700)],
    ]
    let (vm, fake) = await map(layouts, path: [10, 100], more: [[150, 100]])
    var steps: [FlyTo.Step] = []
    await FlyTo.run(to: file, on: vm, step: .zero) { steps.append($0) }
    #expect(steps == [.zoom(view: 150), .zoom(view: 100), .pulse(key: fileKey, node: nil)])
    #expect(vm.path.map(\.view) == [150, 100])
    #expect(fake.calls.contains { $0.method == "moreContains" && !$0.onMain })
}

/// Hand check bug 8: the level that lists the file folded it into its
/// "84 more" block; the fly-to zooms through that block and ends on the
/// file with the pulse.
@Test @MainActor func flyToEndsOnAFileFoldedIntoAMoreBlock() async {
    let layouts: [UInt64: [MapBlock]] = [
        10: [mapBlock(1001, view: 100, 0, 0, 600, 700, name: "Videos"),
             mapBlock(1, view: 1, 600, 0, 400, 700, name: "Free", kind: .free, category: 0)],
        100: [mapBlock(5, 0, 0, 800, 700, name: "Big folder"),
              mapBlock(160, view: 160, 800, 0, 200, 700, name: "84 more", kind: .more(count: 84))],
        160: [mapBlock(6, 0, 0, 500, 700), fileBlock(500, 0, 500, 700)],
    ]
    let (vm, fake) = await map(layouts, path: [10, 100])
    fake.moreContainsNodeHandler = { more, node in more == 160 && node == file }
    var steps: [FlyTo.Step] = []
    await FlyTo.run(to: file, on: vm, step: .zero) { steps.append($0) }
    #expect(steps == [.zoom(view: 100), .zoom(view: 160), .pulse(key: fileKey, node: nil)])
    #expect(vm.path.map(\.view) == [100, 160])
    #expect(vm.pulse?.key == fileKey)
    #expect(fake.calls.contains { $0.method == "moreContainsNode" && !$0.onMain })
}

@Test @MainActor func flyToUnderReduceMotionCrossfadesOnce() async {
    let (vm, _) = await map(levels, path: [10, 100, 200, 300], reduceMotion: true)
    var shown = 0
    vm.onShow = { _ in shown += 1 }
    var steps: [FlyTo.Step] = []
    await FlyTo.run(to: file, on: vm, step: .seconds(5)) { steps.append($0) }
    #expect(steps.last == .pulse(key: fileKey, node: nil))
    #expect(vm.path.map(\.view) == [100, 200, 300])
    // One crossfade straight to the last level (and no 5 s steps).
    #expect(shown == 1)
    #expect(vm.animator.lastTransition == .crossfade)
}

@Test @MainActor func flyToAFileOfAGalleryPulsesItsCard() async {
    var layouts = levels
    layouts[200] = [mapBlock(300, 0, 0, 1000, 700, name: "2025")]
    layouts[200]![0].opensFiles = true
    let (vm, _) = await map(layouts, path: [10, 100, 200, 300])
    var steps: [FlyTo.Step] = []
    await FlyTo.run(to: file, on: vm, step: .zero) { steps.append($0) }
    #expect(vm.levelKind == .files)
    #expect(steps.last == .pulse(key: fileKey, node: file))
    #expect(vm.pulse?.node == file)
}

@Test @MainActor func searchThenFlyToWithTheRealEngine() async throws {
    let data = TestDirs.temp()
    defer { TestDirs.remove(data) }
    let (client, _) = try await MapFixtures.scanFixture(data: data)
    let vm = MapViewModel(engine: client, reduceMotion: true)
    await vm.setCanvasSize(canvas)
    let search = SearchModel(engine: client)
    search.query = "screen"
    // The name index builds after the scan; the model asks again until
    // it is ready.
    let deadline = ContinuousClock.now + .seconds(20)
    while (!search.ready || !search.rows.contains { $0.group == .folder }) && ContinuousClock.now < deadline {
        await search.pending?.value
        try await Task.sleep(for: .milliseconds(50))
    }
    let folder = try #require(search.rows.first { $0.group == .folder })
    let node = try #require(folder.node)
    await FlyTo.run(to: node, on: vm, step: .zero)
    // The map is at the level that lists the folder, its block ringed.
    let chain = try await client.pathTo(node: node)
    #expect(vm.path.map(\.view).filter(chain.contains) == Array(chain.dropFirst()))
    let block = try #require(vm.blocks.first { $0.node == node })
    #expect(block.name == folder.name)
    #expect(vm.pulse?.key == block.key)
}
