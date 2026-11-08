import AppKit
import Foundation
import SwiftUI
import Testing
@preconcurrency import GrainFFI
@testable import Grain

/// The categories' bytes with `bytes` at each category's discriminant.
private func bytes(_ values: [GrainCategory: UInt64]) -> [UInt64] {
    (1...17).map { values[GrainCategory(rawValue: UInt8($0))!] ?? 0 }
}

private func progress(_ categoryBytes: [UInt64], files: UInt64 = 1_000, done: UInt32 = 0, total: UInt32 = 4,
                      current: String = "~/Movies") -> ScanProgressInfo {
    ScanProgressInfo(files: files, bytes: categoryBytes.reduce(0, +), current: current,
                     categoryBytes: categoryBytes, topLevelDone: done, topLevelTotal: total, elapsedMs: 100)
}

@Test @MainActor func fractionUsesThePreviousSnapshot() {
    let scan = ScanAnimationModel(expected: bytes([.videos: 100, .photos: 50]), capacity: 1_000)
    #expect(scan.fraction(of: .videos) == 0)
    scan.apply(progress(bytes([.videos: 50, .photos: 60, .audio: 5])))
    #expect(scan.fraction(of: .videos) == 0.5)
    // Past the snapshot's size: capped until the scan finishes.
    #expect(scan.fraction(of: .photos) == 0.99)
    // A category the snapshot didn't have.
    #expect(scan.fraction(of: .audio) == 0.99)
    #expect(scan.fraction(of: .documents) == 0)
    scan.finish()
    for c in GrainCategory.allCases {
        #expect(scan.fraction(of: c) == 1)
    }
}

@Test @MainActor func fractionWithoutSnapshotUsesTopLevelProgress() {
    let scan = ScanAnimationModel(expected: nil, capacity: 1_000)
    #expect(scan.fraction(of: .videos) == 0)
    scan.apply(progress(bytes([.videos: 50]), done: 3, total: 4))
    #expect(scan.fraction(of: .videos) == 0.75)
    #expect(scan.fraction(of: .photos) == 0.75)
    scan.apply(progress(bytes([.videos: 50]), done: 4, total: 4))
    #expect(scan.fraction(of: .videos) == 0.99)
    scan.apply(progress(bytes([.videos: 50]), done: 0, total: 0))
    #expect(scan.fraction(of: .videos) == 0)
    scan.finish()
    #expect(scan.fraction(of: .videos) == 1)
}

@Test @MainActor func categorySettlesExactlyOnce() {
    let scan = ScanAnimationModel(expected: bytes([.videos: 100, .photos: 50]), capacity: 1_000)
    let t0 = 1_000.0
    scan.apply(progress(bytes([.videos: 10, .photos: 50])), at: t0)
    #expect(scan.settled == [.photos])
    #expect(scan.settledAt[.photos] == t0)
    // It reached 0.99 already: a later update doesn't settle it again.
    scan.apply(progress(bytes([.videos: 20, .photos: 70])), at: t0 + 1)
    #expect(scan.settledAt[.photos] == t0)
    // Finish settles the rest, and only them.
    scan.finish(at: t0 + 2)
    #expect(scan.settled == [.videos, .photos])
    #expect(scan.settledAt[.photos] == t0)
    #expect(scan.settledAt[.videos] == t0 + 2)
    // The settle: 2 % up at 40 % of 0.5 s, then back.
    #expect(scan.settleScale(.photos, at: t0) == 1)
    #expect(abs(scan.settleScale(.photos, at: t0 + 0.2) - 1.02) < 1e-9)
    #expect(scan.settleScale(.photos, at: t0 + 0.1) > 1 && scan.settleScale(.photos, at: t0 + 0.1) < 1.02)
    #expect(scan.settleScale(.photos, at: t0 + 0.35) > 1 && scan.settleScale(.photos, at: t0 + 0.35) < 1.02)
    #expect(scan.settleScale(.photos, at: t0 + 0.5) == 1)
    #expect(scan.settleScale(.documents, at: t0 + 0.2) == 1)
    // Reduce Motion: no settle.
    let reduced = ScanAnimationModel(expected: bytes([.photos: 50]), capacity: 1_000, reduceMotion: true)
    reduced.apply(progress(bytes([.photos: 50])), at: t0)
    #expect(reduced.settled == [.photos])
    #expect(reduced.settleScale(.photos, at: t0 + 0.2) == 1)
}

