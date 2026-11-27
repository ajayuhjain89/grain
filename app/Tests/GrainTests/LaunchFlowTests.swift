import AppKit
import Foundation
import SwiftUI
@preconcurrency import GrainFFI
import Testing
@testable import Grain

/// An access probe whose answer the test flips.
private final class FakeProbe: AccessProbe, @unchecked Sendable {
    private let lock = NSLock()
    private var _granted: Bool
    private var _asked = 0

    init(granted: Bool) { _granted = granted }

    var granted: Bool {
        get { lock.withLock { _granted } }
        set { lock.withLock { _granted = newValue } }
    }

    /// How many times the model asked.
    var asked: Int { lock.withLock { _asked } }

    func hasFullDiskAccess() -> Bool {
        lock.withLock {
            _asked += 1
            return _granted
        }
    }
}

private func disk(files: UInt64 = 2_275_343) -> DiskInfo {
    DiskInfo(name: "Macintosh HD", capacity: 994_000_000_000, free: 103_000_000_000, purgeable: nil,
             used: 891_000_000_000, unattributed: 0, macos: 0, systemData: 0, everythingElse: 0,
             categoryBytes: Array(repeating: 0, count: 17), files: files)
}

private func loadInfo(ageSecs: UInt64) -> LoadInfo {
    LoadInfo(generation: 1, nodes: 3_000_000, ageSecs: ageSecs, disk: disk())
}

private func summary(skipped: UInt32) -> ScanSummary {
    ScanSummary(generation: 2, files: 2_275_343, skipped: skipped, elapsedMs: 9_000, snapshotSaved: true,
                disk: disk())
}

/// No launch arguments, as a plain launch of the app.
private let plainLaunch = LaunchArgs([:], release: false)

/// Wait on the main actor until `condition` holds, at most `timeout`.
@MainActor
private func waitUntil(_ timeout: Duration, _ condition: () -> Bool) async -> Bool {
    let clock = ContinuousClock()
    let deadline = clock.now + timeout
    while !condition() {
        if clock.now >= deadline { return false }
        try? await Task.sleep(for: .milliseconds(20))
    }
    return true
}

private func everything() -> FilterSpec {
    FilterSpec(minBytes: 0, notModifiedMonths: 0, safetyMask: 0xFF, categoryMask: .max, hideProtected: false)
}

@Test @MainActor func snapshotGoesStraightToReadyWithAge() async {
    let fake = FakeEngine()
    fake.loadSnapshotHandler = { loadInfo(ageSecs: 2 * 86_400 + 600) }
    let probe = FakeProbe(granted: false)
    let sleeper = ManualSleeper()
    let model = AppModel(launchArgs: plainLaunch, engine: EngineClient(engine: fake), probe: probe,
                         settings: .scratch(), sleeper: sleeper)
    #expect(model.phase == .launching)
    await model.launch()
    #expect(model.phase == .ready)
    #expect(model.disk == disk())
    #expect(model.snapshotAgeLine(now: Date()) == "Last scanned 2 days ago")
    // Besides the duplicates minimum size (pushed at launch, not awaited):
    // the time zone first, so the first sample counts the local day.
    #expect(fake.calls.map(\.method).filter { $0 != "setDupesMinSize" } == ["setOverTimeSettings", "loadSnapshot"])
    // Ready: no poll was started, the probe isn't asked, and no scan starts.
    #expect(model.accessPollTask == nil)
    #expect(sleeper.requested.isEmpty)
    #expect(probe.asked == 0)
}

