import AppKit
import Foundation
import Testing
@preconcurrency import GrainFFI
@testable import Grain

/// The spec's performance targets that apply to milestone 2 (spec §5,
/// design §21; Task 41). Each asserts a `ContinuousClock` p95. They are
/// budgets, so they live in `PerfBudgetTests` (run alone and optimized by
/// `make perf`; `make test-swift FILTER=PerfTests` runs them alone too).
/// The "real" ones need M1's real snapshot of this Mac (2.66M nodes, in
/// ~/Library/Application Support/Grain/snapshots) and run only with
/// `GRAIN_PERF_REAL=1`; they only ever read it.
extension PerfBudgetTests {
    @Suite(.serialized) struct PerfTests {}
}

private let real = ProcessInfo.processInfo.environment["GRAIN_PERF_REAL"] == "1"
private let realOnly = ConditionTrait.enabled(
    if: real, "needs M1's real snapshot: run with GRAIN_PERF_REAL=1 (it reads ~/Library/Application Support/Grain)")

/// M1's 49 search bench queries (`grain bench`'s `keystrokes()`): every
/// prefix of four typed queries, then eleven whole ones.
let benchQueries: [String] = {
    let typed = ["f0123456.bin", "d03/d17/f01", "0042", "bin ext:bin"]
    let whole = [">1mb", ">3mb ext:bin", "ext:bin", "kind:other", "kind:caches", "older:1y", "f00 >2mb", "zzz",
                 "f9999999", "/d01/", "d31/"]
    return typed.flatMap { q in q.indices.map { String(q[...$0]) } } + whole
}()

/// The real snapshot loaded once per process, read-only (`nil` without one).
@MainActor
private enum RealSnapshot {
    private static var loaded: Task<(EngineClient, DiskInfo)?, any Error>?

    static func client() async throws -> (EngineClient, DiskInfo)? {
        if let loaded { return try await loaded.value }
        let task = Task { () throws -> (EngineClient, DiskInfo)? in
            let client = try EngineClient(config: EngineConfig(dataDir: nil, fixtureRoot: nil))
            guard let info = try await client.loadSnapshot() else { return nil }
            return (client, info.disk)
        }
        loaded = task
        return try await task.value
    }
}

/// Wait until the engine's search index is built (it builds in the
/// background after a scan or a load; before, every search answers "not
/// ready" with no hits).
private func searchReady(_ client: EngineClient) async throws {
    for _ in 0..<1_200 {
        if try await client.search(query: "a", limit: 1, within: nil).ready { return }
        try await Task.sleep(for: .milliseconds(50))
    }
    Issue.record("the search index wasn't ready after 60 s")
}

private func ms(_ d: Duration) -> Double {
    let (s, atto) = d.components
    return Double(s) * 1000 + Double(atto) / 1e15
}

extension PerfBudgetTests.PerfTests {
    // MARK: - launch

    /// Launch to usable with the snapshot: `AppModel.launch()` with the real
    /// engine up to the first draw of the root layout into a 1024 × 700
    /// bitmap; the median of 3 under 3 s.
    @Test(realOnly) @MainActor func launchToUsableWithRealSnapshot() async throws {
        let canvas = CGSize(width: 1024, height: 700)
        var runs: [Duration] = []
        for _ in 0..<3 {
            let clock = ContinuousClock()
            let start = clock.now
            let app = AppModel(launchArgs: LaunchArgs([:], release: false), settings: .scratch())
            await app.launch()
            #expect(app.phase == .ready)
            let engine = try #require(app.engine)
            let map = MapViewModel(engine: engine, reduceMotion: true)
            map.disk = app.disk
            await map.setCanvasSize(canvas)
            let bitmap = MapFixtures.bitmap(canvas)
            let record = MapRenderer.draw(map.renderBlocks(at: MapAnimator.now() + 1), in: bitmap, theme: .light,
                                          size: canvas)
            runs.append(clock.now - start)
            #expect(!record.labels.isEmpty)
        }
        let median = runs.sorted()[1]
        print("perf launch (real) median: \(ms(median)) ms of \(runs.map(ms))")
        #expect(median < .seconds(3))
    }

