import Foundation
@preconcurrency import GrainFFI
import Testing
@testable import Grain

/// Collects a ScanBridge's events on the main actor.
@MainActor
private final class EventLog {
    var progress: [UInt64] = []
    var finished = 0
    var failed: [FfiError] = []
    var eventsAfterEnd = 0
}

private func progress(files: UInt64) -> ScanProgressInfo {
    ScanProgressInfo(files: files, bytes: files * 4096, current: "/fixture", categoryBytes: Array(repeating: 0, count: 17),
                     topLevelDone: 0, topLevelTotal: 1, elapsedMs: files)
}

private func summary() -> ScanSummary {
    ScanSummary(generation: 1, files: 1000, skipped: 0, elapsedMs: 10, snapshotSaved: false,
                disk: DiskInfo(name: "Fixture", capacity: 1 << 30, free: 1 << 29, purgeable: nil, used: 1 << 29,
                               unattributed: 0, macos: 0, systemData: 0, everythingElse: 0,
                               categoryBytes: Array(repeating: 0, count: 17), files: 1000))
}

/// A bridge whose closures capture `log` weakly, as the app's model does.
@MainActor
private func bridge(_ log: EventLog, onEnd: @escaping @MainActor () -> Void = {}) -> ScanBridge {
    ScanBridge(
        onProgress: { [weak log] p in
            guard let log else { return }
            if log.finished > 0 || !log.failed.isEmpty { log.eventsAfterEnd += 1 }
            log.progress.append(p.files)
        },
        onFinished: { [weak log] _ in
            log?.finished += 1
            onEnd()
        },
        onFailed: { [weak log] e in
            log?.failed.append(e)
            onEnd()
        })
}

/// Runs `body` on a thread of its own, as the Rust scan thread does.
private func onScanThread(_ body: @escaping @Sendable () -> Void) {
    let thread = Thread(block: body)
    thread.name = "fake-scan"
    thread.start()
}

@Test @MainActor func callbacksArriveOnMainInOrder() async {
    let log = EventLog()
    await confirmation("finished arrives") { finished in
        await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in
            let b = bridge(log) {
                #expect(Thread.isMainThread)
                finished()
                done.resume()
            }
            onScanThread {
                #expect(!Thread.isMainThread)
                for i in 0..<1000 { b.onProgress(p: progress(files: UInt64(i))) }
                b.onFinished(s: summary())
            }
        }
    }
    #expect(log.progress == Array(0..<1000))
    #expect(log.finished == 1)
    #expect(log.eventsAfterEnd == 0)
}

@Test @MainActor func eventsAfterFinishedAreDropped() async {
    for endWithFailure in [false, true] {
        let log = EventLog()
        await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in
            let b = bridge(log) { done.resume() }
            onScanThread {
                b.onProgress(p: progress(files: 1))
                if endWithFailure { b.onFailed(e: .Cancelled) } else { b.onFinished(s: summary()) }
                // Everything after the end is dropped, including a second end.
                b.onProgress(p: progress(files: 2))
                b.onFinished(s: summary())
                b.onFailed(e: .Cancelled)
            }
        }
        // Let anything that was (wrongly) queued after the end run.
        await withCheckedContinuation { c in DispatchQueue.main.async { c.resume() } }
        #expect(log.progress == [1])
        #expect(log.finished == (endWithFailure ? 0 : 1))
        #expect(log.failed == (endWithFailure ? [.Cancelled] : []))
    }
}

@Test @MainActor func aReleasedModelIsNotKeptAlive() async {
    var log: EventLog? = EventLog()
    weak let weakLog = log
    let b = bridge(log!)
    log = nil
    #expect(weakLog == nil)
    b.onProgress(p: progress(files: 1))
    await withCheckedContinuation { c in DispatchQueue.main.async { c.resume() } }
}

@Test func engineCallsRunOffMain() async throws {
    let fake = FakeEngine()
    fake.childrenHandler = { _ in ChildPage(total: 0, rows: [], opensFiles: false) }
    fake.searchHandler = { _ in SearchResults(ready: true, hits: [], elapsedUs: 1) }
    fake.rootViewHandler = { _ in 7 }
    let client = EngineClient(engine: fake)

    _ = try await client.loadSnapshot()
    _ = try await client.layout(req: layoutRequest())
    _ = try await client.children(req: childrenRequest(limit: 50))
    _ = try await client.search(query: "mov", limit: 40, within: nil)
    #expect(try await client.rootView(lens: .type) == 7)
    _ = try await client.pathTo(node: NodeRef(generation: 1, id: 1))
    _ = try await client.history()
    _ = try await client.freedSince()
    #expect(try await client.refreshFolder(path: "/fixture") == .refreshed)
    await #expect(throws: FfiError.self) { try await client.disk() }

    let calls = fake.calls
    #expect(calls.map(\.method) == ["loadSnapshot", "layout", "children", "search", "rootView", "pathTo",
                                    "history", "freedSince", "refreshFolder", "disk"])
    #expect(calls.allSatisfy { !$0.onMain })
}

