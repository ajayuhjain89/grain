import Foundation
@preconcurrency import GrainFFI
import Testing
@testable import Grain

/// Power the test drives: low or not, and a change signal.
private final class FakePower: PowerSource, @unchecked Sendable {
    private let lock = NSLock()
    private var low: Bool
    private var continuation: AsyncStream<Void>.Continuation?
    private let stream: AsyncStream<Void>

    init(low: Bool = false) {
        self.low = low
        var c: AsyncStream<Void>.Continuation?
        stream = AsyncStream { c = $0 }
        continuation = c
    }

    func onBatteryBelow20() -> Bool { lock.withLock { low } }
    func changes() -> AsyncStream<Void> { stream }

    func set(low: Bool) {
        lock.withLock { self.low = low }
        continuation?.yield()
    }
}

/// The order things happened in, across the fakes.
private final class Log: @unchecked Sendable {
    private let lock = NSLock()
    private var _events: [String] = []
    var events: [String] { lock.withLock { _events } }
    func add(_ e: String) { lock.withLock { _events.append(e) } }
    func count(_ prefix: String) -> Int { events.filter { $0.hasPrefix(prefix) }.count }
}

private struct FakeReader: ContentReading {
    let log: Log
    func read(_ req: ContentRequest) async -> ContentRec {
        log.add("read \(req.path)")
        return ContentRec(textHits: nil, vision: VisionRec(document: false, faces: 0, textHits: TextHitsRec(
            validated: [], formatOnly: [], strongTerms: [], weakTerms: [])), archiveNames: nil, readable: true,
                          partial: false, cameraMake: nil, aiSource: false)
    }
}

private func req(_ n: Int) -> ContentRequest {
    ContentRequest(key: FileKeyRec(dev: 1, inode: UInt64(n), mtime: 0, size: 1), path: "/f\(n)", kind: .screenshots)
}

private struct Rig {
    let app: AppModel
    let fake: FakeEngine
    let scheduler: RelevanceScheduler
    let power: FakePower
    let log: Log
}

/// A scheduler over a fake engine whose `needsContent` answers `batches` in
/// turn (then nothing), with a fake pass 1, reader and power.
@MainActor
private func rig(batches: [[ContentRequest]], low: Bool = false, repeatLast: Bool = false,
                 pass1: CollectResult = CollectResult(files: 3, spotlightOff: true, ended: true, fallback: true),
                 reloadGap: Duration = .zero, pageChanges: Bool = true,
                 dupesPoll: Duration = .seconds(1)) -> Rig {
    let fake = FakeEngine()
    let log = Log()
    let queue = Locked(batches)
    fake.needsContentHandler = { _ in
        log.add("needs")
        var next: [ContentRequest] = []
        queue.mutate { q in
            guard let first = q.first else { return }
            if !(repeatLast && q.count == 1) { q.removeFirst() }
            next = first
        }
        return next
    }
    // Each put changes the page the next ask applies (the stamp moves).
    fake.putContentHandler = { key, _ in
        log.add("put \(key.inode)")
        if pageChanges { fake.bumpStamp() }
    }
    fake.beforeSuggestions = { log.add("reload") }
    let app = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: fake),
                       probe: FullDiskAccess(), settings: .scratch(), mover: FakeMover())
    let reclaim = ReclaimModel(app: app)
    let power = FakePower(low: low)
    let scheduler = RelevanceScheduler(app: app, reclaim: reclaim, power: power, collect: { _ in
        log.add("pass1")
        return pass1
    }, reader: { _ in FakeReader(log: log) }, reloadGap: reloadGap, dupesPoll: dupesPoll)
    return Rig(app: app, fake: fake, scheduler: scheduler, power: power, log: log)
}

private func summary() -> ScanSummary {
    let gb = FakeReclaim.gb
    return ScanSummary(generation: 1, files: 1000, skipped: 0, elapsedMs: 10, snapshotSaved: false,
                       disk: DiskInfo(name: "Macintosh HD", capacity: 994 * gb, free: 103 * gb, purgeable: nil,
                                      used: 891 * gb, unattributed: 0, macos: 12 * gb, systemData: 22 * gb,
                                      everythingElse: 0, categoryBytes: Array(repeating: 0, count: 17), files: 1000))
}

