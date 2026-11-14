import Foundation
@preconcurrency import GrainFFI
import Testing
@testable import Grain

private let gb = FakeReclaim.gb

/// Running apps the test opens and quits.
private final class FakeRunningApps: RunningApps, @unchecked Sendable {
    private let lock = NSLock()
    private var ids: Set<String>
    private var bundles: [String: String] = [:]
    private var continuation: AsyncStream<Void>.Continuation?
    private let stream: AsyncStream<Void>

    init(_ ids: Set<String> = []) {
        self.ids = ids
        var c: AsyncStream<Void>.Continuation?
        stream = AsyncStream { c = $0 }
        continuation = c
    }

    func running() -> Set<String> { lock.withLock { ids } }
    /// `/Applications/<id>.app`, or the path `launch` gave.
    func paths() -> [String] { lock.withLock { ids.map { bundles[$0] ?? "/Applications/\($0).app" } } }
    func changes() -> AsyncStream<Void> { stream }

    func quit(_ id: String) {
        _ = lock.withLock { ids.remove(id) }
        continuation?.yield()
    }

    func launch(_ id: String, at path: String) {
        lock.withLock {
            ids.insert(id)
            bundles[id] = path
        }
        continuation?.yield()
    }
}

private struct Rig {
    let model: ReclaimModel
    let fake: FakeEngine
    let app: AppModel
    let mover: FakeMover
}

@MainActor
private func rig(running: Set<String> = [], apps: FakeRunningApps? = nil) -> Rig {
    let fake = FakeEngine()
    let mover = FakeMover()
    let app = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: fake),
                       probe: FullDiskAccess(), settings: .scratch(), mover: mover)
    let model = ReclaimModel(app: app, runningApps: apps ?? FakeRunningApps(running))
    return Rig(model: model, fake: fake, app: app, mover: mover)
}

/// Waits for `condition` with a deadline; false when it never held.
@MainActor
private func waitUntil(timeout: Duration = .seconds(20), _ condition: () -> Bool) async -> Bool {
    let deadline = ContinuousClock.now + timeout
    while !condition() {
        if ContinuousClock.now >= deadline { return false }
        try? await Task.sleep(for: .milliseconds(5))
    }
    return true
}

private func summary() -> ScanSummary {
    ScanSummary(generation: 1, files: 1000, skipped: 0, elapsedMs: 10, snapshotSaved: false,
                disk: DiskInfo(name: "Macintosh HD", capacity: 994 * gb, free: 103 * gb, purgeable: nil,
                               used: 891 * gb, unattributed: 0, macos: 12 * gb, systemData: 22 * gb,
                               everythingElse: 0, categoryBytes: Array(repeating: 0, count: 17), files: 1000))
}

@Test @MainActor func reloadReadsSuggestionsJunkAndSystemData() async {
    let r = rig()
    await r.model.reload()
    #expect(r.model.page?.totals.reclaimable == 58 * gb)
    #expect(r.model.page?.totals.onDisk == 61 * gb)
    #expect(r.model.page?.safeCount == 6)
    #expect(r.model.junk.map(\.tier) == [.nothingBreaks, .comesBack])
    // Every junk file once: 41 GB of files and 14 GB of Docker.
    #expect(r.model.page?.junkTicked.reclaimable == 55 * gb)
    #expect(r.model.systemData?.total == 22 * gb)
    #expect(r.model.macos.count == 2)
}

@Test @MainActor func rowsWithNothingToFreeAreSetApart() async {
    let r = rig()
    await r.model.reload()
    // "Slim GarageBand": every item needs an administrator.
    #expect(!r.model.rows.contains { $0.id == FakeReclaim.garageBand })
    #expect(r.model.adminOnlyRows.map(\.id) == [FakeReclaim.garageBand])
    #expect(r.model.rows.count == 5)
}