@Test @MainActor func snapshotAgeShowsOnlyPastAnHour() async {
    let fake = FakeEngine()
    fake.loadSnapshotHandler = { loadInfo(ageSecs: 50 * 60) }
    let model = AppModel(launchArgs: plainLaunch, engine: EngineClient(engine: fake), probe: FakeProbe(granted: true), settings: .scratch())
    await model.launch()
    let now = Date()
    #expect(model.snapshotAgeLine(now: now) == nil)
    #expect(model.snapshotAgeLine(now: now + 11 * 60) == "Last scanned 1 hour ago")
    #expect(model.snapshotAgeLine(now: now + 5 * 3_600) == "Last scanned 5 hours ago")
    #expect(model.snapshotAgeLine(now: now + 86_400) == "Last scanned 1 day ago")
}

@Test func ageTextCountsWholeUnits() {
    #expect(ScanAge.ago(seconds: 0) == "just now")
    #expect(ScanAge.ago(seconds: 59) == "just now")
    #expect(ScanAge.ago(seconds: 60) == "1 minute ago")
    #expect(ScanAge.ago(seconds: 3_599) == "59 minutes ago")
    #expect(ScanAge.ago(seconds: 3_600) == "1 hour ago")
    #expect(ScanAge.ago(seconds: 86_399) == "23 hours ago")
    #expect(ScanAge.ago(seconds: 2 * 86_400) == "2 days ago")
}

@Test @MainActor func noSnapshotShowsOnboarding() async {
    let fake = FakeEngine()
    let model = AppModel(launchArgs: plainLaunch, engine: EngineClient(engine: fake), probe: FakeProbe(granted: false), settings: .scratch())
    await model.launch()
    #expect(model.phase == .onboarding)
    #expect(model.disk == nil)
    #expect(model.snapshotAgeLine(now: Date()) == nil)
    // Besides the duplicates minimum size (pushed at launch, not awaited):
    // the time zone first, so the first sample counts the local day.
    #expect(fake.calls.map(\.method).filter { $0 != "setDupesMinSize" } == ["setOverTimeSettings", "loadSnapshot"])
}

@Test @MainActor func accessGrantedStartsTheScanAutomatically() async throws {
    let fake = FakeEngine()
    let requests = Locked<[ScanRequest]>([])
    fake.startScanHandler = { req, _ in
        requests.mutate { $0.append(req) }
        return ScanTask(noPointer: .init())
    }
    let probe = FakeProbe(granted: false)
    // The test wakes the poll itself, so the check is on what the model
    // asks for (a 2 s interval: within 2 s of the grant), not on how soon a
    // busy main thread gets round to it.
    let sleeper = ManualSleeper()
    let model = AppModel(launchArgs: plainLaunch, engine: EngineClient(engine: fake), probe: probe,
                         settings: .scratch(), sleeper: sleeper)
    #expect(model.accessPollInterval == .seconds(2))
    await model.launch()
    #expect(model.phase == .onboarding)
    // Asked once at the start, then a 2 s wait.
    #expect(await sleeper.untilSleeping() == .seconds(2))
    #expect(probe.asked == 1)
    // Still missing at the first poll: it waits again.
    #expect(sleeper.wake())
    #expect(await sleeper.untilSleeping() == .seconds(2))
    #expect(probe.asked == 2)
    #expect(model.phase == .onboarding)
    // Granted: the next poll starts the scan.
    probe.granted = true
    let poll = try #require(model.accessPollTask)
    #expect(sleeper.wake())
    #expect(await ManualSleeper.ended(poll))
    #expect(model.phase == .scanning(firstScan: true))
    #expect(requests.value == [ScanRequest(root: nil, excluded: [])])
    // Polling stopped once the scan started: no more waits, no more asks.
    #expect(model.accessPollTask == nil)
    #expect(sleeper.pending == 0)
    #expect(probe.asked == 3)
    #expect(sleeper.requested == [.seconds(2), .seconds(2)])
}

