import Foundation
import Testing
@preconcurrency import GrainFFI
@testable import Grain

// MARK: - fixtures

func activityRow(_ name: String, _ last10: Int64, rate: Int64 = 0, node: NodeRef? = nil, fast: Bool = false,
                 background: Bool = false, key: String? = nil) -> ActivityRow {
    ActivityRow(key: key ?? "owner:" + name.lowercased(), name: name, node: node, last10Min: last10,
                ratePerMin: rate, sparkline: (0..<30).map { Int64($0 % 7) * last10 / 70 }, growingFast: fast,
                background: background)
}

func activityFixture(rows: [ActivityRow]? = nil, today: Int64 = 9_400_000_000, off: Bool = false) -> Activity {
    let rows = rows ?? [
        activityRow("Docker", 2_900_000_000, rate: 288_000_000, node: NodeRef(generation: 1, id: 7), fast: true),
        activityRow("Xcode", 512_000_000, rate: 52_000_000),
        activityRow("Photos", 128_000_000, rate: 12_600_000, background: true),
    ]
    let column = { (start: Int64) in
        TimelineColumn(start: start, stacks: [TimelineStack(name: "Docker", bytes: 300_000_000),
                                              TimelineStack(name: "Everything else", bytes: 4_000_000)])
    }
    return Activity(rows: rows, timeline: (0..<60).map { column(1_800_000_000 + Int64($0) * 60) }, todayTotal: today,
                    todayRing: [RingSlice(name: "Docker", bytes: 7_000_000_000, colourKey: "owner:docker"),
                                RingSlice(name: "Everything else", bytes: 2_400_000_000, colourKey: "other")],
                    liveOff: off)
}

func alertFixture(_ id: String = "a1", at: Int64 = 1_800_000_000, node: NodeRef? = NodeRef(generation: 1, id: 7))
    -> AlertInfo {
    AlertInfo(id: id, at: at, folder: "/Users/me/Library/Containers/com.docker.docker", name: "Docker",
              owner: "Docker", bytes: 6_200_000_000, windowSecs: 600,
              title: "Docker's data grew 6.2 GB in the last 10 minutes.", node: node)
}

private func disk() -> DiskInfo {
    DiskInfo(name: "Macintosh HD", capacity: 494_000_000_000, free: 72_000_000_000, purgeable: nil,
             used: 422_000_000_000, unattributed: 0, macos: 0, systemData: 0, everythingElse: 0,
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

/// An app over a fake engine that answers `liveActivity` from `answer`.
@MainActor
private struct Rig {
    let fake = FakeEngine()
    let app: AppModel
    let model: ActivityModel
    let sleeper = ManualSleeper()
    let asked: Locked<[(ActivityBy, ActivityRange)]>
    let answer: Locked<(ActivityBy, ActivityRange) -> Activity>
    let alerts: Locked<[AlertInfo]>

    init(alerts: [AlertInfo] = [], make: (@Sendable (ActivityBy, ActivityRange) -> Activity)? = nil) {
        let answer = Locked<(ActivityBy, ActivityRange) -> Activity>(make ?? { _, _ in activityFixture() })
        let alerts = Locked(alerts)
        let asked = Locked<[(ActivityBy, ActivityRange)]>([])
        self.answer = answer
        self.alerts = alerts
        self.asked = asked
        fake.activityHandler = { by, range in
            asked.mutate { $0.append((by, range)) }
            return answer.value(by, range)
        }
        fake.alertsHandler = { alerts.value }
        fake.diskHandler = { disk() }
        app = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: fake),
                       probe: FullDiskAccess(), settings: SettingsStore.scratch())
        model = ActivityModel(app: app, sleeper: sleeper)
        app.scanFinished(ScanSummary(generation: 1, files: 1, skipped: 0, elapsedMs: 1, snapshotSaved: true,
                                     disk: disk()))
    }

    var reads: Int { asked.value.count }
}

// MARK: - the 1.5 s refresh

