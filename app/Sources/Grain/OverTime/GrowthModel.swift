import Foundation
import Observation
@preconcurrency import GrainFFI

/// Over time › Growth (spec §5.4): used space over the selected range, what
/// grew by app, folder or category, and the "Since you last opened Grain"
/// card. Read again when the index changes (at most once per 10 s) and
/// every 60 s.
@MainActor
@Observable
final class GrowthModel {
    /// The range shown.
    private(set) var range: GrowthRange = .month
    /// What "What grew" is grouped by.
    private(set) var by: GrowthBy = .app
    /// The engine's last answer; `nil` until the first read.
    private(set) var growth: Growth?
    /// The card at the top, until it is dismissed.
    private(set) var sinceLastOpen: SinceLastOpen?
    /// Why the last read failed, shown inline (the old answer stays).
    private(set) var error: String?
    /// When `growth` was read.
    private(set) var checkedAt: Date?
    /// "Grain couldn't read its history and started recording again.", for
    /// the rest of this run, when the history file couldn't be read.
    private(set) var historyNotice: String?

    @ObservationIgnored let app: AppModel
    /// Where a row goes: the sidebar's selection (set by `SidebarModel`).
    @ObservationIgnored var select: (SidebarItem) -> Void = { _ in }
    @ObservationIgnored private let now: () -> Date
    @ObservationIgnored private let sleeper: any Sleeper
    @ObservationIgnored private var watching = false
    @ObservationIgnored private var loads = 0
    @ObservationIgnored private var lastLoad: Date?
    @ObservationIgnored private var trailing: Task<Void, Never>?
    @ObservationIgnored private var ticker: Task<Void, Never>?
    /// The visit the card was asked for: it is asked once per visit.
    @ObservationIgnored private var askedFor: Date?

    /// The fastest it reads again after a content change.
    static let minGap: TimeInterval = 10
    /// How often it reads again regardless.
    static let period: Duration = .seconds(60)
    static let unreadable = "Growth couldn't be read."

    init(app: AppModel, now: @escaping () -> Date = Date.init, sleeper: any Sleeper = TaskSleeper()) {
        self.app = app
        self.now = now
        self.sleeper = sleeper
    }

    // MARK: - reading

    /// Read now, and again whenever the index changes (throttled) and every
    /// 60 s, while the app runs.
    func start() {
        guard !watching else { return }
        watching = true
        watchContent()
        ticker = Task { [weak self, sleeper] in
            while !Task.isCancelled {
                do { try await sleeper.sleep(for: Self.period) } catch { return }
                guard let self else { return }
                if self.app.hasIndex { await self.load() }
            }
        }
        if app.hasIndex { Task { await load() } }
    }

    private func watchContent() {
        withObservationTracking {
            _ = app.contentVersion
            _ = app.lastScanned
        } onChange: { [weak self] in
            Task { @MainActor in
                guard let self else { return }
                self.watchContent()
                self.contentChanged()
            }
        }
    }

    /// The index changed: read now, or once the 10 s since the last read
    /// have passed.
    func contentChanged() {
        guard app.hasIndex else { return }
        let gap = lastLoad.map { now().timeIntervalSince($0) } ?? .infinity
        if gap >= Self.minGap {
            Task { await load() }
        } else if trailing == nil {
            let wait = Self.minGap - gap
            trailing = Task { [weak self, sleeper] in
                do { try await sleeper.sleep(for: .seconds(wait)) } catch { return }
                guard let self else { return }
                self.trailing = nil
                await self.load()
            }
        }
    }

    /// Read the growth for the range and grouping, and ask for the card once
    /// for this visit. A read that a newer one overtook drops its answer. A
    /// range with no history yet gives way to the longest one that has some.
    func load() async {
        // The demo disk's screens are seeded (`DemoDisk`): nothing reads over them.
        if app.launchArgs.demo { return }
        guard let engine = app.engine else { return }
        loads += 1
        let mine = loads
        lastLoad = now()
        if historyNotice == nil, let notice = try? await engine.historyNotice() {
            historyNotice = notice
        }
        do {
            var fresh = try await engine.growth(range: range, by: by)
            guard mine == loads else { return }
            if !fresh.availableRanges.contains(range), let fallback = Self.fallback(for: range, in: fresh.availableRanges) {
                range = fallback
                fresh = try await engine.growth(range: fallback, by: by)
                guard mine == loads else { return }
            }
            growth = fresh
            checkedAt = now()
            error = nil
        } catch {
            guard mine == loads else { return }
            self.error = Self.unreadable
            FileHandle.standardError.write(Data("Grain: couldn't read Growth: \(error)\n".utf8))
        }
        await askSinceLastOpen(engine)
    }

    /// Show `growth` as if read at `at` (the UI audit's and the previews').
    func seed(_ growth: Growth, since: SinceLastOpen? = nil, range: GrowthRange? = nil, by: GrowthBy? = nil,
              at: Date? = nil) {
        self.growth = growth
        sinceLastOpen = since
        if let range { self.range = range }
        if let by { self.by = by }
        checkedAt = at ?? now()
        error = nil
    }

    /// The card, asked once for each visit: the engine compares the last
    /// sample before the visit with the latest one.
    private func askSinceLastOpen(_ engine: any EngineAPI) async {
        guard let from = app.sinceReference, askedFor != from else { return }
        askedFor = from
        let found = try? await engine.sinceLastOpen(lastOpen: Int64(from.timeIntervalSince1970))
        // A visit that dismissed the card meanwhile stays dismissed.
        guard app.sinceReference == from else { return }
        sinceLastOpen = found.flatMap { $0.delta == 0 || $0.line.isEmpty ? nil : $0 }
    }