@Test @MainActor func openingADetailTicksEveryItem() async {
    let r = rig()
    await r.model.open(FakeReclaim.derivedData)
    guard let d = r.model.detail else {
        Issue.record("the detail didn't open")
        return
    }
    #expect(d.ticked == Set(d.detail.items.map(\.key)))
    #expect(d.ticked.count == 3)
    #expect(d.frees.reclaimable == 27 * gb)
    #expect(d.frees.onDisk == 28 * gb)
    #expect(d.canAct)
    r.model.close()
    #expect(r.model.detail == nil)
}

@Test @MainActor func untickingUpdatesFrees() async {
    let r = rig()
    await r.model.open(FakeReclaim.derivedData)
    r.model.toggle(FakeReclaim.grainDerived)
    #expect(r.model.detail?.ticked.contains(FakeReclaim.grainDerived) == false)
    guard await waitUntil({ r.model.detail?.frees.reclaimable == 24_600_000_000 }) else {
        Issue.record("frees never dropped by 2.4 GB: \(String(describing: r.model.detail?.frees))")
        return
    }
    #expect(r.model.detail?.canAct == true)
    // Ticked again: back to 27 GB.
    r.model.toggle(FakeReclaim.grainDerived)
    guard await waitUntil({ r.model.detail?.frees.reclaimable == 27 * gb }) else {
        Issue.record("frees didn't come back")
        return
    }
}

@Test @MainActor func untickingEverythingDisablesTheAction() async {
    let r = rig()
    await r.model.open(FakeReclaim.derivedData)
    guard let items = r.model.detail?.detail.items else {
        Issue.record("the detail didn't open")
        return
    }
    for item in items { r.model.toggle(item.key) }
    guard let d = r.model.detail else {
        Issue.record("the detail closed")
        return
    }
    #expect(d.ticked.isEmpty)
    #expect(!d.canAct)
    // At once, without asking the engine about nothing.
    #expect(ByteFormat.string(d.frees.reclaimable) == "Zero KB")
    let asked = r.fake.calls.filter { $0.method == "totals" }.count
    try? await Task.sleep(for: .milliseconds(120))
    #expect(r.fake.calls.filter { $0.method == "totals" }.count == asked)
    #expect(r.model.detail?.frees.reclaimable == 0)
}

@Test @MainActor func keepRemovesTheItemAndUndoRestoresIt() async {
    let r = rig()
    await r.model.reload()
    await r.model.open(FakeReclaim.derivedData)
    await r.model.keep(FakeReclaim.grainDerived)
    #expect(r.model.detail?.detail.items.contains { $0.key == FakeReclaim.grainDerived } == false)
    #expect(r.model.detail?.frees.reclaimable == 24_600_000_000)
    #expect(r.model.page?.totals.reclaimable == 55_600_000_000)
    guard let toast = r.app.toasts.current, toast.undo != nil else {
        Issue.record("no toast with Undo")
        return
    }
    #expect(toast.text == "Kept Grain-abcdef · Grain won't suggest it again")

    r.app.toasts.undo()
    guard await waitUntil({ r.model.detail?.detail.items.contains { $0.key == FakeReclaim.grainDerived } == true }) else {
        Issue.record("Undo didn't bring the item back")
        return
    }
    // Back, ticked, and in every total again.
    #expect(r.model.detail?.ticked.contains(FakeReclaim.grainDerived) == true)
    #expect(await waitUntil({ r.model.detail?.frees.reclaimable == 27 * gb }))
    #expect(r.model.page?.totals.reclaimable == 58 * gb)
}

@Test @MainActor func notNowHidesTheItemWithUndo() async {
    let r = rig()
    await r.model.reload()
    await r.model.open(FakeReclaim.matlab)
    await r.model.notNow(FakeReclaim.matlabKey)
    // Its only item gone: the detail closes, the row leaves the list.
    #expect(r.model.detail == nil)
    #expect(!r.model.rows.contains { $0.id == FakeReclaim.matlab })
    #expect(r.app.toasts.current?.text == "Hidden MATLAB_R2024a.app for 30 days")
    r.app.toasts.undo()
    #expect(await waitUntil({ r.model.rows.contains { $0.id == FakeReclaim.matlab } }))
}