@Test @MainActor func engineCallsFromTheMainActorStillRunOffMain() async throws {
    let fake = FakeEngine()
    let client = EngineClient(engine: fake)
    _ = try await client.layout(req: layoutRequest())
    _ = try? await client.inspect(view: 1)
    #expect(fake.calls.map(\.method) == ["layout", "inspect"])
    #expect(fake.calls.allSatisfy { !$0.onMain })
}

@Test @MainActor func pageSyncIsTheOneMainThreadCall() throws {
    let fake = FakeEngine()
    fake.childrenHandler = { req in ChildPage(total: 200_000, rows: [], opensFiles: req.limit == 500) }
    let client = EngineClient(engine: fake)
    let page = try client.pageSync(childrenRequest(limit: 500))
    #expect(page.total == 200_000)
    #expect(page.opensFiles)
    #expect(fake.calls == [FakeEngine.Call(method: "children", onMain: true)])
}

@Test func refreshThatNeedsARescanSaysSo() async throws {
    let fake = FakeEngine()
    let client = EngineClient(engine: fake)
    fake.refreshFolderHandler = { path in throw FfiError.RescanNeeded(path: path) }
    #expect(try await client.refreshFolder(path: "/fixture/a") == .rescanNeeded)
    // Any other error still throws, an `Io` with the old text included.
    fake.refreshFolderHandler = { path in throw FfiError.NotFound(path: path) }
    await #expect(throws: FfiError.NotFound(path: "/fixture/a")) {
        try await client.refreshFolder(path: "/fixture/a")
    }
    let io = FfiError.Io(path: "/fixture/a", message: "the index is full: a full rescan is needed")
    fake.refreshFolderHandler = { _ in throw io }
    await #expect(throws: io) { try await client.refreshFolder(path: "/fixture/a") }
}

@Test func aPutBacksRefreshNeverHoldsUpTheMapsCalls() async throws {
    let fake = FakeEngine()
    let client = EngineClient(engine: fake)
    let release = DispatchSemaphore(value: 0)
    let order = Locked<[String]>([])
    let started = DispatchSemaphore(value: 0)
    fake.refreshFolderHandler = { _ in
        started.signal()
        // Bounded, so a regression fails the order check below instead of
        // hanging the suite.
        _ = release.wait(timeout: .now() + 30)
        order.mutate { $0.append("refresh done") }
    }
    let refresh = Task { try await client.refreshFolder(path: "/fixture/a.mov") }
    await withCheckedContinuation { c in DispatchQueue.global().async { started.wait(); c.resume() } }
    // While the refresh reads the disk, the map's calls still run.
    _ = try await client.layout(req: layoutRequest())
    _ = try? await client.inspect(view: 1)
    order.mutate { $0.append("map calls done") }
    release.signal()
    #expect(try await refresh.value == .refreshed)
    #expect(order.value == ["map calls done", "refresh done"])
}

/// The relevance calls (stage 3b, ruling F37): pass 1 and pass 2's ingest
/// on the utility relevance queue, the protected list with Suggestions on
/// the reclaim queue, and the UI's quick calls on the interactive one.
@Test func relevanceCallsRunOnTheUtilityQueue() async throws {
    let fake = FakeEngine()
    let client = EngineClient(engine: fake)
    let key = FileKeyRec(dev: 1, inode: 2, mtime: 3, size: 4)
    _ = try await client.relevanceScope(screenshotDir: "/Users/me/Desktop", downloadDirs: ["/Users/me/Downloads"])
    try await client.putUsage(batch: [])
    try await client.endUsagePass()
    _ = try await client.needsContent(limit: 50)
    _ = try await client.textHits(text: "hello")
    try await client.putContent(key: key, content: ContentRec(textHits: nil, vision: nil, archiveNames: nil,
                                                              readable: true, partial: false, cameraMake: nil, aiSource: false))
    _ = try await client.protectedFiles()
    _ = try await client.protectedPage(category: "financial", offset: 0, limit: 50)
    try await client.markNotSensitive(key: ItemKeyRec(path: "/Users/me/a.png", inode: 2))
    try await client.setLearning(on: false)
    _ = try await client.learningEnabled()
    try await client.resetLearning()
    _ = try await client.suggestionsStamp()

    let ran = Dictionary(fake.queues.map { ($0.method, $0) }, uniquingKeysWith: { a, _ in a })
    for m in ["relevanceScope", "putUsage", "endUsagePass", "needsContent", "textHits", "putContent"] {
        #expect(ran[m]?.label == "dev.grain.engine.relevance", "\(m)")
        #expect(ran[m]?.qos == QOS_CLASS_UTILITY, "\(m)")
    }
    for m in ["protectedFiles", "protectedPage"] {
        #expect(ran[m]?.label == "dev.grain.engine.reclaim", "\(m)")
    }
    for m in ["markNotSensitive", "setLearning", "learningEnabled", "resetLearning", "suggestionsStamp"] {
        #expect(ran[m]?.label == "dev.grain.engine.interactive", "\(m)")
    }
    #expect(fake.calls.allSatisfy { !$0.onMain })
}