@Test @MainActor func countUpInterpolatesAndReduceMotionJumps() async {
    let scan = ScanAnimationModel(expected: nil, capacity: 1_000)
    let t0 = 2_000.0
    scan.apply(progress(bytes([.videos: 100])), at: t0)
    // Nothing shown before the tick picks it up.
    #expect(scan.displayedBytes(.videos, at: t0) == 0)
    await scan.tick(at: t0)
    #expect(scan.displayedBytes(.videos, at: t0) == 0)
    #expect(scan.displayedBytes(.videos, at: t0 + 0.075) == 50)
    #expect(scan.displayedBytes(.videos, at: t0 + 0.15) == 100)
    #expect(scan.displayedBytes(.videos, at: t0 + 5) == 100)
    // The next tick starts from what is shown at that moment.
    scan.apply(progress(bytes([.videos: 300])), at: t0 + 0.1)
    await scan.tick(at: t0 + 0.1)
    let from = 2.0 / 3.0 * 100
    #expect(abs(Double(scan.displayedBytes(.videos, at: t0 + 0.1)) - from) <= 1)
    #expect(scan.displayedBytes(.videos, at: t0 + 0.25) == 300)
    #expect(scan.bytesRead(at: t0 + 0.25) == 300)

    let reduced = ScanAnimationModel(expected: nil, capacity: 1_000, reduceMotion: true)
    reduced.apply(progress(bytes([.videos: 100])), at: t0)
    #expect(reduced.displayedBytes(.videos, at: t0) == 100)
    await reduced.tick(at: t0)
    #expect(reduced.displayedBytes(.videos, at: t0 + 0.01) == 100)
}

@Test @MainActor func tickIntervalIs150ms() async throws {
    #expect(ScanAnimationModel.tickInterval == .milliseconds(150))
    let fake = FakeEngine()
    let layouts = Locked(0)
    fake.liveLayoutHandler = { _, _, _, _ in
        layouts.mutate { $0 += 1 }
        return []
    }
    // The test wakes the timer itself: each tick is checked against the
    // sleep that follows it, not against the wall clock.
    let sleeper = ManualSleeper()
    let signposts = Signposts()
    let scan = ScanAnimationModel(expected: nil, capacity: 1_000, engine: EngineClient(engine: fake),
                                  sleeper: sleeper, signposts: signposts)
    await scan.setCanvasSize(CGSize(width: 800, height: 600))
    // No bytes when the canvas was set: no layout then.
    #expect(layouts.value == 0)
    scan.apply(progress(bytes([.videos: 100])))
    scan.start()
    for n in 1...5 {
        // A tick (one live layout), then a 150 ms sleep before the next.
        #expect(await sleeper.untilSleeping() == .milliseconds(150))
        #expect(layouts.value == n)
        #expect(sleeper.wake())
    }
    #expect(await sleeper.untilSleeping() == .milliseconds(150))
    #expect(layouts.value == 6)
    // Finished: the sleep is cancelled and the timer ends without a tick.
    let timer = try #require(scan.timerTask)
    scan.finish()
    #expect(sleeper.pending == 0, "finish cancels the sleep")
    // (Woken anyway if it wasn't cancelled, so a broken stop fails here
    // instead of hanging.)
    sleeper.wake()
    #expect(await ManualSleeper.ended(timer))
    #expect(layouts.value == 6)
    #expect(sleeper.requested == Array(repeating: .milliseconds(150), count: 6))
    #expect(scan.timerTask == nil)
    // Each live layout is a re-layout sample (`-GrainPerfReport`).
    #expect(signposts.samples(.relayout).count == 6)
}