    /// The longest range below `range` that has history (Week always does).
    static func fallback(for range: GrowthRange, in available: [GrowthRange]) -> GrowthRange? {
        let order: [GrowthRange] = [.week, .month, .threeMonths, .year]
        guard let at = order.firstIndex(of: range) else { return nil }
        return order[..<at].last { available.contains($0) } ?? available.first
    }

    // MARK: - doing

    /// Whether `range` has history to show.
    func isAvailable(_ range: GrowthRange) -> Bool {
        growth?.availableRanges.contains(range) ?? (range == .week)
    }

    /// Show another range (a range without history is ignored).
    func set(range new: GrowthRange) async {
        guard isAvailable(new), new != range else { return }
        range = new
        await load()
    }

    /// Group "What grew" another way, reading the rows again.
    func set(by new: GrowthBy) async {
        guard new != by else { return }
        by = new
        await load()
    }

    /// Dismiss the card; it stays gone for this visit.
    func dismissSinceLastOpen() {
        sinceLastOpen = nil
        app.finishSinceReference()
    }

    /// A row of "What grew": fly to its folder in the map (a row with no
    /// node of its own has nowhere to go).
    func open(_ row: GrowthRow) {
        guard let node = row.node else { return }
        app.requestFly(to: node)
        select(.disk)
    }

    // MARK: - what the page says

    /// Fewer than two recorded days: the page compares the last scan with now.
    var notEnoughHistory: Bool { (growth?.points.count ?? 0) < 2 }

    /// "7 days", "30 days", "90 days", "a year".
    nonisolated static func span(_ range: GrowthRange) -> String {
        switch range {
        case .week: "7 days"
        case .month: "30 days"
        case .threeMonths: "90 days"
        case .year: "a year"
        }
    }

    nonisolated static func title(_ range: GrowthRange) -> String {
        switch range {
        case .week: "Week"
        case .month: "Month"
        case .threeMonths: "3 months"
        case .year: "Year"
        }
    }

    nonisolated static func title(_ by: GrowthBy) -> String {
        switch by {
        case .app: "By app"
        case .folder: "By folder"
        case .category: "By category"
        }
    }

    /// "+6.4 GB" or "−2.1 GB" (a real minus sign), "0" for nothing.
    nonisolated static func signed(_ delta: Int64, binary: Bool = false) -> String {
        if delta == 0 { return "0" }
        let size = ByteFormat.string(delta.magnitude, binary: binary)
        return (delta > 0 ? "+" : "\u{2212}") + size
    }

    /// "+12 GB in 30 days".
    nonisolated static func changeLine(_ growth: Growth, range: GrowthRange, binary: Bool = false) -> String {
        "\(signed(growth.change, binary: binary)) in \(span(range))"
    }

    /// "Grain started recording on 26 Nov".
    nonisolated static func recordingLine(_ since: String) -> String { "Grain started recording on \(since)" }

    /// Day-by-day facts over the range's points: the average change a
    /// recorded day, the day that grew most (with its growth), and free
    /// space at the first point and now. `nil` under two points.
    nonisolated static func dayFacts(_ points: [GrowthPoint])
        -> (perDay: Int64, busiest: (day: UInt32, grew: Int64)?, freeThen: UInt64, freeNow: UInt64)? {
        guard let first = points.first, let last = points.last, points.count >= 2, last.day > first.day else {
            return nil
        }
        let change = Int64(clamping: last.used) - Int64(clamping: first.used)
        let perDay = change / Int64(last.day - first.day)
        var busiest: (day: UInt32, grew: Int64)?
        for (a, b) in zip(points, points.dropFirst()) where b.day == a.day + 1 {
            let grew = Int64(clamping: b.used) - Int64(clamping: a.used)
            if grew > 0, grew > (busiest?.grew ?? 0) { busiest = (b.day, grew) }
        }
        return (perDay, busiest, first.free, last.free)
    }

    /// What was freed with Grain over the range.
    nonisolated static func freed(_ growth: Growth) -> UInt64 {
        growth.points.reduce(UInt64(0)) { $0.saturatingAdd($1.freedByGrain) }
    }

    /// The chart's runs of consecutive days: a missing day ends one and
    /// starts the next, so gaps stay gaps.
    nonisolated static func runs(_ points: [GrowthPoint]) -> [[GrowthPoint]] {
        var out: [[GrowthPoint]] = []
        for p in points.sorted(by: { $0.day < $1.day }) {
            if let last = out.last?.last, p.day == last.day + 1 {
                out[out.count - 1].append(p)
            } else {
                out.append([p])
            }
        }
        return out
    }

    /// "Freed 4 GB with Grain".
    nonisolated static func freedText(_ bytes: UInt64, binary: Bool = false) -> String {
        "Freed \(ByteFormat.string(bytes, binary: binary)) with Grain"
    }

    /// What shrank, in total, over the rows shown.
    nonisolated static func shrank(_ rows: [GrowthRow]) -> UInt64 {
        rows.filter { $0.delta < 0 }.reduce(UInt64(0)) { $0.saturatingAdd($1.delta.magnitude) }
    }

    /// The biggest grower: the first row that grew.
    nonisolated static func biggestGrower(_ rows: [GrowthRow]) -> GrowthRow? {
        rows.first { $0.delta > 0 }
    }

    /// "31 GB to 50 GB".
    nonisolated static func fromTo(_ row: GrowthRow, binary: Bool = false) -> String {
        "\(ByteFormat.string(row.start, binary: binary)) to \(ByteFormat.string(row.end, binary: binary))"
    }
}
