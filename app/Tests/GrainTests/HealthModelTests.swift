import Foundation
import Testing
@preconcurrency import GrainFFI
@testable import Grain

// MARK: - fixtures

func finding(_ id: String, kind: FindingKindRec = .jump, title: String = "Docker grew much faster than usual",
             action: FindingAction = .nothing, hasBaseline: Bool = true,
             evidence: [FindingEvidence]? = nil) -> FindingInfo {
    FindingInfo(id: id, kind: kind, title: title,
                explanation: "Docker grew 15 GB since Tuesday. It usually grows about 1 GB a week.",
                evidence: evidence ?? [
                    FindingEvidence(label: "Grew", value: "15 GB", source: .dailySizes, window: "since Tuesday"),
                    FindingEvidence(label: "Usually", value: "about 1 GB a week", source: .dailySizes, window: "12 weeks"),
                ], action: action, hasBaseline: hasBaseline)
}

func health(unusual: [FindingInfo] = [], other: [FindingInfo] = [], dismissed: [FindingInfo] = [],
            resolved: [FindingInfo] = [], forecast: String = "Full in about 4 months",
            recordingSince: String? = "2 Sep") -> HealthInfo {
    HealthInfo(statusLine: HealthModel.statusLine(unusual: unusual.count), unusual: unusual, other: other,
               dismissed: dismissed, resolved: resolved, forecast: ForecastInfo(text: forecast, days: 120),
               growthRing30d: [RingSlice(name: "Developer", bytes: 19_000_000_000, colourKey: "category:2"),
                               RingSlice(name: "Photos", bytes: 6_000_000_000, colourKey: "category:3"),
                               RingSlice(name: "Everything else", bytes: 2_000_000_000, colourKey: "other")],
               recordingSince: recordingSince)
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

private func disk() -> DiskInfo {
    DiskInfo(name: "Macintosh HD", capacity: 994_000_000_000, free: 103_000_000_000, purgeable: nil,
             used: 891_000_000_000, unattributed: 0, macos: 0, systemData: 0, everythingElse: 0,
             categoryBytes: Array(repeating: 0, count: 17), files: 1)
}

/// An app over a fake engine that answers `health()` from `state`.
@MainActor
private struct Rig {
    let fake = FakeEngine()
    let app: AppModel
    let model: HealthModel
    let clock = Box(Date(timeIntervalSince1970: 1_800_000_000))
    let sleeper = ManualSleeper()
    let state: Box<HealthInfo>

    final class Box<T>: @unchecked Sendable {
        private let lock = NSLock()
        private var value: T
        init(_ v: T) { value = v }
        var get: T {
            get { lock.withLock { value } }
            set { lock.withLock { value = newValue } }
        }
    }

    init(_ info: HealthInfo) {
        state = Box(info)
        Self.script(fake, state)
        app = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: fake),
                       probe: FullDiskAccess(), settings: .scratch())
        let clock = clock
        model = HealthModel(app: app, now: { clock.get }, sleeper: sleeper)
    }

    /// The fake's answers, made outside the main actor (the engine's queue
    /// calls them).
    nonisolated static func script(_ fake: FakeEngine, _ state: Box<HealthInfo>) {
        fake.healthHandler = { state.get }
    }

    /// Dismissing moves a finding to "Dismissed" in the engine's answer;
    /// restoring puts back all of `all`.
    nonisolated static func scriptDismissals(_ fake: FakeEngine, _ state: Box<HealthInfo>, all: [FindingInfo]) {
        fake.dismissHandler = { id in
            state.get = health(unusual: all.filter { $0.id != id }, dismissed: all.filter { $0.id == id })
        }
        fake.restoreHandler = { _ in state.get = health(unusual: all) }
    }

    /// The app with an index loaded, as after a scan.
    func scanned() async {
        fake.diskHandler = { disk() }
        app.scanFinished(ScanSummary(generation: 1, files: 1, skipped: 0, elapsedMs: 1, snapshotSaved: true, disk: disk()))
    }
}