@Test @MainActor func refreshesEvery1_5sOnlyWhileVisible() async {
    let r = Rig()
    #expect(r.reads == 0, "nothing reads before the screen is shown")

    r.model.start()
    #expect(await r.sleeper.untilSleeping() == .milliseconds(1500))
    #expect(r.reads == 1, "it reads at once, then waits")
    #expect(r.model.activity != nil)
    #expect(r.model.isRunning)

    // Showing it again changes nothing.
    r.model.start()

    r.sleeper.wake()
    #expect(await r.sleeper.untilSleeping() == .milliseconds(1500))
    #expect(r.reads == 2, "each tick reads once")

    // The screen goes away: no sleep waits, nothing reads.
    r.model.stop()
    #expect(!r.model.isRunning)
    #expect(r.sleeper.pending == 0)
    #expect(r.sleeper.wake() == false)
    try? await Task.sleep(for: .milliseconds(50))
    #expect(r.reads == 2)

    // Back again: it reads at once.
    r.model.start()
    #expect(await r.sleeper.untilSleeping() == .milliseconds(1500))
    #expect(r.reads == 3)
    r.model.stop()
    #expect(r.sleeper.requested.allSatisfy { $0 == .milliseconds(1500) })
}

@Test @MainActor func aFailedReadKeepsTheOldAnswerAndTriesAgain() async {
    let r = Rig()
    await r.model.load()
    let before = r.model.activity?.rows.map(\.key)
    r.fake.activityHandler = { _, _ in throw FfiError.NotFound(path: "gone") }
    await r.model.load()
    #expect(r.model.error == ActivityModel.unreadable)
    #expect(r.model.activity?.rows.map(\.key) == before)
    r.fake.activityHandler = { _, _ in activityFixture() }
    await r.model.load()
    #expect(r.model.error == nil)
}

// MARK: - rows

@Test @MainActor func rowsKeepIdentityAcrossRefreshes() async {
    let docker = NodeRef(generation: 1, id: 7)
    let r = Rig(make: { @Sendable _, _ in
        activityFixture(rows: [activityRow("Docker", 2_900_000_000, node: docker),
                               activityRow("Xcode", 512_000_000)])
    })
    await r.model.load()
    #expect(r.model.activity?.rows.map(\.key) == ["owner:docker", "owner:xcode"])
    let dockerSlot = r.model.slot("Docker"), xcodeSlot = r.model.slot("Xcode")
    #expect(dockerSlot != xcodeSlot)

    // Numbers and sparklines change, an order flips, a row joins: the
    // rows that stay keep their keys and their colours.
    r.answer.mutate {
        $0 = { _, _ in
            activityFixture(rows: [activityRow("Xcode", 900_000_000, rate: 9),
                                   activityRow("Docker", 3_100_000_000, rate: 8, node: docker),
                                   activityRow("Photos", 10_000_000)])
        }
    }
    await r.model.load()
    let keys = r.model.activity?.rows.map(\.key) ?? []
    #expect(keys == ["owner:xcode", "owner:docker", "owner:photos"])
    #expect(Set(keys).count == keys.count, "a key names one row, so SwiftUI updates it in place")
    #expect(r.model.slot("Docker") == dockerSlot && r.model.slot("Xcode") == xcodeSlot)
    #expect(r.model.slot("Photos") != dockerSlot && r.model.slot("Photos") != xcodeSlot)
    #expect(r.model.slot("Everything else") == ActivityModel.namedSlots)
}

@Test @MainActor func tagsAndFiguresComeFromTheRow() async {
    let r = Rig()
    await r.model.load()
    let rows = r.model.activity!.rows
    #expect(rows[0].growingFast && !rows[0].background)
    #expect(rows[2].background && !rows[2].growingFast)
    #expect(ActivityModel.rate(288_000_000) == "4.8 MB/s")
    #expect(ActivityModel.rate(12_600_000) == "210 KB/s")
    #expect(ActivityModel.rate(1_000) == "under 1 KB/s")
    #expect(ActivityModel.rate(-60_000_000) == "\u{2212}1.0 MB/s")
    #expect(ActivityModel.total(2_900_000_000) == "2.9 GB")
    #expect(ActivityModel.total(-120_000_000) == "\u{2212}120 MB")
    #expect(r.model.last10Minutes == 3_540_000_000)
}