    // MARK: - hover

    /// A hover: the hit-test, `MapViewModel.hover` and one draw of 2,000
    /// blocks; p95 of 200 under 8 ms.
    @Test @MainActor func hoverP95() async {
        let size = CGSize(width: 1000, height: 700)
        let many = MapFixtures.blocks2000(size: size).enumerated().map { i, r in
            mapBlock(UInt64(10_000 + i), Float(r.rect.minX - 4), Float(r.rect.minY - 4), Float(r.rect.width + 8),
                     Float(r.rect.height + 8), name: r.name, category: UInt8(i % 14 + 1), tone: UInt8(i % 3))
        }
        let fake = FakeEngine()
        fake.rootViewHandler = { _ in 10 }
        fake.layoutHandler = { _ in many }
        let vm = MapViewModel(engine: EngineClient(engine: fake), reduceMotion: true)
        let canvas = CGSize(width: size.width + MapGeometry.inset.left + MapGeometry.inset.right,
                            height: size.height + MapGeometry.inset.top + MapGeometry.inset.bottom)
        await vm.setCanvasSize(canvas)
        #expect(vm.blocks.count == 2_000)
        let bitmap = MapFixtures.bitmap(canvas)
        let later = MapAnimator.now() + 5
        var rng = SplitMix64(state: 41)
        let p95 = Perf.p95(runs: 200, attempts: 3, budget: .milliseconds(8)) {
            let p = CGPoint(x: .random(in: 20..<1020, using: &rng), y: .random(in: 6..<706, using: &rng))
            vm.hover(at: p)
            MapRenderer.draw(vm.renderBlocks(at: later), in: bitmap, theme: .light, size: canvas)
        }
        print("perf hover p95: \(ms(p95)) ms")
        #expect(p95 < .milliseconds(8))
    }

    // MARK: - zoom start

    /// A map over a fake engine: a root of `n` blocks, each opening a level
    /// of 12 (cached unless `gate`).
    @MainActor private func zoomModel(gate: Gate? = nil) async -> MapViewModel {
        let root: [MapBlock] = (0..<6).map { i in
            let x = Float(i % 3) * 330, y = Float(i / 3) * 350
            return mapBlock(UInt64(100 + i), x, y, 330, 350)
        }
        let child: [MapBlock] = (0..<12).map { i in
            let x = Float(i % 4) * 250, y = Float(i / 4) * 233
            return mapBlock(UInt64(1_000 + i), x, y, 250, 233)
        }
        let fake = FakeEngine()
        fake.rootViewHandler = { _ in 10 }
        fake.layoutHandler = { req in
            if req.view == 10 { return root }
            gate?.wait()
            return child
        }
        let vm = MapViewModel(engine: EngineClient(engine: fake), reduceMotion: false)
        await vm.setCanvasSize(CGSize(width: 1040, height: 726))
        return vm
    }

    /// From a click to the zoom's first target, with the level's layout
    /// cached: p95 of 100 under 16 ms.
    @Test @MainActor func zoomStartP95() async {
        let vm = await zoomModel()
        // Every level's layout cached, as the engine's prefetch and the
        // view model's cache leave them.
        for b in vm.blocks {
            await vm.zoom(into: b)
            await vm.back()
        }
        let points = vm.blocks.map { vm.canvasRect($0) }.map { CGPoint(x: $0.midX, y: $0.midY) }
        var samples: [Duration] = []
        let clock = ContinuousClock()
        for i in 0..<100 {
            let start = clock.now
            await vm.click(at: points[i % points.count])
            samples.append(clock.now - start)
            #expect(vm.path.count == 1)
            await vm.back()
        }
        let p95 = Perf.p95(of: samples)
        print("perf zoom start p95: \(ms(p95)) ms")
        #expect(p95 < .milliseconds(16))
    }