@Test @MainActor func needsAdminItemsCantBeTicked() async {
    let r = rig()
    await r.model.open(FakeReclaim.appCaches)
    guard let d = r.model.detail else {
        Issue.record("the detail didn't open")
        return
    }
    #expect(d.detail.items.count == 4)
    #expect(!d.ticked.contains(FakeReclaim.iconServices))
    #expect(d.ticked.count == 3)
    #expect(!d.isTickable(d.detail.items.first { $0.key == FakeReclaim.iconServices }!))
    r.model.toggle(FakeReclaim.iconServices)
    #expect(r.model.detail?.ticked.contains(FakeReclaim.iconServices) == false)
    #expect(r.model.detail?.frees.reclaimable == 14 * gb)
}

@Test @MainActor func allOrNothingItemsHaveNoTickBoxes() async {
    let r = rig()
    await r.model.open(FakeReclaim.buildCache)
    guard let d = r.model.detail else {
        Issue.record("the detail didn't open")
        return
    }
    #expect(d.ticked.count == 1)
    #expect(d.frees.reclaimable == 8_600_000_000)
    r.model.toggle(d.detail.items[0].key)
    #expect(r.model.detail?.ticked.count == 1)
    #expect(r.model.detail?.canAct == true)
}

@Test @MainActor func commandItemsFreeWhatTheToolSays() async {
    let r = rig()
    await r.model.open(FakeReclaim.dockerImages)
    #expect(r.model.detail?.frees.reclaimable == 5_400_000_000)
    let grainDev = r.model.detail?.detail.items.first { $0.commandItem == "grain-dev" }
    r.model.toggle(grainDev!.key)
    #expect(await waitUntil({ r.model.detail?.frees.reclaimable == 3_000_000_000 }))
}

@Test @MainActor func anOpenAppDisablesTheActionUntilItQuits() async {
    let apps = FakeRunningApps([FakeReclaim.slackBundle])
    let r = rig(apps: apps)
    await r.model.open(FakeReclaim.appCaches)
    #expect(r.model.detail?.openApps == ["Slack"])
    #expect(r.model.detail?.canAct == false)
    // Unticked, Slack's cache doesn't hold the action back.
    r.model.toggle(FakeReclaim.slackCache)
    #expect(r.model.detail?.openApps == [])
    #expect(r.model.detail?.canAct == true)
    r.model.toggle(FakeReclaim.slackCache)
    #expect(r.model.detail?.canAct == false)
    apps.quit(FakeReclaim.slackBundle)
    guard await waitUntil({ r.model.detail?.canAct == true }) else {
        Issue.record("the action stayed disabled after Slack quit")
        return
    }
    #expect(r.model.detail?.openApps == [])
}

@Test @MainActor func cleanSafeItemsLeavesOutOpenAppsAndNeedsAdmin() async {
    let r = rig(running: [FakeReclaim.slackBundle])
    await r.model.reload()
    let clean = await r.model.safeClean()
    // DerivedData's three and App caches' Spotify and Chrome: not Slack's
    // (open), not icon services (needs an administrator).
    #expect(Set(clean.nodes) == Set([11, 12, 13, 22, 23].map(FakeReclaim.node)))
    #expect(clean.count == 5)
    #expect(clean.openApps == ["Slack"])
    #expect(clean.frees.reclaimable == 33 * gb)
}