@Test @MainActor func accessAlreadyGrantedWaitsForTheButton() async {
    let fake = FakeEngine()
    fake.startScanHandler = { _, _ in ScanTask(noPointer: .init()) }
    let probe = FakeProbe(granted: true)
    let sleeper = ManualSleeper()
    let model = AppModel(launchArgs: plainLaunch, engine: EngineClient(engine: fake),
                         probe: probe, accessPollInterval: .milliseconds(50), settings: .scratch(), sleeper: sleeper)
    await model.launch()
    // Granted all along: every poll asks, none starts a scan.
    for n in 1...3 {
        #expect(await sleeper.untilSleeping() == .milliseconds(50))
        #expect(probe.asked == n)
        #expect(sleeper.wake())
    }
    #expect(await sleeper.untilSleeping() == .milliseconds(50))
    #expect(probe.asked == 4)
    #expect(model.phase == .onboarding)
    await model.scanTapped()
    #expect(model.phase == .scanning(firstScan: true))
    #expect(sleeper.pending == 0)
}

@Test @MainActor func skippedFoldersShowTheBanner() {
    let model = AppModel(launchArgs: plainLaunch, engine: EngineClient(engine: FakeEngine()),
                         probe: FakeProbe(granted: false), settings: .scratch())
    #expect(!model.showsPartialAccessBanner)
    model.scanFinished(summary(skipped: 3))
    #expect(model.phase == .ready)
    #expect(model.showsPartialAccessBanner)
    #expect(PartialAccessBanner.message == "Some folders couldn't be read. Grant Full Disk Access")
    #expect(FullDiskAccess.settingsURL.absoluteString
        == "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")
    #expect(model.unreadableNote == nil)
    model.scanFinished(summary(skipped: 0))
    #expect(!model.showsPartialAccessBanner)
    #expect(model.unreadableNote == nil)
}

/// Hand check bug 13: with Full Disk Access granted, macOS still keeps
/// some folders (SIP, root-only) from every app. Those never bring up the
/// "Grant Full Disk Access" banner, only a quiet, true note.
@Test @MainActor func skippedFoldersWithAccessGrantedShowOnlyAQuietNote() {
    let probe = FakeProbe(granted: true)
    let model = AppModel(launchArgs: plainLaunch, engine: EngineClient(engine: FakeEngine()),
                         probe: probe, settings: .scratch())
    model.scanFinished(summary(skipped: 236))
    #expect(model.phase == .ready)
    #expect(!model.showsPartialAccessBanner)
    #expect(model.unreadableNote == "236 folders weren't scanned: macOS doesn't let apps read them")
    #expect(model.unreadableNote?.contains("Full Disk Access") == false)
    #expect(AppModel.unreadableNote(1) == "1 folder wasn't scanned: macOS doesn't let apps read it")
    model.scanFinished(summary(skipped: 0))
    #expect(model.unreadableNote == nil)
    // Access taken away before the next scan: the banner is back.
    probe.granted = false
    model.scanFinished(summary(skipped: 236))
    #expect(model.showsPartialAccessBanner)
    #expect(model.unreadableNote == nil)
}

@Test @MainActor func aFailedFirstScanGoesBackToOnboarding() async {
    let fake = FakeEngine()
    let listener = Locked<ScanListener?>(nil)
    fake.startScanHandler = { _, l in
        listener.mutate { $0 = l }
        return ScanTask(noPointer: .init())
    }
    let model = AppModel(launchArgs: plainLaunch, engine: EngineClient(engine: fake), probe: FakeProbe(granted: false), settings: .scratch())
    await model.launch()
    await model.scanTapped()
    #expect(model.phase == .scanning(firstScan: true))
    listener.value?.onFailed(e: .Cancelled)
    #expect(await waitUntil(.seconds(30)) { model.phase == .onboarding })
    #expect(model.scanError == nil)
}

