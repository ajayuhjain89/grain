import AppKit
import Foundation
@preconcurrency import GrainFFI
import Testing
@testable import Grain

/// A clock that moves only when the test says: `advance` runs every timer
/// that comes due, in order.
@MainActor
private final class ManualLiveClock: LiveClock {
    final class Timer: LiveTimer {
        let at: Date
        let body: @MainActor () -> Void
        var cancelled = false
        init(at: Date, body: @escaping @MainActor () -> Void) {
            self.at = at
            self.body = body
        }
        func cancel() { cancelled = true }
    }

    private(set) var now: Date
    private var timers: [Timer] = []

    init(now: Date) { self.now = now }

    func after(_ seconds: TimeInterval, _ body: @escaping @MainActor () -> Void) -> any LiveTimer {
        let timer = Timer(at: now.addingTimeInterval(seconds), body: body)
        timers.append(timer)
        return timer
    }

    /// The times of the timers still pending.
    var pending: [Date] { timers.filter { !$0.cancelled }.map(\.at) }

    func advance(by seconds: TimeInterval) {
        let end = now.addingTimeInterval(seconds)
        while let next = timers.filter({ !$0.cancelled && $0.at <= end }).min(by: { $0.at < $1.at }) {
            timers.removeAll { $0 === next }
            now = next.at
            next.body()
        }
        timers.removeAll { $0.cancelled }
        now = end
    }
}

/// The stream, driven by the test.
private final class FakeEventSource: EventSource, @unchecked Sendable {
    private let lock = NSLock()
    private var _starts: [(root: String, since: UInt64)] = []
    private var _stops = 0
    private var handler: (@Sendable ([FsChangeRecord], UInt64) -> Void)?

    var starts: [(root: String, since: UInt64)] { lock.withLock { _starts } }
    var stops: Int { lock.withLock { _stops } }
    var running: Bool { lock.withLock { handler != nil } }

    func start(root: String, since: UInt64,
               handler: @escaping @Sendable ([FsChangeRecord], UInt64) -> Void) -> Bool {
        lock.withLock {
            _starts.append((root, since))
            self.handler = handler
        }
        return true
    }

    func stop() {
        lock.withLock {
            _stops += 1
            handler = nil
        }
    }

    /// One FSEvents callback: `paths` with `flags`, ids from `firstId` up.
    func send(_ paths: [String], flags: UInt32 = 0, firstId: UInt64) {
        let records = paths.enumerated().map { i, p in FsChangeRecord(path: p, flags: flags, id: firstId + UInt64(i)) }
        let handler = lock.withLock { self.handler }
        handler?(records, firstId + UInt64(paths.count - 1))
    }
}

@MainActor
private final class FakeSampler: FrontmostSampling {
    var next = FrontmostSample(frontmost: "com.apple.Safari", withWindows: ["com.apple.Safari", "com.docker.docker"])
    func sample() -> FrontmostSample { next }
}

private let plainLaunch = LaunchArgs([:], release: false)
private let root = "/System/Volumes/Data"

private func disk() -> DiskInfo {
    DiskInfo(name: "Macintosh HD", capacity: 994_000_000_000, free: 103_000_000_000, purgeable: nil,
             used: 891_000_000_000, unattributed: 0, macos: 0, systemData: 0, everythingElse: 0,
             categoryBytes: Array(repeating: 0, count: 17), files: 1)
}

/// Wait on the main actor until `condition` holds, at most `timeout`.
@MainActor
private func waitUntil(_ timeout: Duration = .seconds(10), _ condition: () -> Bool) async -> Bool {
    let clock = ContinuousClock()
    let deadline = clock.now + timeout
    while !condition() {
        if clock.now >= deadline { return false }
        try? await Task.sleep(for: .milliseconds(10))
    }
    return true
}