/// Waits for `condition` with a deadline; false when it never held. The
/// bound is `ManualSleeper.bound`: under a busy parallel `make test` the
/// main actor can stall for ~9 s, which overran the old 10 s bound
/// (noReloadWhenThePageDidntChange). It only matters when the condition
/// never holds; the checks themselves are unchanged.
@MainActor
private func waitUntil(timeout: Duration = ManualSleeper.bound, _ condition: () -> Bool) async -> Bool {
    let deadline = ContinuousClock.now + timeout
    while !condition() {
        if ContinuousClock.now >= deadline { return false }
        try? await Task.sleep(for: .milliseconds(5))
    }
    return true
}

/// Lets queued work run for `d` (to show that something did NOT happen).
private func settle(_ d: Duration = .milliseconds(250)) async {
    try? await Task.sleep(for: d)
}

@Test @MainActor func pass2FollowsPass1() async {
    let r = rig(batches: [(0..<50).map(req), (50..<60).map(req)])
    r.app.scanFinished(summary())
    r.scheduler.start()
    guard await waitUntil({ r.scheduler.idle }) else {
        Issue.record("pass 2 never finished: \(r.log.events)")
        return
    }
    let events = r.log.events
    #expect(events.first == "pass1")
    #expect(r.log.count("pass1") == 1)
    #expect(r.log.count("read ") == 60)
    #expect(r.log.count("put ") == 60)
    // Every read after pass 1, and the first ask after it too.
    #expect(events.firstIndex(of: "needs")! > events.firstIndex(of: "pass1")!)
    #expect(r.scheduler.spotlightOff && r.scheduler.fallback)
    // Pass 1 ran once for this generation: a trash doesn't run it again.
    await r.app.commandRan(folder: nil)
    #expect(r.app.indexVersion == 1)
    await settle()
    #expect(r.log.count("pass1") == 1)
}

@Test @MainActor func pausesOnLowBatteryAndResumes() async {
    let r = rig(batches: [(0..<5).map(req)], low: true)
    r.app.scanFinished(summary())
    r.scheduler.start()
    // Pass 1 still runs on battery (spec §8); pass 2 waits.
    guard await waitUntil({ r.log.count("pass1") == 1 && r.scheduler.paused }) else {
        Issue.record("never paused: \(r.log.events)")
        return
    }
    await settle()
    #expect(r.log.count("needs") == 0)
    #expect(r.log.count("read ") == 0)
    r.power.set(low: false)
    guard await waitUntil({ r.scheduler.idle }) else {
        Issue.record("never resumed: \(r.log.events)")
        return
    }
    #expect(r.log.count("read ") == 5)
    #expect(!r.scheduler.paused)
}

@Test @MainActor func pausesDuringAScan() async {
    let r = rig(batches: [(0..<3).map(req), (3..<6).map(req)])
    r.fake.startScanHandler = { _, _ in ScanTask(noPointer: .init()) }
    r.app.scanFinished(summary())
    await r.app.scanTapped()
    r.scheduler.start()
    guard await waitUntil({ r.scheduler.paused }) else {
        Issue.record("never paused for the scan: \(r.log.events)")
        return
    }
    await settle()
    // Nothing runs while the index is being replaced.
    #expect(r.log.events.isEmpty, "\(r.log.events)")
    r.app.scanFinished(summary())
    guard await waitUntil({ r.scheduler.idle }) else {
        Issue.record("never resumed after the scan: \(r.log.events)")
        return
    }
    #expect(r.log.count("pass1") == 1, "one pass 1 for the new generation")
    #expect(r.log.count("read ") == 6)
}