@Test @MainActor func scanButtonScansTheFixtureWithTheRealEngine() async throws {
    let root = TestDirs.fixture()
    let data = TestDirs.temp()
    defer {
        TestDirs.remove(root)
        TestDirs.remove(data)
    }
    // Off the main actor (see `MapFixtures.scanFixture`).
    try await Task.detached { try FixtureBuilder.build(at: root) }.value
    let engine = try EngineClient(config: EngineConfig(dataDir: data.path, fixtureRoot: root.path))
    let model = AppModel(launchArgs: plainLaunch, engine: engine, probe: FakeProbe(granted: false), settings: .scratch())
    await model.launch()
    #expect(model.phase == .onboarding)
    await model.scanTapped()
    #expect(await waitUntil(.seconds(30)) { model.phase == .ready })
    #expect(model.skipped == 0)
    #expect(!model.showsPartialAccessBanner)
    #expect((model.disk?.files ?? 0) > 2_000)
    let view = try await engine.rootView(lens: .type)
    let blocks = try await engine.layout(req: LayoutRequest(view: view, w: 1024, h: 700, showFree: true,
                                                            filter: everything()))
    let names = Set(blocks.map(\.name))
    #expect(names.contains("Videos"), "root blocks: \(names.sorted())")
    #expect(names.isSuperset(of: ["Photos", "Projects", "Documents", "Audio", "Archives"]),
            "root blocks: \(names.sorted())")
}

@Test @MainActor func fixtureModeBuildsTheFixtureAndScansAtOnce() async throws {
    let root = TestDirs.fixture()
    let data = TestDirs.temp()
    defer {
        TestDirs.remove(root)
        TestDirs.remove(data)
    }
    let args = LaunchArgs(["GrainFixture": root.path, "GrainDataDir": data.path], release: false)
    let model = AppModel(launchArgs: args, probe: FakeProbe(granted: false), settings: .scratch())
    await model.launch()
    #expect(model.phase == .scanning(firstScan: true) || model.phase == .ready)
    #expect(FileManager.default.fileExists(atPath: root.appending(path: FixtureBuilder.markerName).path))
    #expect(await waitUntil(.seconds(30)) { model.phase == .ready })
}

@Test func fixtureHasTheSpecialCases() throws {
    let root = TestDirs.fixture()
    defer { TestDirs.remove(root) }
    try FixtureBuilder.build(at: root)
    let fm = FileManager.default
    func path(_ p: String) -> String { root.appending(path: p).path }

    let many = try fm.contentsOfDirectory(atPath: path(FixtureBuilder.manyFilesFolder))
    #expect(many.count == FixtureBuilder.manyFilesCount)
    #expect(FixtureBuilder.manyFilesCount == 2_000)

    var isDir: ObjCBool = false
    #expect(fm.fileExists(atPath: path(FixtureBuilder.photosLibrary), isDirectory: &isDir) && isDir.boolValue)

    let a = try fm.attributesOfItem(atPath: path(FixtureBuilder.hardLinkPair.0))
    let b = try fm.attributesOfItem(atPath: path(FixtureBuilder.hardLinkPair.1))
    #expect(a[.systemFileNumber] as? Int == b[.systemFileNumber] as? Int)
    #expect(a[.referenceCount] as? Int == 2)

    #expect(try fm.destinationOfSymbolicLink(atPath: path(FixtureBuilder.symlink)).isEmpty == false)

    let odd = FixtureBuilder.oddName
    #expect(odd.unicodeScalars.contains("\u{0301}"))
    #expect(odd.unicodeScalars.contains { $0.properties.isEmojiPresentation })
    let oddFolder = try fm.contentsOfDirectory(atPath: path(FixtureBuilder.oddNameFolder))
    #expect(oddFolder.contains { $0.unicodeScalars.elementsEqual(odd.unicodeScalars) })

    // A duplicate group: distinct files, byte for byte the same.
    let copies = try FixtureBuilder.duplicateCopies.map { try Data(contentsOf: root.appending(path: $0)) }
    #expect(copies.count == 2 && Set(copies).count == 1)
    #expect(copies[0].count == FixtureBuilder.duplicateBytes && FixtureBuilder.duplicateBytes >= 1_000_000)
    let inodes = try FixtureBuilder.duplicateCopies.map {
        try fm.attributesOfItem(atPath: path($0))[.systemFileNumber] as? Int
    }
    #expect(Set(inodes).count == 2)

    // About 36 MB (1 mockup GB = 40 KB), in real bytes.
    let total = byteCount(at: root)
    #expect(total > 30_000_000 && total < 50_000_000, "\(total) bytes")

    // A second build leaves a finished fixture alone; a folder with other
    // things in it is refused.
    try FixtureBuilder.buildIfMissing(at: root)
    let other = TestDirs.fixture()
    defer { TestDirs.remove(other) }
    try fm.createDirectory(at: other, withIntermediateDirectories: true)
    try Data("mine".utf8).write(to: other.appending(path: "mine.txt"))
    #expect(throws: FixtureBuilder.Failure.self) { try FixtureBuilder.buildIfMissing(at: other) }
}