@Test @MainActor func byToggleAndRangeReadAgain() async {
    let r = Rig(make: { @Sendable by, range in
        activityFixture(rows: [activityRow(by == .folder ? "Library" : "Docker", 1_000_000_000,
                                           key: by == .folder ? "/Users/me/Library" : nil)])
    })
    await r.model.load()
    #expect(r.model.activity?.rows.map(\.name) == ["Docker"])
    await r.model.set(by: .folder)
    #expect(r.model.by == .folder)
    #expect(r.model.activity?.rows.map(\.name) == ["Library"])
    await r.model.set(range: .day)
    #expect(r.asked.value.last?.1 == .day)
    let n = r.reads
    await r.model.set(range: .day)
    await r.model.set(by: .folder)
    #expect(r.reads == n, "the same choice reads nothing")
}

@Test @MainActor func aRowsFolderIsReadOnce() async {
    let r = Rig(make: { @Sendable _, _ in
        activityFixture(rows: [activityRow("Docker", 1_000_000_000, node: NodeRef(generation: 1, id: 7))])
    })
    let paths = Locked(0)
    r.fake.nodePathHandler = { _ in
        paths.mutate { $0 += 1 }
        return NSHomeDirectory() + "/Library/Containers/com.docker.docker"
    }
    await r.model.load()
    #expect(await waitUntil { r.model.paths["owner:docker"] != nil })
    #expect(r.model.paths["owner:docker"] == "~/Library/Containers/com.docker.docker")
    await r.model.load()
    await r.model.load()
    #expect(paths.value == 1)
}

// MARK: - quiet and off

@Test @MainActor func quietStateShowsTodayTotal() async {
    let r = Rig(make: { @Sendable _, _ in activityFixture(rows: []) })
    await r.model.load()
    #expect(r.model.isQuiet)
    #expect(!r.model.isOff)
    #expect(ActivityModel.quietTitle == "Nothing is growing right now.")
    #expect(r.model.todayLine() == "+9.4 GB today, mostly Docker")
    #expect(r.model.last10Minutes == 0)

    // Nothing grew today, or only "Everything else" did.
    #expect(ActivityModel.todayLine(activityFixture(rows: [], today: 0)) == "Nothing grew today")
    var other = activityFixture(rows: [])
    other.todayRing = [RingSlice(name: "Everything else", bytes: 1_000_000_000, colourKey: "other")]
    #expect(ActivityModel.todayLine(other) == "+9.4 GB today")
}

@Test @MainActor func liveOffSaysSo() async {
    let r = Rig(make: { @Sendable _, _ in activityFixture(rows: [], off: true) })
    await r.model.load()
    #expect(r.model.isOff)
    #expect(!r.model.isQuiet, "off is not the same as quiet")
    #expect(ActivityModel.offTitle == "Live updates are off")
}

// MARK: - alerts

@Test @MainActor func alertClickFliesToTheFolder() async {
    let node = NodeRef(generation: 1, id: 7)
    let r = Rig(alerts: [alertFixture("a1", node: node), alertFixture("a2", node: nil)])
    await r.model.load()
    #expect(r.model.alerts.map(\.id) == ["a1", "a2"])
    var selected: [SidebarItem] = []
    r.model.select = { selected.append($0) }

    r.model.open(r.model.alerts[0])
    #expect(selected == [.disk])
    #expect(r.app.takeFlyRequest() == node)

    // An alert whose folder is gone from the index goes nowhere.
    r.model.open(r.model.alerts[1])
    #expect(selected == [.disk])
    #expect(r.app.takeFlyRequest() == nil)

    // So does a growing row's click: it flies to its folder.
    r.model.open(r.model.activity!.rows[0])
    #expect(selected == [.disk, .disk])
    #expect(r.app.takeFlyRequest() == NodeRef(generation: 1, id: 7))
}