@Test @MainActor func aTrashElsewhereReloadsSuggestions() async {
    let r = rig()
    r.model.start()
    r.app.scanFinished(summary())
    guard await waitUntil({ r.model.page?.totals.reclaimable == 58 * gb }) else {
        Issue.record("a new index didn't load suggestions")
        return
    }
    // Trash MATLAB from the map.
    let node = FakeReclaim.matlabNode
    let path = "/Applications/MATLAB_R2024a.app"
    r.mover.add("/Applications", inode: 2)
    r.mover.add(path, inode: 31)
    let fixture = r.fake.reclaim
    r.fake.planTrashHandler = { _ in
        TrashPlan(items: [TrashItem(node: node, path: path, displayPath: path, name: "MATLAB_R2024a.app",
                                    bytes: 4 * gb, reclaimable: 3 * gb)],
                  bytes: 4 * gb, reclaimable: 3 * gb, onDisk: 4 * gb, shared: gb, refused: [])
    }
    r.fake.verifyTargetHandler = { _ in VerifiedTarget(path: path, dev: 1, inode: 31) }
    r.fake.recordTrashedHandler = { items in
        fixture.remove(items.map(\.node))
        return []
    }
    await r.app.moveToTrash([node], source: "Disk map")
    guard await waitUntil({ r.model.page?.totals.reclaimable == 55 * gb }) else {
        Issue.record("suggestions weren't read again: \(String(describing: r.model.page?.totals))")
        return
    }
    #expect(!r.model.rows.contains { $0.id == FakeReclaim.matlab })
}

@Test @MainActor func theEngineHearsTheRunningAppsAtEveryReloadAndOnEveryLaunchOrQuit() async {
    let apps = FakeRunningApps()
    apps.launch("com.tinyspeck.slackmacgap", at: "/Applications/Slack.app")
    let r = rig(apps: apps)
    r.model.start()
    r.app.scanFinished(summary())
    guard await waitUntil({ r.model.page != nil }) else {
        Issue.record("a new index didn't load suggestions")
        return
    }
    #expect(r.fake.runningApps.last == ["/Applications/Slack.app"])
    let reads = r.fake.calls.filter { $0.method == "suggestions" }.count
    // A launch: the engine hears it and Suggestions are read again (a
    // running app is never an unused one).
    apps.launch("com.mathworks.matlab", at: "/Applications/MATLAB_R2024a.app")
    guard await waitUntil({ r.fake.runningApps.last == ["/Applications/MATLAB_R2024a.app", "/Applications/Slack.app"] })
    else {
        Issue.record("the engine never heard MATLAB launch: \(r.fake.runningApps)")
        return
    }
    guard await waitUntil({ r.fake.calls.filter { $0.method == "suggestions" }.count > reads }) else {
        Issue.record("a launch didn't read Suggestions again")
        return
    }
    // A quit too.
    apps.quit("com.mathworks.matlab")
    guard await waitUntil({ r.fake.runningApps.last == ["/Applications/Slack.app"] }) else {
        Issue.record("the engine never heard MATLAB quit: \(r.fake.runningApps)")
        return
    }
    // Nothing changed: the engine isn't told again.
    let told = r.fake.runningApps.count
    await r.model.reload()
    #expect(r.fake.runningApps.count == told)
}

@Test @MainActor func aDetailTicksWhatTheEngineTicksByDefault() async {
    let r = rig()
    // MATLAB: low confidence, so the engine ticks nothing (D4).
    await r.model.open(FakeReclaim.matlab)
    guard let d = r.model.detail else {
        Issue.record("the detail didn't open")
        return
    }
    #expect(d.ticked.isEmpty)
    #expect(!d.canAct)
    #expect(d.frees.reclaimable == 0)
    #expect(d.allTicked == .none)
    // The header box ticks every tickable item, then none.
    r.model.tickAll(true)
    #expect(r.model.detail?.ticked == [FakeReclaim.matlabKey])
    #expect(r.model.detail?.allTicked == .all)
    r.model.tickAll(false)
    #expect(r.model.detail?.ticked.isEmpty == true)
    #expect(r.model.detail?.frees.reclaimable == 0)
    // App caches: everything but the item that needs an administrator,
    // which the header box never ticks either.
    await r.model.open(FakeReclaim.appCaches)
    #expect(r.model.detail?.ticked.count == 3)
    #expect(r.model.detail?.allTicked == .all)
    r.model.toggle(FakeReclaim.slackCache)
    #expect(r.model.detail?.allTicked == .some)
    r.model.tickAll(true)
    #expect(r.model.detail?.ticked.count == 3)
    #expect(r.model.detail?.ticked.contains(FakeReclaim.iconServices) == false)
}