// MARK: - the model

@Test @MainActor func statusLineShowsNormalAndUnusualCounts() async {
    #expect(HealthModel.statusLine(unusual: 0) == "Storage is behaving normally")
    #expect(HealthModel.statusLine(unusual: 1) == "1 thing looks unusual")
    #expect(HealthModel.statusLine(unusual: 2) == "2 things look unusual")

    let r = Rig(health())
    await r.model.load()
    #expect(r.model.statusLine == "Storage is behaving normally")
    #expect(r.model.unusualCount == 0)

    r.state.get = health(unusual: [finding("a"), finding("b", kind: .cacheComesBack)])
    await r.model.load()
    #expect(r.model.statusLine == "2 things look unusual")
    #expect(r.model.unusualCount == 2)
}

@Test @MainActor func dismissMovesTheFindingToDismissed() async {
    let a = finding("a"), b = finding("b", kind: .cacheComesBack, title: "Slack's cache keeps coming back")
    let r = Rig(health(unusual: [a, b]))
    Rig.scriptDismissals(r.fake, r.state, all: [a, b])
    await r.model.load()
    #expect(r.model.info?.unusual.map(\.id) == ["a", "b"])

    await r.model.dismiss("a")
    #expect(r.fake.dismissed == ["a"])
    #expect(r.model.info?.unusual.map(\.id) == ["b"])
    #expect(r.model.info?.dismissed.map(\.id) == ["a"])
    #expect(r.model.statusLine == "1 thing looks unusual")

    await r.model.restore("a")
    #expect(r.fake.restored == ["a"])
    #expect(r.model.info?.unusual.map(\.id) == ["a", "b"])
    #expect(r.model.info?.dismissed.isEmpty == true)
}

@Test @MainActor func actionOpensTheSuggestionOrFliesToTheFolder() async {
    let r = Rig(health())
    var selected: [SidebarItem] = []
    r.model.select = { selected.append($0) }

    r.model.perform(.openSuggestion(id: "docker.unused_images:docker"))
    r.model.perform(.openSuggestions)
    r.model.perform(.openJunkRule(ruleId: "xcode.derived_data"))
    #expect(selected == [.suggestions, .suggestions, .junk])

    // Show in map flies to the node and shows the map.
    let node = NodeRef(generation: 3, id: 42)
    r.model.perform(.showInMap(path: "/Users/me/Library/Caches/Slack", node: node))
    #expect(selected.last == .disk)
    #expect(r.app.takeFlyRequest() == node)

    // Nothing to open: nothing moves.
    r.model.perform(.nothing)
    #expect(selected.count == 4)
    #expect(r.app.takeFlyRequest() == nil)

    #expect(HealthModel.actionTitle(.showInMap(path: "/x", node: nil)) == "Show in map")
    #expect(HealthModel.actionTitle(.openSuggestion(id: "x")) == "Review in Suggestions")
    #expect(HealthModel.actionTitle(.nothing) == nil)
}

@Test func noBaselineFindingSaysSo() {
    #expect(HealthModel.baselineNote(finding("a", hasBaseline: false)) == "No baseline yet")
    #expect(HealthModel.baselineNote(finding("a", hasBaseline: true)) == nil)
    // The evidence names its source and window.
    #expect(HealthModel.sourceLine(finding("a")) == "From recorded daily sizes, since Tuesday")
    let mixed = finding("c", kind: .cacheComesBack, evidence: [
        FindingEvidence(label: "Cleared", value: "2.6 GB", source: .cleanupHistory, window: "14 November"),
        FindingEvidence(label: "Grown back", value: "2.2 GB", source: .dailySizes, window: "9 days"),
    ])
    #expect(HealthModel.sourceLine(mixed) == "From Cleanup history and recorded daily sizes, 14 November")
    #expect(HealthModel.sourceLine(finding("d", evidence: [])) == nil)
}