@Test @MainActor func reloadsSuggestionsAfterEachBatch() async {
    let r = rig(batches: [(0..<3).map(req), (3..<5).map(req)])
    r.app.scanFinished(summary())
    r.scheduler.start()
    guard await waitUntil({ r.scheduler.idle }) else {
        Issue.record("pass 2 never finished: \(r.log.events)")
        return
    }
    let e = r.log.events.filter { $0 == "pass1" || $0 == "needs" || $0 == "reload" || $0.hasPrefix("put ") }
    // Pass 1 ended → reload; each batch's puts → the next ask applies them
    // → reload. No reload when nothing new was put.
    #expect(e == ["pass1", "reload", "needs", "put 0", "put 1", "put 2", "needs", "reload", "put 3", "put 4",
                  "needs", "reload"], "\(e)")
}

@Test @MainActor func reloadsAtMostEveryGapAndAlwaysAtTheEnd() async {
    // A long gap: the batches in between show nothing; the end shows all.
    let r = rig(batches: [(0..<3).map(req), (3..<5).map(req), (5..<6).map(req)], reloadGap: .seconds(3600))
    r.app.scanFinished(summary())
    r.scheduler.start()
    guard await waitUntil({ r.scheduler.idle }) else {
        Issue.record("pass 2 never finished: \(r.log.events)")
        return
    }
    let e = r.log.events.filter { $0 == "pass1" || $0 == "needs" || $0 == "reload" }
    #expect(e == ["pass1", "reload", "needs", "needs", "needs", "needs", "reload"], "\(e)")
}

@Test @MainActor func noReloadWhenThePageDidntChange() async {
    // Content was put, but the engine's page stayed the same: no redraw.
    let r = rig(batches: [(0..<3).map(req), (3..<5).map(req)], pageChanges: false)
    r.app.scanFinished(summary())
    r.scheduler.start()
    guard await waitUntil({ r.scheduler.idle }) else {
        Issue.record("pass 2 never finished: \(r.log.events)")
        return
    }
    let e = r.log.events.filter { $0 == "pass1" || $0 == "needs" || $0 == "reload" }
    #expect(e == ["pass1", "reload", "needs", "needs", "needs"], "\(e)")
}

@Test @MainActor func stopsWhenNothingIsLeft() async {
    // The engine keeps asking for the same files (say they stay unknown):
    // each is read once, and the loop ends.
    let r = rig(batches: [(0..<4).map(req)], repeatLast: true)
    r.app.scanFinished(summary())
    r.scheduler.start()
    guard await waitUntil({ r.scheduler.idle }) else {
        Issue.record("never stopped: \(r.log.events)")
        return
    }
    await settle()
    #expect(r.log.count("read ") == 4)
    #expect(r.log.count("needs") == 2)
    // Nothing at all to read: idle at once.
    let empty = rig(batches: [])
    empty.app.scanFinished(summary())
    empty.scheduler.start()
    #expect(await waitUntil({ empty.scheduler.idle }))
    #expect(empty.log.count("read ") == 0)
}

@Test @MainActor func aFailedPass1NeverStopsPass2OrRepeats() async {
    let r = rig(batches: [(0..<2).map(req)], pass1: CollectResult(files: 0, spotlightOff: false, ended: false))
    r.app.scanFinished(summary())
    r.scheduler.start()
    guard await waitUntil({ r.scheduler.idle }) else {
        Issue.record("pass 2 never finished: \(r.log.events)")
        return
    }
    #expect(r.log.count("pass1") == 1)
    #expect(r.log.events.prefix(2) == ["pass1", "needs"], "no reload for a pass that didn't end")
    #expect(r.log.count("read ") == 2)
}

@Test @MainActor func noIndexNoWork() async {
    let r = rig(batches: [(0..<2).map(req)])
    r.scheduler.start()
    await settle()
    #expect(r.log.events.isEmpty)
}