/// An app over a fake engine whose snapshot has event id `startId`, with
/// live updates on the fakes; launched, the stream started.
@MainActor
private struct Harness {
    let fake = FakeEngine()
    let source = FakeEventSource()
    let clock: ManualLiveClock
    let sampler = FakeSampler()
    let center = NotificationCenter()
    let settings = SettingsStore.scratch()
    /// The wait before Suggestions follow live changes.
    let reclaimSleeper = ManualSleeper()
    /// The wait between two shown live changes.
    let showSleeper = ManualSleeper()
    let app: AppModel

    init(startId: UInt64 = 4_242, now: Date = Harness.noon()) async {
        clock = ManualLiveClock(now: now)
        fake.startId = startId
        fake.loadSnapshotHandler = { LoadInfo(generation: 1, nodes: 10, ageSecs: 60, disk: disk()) }
        fake.diskHandler = { disk() }
        app = AppModel(launchArgs: plainLaunch, engine: EngineClient(engine: fake), settings: settings,
                       sleeper: ManualSleeper(), reclaimSleeper: reclaimSleeper, showSleeper: showSleeper)
        await app.enableLive(LiveConfig(source: source, clock: clock, sampler: sampler, center: center, root: root,
                                        calendar: .current))
        await app.launch()
    }

    /// Today at noon, local time.
    static func noon() -> Date {
        Calendar.current.date(bySettingHour: 12, minute: 0, second: 0, of: Date()) ?? Date()
    }

    var batches: Int { fake.live.batches.count }
}

@Test @MainActor func catchUpStartsFromTheSnapshotId() async {
    let h = await Harness(startId: 4_242)
    #expect(await waitUntil { h.source.starts.count == 1 })
    #expect(h.source.starts.first?.root == root)
    #expect(h.source.starts.first?.since == 4_242)
    #expect(h.app.liveState == .catchingUp)
    #expect(h.fake.live.states.first == .catchingUp)
    // The settings with this Mac's time zone: once the engine is made
    // (before the snapshot loads), and again when the controller starts.
    #expect(h.fake.live.overTimeSettings.count == 2)
    #expect(h.fake.live.overTimeSettings.allSatisfy { $0.tzOffsetSecs == Int32(TimeZone.current.secondsFromGMT()) })
    #expect(h.fake.live.overTimeSettings.first?.alertBytes == 5_000_000_000)
}

@Test @MainActor func catchingUpUntilHistoryDoneThenWatching() async {
    let h = await Harness()
    #expect(await waitUntil { h.source.running })
    h.source.send(["/Users/me/Downloads"], firstId: 4_300)
    #expect(await waitUntil { h.batches == 1 })
    #expect(await waitUntil { h.app.live?.lastAppliedId == 4_300 })
    #expect(h.app.liveState == .catchingUp)
    #expect(h.app.liveStatusLine == "Catching up…")
    // No launch sample before the catch-up ends.
    #expect(h.fake.live.samples.isEmpty)

    h.clock.advance(by: LiveController.batchGap)
    h.source.send([root], flags: 0x10, firstId: 4_301)
    #expect(await waitUntil { h.app.liveState == .watching })
    #expect(h.app.liveStatusLine == "Watching")
    #expect(await waitUntil { h.fake.live.samples == [.launch] })
}

@Test @MainActor func batchesAtMostOncePer1_5Seconds() async {
    let h = await Harness()
    #expect(await waitUntil { h.source.running })
    let start = h.clock.now
    h.source.send(["/Users/me/a"], firstId: 10_000)
    #expect(await waitUntil { h.batches == 1 })

    h.clock.advance(by: 0.5)
    h.source.send(["/Users/me/b"], firstId: 10_001)
    h.clock.advance(by: 0.5)
    h.source.send(["/Users/me/c", "/Users/me/d"], firstId: 10_002)
    // Both wait for one timer at 1.5 s after the first apply.
    let due = start.addingTimeInterval(LiveController.batchGap)
    #expect(await waitUntil { h.clock.pending.contains(due) })
    try? await Task.sleep(for: .milliseconds(50))
    #expect(h.batches == 1)

    h.clock.advance(by: 0.49)
    try? await Task.sleep(for: .milliseconds(50))
    #expect(h.batches == 1)
    h.clock.advance(by: 0.01)
    #expect(await waitUntil { h.batches == 2 })
    let second = h.fake.live.batches.last
    #expect(second?.events.map(\.path) == ["/Users/me/b", "/Users/me/c", "/Users/me/d"])
    #expect(second?.lastEventId == 10_003)
}