/// A 2,000-file batch on the relevance queue never holds up Suggestions,
/// the protected list or the learning switch (ruling F37).
@Test func aUsageBatchNeverHoldsUpTheUIsCalls() async throws {
    let fake = FakeEngine()
    let client = EngineClient(engine: fake)
    let release = DispatchSemaphore(value: 0)
    let started = DispatchSemaphore(value: 0)
    let order = Locked<[String]>([])
    fake.putUsageHandler = { _ in
        started.signal()
        _ = release.wait(timeout: .now() + 30)
        order.mutate { $0.append("batch done") }
    }
    let batch = Task { try await client.putUsage(batch: []) }
    await withCheckedContinuation { c in DispatchQueue.global().async { started.wait(); c.resume() } }
    _ = try await client.suggestions()
    _ = try await client.protectedFiles()
    try await client.setLearning(on: true)
    _ = try await client.suggestionsStamp()
    order.mutate { $0.append("ui calls done") }
    release.signal()
    try await batch.value
    #expect(order.value == ["ui calls done", "batch done"])
}

/// Every duplicates and category call (stage 3c) reaches the engine on the
/// reclaim queue, off the main thread, with its arguments.
@Test func dupesAndCategoryCallsReachTheEngine() async throws {
    let fake = FakeEngine()
    let node = NodeRef(generation: 1, id: 42)
    let keeper = DupeCopy(node: node, path: "/Users/me/Documents/a.mov", keeps: true, ticked: false,
                          canRemove: true, modified: 0)
    let extra = DupeCopy(node: NodeRef(generation: 1, id: 43), path: "/Users/me/Downloads/a.mov", keeps: false,
                         ticked: true, canRemove: true, modified: 0)
    let group = DupeGroupRow(key: "g1", kind: .file, name: "a.mov", bytesEach: 5_000_000, copies: [keeper, extra],
                             frees: 5_000_000, personal: .clear, category: 1)
    fake.dupesPage.groups = [group]
    fake.dupesPage.totals = TotalsRec(onDisk: 5_000_000, reclaimable: 5_000_000, shared: 0)
    let client = EngineClient(engine: fake)

    let status = try await client.dupesStatus()
    #expect(!status.checking)
    #expect(try await client.duplicates().groups.map(\.key) == ["g1"])
    try await client.setDupeStrategy(strategy: .newest)
    try await client.setKeeper(group: "g1", node: extra.node)
    try await client.keepGroup(group: "g1")
    try await client.notNowGroup(group: "g2")
    try await client.setDupesMinSize(bytes: 10_000_000)
    _ = try await client.planDuplicates(targets: [node])
    let suggestions = try await client.suggestions()
    #expect(suggestions.duplicates.reclaimable == 5_000_000)
    #expect(suggestions.combined.reclaimable >= suggestions.totals.reclaimable + 5_000_000)

    let rule = CategoryRuleRec(id: "", kind: .folderIs, value: "~/Work", target: 2, subgroup: nil, moves: 0)
    _ = try await client.categoryRules()
    let saved = try await client.setCategoryRules(rules: [rule])
    #expect(saved.rules.count == 1)
    #expect(try await client.categoryRules().rules.map(\.value) == ["~/Work"])
    _ = try await client.previewRule(rule: rule)
    _ = try await client.otherReport()

    #expect(fake.strategies == [.newest])
    #expect(fake.keepers.map(\.group) == ["g1"])
    #expect(fake.keepers.map(\.node) == [extra.node])
    #expect(fake.keptGroups == ["g1"])
    #expect(fake.notNowGroups == ["g2"])
    #expect(fake.minSizes == [10_000_000])
    #expect(fake.plannedTargets == [[node]])
    #expect(fake.savedRules.map { $0.map(\.value) } == [["~/Work"]])
    #expect(fake.previews.map(\.value) == ["~/Work"])

    let methods = ["dupesStatus", "duplicates", "setDupeStrategy", "setKeeper", "keepGroup", "notNowGroup",
                   "setDupesMinSize", "categoryRules", "setCategoryRules", "previewRule",
                   "otherReport"]
    let ran = Dictionary(fake.queues.map { ($0.method, $0) }, uniquingKeysWith: { a, _ in a })
    for m in methods {
        #expect(ran[m]?.label == "dev.grain.engine.reclaim", "\(m)")
    }
    // The trash's plan is the user's action: never behind a listing.
    #expect(ran["planDuplicates"]?.label == "dev.grain.engine.interactive")
    #expect(fake.calls.allSatisfy { !$0.onMain })
}