@Test func neverStartsUnderFixtureAuditSmokeOrPerf() {
    #expect(RelevanceScheduler.allowed(LaunchArgs([:], release: false)))
    #expect(RelevanceScheduler.allowed(LaunchArgs(["GrainDataDir": "/tmp/d"], release: false)))
    #expect(!RelevanceScheduler.allowed(LaunchArgs(["GrainFixture": "/tmp/f"], release: false)))
    #expect(!RelevanceScheduler.allowed(LaunchArgs(["GrainUIAudit": "/tmp/a"], release: false)))
    #expect(!RelevanceScheduler.allowed(LaunchArgs(["GrainSmoke": "YES"], release: false)))
    #expect(!RelevanceScheduler.allowed(LaunchArgs(["GrainPerfReport": "/tmp/p.json"], release: false)))
}

/// Turns the power low once it has read `after` files.
private struct DrainingReader: ContentReading {
    let log: Log
    let power: FakePower
    let after: Int
    func read(_ req: ContentRequest) async -> ContentRec {
        let base = await FakeReader(log: log).read(req)
        if log.count("read ") == after { power.set(low: true) }
        try? await Task.sleep(for: .milliseconds(5))
        return base
    }
}

@Test @MainActor func lowBatteryPausesInTheMiddleOfABatch() async {
    let fake = FakeEngine()
    let log = Log()
    let batch = (0..<20).map(req)
    // The engine asks for the whole batch until each file is read.
    fake.needsContentHandler = { _ in
        log.add("needs")
        return batch
    }
    let app = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: fake),
                       probe: FullDiskAccess(), settings: .scratch(), mover: FakeMover())
    let power = FakePower()
    let scheduler = RelevanceScheduler(app: app, reclaim: ReclaimModel(app: app), power: power,
                                       collect: { _ in CollectResult(files: 0, spotlightOff: false, ended: false) },
                                       reader: { _ in DrainingReader(log: log, power: power, after: 3) })
    app.scanFinished(summary())
    scheduler.start()
    guard await waitUntil({ scheduler.paused }) else {
        Issue.record("never paused: \(log.events)")
        return
    }
    let readSoFar = log.count("read ")
    #expect(readSoFar >= 3 && readSoFar < 20, "\(readSoFar)")
    power.set(low: false)
    guard await waitUntil({ scheduler.idle }) else {
        Issue.record("never resumed: \(log.events)")
        return
    }
    // The rest of the batch, each file once.
    #expect(log.count("read ") == 20)
}

/// The duplicate check confirms groups while pass 2 is idle: when its
/// stamp moves, pass 2 asks again, so the new copies get read.
@Test @MainActor func aMovingDuplicatesStampRunsPass2Again() async {
    // Batches: one file, then nothing, then a duplicate copy.
    let r = rig(batches: [[req(1)], [], [req(2)]], dupesPoll: .milliseconds(20))
    r.fake.dupesPage = DupesPage(groups: [], similar: [], totals: TotalsRec(onDisk: 0, reclaimable: 0, shared: 0),
                                 status: DupesStatus(checking: true, percent: 30, unreadable: 0, stamp: 1),
                                 strategy: .recommended)
    r.app.scanFinished(summary())
    r.scheduler.start()
    guard await waitUntil({ r.scheduler.idle }) else {
        Issue.record("pass 2 never finished: \(r.log.events)")
        return
    }
    await settle()
    // The stamp didn't move: nothing more is asked.
    #expect(r.log.count("read ") == 1)
    #expect(r.log.count("needs") == 2)
    // A group is confirmed: the stamp moves while checking.
    r.fake.bumpDupesStamp()
    guard await waitUntil({ r.log.count("read ") == 2 }) else {
        Issue.record("pass 2 didn't run again: \(r.log.events)")
        return
    }
    #expect(r.log.events.contains("read /f2"))
    // The check ends: the poll stops after one last look.
    var done = r.fake.dupesPage
    done.status.checking = false
    done.status.stamp += 1
    r.fake.dupesPage = done
    guard await waitUntil({ r.scheduler.idle && r.log.count("needs") >= 5 }) else {
        Issue.record("pass 2 didn't look once more at the end: \(r.log.events)")
        return
    }
    await settle()
    let asks = r.fake.calls.filter { $0.method == "dupesStatus" }.count
    await settle()
    #expect(r.fake.calls.filter { $0.method == "dupesStatus" }.count == asks, "the poll stopped")
}