    /// On a cache miss the lift still starts at once (the layout follows):
    /// p95 of 30 under 16 ms from the click to the lift.
    @Test @MainActor func zoomStartOnCacheMissStillLiftsFast() async {
        let gate = Gate()
        let vm = await zoomModel(gate: gate)
        let target = vm.blocks[0]
        let p = CGPoint(x: vm.canvasRect(target).midX, y: vm.canvasRect(target).midY)
        var samples: [Duration] = []
        let clock = ContinuousClock()
        for _ in 0..<30 {
            vm.layoutCache.removeAll()
            gate.close()
            // Settled first: the lift is what starts the animation.
            while vm.animator.isAnimating { try? await Task.sleep(for: .milliseconds(20)) }
            let start = clock.now
            let zoom = Task { @MainActor in await vm.click(at: p) }
            while !vm.animator.isAnimating { await Task.yield() }
            samples.append(clock.now - start)
            gate.open()
            await zoom.value
            await vm.back()
        }
        let p95 = Perf.p95(of: samples)
        print("perf zoom lift on a cache miss p95: \(ms(p95)) ms")
        #expect(p95 < .milliseconds(16))
    }

    // MARK: - relayout

    /// Re-layout of a 2,000-block level through the FFI (the `Engine.layout`
    /// round trip, marshalling included): p95 of 50 under 4 ms. Rust keeps
    /// every block at least 7,000 pt² (smaller ones merge into "N more"),
    /// so 2,000 blocks need a canvas of about 15 M pt²: the fixture's 2,000
    /// equal screenshots on a 5,000 × 3,000 canvas.
    @Test @MainActor func relayout2000ViaFFI() async throws {
        let data = TestDirs.temp()
        defer { TestDirs.remove(data) }
        let (client, _) = try await MapFixtures.scanFixture(data: data)
        let view = try await manyFilesLevel(client)
        func request(_ i: Int) -> LayoutRequest {
            // A new size each time, as during a scan or a resize: no cached
            // layout.
            LayoutRequest(view: view, w: Float(5_000 + i), h: 3_000, showFree: false, filter: MapFixtures.everything)
        }
        let first = try await client.layout(req: request(-1))
        #expect(first.count >= 2_000, "the 2,000-file folder lays out \(first.count) blocks")
        var samples: [Duration] = []
        let clock = ContinuousClock()
        for attempt in 0..<3 {
            samples = []
            for i in 0..<50 {
                let req = request(i + attempt * 50)
                let start = clock.now
                let blocks = try await client.layout(req: req)
                samples.append(clock.now - start)
                #expect(blocks.count >= 2_000)
            }
            if Perf.p95(of: samples) < .milliseconds(4) { break }
        }
        let p95 = Perf.p95(of: samples)
        print("perf relayout 2000 p95: \(ms(p95)) ms (\(first.count) blocks)")
        #expect(p95 < .milliseconds(4))
    }

    /// The fixture's folder of 2,000 files.
    private func manyFilesLevel(_ client: EngineClient) async throws -> UInt64 {
        try await searchReady(client)
        let hits = try await client.search(query: "Screenshot 0001", limit: 40, within: nil).hits
        let node = try #require(hits.compactMap(\.node).first)
        return try #require(try await client.pathTo(node: node).last)
    }

    // MARK: - search

    /// A keystroke's search on the fixture: M1's 49 bench queries through
    /// `EngineClient` with 40 hits marshalled; p95 under 16 ms.
    @Test @MainActor func searchKeystrokeFixture() async throws {
        let data = TestDirs.temp()
        defer { TestDirs.remove(data) }
        let (client, _) = try await MapFixtures.scanFixture(data: data)
        let p95 = try await searchP95(client)
        print("perf search keystroke (fixture) p95: \(ms(p95)) ms")
        #expect(p95 < .milliseconds(16))
    }

    @Test(realOnly) @MainActor func searchKeystrokeReal() async throws {
        let (client, _) = try #require(try await RealSnapshot.client(), "no real snapshot")
        let p95 = try await searchP95(client)
        print("perf search keystroke (real) p95: \(ms(p95)) ms")
        #expect(p95 < .milliseconds(16))
    }