/// "Move N copies to Trash" never waits behind slow reclaim work (a tool
/// listing waiting on `xcrun` or `docker`, Suggestions on a big disk):
/// its plan answers while the reclaim queue is held.
@Test func planDuplicatesDoesNotWaitBehindReclaimWork() async throws {
    let fake = FakeEngine()
    let held = DispatchSemaphore(value: 0)
    let entered = DispatchSemaphore(value: 0)
    fake.dupesStatusHandler = {
        entered.signal()
        held.wait()
        return DupesStatus(checking: false, percent: 100, unreadable: 0, stamp: 0)
    }
    let client = EngineClient(engine: fake)
    let slow = Task { try await client.dupesStatus() }
    // The reclaim queue is now held (its call is waiting).
    await withCheckedContinuation { (c: CheckedContinuation<Void, Never>) in
        DispatchQueue.global().async { entered.wait(); c.resume() }
    }
    let planned = Task { try await client.planDuplicates(targets: [NodeRef(generation: 1, id: 7)]) }
    let deadline = ContinuousClock.now + .seconds(2)
    while fake.plannedTargets.isEmpty, ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(10)) }
    let answered = !fake.plannedTargets.isEmpty
    held.signal()
    _ = try await slow.value
    _ = try await planned.value
    #expect(answered, "planDuplicates waited behind the reclaim queue")
}

/// While the user types, only the latest preview's answer comes back: one
/// that finishes after a newer call started is dropped, and one still
/// waiting on the queue when a newer call arrives never reaches the engine.
@Test func previewKeepsOnlyTheLatest() async throws {
    let fake = FakeEngine()
    let client = EngineClient(engine: fake)
    let started = DispatchSemaphore(value: 0)
    let release = DispatchSemaphore(value: 0)
    fake.beforePreview = { rule in
        guard rule.value == "a" else { return }
        started.signal()
        _ = release.wait(timeout: .now() + 30)
    }
    fake.previewRuleHandler = { rule in
        RulePreviewRec(bytes: UInt64(rule.value.count), files: 1, from: [])
    }
    func rule(_ value: String) -> CategoryRuleRec {
        CategoryRuleRec(id: "", kind: .nameContains, value: value, target: 3, subgroup: nil, moves: 0)
    }

    let first = Task { try await client.previewRule(rule: rule("a")) }
    await withCheckedContinuation { c in DispatchQueue.global().async { started.wait(); c.resume() } }
    let second = Task { try await client.previewRule(rule: rule("ab")) }
    let deadline = ContinuousClock.now + .seconds(10)
    while client.previewsAsked < 2, ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(5)) }
    let third = Task { try await client.previewRule(rule: rule("abc")) }
    while client.previewsAsked < 3, ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(5)) }
    release.signal()

    await #expect(throws: CancellationError.self) { try await first.value }
    await #expect(throws: CancellationError.self) { try await second.value }
    #expect(try await third.value.bytes == 3)
    // "ab" was superseded before its turn: the engine never saw it.
    #expect(fake.previews.map(\.value) == ["a", "abc"])
}

@Test func theRealEngineWorksThroughTheClient() async throws {
    let dir = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
    let client = try EngineClient(config: EngineConfig(dataDir: dir.path, fixtureRoot: nil))
    #expect(try await client.loadSnapshot() == nil)
    #expect(try await client.history().isEmpty)
}

private func filter() -> FilterSpec {
    FilterSpec(minBytes: 0, notModifiedMonths: 0, safetyMask: 0xFF, categoryMask: .max, hideProtected: false)
}

private func layoutRequest() -> LayoutRequest {
    LayoutRequest(view: 1, w: 800, h: 600, showFree: false, filter: filter())
}

private func childrenRequest(limit: UInt32) -> ChildrenRequest {
    ChildrenRequest(view: 1, sort: .size, descending: true, filter: filter(), offset: 0, limit: limit)
}