@Test func ringArcsAreSharesOfCapacity() {
    let gap = 1.5 / (2 * Double.pi * 82)
    let shares = [(GrainCategory.photos, UInt64(250)), (.videos, 500), (.audio, 0)]
        .map { Ring.Share(key: Int($0.0.rawValue), category: $0.0, bytes: $0.1) }
    let arcs = Ring.arcs(shares, total: 1_000, style: .disk) { $0.category == .videos ? 0.5 : 1 }
    // Largest first, empty ones left out, from the top of the ring.
    #expect(arcs.map(\.category) == [.videos, .photos])
    #expect(arcs[0].start == 0)
    #expect(abs(arcs[0].length - (0.5 - gap)) < 1e-12)
    #expect(abs(arcs[0].filled - (0.5 - gap) * 0.5) < 1e-12)
    #expect(arcs[1].start == 0.5)
    #expect(abs(arcs[1].length - (0.25 - gap)) < 1e-12)
    #expect(abs(arcs[1].filled - (0.25 - gap)) < 1e-12)
    #expect(Ring.arcs([Ring.Share(key: 1, category: .videos, bytes: 5)], total: 0, style: .disk).isEmpty)
    #expect(Ring.Style.disk == Ring.Style(size: 200, radius: 82, lineWidth: 10, gap: 1.5))
    #expect(Ring.Style.donut == Ring.Style(size: 140, radius: 54, lineWidth: 14, gap: 2))
}

@Test @MainActor func ringUsesTheSnapshotOrLiveBytes() {
    let rescan = ScanAnimationModel(expected: bytes([.videos: 500, .photos: 250]), capacity: 1_000)
    rescan.apply(progress(bytes([.videos: 250])))
    let a = rescan.ringArcs
    #expect(a.map(\.category) == [.videos, .photos])
    #expect(abs(a[0].filled - a[0].length * 0.5) < 1e-12)
    #expect(a[1].filled == 0)
    // The first scan: the live bytes are what was read, drawn in full.
    let first = ScanAnimationModel(expected: nil, capacity: 1_000)
    first.apply(progress(bytes([.videos: 100, .photos: 300]), done: 1, total: 4))
    let b = first.ringArcs
    #expect(b.map(\.category) == [.photos, .videos])
    #expect(b.allSatisfy { $0.filled == $0.length })
    // The categories list: snapshot order, the unstarted ones marked.
    let rows = rescan.categoryRows(at: MapAnimator.now())
    #expect(rows.map(\.category) == [.videos, .photos])
    #expect(rows.map(\.started) == [true, false])
    #expect(rows.map(\.value) == ["50%", "—"])
    #expect(rescan.countsLine == "\(1_000.formatted()) files · 0 of 2 categories")
}

/// Hand check bug 7: on the first scan (no snapshot to measure against)
/// each category row shows its own bytes read so far, not the overall
/// top-level progress repeated on every row.
@Test @MainActor func firstScanRowsShowEachCategorysOwnBytes() {
    let first = ScanAnimationModel(expected: nil, capacity: 1_000_000_000, reduceMotion: true)
    first.apply(progress(bytes([.videos: 300_000_000, .photos: 120_000_000]), done: 3, total: 4))
    let rows = first.categoryRows(at: MapAnimator.now())
    #expect(rows.map(\.category) == [.videos, .photos])
    #expect(rows.map(\.value) == ["300 MB", "120 MB"])
    #expect(rows.allSatisfy { !$0.settled })
}

@Test @MainActor func firstScanClickShowsInfoToastNotZoom() async {
    let fake = FakeEngine()
    fake.liveLayoutHandler = { _, capacity, w, h in
        [mapBlock(1001, view: 0, 0, 0, w * 0.6, h, name: "Videos", bytes: 600, category: 1),
         mapBlock(2, view: 2, w * 0.6, 0, w * 0.4, h, name: "Unscanned", kind: .unscanned, bytes: capacity - 600,
                  category: 0)]
    }
    let scan = ScanAnimationModel(expected: nil, capacity: 1_000, engine: EngineClient(engine: fake))
    var infos: [String] = []
    scan.onInfo = { infos.append($0) }
    await scan.setCanvasSize(CGSize(width: 840, height: 626))
    #expect(scan.blocks.isEmpty)
    #expect(!scan.hasBytes)
    scan.apply(progress(bytes([.videos: 600])))
    await scan.tick()
    #expect(scan.hasBytes)
    #expect(scan.blocks.map(\.key) == [1001, 2])
    let p = CGPoint(x: MapGeometry.inset.left + 50, y: MapGeometry.inset.top + 50)
    scan.hover(at: p)
    #expect(scan.hoveredKey == 1001)
    scan.click(at: p)
    #expect(infos == ["Grain can open this when the scan finishes"])
    // Nothing zooms: no level was asked for.
    #expect(!fake.calls.contains { $0.method == "layout" || $0.method == "rootView" })
    // The unread strip says nothing.
    scan.click(at: CGPoint(x: MapGeometry.inset.left + 700, y: MapGeometry.inset.top + 50))
    #expect(infos.count == 1)
    // The blocks carry the scan look: the bottom line while being read.
    let frame = scan.renderBlocks(at: MapAnimator.now() + 5)
    let videos = frame.first { $0.key == 1001 }!
    #expect(videos.scanning && videos.scanLine == 0)
    #expect(frame.first { $0.key == 2 }!.paint == .hatched)
}