@Test @MainActor func changeSummaryBumpsContentVersion() async {
    let h = await Harness()
    h.fake.applyChangesHandler = { _, last in
        ChangeSummary(contentVersion: 7, appliedEventId: last, grew: 4_096, state: .watching)
    }
    #expect(await waitUntil { h.source.running })
    let before = h.app.contentVersion
    h.source.send(["/Users/me/Desktop"], firstId: 5_000)
    #expect(await waitUntil { h.app.contentVersion == before + 1 })

    // The same engine version again (nothing changed): no reload.
    h.clock.advance(by: LiveController.batchGap)
    h.source.send(["/Users/me/Desktop"], firstId: 5_001)
    #expect(await waitUntil { h.batches == 2 })
    #expect(await waitUntil { h.app.live?.lastAppliedId == 5_001 })
    #expect(h.app.contentVersion == before + 1)
}

@Test @MainActor func rootChangedShowsNeedsRescanAndNeverScansByItself() async {
    let h = await Harness()
    #expect(await waitUntil { h.source.running })
    h.source.send([root], flags: 0x20, firstId: 6_000)
    #expect(await waitUntil { h.app.liveState.isNeedsRescan })
    #expect(h.app.liveStatusLine == "Needs a rescan")
    try? await Task.sleep(for: .milliseconds(100))
    #expect(h.app.phase == .ready)
    #expect(!h.fake.calls.map(\.method).contains("startScan"))
    // Turning the setting off and on doesn't hide it: only a scan does.
    h.settings.keepUpToDate = false
    #expect(await waitUntil { h.source.stops == 1 })
    h.settings.keepUpToDate = true
    #expect(await waitUntil { h.source.starts.count == 2 })
    #expect(await waitUntil { h.app.liveState.isNeedsRescan })
}

@Test @MainActor func settingOffStopsTheStreamAndShowsPaused() async {
    let h = await Harness()
    #expect(await waitUntil { h.source.running })
    h.settings.keepUpToDate = false
    #expect(await waitUntil { h.source.stops == 1 && h.app.liveState == .paused })
    #expect(!h.source.running)
    #expect(h.app.liveStatusLine == "Paused")
    #expect(await waitUntil { h.fake.live.states.last == .paused })

    // On again: caught up from the engine's id.
    h.fake.startId = 7_000
    h.settings.keepUpToDate = true
    #expect(await waitUntil { h.source.starts.count == 2 })
    #expect(h.source.starts.last?.since == 7_000)
    #expect(await waitUntil { h.app.liveState == .catchingUp })
}

@Test @MainActor func settingOffAtLaunchNeverStartsTheStream() async {
    let settings = SettingsStore.scratch()
    settings.keepUpToDate = false
    let fake = FakeEngine()
    fake.startId = 1
    fake.loadSnapshotHandler = { LoadInfo(generation: 1, nodes: 10, ageSecs: 60, disk: disk()) }
    let source = FakeEventSource()
    let app = AppModel(launchArgs: plainLaunch, engine: EngineClient(engine: fake), settings: settings,
                       sleeper: ManualSleeper())
    await app.enableLive(LiveConfig(source: source, clock: ManualLiveClock(now: Date()), sampler: FakeSampler(),
                                    center: NotificationCenter(), root: root, calendar: .current))
    await app.launch()
    #expect(await waitUntil { fake.live.states.last == .paused })
    #expect(source.starts.isEmpty)
    #expect(app.liveStatusLine == "Paused")
}

