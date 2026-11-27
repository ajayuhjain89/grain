import Foundation
import Testing
@preconcurrency import GrainFFI
@testable import Grain

// MARK: - fixtures

/// 20 November 2026 as a day number.
private let day0: UInt32 = 20_777

func growthRow(_ name: String, start: UInt64, end: UInt64, node: NodeRef? = nil) -> GrowthRow {
    GrowthRow(key: "owner:" + name.lowercased(), name: name, node: node, start: start, end: end,
              delta: Int64(end) - Int64(start))
}

func growthPoint(_ n: UInt32, used: UInt64, freed: UInt64 = 0) -> GrowthPoint {
    GrowthPoint(day: day0 + n, used: used, free: 494_000_000_000 - used, freedByGrain: freed)
}

func growth(points: [GrowthPoint]? = nil, rows: [GrowthRow]? = nil, ranges: [GrowthRange] = [.week, .month],
            since: String? = "2 Sep") -> Growth {
    let points = points ?? (0..<30).map { growthPoint(UInt32($0), used: 395_000_000_000 + UInt64($0) * 900_000_000) }
    let rows = rows ?? [
        growthRow("Docker", start: 31_000_000_000, end: 50_000_000_000, node: NodeRef(generation: 1, id: 7)),
        growthRow("Xcode", start: 38_000_000_000, end: 44_200_000_000),
        growthRow("Photos", start: 64_400_000_000, end: 59_600_000_000),
    ]
    return Growth(points: points, change: 26_000_000_000, rows: rows, recordingSince: since, availableRanges: ranges,
                  byCategoryRing: [RingSlice(name: "Developer", bytes: 19_000_000_000, colourKey: "category:2"),
                                   RingSlice(name: "Photos", bytes: 4_000_000_000, colourKey: "category:3"),
                                   RingSlice(name: "Everything else", bytes: 3_000_000_000, colourKey: "other")])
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

/// An app over a fake engine that answers `growth` from `answer`.
@MainActor
private struct Rig {
    let fake = FakeEngine()
    let app: AppModel
    let model: GrowthModel
    let settings = SettingsStore.scratch()
    let asked = Locked<[(GrowthRange, GrowthBy)]>([])
    let sinceAsked = Locked<[Int64]>([])
    let answer: Locked<(GrowthRange, GrowthBy) -> Growth>

    init(lastOpened: Date? = nil, ranges: [GrowthRange] = [.week, .month],
         since: SinceLastOpen? = nil, make: (@Sendable (GrowthRange, GrowthBy) -> Growth)? = nil) {
        let answer = Locked<(GrowthRange, GrowthBy) -> Growth>(make ?? Self.defaultAnswer(ranges))
        self.answer = answer
        Self.script(fake, answer, asked, sinceAsked, since)
        settings.lastOpenedAt = lastOpened
        app = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: fake),
                       probe: FullDiskAccess(), settings: settings)
        model = GrowthModel(app: app, sleeper: ManualSleeper())
        app.scanFinished(ScanSummary(generation: 1, files: 1, skipped: 0, elapsedMs: 1, snapshotSaved: true,
                                     disk: disk()))
    }

    nonisolated static func defaultAnswer(_ ranges: [GrowthRange]) -> @Sendable (GrowthRange, GrowthBy) -> Growth {
        { _, _ in growth(ranges: ranges) }
    }

    /// The fake's answers, made outside the main actor (the engine's queue
    /// calls them).
    nonisolated static func script(_ fake: FakeEngine, _ answer: Locked<(GrowthRange, GrowthBy) -> Growth>,
                                   _ asked: Locked<[(GrowthRange, GrowthBy)]>, _ sinceAsked: Locked<[Int64]>,
                                   _ since: SinceLastOpen?) {
        fake.growthHandler = { range, by in
            asked.mutate { $0.append((range, by)) }
            return answer.value(range, by)
        }
        fake.sinceHandler = { last in
            sinceAsked.mutate { $0.append(last) }
            return since
        }
        fake.diskHandler = { disk() }
    }
}

// MARK: - ranges

@Test @MainActor func unavailableRangesAreDisabled() async {
    let r = Rig(ranges: [.week, .month])
    #expect(r.model.isAvailable(.week), "Week is available before the first read")
    #expect(!r.model.isAvailable(.year), "nothing is known to be recorded yet")
    await r.model.load()
    #expect(r.model.isAvailable(.week) && r.model.isAvailable(.month))
    #expect(!r.model.isAvailable(.threeMonths) && !r.model.isAvailable(.year))

    // Choosing one with no history asks the engine for nothing.
    let before = r.asked.value.count
    await r.model.set(range: .year)
    #expect(r.model.range == .month)
    #expect(r.asked.value.count == before)

    // An available one reads again for that range.
    await r.model.set(range: .week)
    #expect(r.model.range == .week)
    #expect(r.asked.value.last?.0 == .week)
}