@Test @MainActor func couldntTellAppsAreOnTheirOwnLineAndNeverCleaned() async {
    let r = rig()
    await r.model.reload()
    #expect(r.model.couldntTellRows.map(\.id) == [FakeReclaim.zoom])
    #expect(!r.model.rows.contains { $0.id == FakeReclaim.zoom })
    #expect(!r.model.adminOnlyRows.contains { $0.id == FakeReclaim.zoom })
    // Out of "You could free" and of "Clean N safe items".
    #expect(r.model.page?.totals.reclaimable == 58 * gb)
    let clean = await r.model.safeClean()
    #expect(!clean.nodes.contains(FakeReclaim.node(32)))
    // Its detail starts with nothing ticked.
    await r.model.open(FakeReclaim.zoom)
    #expect(r.model.detail?.ticked.isEmpty == true)
}

@Test @MainActor func allOrNothingItemsCantBeKept() async {
    let r = rig()
    await r.model.open(FakeReclaim.buildCache)
    let item = r.model.detail?.detail.items.first
    #expect(item?.canKeep == false)
    // Asked anyway, the engine refuses and nothing changes.
    await r.model.keep(item!.key)
    #expect(r.model.detail?.detail.items.count == 1)
    #expect(r.app.toasts.current?.text.hasPrefix("Couldn't change") == true)
}

// MARK: - loading and stale-while-revalidate (Task 0)

/// Holds the fake's `suggestions()` until released, at most 10 s.
private final class SuggestionsGate: @unchecked Sendable {
    let entered = Locked(false)
    private let release = DispatchSemaphore(value: 0)

    func hold() {
        entered.mutate { $0 = true }
        _ = release.wait(timeout: .now() + 10)
    }

    func open() { release.signal() }
}

@Test @MainActor func aReloadKeepsTheLastPageUntilTheNewOneArrives() async {
    let r = rig()
    await r.model.reload()
    guard let old = r.model.page else {
        Issue.record("the first reload read no page")
        return
    }
    #expect(r.model.suggestionsState == .ready)
    let rowsBefore = r.model.rows.map(\.id)
    // The next page lacks Xcode's rule, and is held back while read.
    try? r.fake.reclaim.setEnabled("xcode.derived_data", on: false)
    let gate = SuggestionsGate()
    r.fake.beforeSuggestions = { gate.hold() }
    let done = Locked(false)
    Task {
        await r.model.reload()
        done.mutate { $0 = true }
    }
    guard await waitUntil({ gate.entered.value }) else {
        gate.open()
        Issue.record("the reload never asked for suggestions")
        return
    }
    // While it is read: the last page, never a blank list or placeholders.
    #expect(r.model.page == old)
    #expect(r.model.rows.map(\.id) == rowsBefore)
    #expect(r.model.suggestionsState == .ready)
    #expect(SuggestionsInspector.status(loading: r.model.suggestionsState == .loading, rows: r.model.rows) == nil)
    gate.open()
    guard await waitUntil({ done.value }) else {
        Issue.record("the reload never finished")
        return
    }
    #expect(r.model.page != old)
    #expect(!r.model.rows.contains { $0.id == FakeReclaim.derivedData })
    #expect(r.model.suggestionsState == .ready)
}