@Test @MainActor func sleepSavesAndWakeResumesFromLastId() async {
    let h = await Harness(startId: 100)
    #expect(await waitUntil { h.source.running })
    h.source.send(["/Users/me/Movies"], firstId: 150)
    #expect(await waitUntil { h.app.live?.lastAppliedId == 150 })

    h.center.post(name: NSWorkspace.willSleepNotification, object: nil)
    #expect(await waitUntil { h.fake.live.saves == 1 })

    h.center.post(name: NSWorkspace.didWakeNotification, object: nil)
    #expect(await waitUntil { h.source.starts.count == 2 })
    #expect(h.source.stops == 1)
    #expect(h.source.starts.last?.since == 150)
    #expect(await waitUntil { h.app.liveState == .catchingUp })
}

@Test @MainActor func minuteTickFlushesHistoryAndSendsFrontmost() async {
    let h = await Harness()
    #expect(await waitUntil { h.source.running })
    h.clock.advance(by: 59)
    try? await Task.sleep(for: .milliseconds(50))
    #expect(h.fake.live.flushes == 0)
    h.clock.advance(by: 1)
    #expect(await waitUntil { h.fake.live.flushes == 1 && h.fake.live.frontmost.count == 1 })
    #expect(h.fake.live.frontmost.first?.frontmost == "com.apple.Safari")
    #expect(h.fake.live.frontmost.first?.withWindows == ["com.apple.Safari", "com.docker.docker"])
    // Same day: no daily sample.
    #expect(!h.fake.live.samples.contains(.daily))

    h.clock.advance(by: 60)
    #expect(await waitUntil { h.fake.live.flushes == 2 && h.fake.live.frontmost.count == 2 })
}

@Test @MainActor func firstTickOfANewDayTakesADailySample() async {
    let late = Calendar.current.date(bySettingHour: 23, minute: 59, second: 30, of: Date()) ?? Date()
    let h = await Harness(now: late)
    #expect(await waitUntil { h.source.running })
    h.clock.advance(by: 60)
    #expect(await waitUntil { h.fake.live.samples.filter { $0 == .daily }.count == 1 })
    h.clock.advance(by: 60)
    #expect(await waitUntil { h.fake.live.flushes == 2 })
    #expect(h.fake.live.samples.filter { $0 == .daily }.count == 1)
}

@Test func liveIsNeverStartedUnderAFixtureAuditSmokeOrPerf() {
    #expect(LiveController.allowed(LaunchArgs([:], release: false)))
    #expect(!LiveController.allowed(LaunchArgs(["GrainFixture": "/tmp/f"], release: false)))
    #expect(!LiveController.allowed(LaunchArgs(["GrainUIAudit": "/tmp/a.json"], release: false)))
    #expect(!LiveController.allowed(LaunchArgs(["GrainSmoke": "YES"], release: false)))
    #expect(!LiveController.allowed(LaunchArgs(["GrainPerfReport": "/tmp/p.json"], release: false)))
}

/// The real stream, on a temp folder only (never the disk): a file written
/// there arrives as a batch whose path is its folder, with a real event id.
@Test func fsEventWatcherReportsAWriteInATempFolder() async throws {
    let dir = TestDirs.temp()
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    defer { TestDirs.remove(dir) }
    let real = dir.path(percentEncoded: false)
    let got = Locked<[(paths: [String], last: UInt64)]>([])
    let watcher = FSEventWatcher()
    #expect(watcher.start(root: real, since: 0) { records, last in
        got.mutate { $0.append((records.map(\.path), last)) }
    })
    defer { watcher.stop() }
    // The stream needs a moment before it sees writes.
    try await Task.sleep(for: .milliseconds(300))
    try Data("x".utf8).write(to: dir.appending(path: "new.txt"))
    let clock = ContinuousClock()
    let deadline = clock.now + .seconds(10)
    // FSEvents reports the real path (/private/var/…): match on the name.
    let folder = dir.lastPathComponent
    while clock.now < deadline, !got.value.contains(where: { b in b.paths.contains { $0.contains(folder) } }) {
        try await Task.sleep(for: .milliseconds(50))
    }
    let batch = got.value.first { b in b.paths.contains { $0.contains(folder) } }
    #expect(batch != nil, "got \(got.value.map(\.paths)) for \(folder)")
    #expect((batch?.last ?? 0) > 0)
}