@Test @MainActor func alertsTodayCountsFromMidnight() async {
    let noon = Date(timeIntervalSince1970: 1_800_000_000)
    let r = Rig()
    let model = ActivityModel(app: r.app, now: { noon }, sleeper: ManualSleeper())
    let midnight = Int64(Calendar.current.startOfDay(for: noon).timeIntervalSince1970)
    model.seed(activityFixture(), alerts: [alertFixture("a", at: midnight + 60), alertFixture("b", at: midnight - 60)])
    #expect(model.alertsToday() == 1)
}

@Test func alertTimeReadsLikeTheMockup() {
    let t = Int64(DateComponents(calendar: .current, year: 2026, month: 11, day: 24, hour: 14, minute: 12)
        .date!.timeIntervalSince1970)
    #expect(ActivityModel.when(t) == "Tuesday 24 November, 14:12")
}

// MARK: - the timeline

@MainActor
@Test func timelineOmitsEmptyStacksAndLabelsFiveTicks() {
    let columns = (0..<60).map { i in
        TimelineColumn(start: Int64(i) * 60, stacks: i == 3 ? [TimelineStack(name: "Docker", bytes: 5),
                                                              TimelineStack(name: "Slack", bytes: 0)] : [])
    }
    let pieces = ActivityTimeline.pieces(columns)
    #expect(pieces.map(\.name) == ["Docker"] && pieces[0].column == 3)
    #expect(ActivityTimeline.ticks(60) == [0, 15, 30, 44, 59])
    #expect(ActivityTimeline.ticks(1).isEmpty)
    #expect(ActivityModel.step(.hour) == 60 && ActivityModel.step(.day) == 600 && ActivityModel.step(.week) == 3_600)
    let names = ActivityTimeline.names(pieces + [.init(column: 4, name: "Everything else", bytes: 1)]) {
        $0 == "Everything else" ? 5 : 0
    }
    #expect(names == ["Docker", "Everything else"])
}

// MARK: - one colour per owner

@Test @MainActor func theRingUsesTheSameColourAsTheRowsAndTimeline() async {
    let r = Rig(make: { @Sendable _, _ in activityFixture() })
    await r.model.load()
    let activity = try! #require(r.model.activity)
    for theme in ThemeID.allCases {
        let (arcs, legend) = ActivityInspector.arcs(activity.todayRing, model: r.model, theme: theme)
        #expect(arcs.count == 2)
        for slice in activity.todayRing {
            let want = r.model.rgba(slice.name, theme: theme)
            #expect(legend.first { $0.name == slice.name }?.colour == want, "\(slice.name) \(theme)")
            #expect(want == ActivityStyle.rgba(r.model.slot(slice.name), theme: theme))
        }
        #expect(Set(arcs.compactMap(\.colour)) == Set(activity.todayRing.map { r.model.rgba($0.name, theme: theme) }))
    }
    // Docker's row, its timeline stack and its ring slice share one slot;
    // "Everything else" has the last.
    #expect(r.model.slot("Docker") != r.model.slot("Everything else"))
    #expect(r.model.slot("Everything else") == ActivityModel.namedSlots)
}

@Test @MainActor func aRowWithAPathIsNotLookedUp() async {
    let r = Rig(make: { @Sendable _, _ in
        var row = activityRow("Docker", 1_000_000_000, node: NodeRef(generation: 1, id: 7))
        row.path = "/Users/me/Library/Containers/com.docker.docker"
        row.bundleId = "com.docker.docker"
        return activityFixture(rows: [row])
    })
    let asked = Locked(0)
    r.fake.nodePathHandler = { _ in
        asked.mutate { $0 += 1 }
        return "/elsewhere"
    }
    await r.model.load()
    try? await Task.sleep(for: .milliseconds(50))
    #expect(asked.value == 0)
    #expect(r.model.paths.isEmpty)
}