@Test @MainActor func aFailedReloadKeepsTheLastPage() async {
    let r = rig()
    await r.model.reload()
    let old = r.model.page
    #expect(old != nil)
    r.fake.reclaimError = FfiError.Invalid(message: "scripted")
    await r.model.reload()
    #expect(r.model.page == old)
    #expect(r.model.error != nil)
    #expect(r.model.suggestionsState == .ready)
    #expect(r.model.junkState == .ready)
    #expect(r.model.systemState == .ready)
}

@Test @MainActor func theFirstLoadIsLoadingNeverEmpty() async {
    let r = rig()
    // Before any page: placeholders, and the inspector says so.
    #expect(r.model.suggestionsState == .loading)
    #expect(r.model.junkState == .loading)
    #expect(r.model.systemState == .loading)
    #expect(SuggestionsInspector.status(loading: true, rows: r.model.rows) == "Finding suggestions…")
    #expect(JunkInspector.status(loading: true, empty: true) == "Finding junk…")
    let gate = SuggestionsGate()
    r.fake.beforeSuggestions = { gate.hold() }
    let done = Locked(false)
    Task {
        await r.model.reload()
        done.mutate { $0 = true }
    }
    guard await waitUntil({ gate.entered.value }) else {
        gate.open()
        Issue.record("the reload never asked for suggestions")
        return
    }
    // Still reading: loading, not "Nothing to suggest right now".
    #expect(r.model.suggestionsState == .loading)
    #expect(SuggestionsInspector.status(loading: r.model.suggestionsState == .loading, rows: r.model.rows)
        == SuggestionsInspector.loadingText)
    gate.open()
    guard await waitUntil({ done.value }) else {
        Issue.record("the reload never finished")
        return
    }
    #expect(r.model.suggestionsState == .ready)
    #expect(r.model.junkState == .ready)
    #expect(r.model.systemState == .ready)
    #expect(SuggestionsInspector.status(loading: false, rows: r.model.rows) == nil)
}

@Test @MainActor func onlyARealEmptyPageSaysNothingToSuggest() async {
    let r = rig()
    for rule in ["xcode.derived_data", "caches.apps", "docker.unused_images", "docker.build_cache", "apps.unused",
                 "apps.extras"] {
        try? r.fake.reclaim.setEnabled(rule, on: false)
    }
    await r.model.reload()
    #expect(r.model.page != nil)
    #expect(r.model.suggestionsState == .empty)
    #expect(SuggestionsInspector.status(loading: false, rows: r.model.rows) == "Nothing to suggest right now.")
    #expect(JunkInspector.status(loading: false, empty: true) == "No junk right now.")
}

@Test @MainActor func aFirstLoadThatFailsIsNotLoadingForever() async {
    let r = rig()
    r.fake.reclaimError = FfiError.Invalid(message: "scripted")
    await r.model.reload()
    #expect(r.model.page == nil)
    #expect(r.model.suggestionsState == .failed)
}

@Test @MainActor func startReadsThePagesAsSoonAsAnIndexLoads() async {
    // The app starts the model at launch: an index loading reads every
    // page, before any of the screens opens.
    let r = rig()
    r.fake.loadSnapshotHandler = {
        LoadInfo(generation: 1, nodes: 1000, ageSecs: 60, disk: summary().disk)
    }
    r.model.start()
    #expect(r.model.suggestionsState == .loading)
    await r.app.launch()
    guard await waitUntil({ r.model.suggestionsState == .ready && r.model.systemState == .ready }) else {
        Issue.record("the pages weren't read after the load: \(r.model.suggestionsState)")
        return
    }
    #expect(r.model.junkState == .ready)
}

// MARK: - Smart suggestions (stage 3b)

private func suggestionsCalls(_ fake: FakeEngine) -> Int {
    fake.calls.filter { $0.method == "suggestions" }.count
}