@Test @MainActor func sidebarBarKeepsTheSnapshotOrderWhileScanning() async {
    let fake = FakeEngine()
    fake.startScanHandler = { _, _ in ScanTask(noPointer: .init()) }
    let disk = DiskInfo(name: "Macintosh HD", capacity: 1_000, free: 100, purgeable: nil, used: 900,
                        unattributed: 0, macos: 0, systemData: 0, everythingElse: 0,
                        categoryBytes: bytes([.videos: 500, .photos: 300]), files: 10)
    fake.loadSnapshotHandler = { LoadInfo(generation: 1, nodes: 10, ageSecs: 10, disk: disk) }
    let app = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: fake),
                       probe: FullDiskAccess(), settings: .scratch())
    await app.launch()
    await app.scanTapped()
    let scan = try! #require(app.scanAnimation)
    #expect(scan.expected == disk.categoryBytes && scan.capacity == 1_000)
    app.scanProgressed(progress(bytes([.videos: 10, .photos: 200])))
    let sidebar = SidebarModel(app: app)
    // Photos has more so far, but Videos stays first, as in the snapshot.
    #expect(sidebar.barSegments.map(\.0) == [.videos, .photos])
    #expect(app.scanContextLine == "Showing the last scan until this one finishes")
    app.scanFinished(ScanSummary(generation: 2, files: 10, skipped: 0, elapsedMs: 10, snapshotSaved: true,
                                 disk: disk))
    #expect(app.scanContextLine == nil)
    #expect(scan.finished)
}

@Test @MainActor func finishMorphsTheLiveMapIntoTheRoot() async {
    let fake = FakeEngine()
    fake.rootViewHandler = { _ in 10 }
    fake.layoutHandler = { _ in
        [mapBlock(1001, view: 100, 0, 0, 700, 700, name: "Videos", category: 1),
         mapBlock(1, view: 1, 700, 0, 300, 700, name: "Free", kind: .free, category: 0)]
    }
    let live = [mapBlock(1001, view: 0, 0, 0, 500, 700, name: "Videos", category: 1),
                mapBlock(2, view: 2, 500, 0, 500, 700, name: "Unscanned", kind: .unscanned, category: 0)]
    let map = MapViewModel(engine: EngineClient(engine: fake), reduceMotion: false)
    map.seed(fromScan: live)
    await map.setCanvasSize(CGSize(width: 1040, height: 726))
    // The morph started when the layout arrived, just before this.
    let t0 = MapAnimator.now()
    #expect(map.animator.lastTransition == .scanFinish)
    let early = map.renderBlocks(at: t0 + 0.1)
    // Videos springs from its live rect; Free hasn't started to draw in.
    let videos = early.last { $0.key == 1001 }!
    #expect(videos.rect.width > 500 && videos.rect.width < 700)
    #expect(early.last { $0.key == 1 }!.opacity == 0)
    #expect(early.last { $0.key == 2 }!.opacity < 1)
    // Free draws in after the counter's fade, over 0.26 s.
    let free = map.renderBlocks(at: t0 + Motion.Scan.counterFade + 0.13).last { $0.key == 1 }!
    #expect(free.opacity > 0 && free.opacity < 1)
    let settled = map.renderBlocks(at: t0 + 3)
    #expect(Set(settled.map(\.key)) == [1001, 1])
    #expect(settled.allSatisfy { $0.isAtRest })
}