    /// The 49 queries, 3 runs each (the first run warms nothing up: each
    /// query is new to the engine), as `SearchModel` asks them.
    private func searchP95(_ client: EngineClient) async throws -> Duration {
        try await searchReady(client)
        var samples: [Duration] = []
        var hits = 0
        let clock = ContinuousClock()
        for _ in 0..<3 {
            for q in benchQueries {
                let start = clock.now
                let found = try await client.search(query: q, limit: SearchModel.limit, within: nil)
                hits += found.hits.map(\.name).count
                samples.append(clock.now - start)
                #expect(found.ready)
            }
        }
        #expect(samples.count == 49 * 3)
        print("perf search: \(hits / 3) hits over the 49 queries")
        return Perf.p95(of: samples)
    }

    // MARK: - memory

    /// The UI's memory: after the engine has loaded, a scripted session (a
    /// zoom 5 levels down with offscreen draws, a gallery of 2,000 files
    /// with thumbnails, a long list scrolled through, 10 searches). The
    /// process's footprint growth less the engine's own growth
    /// (`memory_report`) stays under 150 MB.
    @Test @MainActor func uiMemoryUnder150MB() async throws {
        let data = TestDirs.temp()
        defer { TestDirs.remove(data) }
        let (client, disk) = try await MapFixtures.scanFixture(data: data)
        let gallery = try await manyFilesLevel(client)
        let ui = try await session(client, disk: disk, gallery: gallery)
        print("perf UI memory (fixture): \(ui / 1_000_000) MB")
        #expect(ui < 150_000_000)
    }

    @Test(realOnly) @MainActor func uiMemoryUnder150MBReal() async throws {
        let (client, disk) = try #require(try await RealSnapshot.client(), "no real snapshot")
        // The real disk's largest level of files, down the largest blocks.
        let ui = try await session(client, disk: disk, gallery: nil)
        print("perf UI memory (real): \(ui / 1_000_000) MB")
        #expect(ui < 150_000_000)
    }

    /// The session; returns the UI's growth in bytes.
    @MainActor private func session(_ client: EngineClient, disk: DiskInfo, gallery: UInt64?) async throws -> UInt64 {
        // The engine settled first (its search index builds in the
        // background after a load), so its growth is the session's.
        try await searchReady(client)
        let before = await settledFootprint()
        let engineBefore = MemoryProbe.engineBytes(try await client.memoryReport())
        let canvas = CGSize(width: 1040, height: 726)
        let map = MapViewModel(engine: client, reduceMotion: true)
        map.disk = disk
        await map.setCanvasSize(canvas)
        func phase(_ what: String) async {
            let e = (try? await client.memoryReport()).map(MemoryProbe.engineBytes) ?? 0
            print("perf session: after \(what): footprint +\(MemoryProbe.footprint().saturatingSubtract(before) / 1_000_000) MB, engine +\(e.saturatingSubtract(engineBefore) / 1_000_000) MB")
        }
        let bitmap = MapFixtures.bitmap(canvas)
        func draw() { MapRenderer.draw(map.renderBlocks(at: MapAnimator.now() + 1), in: bitmap, theme: .light, size: canvas) }
        draw()
        // Zoom 5 levels, down the largest blocks that open (on to a level of
        // files for the gallery, at most 12 levels).
        var galleryView = gallery
        for depth in 0..<12 {
            if depth >= 5, galleryView != nil { break }
            guard let next = map.blocks.first(where: { $0.kind.opens && $0.view != 0 }) else { break }
            await map.zoom(into: next)
            draw()
            if galleryView == nil, map.levelKind == .files { galleryView = map.currentView }
        }
        await phase("the zoom")
        // A gallery (its cards: the first 1,000) and the thumbnails of up to
        // 2,000 of the level's files.
        var gallery: GalleryModel?
        var thumbs: ThumbnailCache?
        if let galleryView {
            let model = GalleryModel(engine: client)
            await model.load(view: galleryView, filter: MapFixtures.everything, version: 1)
            let files = try await PagedChildren.load(engine: client, view: galleryView, sort: .size, descending: true,
                                                     filter: MapFixtures.everything)
            let cache = ThumbnailCache()
            var made = 0
            for i in 0..<min(files.count, 2_000) {
                let row = files[i]
                guard let node = row.node, let path = try? await client.nodePath(node: node) else { continue }
                if await cache.thumbnail(path: path, mtime: row.modified, size: row.bytes, scale: 2) != nil { made += 1 }
            }
            print("perf session: gallery of \(model.rows.count) cards, \(made) thumbnails of \(files.count) files")
            (gallery, thumbs) = (model, cache)
        }
        await phase("the gallery")
        // A 200,000-row list scrolled through, page by page as the table
        // asks (the disk's own levels are rarely that long; the rows come
        // from a fake level so the UI side is what is measured).
        let list = try await PagedChildren.load(engine: EngineClient(engine: longLevel(200_000)), view: 7,
                                                sort: .size, descending: true, filter: MapFixtures.everything)
        var names = 0
        for i in 0..<list.count { names &+= list[i].name.utf8.count }
        print("perf session: list of \(list.count) rows scrolled (\(names) name bytes)")
        await phase("the list")
        // Ten searches.
        for q in benchQueries.suffix(10) {
            _ = try await client.search(query: q, limit: SearchModel.limit, within: nil)
        }
        // The engine's background work settled: each layout prefetches the
        // largest levels' entries and details on Rust's threads, live memory
        // memory_report doesn't count while it runs (on the real disk up to
        // +210 MB for about 12 s after the zoom, then gone). What stays is
        // the session's.
        let after = await settledFootprint()
        let grown = after.saturatingSubtract(before)
        let engineGrown = MemoryProbe.engineBytes(try await client.memoryReport()).saturatingSubtract(engineBefore)
        withExtendedLifetime((map, list, gallery, thumbs)) {}
        print("perf session: footprint +\(grown / 1_000_000) MB, engine +\(engineGrown / 1_000_000) MB")
        return grown.saturatingSubtract(engineGrown)
    }
}