@Test @MainActor func aRangeWithoutHistoryGivesWayToTheLongestThatHasSome() async {
    let r = Rig(ranges: [.week])
    await r.model.load()
    #expect(r.model.range == .week, "the default Month isn't recorded yet")
    #expect(r.asked.value.map(\.0) == [.month, .week])
    #expect(GrowthModel.fallback(for: .year, in: [.week, .month]) == .month)
    #expect(GrowthModel.fallback(for: .threeMonths, in: [.week]) == .week)
}

// MARK: - what grew

@Test @MainActor func byToggleReloadsRows() async {
    let r = Rig(make: { @Sendable _, by in
        let rows = [growthRow(by == .folder ? "Library" : "Docker", start: 1_000_000_000, end: 5_000_000_000)]
        return growth(rows: rows)
    })
    await r.model.load()
    #expect(r.model.by == .app)
    #expect(r.model.growth?.rows.map(\.name) == ["Docker"])

    await r.model.set(by: .folder)
    #expect(r.model.by == .folder)
    #expect(r.asked.value.last?.1 == .folder)
    #expect(r.model.growth?.rows.map(\.name) == ["Library"])

    await r.model.set(by: .category)
    #expect(r.asked.value.last?.1 == .category)
    // The same grouping again reads nothing.
    let n = r.asked.value.count
    await r.model.set(by: .category)
    #expect(r.asked.value.count == n)
}

@Test @MainActor func rowClickFliesToTheNode() async {
    let r = Rig()
    await r.model.load()
    var selected: [SidebarItem] = []
    r.model.select = { selected.append($0) }
    let node = NodeRef(generation: 1, id: 7)

    r.model.open(r.model.growth!.rows[0])
    #expect(selected == [.disk])
    #expect(r.app.takeFlyRequest() == node)

    // A row with no node of its own (a category, an app without a folder) goes nowhere.
    r.model.open(r.model.growth!.rows[1])
    #expect(selected == [.disk])
    #expect(r.app.takeFlyRequest() == nil)
}

// MARK: - since you last opened Grain

@Test @MainActor func sinceLastOpenShowsOnceAndDismisses() async {
    let line = SinceLastOpen(line: "Since Wednesday: +6.4 GB, mostly Docker (+5.8 GB)", delta: 6_400_000_000)
    let last = Date(timeIntervalSince1970: 1_800_000_000)
    let r = Rig(lastOpened: last, since: line)
    #expect(r.app.sinceReference == last, "a launch compares from the last close")

    await r.model.load()
    #expect(r.model.sinceLastOpen?.line == line.line)
    #expect(r.sinceAsked.value == [1_800_000_000])

    // Reading again asks nothing and keeps it.
    await r.model.load()
    #expect(r.sinceAsked.value.count == 1)
    #expect(r.model.sinceLastOpen != nil)

    r.model.dismissSinceLastOpen()
    #expect(r.model.sinceLastOpen == nil)
    #expect(r.app.sinceReference == nil)
    await r.model.load()
    #expect(r.model.sinceLastOpen == nil, "dismissed for this visit")
    #expect(r.sinceAsked.value.count == 1)
}

@Test @MainActor func aFirstLaunchHasNothingToCompareFrom() async {
    let r = Rig(lastOpened: nil, since: SinceLastOpen(line: "Since Monday: +1 GB", delta: 1))
    await r.model.load()
    #expect(r.model.sinceLastOpen == nil)
    #expect(r.sinceAsked.value.isEmpty)
}

@Test @MainActor func aWindowReopenedAfter12HoursComparesFromItsClose() async {
    let closed = Date(timeIntervalSince1970: 1_800_000_000)
    let r = Rig(lastOpened: nil, since: SinceLastOpen(line: "Since Monday: +1 GB", delta: 1))
    r.app.recordLastOpened(closed)
    #expect(r.settings.lastOpenedAt == closed)

    r.app.noteWindowOpened(now: closed.addingTimeInterval(11 * 3600))
    #expect(r.app.sinceReference == nil, "11 h is the same visit")
    r.app.noteWindowOpened(now: closed.addingTimeInterval(13 * 3600))
    #expect(r.app.sinceReference == closed)
    await r.model.load()
    #expect(r.model.sinceLastOpen != nil)
}

@Test @MainActor func aVisitWithNothingToSayShowsNoCard() async {
    let r = Rig(lastOpened: Date(timeIntervalSince1970: 1_800_000_000),
                since: SinceLastOpen(line: "Since earlier today: +0 B", delta: 0))
    await r.model.load()
    #expect(r.model.sinceLastOpen == nil)
}