/// Visual check: the first scan's key frames (the empty outline, blocks
/// growing, mid-scan, the settle) and the scan inspector, light and dark.
@Test @MainActor func rendersTheScanKeyFrames() async throws {
    let engine = try Engine(config: EngineConfig(dataDir: TestDirs.temp().path, fixtureRoot: nil))
    let scan = ScanAnimationModel(expected: nil, capacity: MapFixtures.capacity, engine: EngineClient(engine: engine))
    let canvas = CGSize(width: 840, height: 626)
    await scan.setCanvasSize(canvas)
    let final = MapFixtures.mockupGB.map { UInt64(($0 * 1e9).rounded()) }
    func share(_ k: Double) -> [UInt64] { final.enumerated().map { i, b in i == 9 ? 0 : UInt64(Double(b) * min(1, k * (1 + Double(i % 4) * 0.4))) } }
    let t0 = MapAnimator.now()
    func save(_ name: String, at time: TimeInterval) throws {
        for theme in ThemeID.allCases {
            let ctx = MapFixtures.bitmap(canvas, scale: 2, sheet: theme)
            MapRenderer.draw(scan.renderBlocks(at: time), in: ctx, theme: theme, size: canvas, scale: 2)
            let rep = NSBitmapImageRep(cgImage: ctx.makeImage()!)
            let out = TestDirs.buildDir.appending(path: "renders/scan-\(name)-\(theme).png")
            try FileManager.default.createDirectory(at: out.deletingLastPathComponent(),
                                                    withIntermediateDirectories: true)
            try rep.representation(using: .png, properties: [:])?.write(to: out)
        }
    }
    let path = "~/Library/Developer/Xcode/DerivedData/Storefront-abc/Build/Intermediates.noindex"
    var t = t0
    // The first bytes: blocks growing out of the outline, mid-spring.
    scan.apply(progress(share(0.08), files: 182_000, done: 1, total: 9, current: path), at: t)
    await scan.tick(at: t)
    try save("1-grow", at: t + 0.12)
    for (k, name) in [(0.35, "2-mid"), (0.7, "3-late")] {
        t += 0.6
        scan.apply(progress(share(k), files: UInt64(2_275_343 * k), done: UInt32(9 * k), total: 9, current: path),
                   at: t)
        await scan.tick(at: t)
        try save(name, at: t + 0.6)
    }
    t += 0.6
    scan.finish(final: final, at: t)
    try save("4-settle", at: t + 0.2)
    // The SwiftUI views: the map with its outline and counter, and the
    // scan inspector, mid-scan.
    let mid = ScanAnimationModel(expected: nil, capacity: MapFixtures.capacity, engine: EngineClient(engine: engine))
    await mid.setCanvasSize(canvas)
    mid.apply(progress(Array(repeating: 0, count: 17), files: 18_204, current: "/System/Volumes/Preboot"))
    let busy = ScanAnimationModel(expected: nil, capacity: MapFixtures.capacity, engine: EngineClient(engine: engine))
    await busy.setCanvasSize(canvas)
    busy.apply(progress(share(0.35), files: 796_370, done: 3, total: 9), at: t0 - 2)
    await busy.tick(at: t0 - 2)
    let rescan = ScanAnimationModel(expected: final, capacity: MapFixtures.capacity)
    rescan.apply(progress(share(0.45), files: 1_204_332, done: 4, total: 9,
                          current: "~/Library/Developer/Xcode/DerivedData/Storefront-abc/Build/Intermediates.noindex"),
                 at: t0)
    await rescan.tick(at: t0 - 1)
    for theme in ThemeID.allCases {
        let appearance: NSAppearance.Name = theme == .light ? .aqua : .darkAqua
        _ = try Offscreen.render(ZStack { ScanMapView(scan: mid); ScanCounter(scan: mid) }
            .frame(width: canvas.width, height: canvas.height).background(Tokens.sheet),
                                 size: canvas, appearance: appearance, savingAs: "scan-view-outline-\(theme)")
        _ = try Offscreen.render(ZStack { ScanMapView(scan: busy); ScanCounter(scan: busy) }
            .frame(width: canvas.width, height: canvas.height).background(Tokens.sheet),
                                 size: canvas, appearance: appearance, savingAs: "scan-view-blocks-\(theme)")
        _ = try Offscreen.render(ScanInspectorView(scan: rescan).padding(.horizontal, 26).padding(.top, 26)
            .frame(width: 300, height: 800, alignment: .top).background(Tokens.sheet),
                                 size: CGSize(width: 300, height: 800), appearance: appearance,
                                 savingAs: "scan-inspector-\(theme)")
    }
}