/// The sizes of the regular files below `root` (symlinks not followed).
private func byteCount(at root: URL) -> Int {
    let keys: [URLResourceKey] = [.isRegularFileKey, .fileSizeKey]
    guard let walk = FileManager.default.enumerator(at: root, includingPropertiesForKeys: keys) else { return 0 }
    var total = 0
    for case let url as URL in walk {
        let values = try? url.resourceValues(forKeys: Set(keys))
        if values?.isRegularFile == true { total += values?.fileSize ?? 0 }
    }
    return total
}


@Test @MainActor func onboardingRendersInBothThemes() throws {
    let model = AppModel(launchArgs: plainLaunch, engine: EngineClient(engine: FakeEngine()),
                         probe: FakeProbe(granted: false), settings: .scratch())
    for (name, appearance) in [("light", NSAppearance.Name.aqua), ("dark", .darkAqua)] {
        let rep = try Offscreen.render(OnboardingView(model: model), size: CGSize(width: 1052, height: 800),
                                       appearance: appearance, savingAs: "onboarding-\(name)")
        // The outline, the buttons and the note draw something besides the
        // sheet colour.
        let sheet = rep.colorAt(x: 4, y: 4)
        var differing = 0
        for y in stride(from: 0, to: rep.pixelsHigh, by: 8) {
            for x in stride(from: 0, to: rep.pixelsWide, by: 8) where rep.colorAt(x: x, y: y) != sheet {
                differing += 1
            }
        }
        #expect(differing > 100, "\(name): \(differing) sampled pixels differ from the sheet")
    }
}

/// Hand check bug 11: `-GrainPerfReport`'s `ui_bytes` is taken only once the
/// engine has settled (its name index built): right after the first frame
/// the engine's in-flight load and index build sit in the footprint but not
/// yet in `memory_report`, and were counted as the UI's.
@Test @MainActor func perfReportWaitsForTheEngineToSettle() async throws {
    let dir = TestDirs.temp()
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    defer { TestDirs.remove(dir) }
    let url = dir.appending(path: "perf.json")
    let fake = FakeEngine()
    let asked = Locked(0)
    fake.searchHandler = { _ in
        asked.mutate { $0 += 1 }
        return SearchResults(ready: asked.value >= 3, hits: [], elapsedUs: 0)
    }
    let sleeper = ManualSleeper()
    let model = AppModel(launchArgs: LaunchArgs(["GrainPerfReport": url.path], release: false),
                         engine: EngineClient(engine: fake), probe: FakeProbe(granted: true), settings: .scratch(),
                         sleeper: sleeper)
    let settle = Task { await model.writePerfReportWhenSettled() }
    for _ in 0..<2 {
        #expect(await sleeper.untilSleeping() == AppModel.settlePoll)
        #expect(!FileManager.default.fileExists(atPath: url.path), "not before the engine settles")
        #expect(sleeper.wake())
    }
    await settle.value
    #expect(asked.value == 3)
    #expect(FileManager.default.fileExists(atPath: url.path))
}