@Test func lastOpenedIsKeptBetweenLaunches() async {
    let defaults = ScratchDefaults()
    let when = Date(timeIntervalSince1970: 1_800_000_123)
    await MainActor.run {
        SettingsStore(defaults: defaults).lastOpenedAt = when
        #expect(SettingsStore(defaults: defaults).lastOpenedAt == when)
        let fresh = SettingsStore(defaults: ScratchDefaults())
        #expect(fresh.lastOpenedAt == nil)
    }
}

// MARK: - not enough history

@Test @MainActor func notEnoughHistoryShowsTheSnapshotComparisonAndSentence() async {
    let young = growth(points: [growthPoint(0, used: 420_000_000_000)],
                       rows: [growthRow("Docker", start: 48_600_000_000, end: 50_000_000_000)],
                       ranges: [.week], since: "25 Nov")
    let r = Rig(make: { @Sendable _, _ in young })
    #expect(r.model.notEnoughHistory, "nothing read yet")
    await r.model.load()
    #expect(r.model.notEnoughHistory)
    #expect(r.model.range == .week)
    #expect(r.model.growth?.rows.map(\.name) == ["Docker"], "the rows compare the snapshot with now")
    #expect(GrowthModel.recordingLine("25 Nov") == "Grain started recording on 25 Nov")
    #expect(GrowthModel.fromTo(young.rows[0]) == "49 GB to 50 GB")
    for range in [GrowthRange.month, .threeMonths, .year] { #expect(!r.model.isAvailable(range)) }
}

// MARK: - the words

@Test func figuresAreSignedWithARealMinus() {
    #expect(GrowthModel.signed(6_400_000_000) == "+6.4 GB")
    #expect(GrowthModel.signed(-2_100_000_000) == "\u{2212}2.1 GB")
    #expect(GrowthModel.signed(0) == "0")
    let g = growth()
    #expect(GrowthModel.changeLine(g, range: .month) == "+26 GB in 30 days")
    #expect(GrowthModel.span(.week) == "7 days" && GrowthModel.span(.threeMonths) == "90 days")
    #expect(GrowthModel.freedText(4_000_000_000) == "Freed 4.0 GB with Grain")
    #expect(GrowthModel.title(.threeMonths) == "3 months" && GrowthModel.title(GrowthBy.folder) == "By folder")
}

@Test func theChartBreaksAtAGapAndNeverInterpolates() {
    let pts = [growthPoint(0, used: 1), growthPoint(1, used: 2), growthPoint(4, used: 3), growthPoint(5, used: 4),
               growthPoint(9, used: 5)]
    let runs = GrowthModel.runs(pts)
    #expect(runs.map { $0.map(\.day) } == [[day0, day0 + 1], [day0 + 4, day0 + 5], [day0 + 9]])
    #expect(GrowthModel.runs([]).isEmpty)
    // Out of order input is read in day order.
    #expect(GrowthModel.runs(pts.reversed()).count == 3)
}

@Test func freedWithGrainAddsUpTheMarkedDays() {
    let g = growth(points: [growthPoint(0, used: 5, freed: 6_100_000_000), growthPoint(1, used: 6),
                            growthPoint(2, used: 7, freed: 1_000_000_000)])
    #expect(GrowthModel.freed(g) == 7_100_000_000)
}

@Test func theInspectorsFiguresComeFromTheRows() {
    let rows = growth().rows
    #expect(GrowthModel.biggestGrower(rows)?.name == "Docker")
    #expect(GrowthModel.shrank(rows) == 4_800_000_000)
    #expect(GrowthModel.biggestGrower([growthRow("Photos", start: 5, end: 1)]) == nil)
}

@Test @MainActor func dayNumbersReadAsCalendarDays() {
    // 20 November 2026 is day 20_777 since the epoch.
    #expect(GrowthChart.dayName(day0, "d MMMM") == "20 November")
    #expect(GrowthPage.rangeNote([growthPoint(2, used: 1), growthPoint(0, used: 1)]) == "20 November to today")
}

@Test @MainActor func growthShowsTheHistoryResetNoticeForTheRun() async {
    // Final review 7: the reset notice reaches the user.
    let r = Rig()
    let notice = "Grain couldn't read its history and started recording again."
    r.fake.historyNoticeText = notice
    await r.model.load()
    #expect(r.model.historyNotice == notice)
    // The engine says it once; the model keeps it for the rest of the run.
    await r.model.load()
    #expect(r.model.historyNotice == notice)
    #expect(r.fake.calls.filter { $0.method == "historyNotice" }.count == 1)
}