/// The footprint once it holds still: freed pages handed back
/// (`malloc_zone_pressure_relief`) and read every second until it has not
/// moved by 2 MB for 10 s (at most 45 s). The engine's prefetch after a
/// layout of the real disk works in stages for about 12 s, with plateaus of
/// up to 8 s, holding up to 200 MB while it runs.
@MainActor private func settledFootprint() async -> UInt64 {
    var steady = 0
    var last = UInt64.max
    for _ in 0..<45 {
        malloc_zone_pressure_relief(nil, 0)
        let now = MemoryProbe.footprint()
        if last != .max, max(now, last) - min(now, last) < 2_000_000 { steady += 1 } else { steady = 0 }
        last = now
        if steady >= 10 { break }
        try? await Task.sleep(for: .seconds(1))
    }
    return last
}

/// A fake level 7 of `total` files.
private func longLevel(_ total: Int) -> FakeEngine {
    let fake = FakeEngine()
    fake.childrenHandler = { req in
        let start = min(Int(req.offset), total), end = min(start + Int(req.limit), total)
        let rows = (start..<end).map { i in
            ChildRow(view: 0, node: NodeRef(generation: 1, id: UInt32(i)), name: "Screen Recording \(i).mov",
                     context: "~/Movies/Captures", bytes: UInt64(4_000_000_000 - i), reclaimable: 0, items: 1,
                     modified: 1_700_000_000, category: 1, safety: 2, isDir: false, hasChildren: false,
                     locked: false, lockReason: nil)
        }
        return ChildPage(total: UInt32(total), rows: rows, opensFiles: true)
    }
    return fake
}

/// A gate the fake engine's layout waits at (on the engine's queue).
private final class Gate: @unchecked Sendable {
    private let cond = NSCondition()
    private var isOpen = true

    func close() { cond.withLock { isOpen = false } }
    func open() {
        cond.withLock {
            isOpen = true
            cond.broadcast()
        }
    }

    func wait() {
        cond.withLock {
            while !isOpen { cond.wait() }
        }
    }
}