private func scanned() -> ScanSummary {
    ScanSummary(generation: 2, files: 10, skipped: 0, elapsedMs: 5, snapshotSaved: false, disk: disk())
}

// MARK: - final review

@Test @MainActor func liveBatchesReachSuggestionsAtMostEveryTwoMinutes() async {
    // Final review 1: a busy disk mustn't rebuild Suggestions per batch.
    let h = await Harness()
    #expect(await waitUntil { h.source.running })
    let before = h.app.reclaimVersion
    for i in 0..<3 {
        if i > 0 { h.clock.advance(by: LiveController.batchGap) }
        h.source.send(["/Users/me/Downloads"], firstId: 9_000 + UInt64(i))
        #expect(await waitUntil { h.batches == i + 1 })
    }
    #expect(await waitUntil { h.app.live?.lastAppliedId == 9_002 })
    // The map and lists follow every batch; Suggestions wait.
    #expect(h.app.reclaimVersion == before)
    #expect(await h.reclaimSleeper.untilSleeping() == AppModel.liveReclaimEvery)
    #expect(h.reclaimSleeper.pending == 1, "one wait for all three batches")
    h.reclaimSleeper.wake()
    #expect(await waitUntil { h.app.reclaimVersion == before + 1 })

    // A change Grain made itself reaches them at once, and covers a pending
    // live one.
    h.clock.advance(by: LiveController.batchGap)
    h.source.send(["/Users/me/Downloads"], firstId: 9_100)
    #expect(await h.reclaimSleeper.untilSleeping() != nil)
    await h.app.commandRan(folder: nil)
    #expect(h.app.reclaimVersion == before + 2)
    #expect(await waitUntil { h.reclaimSleeper.pending == 0 }, "the pending wait was cancelled")
    try? await Task.sleep(for: .milliseconds(50))
    #expect(h.app.reclaimVersion == before + 2)
}

@Test @MainActor func compactionMakesEveryModelReadAgain() async {
    // Final review 4 and 11: a new generation, and its content versions
    // start again.
    let h = await Harness()
    #expect(await waitUntil { h.source.running })
    h.source.send(["/Users/me/Desktop"], firstId: 5_000)
    #expect(await waitUntil { h.app.live?.lastAppliedId == 5_000 })
    let (index, content, reclaim) = (h.app.indexVersion, h.app.contentVersion, h.app.reclaimVersion)

    // Nothing to compact: nothing moves.
    await h.app.compactIfIdle()
    #expect(h.app.indexVersion == index)

    h.fake.compacts = true
    await h.app.compactIfIdle()
    #expect(h.app.indexVersion == index + 1)
    #expect(h.app.contentVersion == content + 1)
    #expect(h.app.reclaimVersion == reclaim + 1)

    // The new generation's first batch has version 1, as the old one's
    // did: it still reaches the screen.
    h.fake.compacts = false
    h.clock.advance(by: LiveController.batchGap)
    h.source.send(["/Users/me/Desktop"], firstId: 5_001)
    #expect(await waitUntil { h.app.contentVersion == content + 2 })
}