@Test func theHeadlineFigureIsOneNumberAndOneUnit() {
    #expect(HealthModel.amount(finding("a")) == "15 GB")
    let usual = finding("b", evidence: [FindingEvidence(label: "Usually", value: "about 1 GB a week",
                                                         source: .dailySizes, window: "")])
    #expect(HealthModel.amount(usual) == nil)
}

@Test @MainActor func readsAgainOnContentChangesAtMostOncePer10Seconds() async {
    let r = Rig(health())
    await r.scanned()
    r.model.start()
    #expect(await waitUntil { r.fake.calls.filter { $0.method == "health" }.count == 1 })

    // A change at once after: held back until 10 s have passed.
    await r.app.categoriesChanged()
    #expect(await r.sleeper.untilSleeping() != nil)
    #expect(r.fake.calls.filter { $0.method == "health" }.count == 1)
    r.clock.get = r.clock.get.addingTimeInterval(11)
    // Both timers sleep (the 60 s one first); wake them until the read comes.
    for _ in 0..<4 where r.fake.calls.filter({ $0.method == "health" }).count < 2 { r.sleeper.wake() }
    #expect(await waitUntil { r.fake.calls.filter { $0.method == "health" }.count >= 2 })
}

// MARK: - the sidebar

@Test @MainActor func sidebarShowsAmberCountOnlyWhenUnusual() async {
    let r = Rig(health())
    let sidebar = SidebarModel(app: r.app, health: r.model)
    #expect(sidebar.badge(for: .health) == nil, "nothing is read yet")
    await r.model.load()
    #expect(sidebar.badge(for: .health) == nil, "normal shows no count")

    r.state.get = health(unusual: [finding("a"), finding("b")])
    await r.model.load()
    #expect(sidebar.badge(for: .health) == 2)
    for item in SidebarItem.allCases where item != .health { #expect(sidebar.badge(for: item) == nil) }

    r.state.get = health()
    await r.model.load()
    #expect(sidebar.badge(for: .health) == nil)
}

@Test @MainActor func forecastCardLinksToHealth() async {
    let r = Rig(health())
    let sidebar = SidebarModel(app: r.app, health: r.model)
    #expect(sidebar.forecastCard == nil, "nothing to say before the first read")
    await r.model.load()
    #expect(sidebar.forecastCard?.title == "Full in about 4 months")
    sidebar.selection = .disk
    sidebar.openForecast()
    #expect(sidebar.selection == .health)
    #expect(sidebar.screen == .health)

    // Under two weeks of history: the card says when recording started.
    r.state.get = health(forecast: "Forecast after 2 weeks of recording", recordingSince: "25 Nov")
    await r.model.load()
    #expect(sidebar.forecastCard?.title == "Forecast after 2 weeks of recording")
    #expect(sidebar.forecastCard?.detail == "Grain started recording on 25 Nov")
}

@Test @MainActor func overTimeRowsAreInTheSpecsOrder() {
    let over = SidebarModel.sections.first { $0.title == "Over time" }
    #expect(over?.items == [.health, .growth, .liveActivity, .history])
    #expect(SidebarItem.health.title == "Storage Health")
    #expect(SidebarItem.growth.title == "Growth")
    #expect(SidebarItem.liveActivity.title == "Live activity")
    #expect(SidebarItem.health.symbol == "heart.text.square")
    #expect(SidebarItem.growth.symbol == "chart.line.uptrend.xyaxis")
    #expect(SidebarItem.liveActivity.symbol == "waveform.path.ecg")
}

@Test @MainActor func needsARescanOffersToScanAgain() {
    let r = Rig(health())
    let sidebar = SidebarModel(app: r.app, health: r.model)
    // No stream: "Paused", nothing to offer.
    #expect(sidebar.liveLine == "Paused")
    #expect(sidebar.rescanPrompt == nil)
    #expect(SidebarModel.rescanPromptText
        == "Changes while Grain was closed couldn't be read. Scan again for an exact picture.")
}