@Test @MainActor func notSensitiveReloadsOnceTheBackgroundRebuildIsIn() async {
    let r = rig()
    await r.model.reload()
    r.fake.stamp = 7
    let before = suggestionsCalls(r.fake)
    let key = ItemKeyRec(path: "/Users/me/Documents/Screenshot 1.png", inode: 42)
    #expect(await r.model.markNotSensitive(key))
    #expect(r.fake.notSensitive == [key])
    // The rebuild isn't in yet: no reload.
    try? await Task.sleep(for: .milliseconds(250))
    #expect(suggestionsCalls(r.fake) == before)
    // The engine installs the new page: Suggestions is read again.
    r.fake.bumpStamp()
    #expect(await waitUntil { suggestionsCalls(r.fake) > before })
}

@Test @MainActor func aRebuildFinishedBeforeTheMarkReturnedIsStillSeen() async {
    let r = rig()
    await r.model.reload()
    let fake = r.fake
    // The engine's rebuild is in before the call returns.
    fake.markNotSensitiveHandler = { _ in fake.bumpStamp() }
    let before = suggestionsCalls(fake)
    #expect(await r.model.markNotSensitive(ItemKeyRec(path: "/Users/me/a.png", inode: 1)))
    #expect(await waitUntil { suggestionsCalls(fake) > before })
}

/// The list's row for `id` and the open detail agree: count and size.
@MainActor
private func rowMatchesDetail(_ r: Rig, _ id: String) -> Bool {
    guard let d = r.model.detail?.detail, let row = r.model.page?.rows.first(where: { $0.id == id }) else {
        return false
    }
    let sum = d.items.filter { !$0.needsAdmin }.reduce(UInt64(0)) { $0 + $1.reclaimable }
    return row == d.row && Int(row.itemCount) == d.items.count && row.reclaimable == sum
}

@Test @MainActor func openingADetailNewerThanTheListReadsTheListAgain() async {
    let r = rig()
    await r.model.reload()
    #expect(r.model.page?.rows.first { $0.id == FakeReclaim.derivedData }?.itemCount == 3)
    // The engine installed a newer page the list hasn't read (hand check
    // 2026-11-15: the row said 6 files, its detail listed 108).
    r.fake.reclaim.keepFirst(2, of: FakeReclaim.derivedData)
    await r.model.open(FakeReclaim.derivedData)
    #expect(r.model.detail?.detail.items.count == 2)
    guard await waitUntil({ rowMatchesDetail(r, FakeReclaim.derivedData) }) else {
        Issue.record("the row still disagrees with its detail: \(String(describing: r.model.page?.rows.first))")
        return
    }
}

@Test @MainActor func aPageOnItsWayIsReadOnceTheEngineInstallsIt() async {
    let r = rig()
    r.fake.stamp = 3
    r.fake.reclaim.refreshing = true
    await r.model.reload()
    let before = suggestionsCalls(r.fake)
    // Not in yet: no reload.
    try? await Task.sleep(for: .milliseconds(250))
    #expect(suggestionsCalls(r.fake) == before)
    // The engine installs the newer page: Suggestions is read again, once.
    r.fake.reclaim.refreshing = false
    r.fake.reclaim.keepFirst(2, of: FakeReclaim.derivedData)
    r.fake.bumpStamp()
    guard await waitUntil({ r.model.page?.rows.first { $0.id == FakeReclaim.derivedData }?.itemCount == 2 }) else {
        Issue.record("the newer page was never read")
        return
    }
    try? await Task.sleep(for: .milliseconds(250))
    #expect(suggestionsCalls(r.fake) == before + 1)
}

@Test @MainActor func aFailedNotSensitiveChangesNothing() async {
    let r = rig()
    await r.model.reload()
    r.fake.markNotSensitiveHandler = { key in throw FfiError.NotFound(path: key.path) }
    let before = suggestionsCalls(r.fake)
    #expect(await r.model.markNotSensitive(ItemKeyRec(path: "/Users/me/gone.png", inode: 1)) == false)
    r.fake.bumpStamp()
    try? await Task.sleep(for: .milliseconds(250))
    #expect(suggestionsCalls(r.fake) == before)
}