@Test @MainActor func aScanEndsACatchUpThatNeverSawHistoryDone() async {
    // Final review 3: the HistoryDone record was in a batch that needed a
    // rescan; after the scan the state is Watching.
    let h = await Harness()
    #expect(await waitUntil { h.source.running })
    #expect(h.app.liveState == .catchingUp)
    h.app.scanFinished(scanned())
    #expect(await waitUntil { h.app.liveState == .watching })
    #expect(await waitUntil { h.fake.live.states.last == .watching })
    #expect(h.app.liveStatusLine == "Watching")
}

@Test @MainActor func overTimeSettingsAreSentBeforeTheSnapshotLoads() async {
    // Final review 8: the first sample and Storage Health use the local day.
    let h = await Harness()
    let methods = h.fake.calls.map(\.method)
    let push = methods.firstIndex(of: "setOverTimeSettings")
    let load = methods.firstIndex(of: "loadSnapshot")
    #expect(push != nil && load != nil)
    if let push, let load { #expect(push < load, "\(methods)") }
}

@Test @MainActor func theTickSendsTheTimeZoneAgainWhenItsOffsetMoves() async {
    // Final review 8: daylight saving or travel while Grain keeps running.
    let fake = FakeEngine()
    fake.startId = 1
    let clock = ManualLiveClock(now: Harness.noon())
    var offset: Int32 = 3_600
    let live = LiveController(
        engine: EngineClient(engine: fake),
        config: LiveConfig(source: FakeEventSource(), clock: clock, sampler: FakeSampler(),
                           center: NotificationCenter(), root: root, calendar: .current),
        keepUpToDate: { true }, overTimeSettings: { .defaults(tzOffsetSecs: offset) })
    await live.start()
    #expect(await waitUntil { fake.live.overTimeSettings.map(\.tzOffsetSecs) == [3_600] })
    clock.advance(by: LiveController.tickEvery)
    #expect(await waitUntil { fake.live.flushes == 1 })
    #expect(fake.live.overTimeSettings.count == 1, "the same offset isn't sent again")
    offset = 7_200
    clock.advance(by: LiveController.tickEvery)
    #expect(await waitUntil { fake.live.overTimeSettings.map(\.tzOffsetSecs) == [3_600, 7_200] })
    live.stop()
}

@Test @MainActor func withNoWindowOpenBatchesWaitAMinuteAndTheEngineIsTold() async {
    // On-screen finding F5: with the window closed, every 1.5 s batch
    // recounted the disk and warmed the map's caches for nobody.
    let h = await Harness()
    #expect(await waitUntil { h.source.running })
    h.source.send([root], flags: 0x10, firstId: 4_300)
    #expect(await waitUntil { h.app.liveState == .watching })
    await h.app.windowsOpen(false)
    #expect(h.fake.live.viewing == [false])
    #expect(h.app.live?.gap == LiveController.idleBatchGap)
    // A minute since the last apply: the next batch goes at once.
    h.clock.advance(by: LiveController.idleBatchGap)
    let applied = h.batches
    let start = h.clock.now
    h.source.send(["/Users/me/a"], firstId: 10_000)
    #expect(await waitUntil { h.batches == applied + 1 })
    h.source.send(["/Users/me/b"], firstId: 10_001)
    let due = start.addingTimeInterval(LiveController.idleBatchGap)
    #expect(await waitUntil { h.clock.pending.contains(due) })
    h.clock.advance(by: LiveController.batchGap)
    try? await Task.sleep(for: .milliseconds(50))
    #expect(h.batches == applied + 1, "applied before the idle gap")
    // A window opens: what waits is applied at once.
    await h.app.windowsOpen(true)
    #expect(h.fake.live.viewing == [false, true])
    #expect(await waitUntil { h.batches == applied + 2 })
    #expect(h.app.live?.gap == LiveController.batchGap)
}

@Test @MainActor func aCatchUpWithNoWindowStillAppliesEvery1_5Seconds() async {
    let h = await Harness()
    #expect(await waitUntil { h.source.running })
    await h.app.windowsOpen(false)
    #expect(h.app.liveState == .catchingUp)
    #expect(h.app.live?.gap == LiveController.batchGap)
}

@Test @MainActor func aWindowNobodyCanSeeWaitsAndCatchesUpOnce() async {
    // The window-open follow-up to F5: open, but covered or the screen
    // locked, is treated as closed; seen again, what waited shows once.
    let h = await Harness()
    #expect(await waitUntil { h.source.running })
    h.source.send([root], flags: 0x10, firstId: 4_300)
    #expect(await waitUntil { h.app.liveState == .watching })
    await h.app.setSeen(false)
    #expect(!h.app.viewing && h.app.windowOpen)
    #expect(h.fake.live.viewing == [false])
    #expect(h.app.live?.gap == LiveController.idleBatchGap)
    let content = h.app.contentVersion
    h.fake.applyChangesHandler = { _, last in
        ChangeSummary(contentVersion: last, appliedEventId: last, grew: 4_096, state: .watching)
    }
    h.clock.advance(by: LiveController.idleBatchGap)
    let applied = h.batches
    h.source.send(["/Users/me/a"], firstId: 10_000)
    #expect(await waitUntil { h.batches == applied + 1 })
    try? await Task.sleep(for: .milliseconds(50))
    #expect(h.app.contentVersion == content, "shown to nobody")
    #expect(h.app.liveBehind)
    // Seen again: the engine is told (it warms the map's caches), then the
    // screen reads once.
    await h.app.setSeen(true)
    #expect(h.fake.live.viewing == [false, true])
    #expect(h.app.contentVersion == content + 1)
    #expect(h.app.lastChangeLive)
    #expect(h.app.live?.gap == LiveController.batchGap)
}

@Test @MainActor func liveChangesAreShownAtMostEvery5SecondsWhileSeen() async {
    let h = await Harness()
    #expect(await waitUntil { h.source.running })
    h.fake.applyChangesHandler = { _, last in
        ChangeSummary(contentVersion: last, appliedEventId: last, grew: 4_096, state: .watching)
    }
    let content = h.app.contentVersion
    h.source.send(["/Users/me/a"], firstId: 5_000)
    #expect(await waitUntil { h.app.contentVersion == content + 1 }, "the first change shows at once")
    #expect(await h.showSleeper.untilSleeping() == AppModel.liveShowEvery)
    // Two more batches within the 5 s: applied, not shown yet.
    for id in [5_001, 5_002] as [UInt64] {
        h.clock.advance(by: LiveController.batchGap)
        h.source.send(["/Users/me/b"], firstId: id)
        #expect(await waitUntil { h.app.live?.lastAppliedId == id })
    }
    #expect(h.app.contentVersion == content + 1)
    // 5 s on: both shown together, and the wait starts again.
    h.showSleeper.wake()
    #expect(await waitUntil { h.app.contentVersion == content + 2 })
    #expect(await h.showSleeper.untilSleeping() != nil)
    // Nothing came in meanwhile: the wait ends; the next change shows at once.
    h.showSleeper.wake()
    #expect(await waitUntil { h.showSleeper.pending == 0 })
    try? await Task.sleep(for: .milliseconds(50))
    #expect(h.app.contentVersion == content + 2)
    h.clock.advance(by: LiveController.batchGap)
    h.source.send(["/Users/me/c"], firstId: 5_003)
    #expect(await waitUntil { h.app.contentVersion == content + 3 })
}

@Test func anExpensiveApplyStretchesTheGap() {
    // A cheap apply keeps the 1.5 s gap; a 1 s apply waits 9 s; never past 30 s.
    #expect(LiveController.gap(afterCost: 0.05) == LiveController.batchGap)
    #expect(LiveController.gap(afterCost: 1) == 9)
    #expect(LiveController.gap(afterCost: 10) == LiveController.maxCostGap)
}
