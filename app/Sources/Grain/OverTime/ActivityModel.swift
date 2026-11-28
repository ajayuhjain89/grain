import Foundation
import SwiftUI
import Observation
@preconcurrency import GrainFFI

/// Over time › Live activity (spec §5.9): the folders growing right now, a
/// timeline of growth, and the recent alerts. It reads the engine every
/// 1.5 s, and only while the screen is shown (`start()` on appear, `stop()`
/// on disappear), so a hidden screen costs nothing.
///
/// Rows are keyed by the engine's `key`, so SwiftUI updates a row's numbers
/// and sparkline in place: nothing is removed and added again, nothing
/// blinks.
@MainActor
@Observable
final class ActivityModel {
    /// Rows grouped by app or by folder.
    private(set) var by: ActivityBy = .app
    /// The timeline's range.
    private(set) var range: ActivityRange = .hour
    /// The engine's last answer; `nil` until the first read.
    private(set) var activity: Activity?
    /// Alerts of the last 30 days, newest first.
    private(set) var alerts: [AlertInfo] = []
    /// Why the last read failed (the old answer stays).
    private(set) var error: String?
    /// Where a row's folder is, by row key (read once per row).
    private(set) var paths: [String: String] = [:]
    /// The colour slot of an owner or folder name: the first it was seen
    /// with, so a colour doesn't move when rows reorder.
    private(set) var slots: [String: Int] = [:]
    /// Whether the screen is shown and the model is reading.
    private(set) var isRunning = false

    @ObservationIgnored let app: AppModel
    /// Where a row goes: the sidebar's selection (set by `SidebarModel`).
    @ObservationIgnored var select: (SidebarItem) -> Void = { _ in }
    @ObservationIgnored private let sleeper: any Sleeper
    @ObservationIgnored private let now: () -> Date
    @ObservationIgnored private var ticker: Task<Void, Never>?
    @ObservationIgnored private var loads = 0
    @ObservationIgnored private var pathsAsked: Set<String> = []

    /// How often it reads while shown.
    nonisolated static let period: Duration = .milliseconds(1500)
    nonisolated static let unreadable = "Live activity couldn't be read."
    nonisolated static let quietTitle = "Nothing is growing right now."
    nonisolated static let offTitle = "Live updates are off"
    nonisolated static let offDetail = "Folders show up here while Grain is watching for changes."
    nonisolated static let everythingElse = "Everything else"
    /// Colour slots for names; "Everything else" has the last one.
    nonisolated static let namedSlots = 5

    init(app: AppModel, now: @escaping () -> Date = Date.init, sleeper: any Sleeper = TaskSleeper()) {
        self.app = app
        self.now = now
        self.sleeper = sleeper
    }

    // MARK: - reading

    /// Read now and then every 1.5 s, until `stop()`.
    func start() {
        guard !isRunning else { return }
        isRunning = true
        ticker = Task { [weak self, sleeper] in
            while !Task.isCancelled {
                guard let self else { return }
                await self.load()
                do { try await sleeper.sleep(for: Self.period) } catch { return }
            }
        }
    }

    /// The screen went away: stop reading.
    func stop() {
        isRunning = false
        ticker?.cancel()
        ticker = nil
    }

    /// Read the activity and the alerts once. An answer a newer read
    /// overtook is dropped.
    func load() async {
        // The demo disk's screens are seeded (`DemoDisk`): nothing reads over them.
        if app.launchArgs.demo { return }
        guard let engine = app.engine else { return }
        loads += 1
        let mine = loads
        let (by, range) = (self.by, self.range)
        do {
            let fresh = try await engine.liveActivity(by: by, range: range)
            let recent = (try? await engine.recentAlerts()) ?? alerts
            guard mine == loads else { return }
            assignSlots(fresh)
            activity = fresh
            alerts = recent
            error = nil
            resolvePaths(fresh, engine: engine)
        } catch {
            guard mine == loads else { return }
            self.error = Self.unreadable
            FileHandle.standardError.write(Data("Grain: couldn't read Live activity: \(error)\n".utf8))
        }
    }

    /// Show `activity` as if read now (the UI audit's and the previews').
    func seed(_ activity: Activity, alerts: [AlertInfo] = [], by: ActivityBy? = nil, range: ActivityRange? = nil,
              paths: [String: String] = [:]) {
        if let by { self.by = by }
        if let range { self.range = range }
        assignSlots(activity)
        self.activity = activity
        self.alerts = alerts
        self.paths = paths
        error = nil
    }

    private func assignSlots(_ activity: Activity) {
        if slots.count > 400 { slots = [:] }
        let names = activity.rows.map(\.name) + activity.timeline.flatMap { $0.stacks.map(\.name) }
            + activity.todayRing.map(\.name)
        for name in names where slots[name] == nil {
            slots[name] = name == Self.everythingElse ? Self.namedSlots
                : slots.values.filter { $0 < Self.namedSlots }.count % Self.namedSlots
        }
    }

    /// The folder of each row the engine gave no path, read once.
    private func resolvePaths(_ activity: Activity, engine: any EngineAPI) {
        for row in activity.rows {
            guard row.path == nil, let node = row.node, paths[row.key] == nil,
                  pathsAsked.insert(row.key).inserted else { continue }
            let key = row.key
            Task { [weak self] in
                guard let path = try? await engine.nodePath(node: node) else {
                    _ = self?.pathsAsked.remove(key)
                    return
                }
                self?.paths[key] = Self.tilde(path)
            }
        }
    }

    // MARK: - doing

    /// Group rows another way, reading again.
    func set(by new: ActivityBy) async {
        guard new != by else { return }
        by = new
        await load()
    }

    /// Show the timeline for another range, reading again.
    func set(range new: ActivityRange) async {
        guard new != range else { return }
        range = new
        await load()
    }

    /// A row: fly to its folder in the map (a row with no node has nowhere
    /// to go).
    func open(_ row: ActivityRow) {
        guard let node = row.node else { return }
        fly(to: node)
    }

    /// An alert: fly to its folder in the map.
    func open(_ alert: AlertInfo) {
        guard let node = alert.node else { return }
        fly(to: node)
    }

    private func fly(to node: NodeRef) {
        app.requestFly(to: node)
        select(.disk)
    }

    // MARK: - what the page says

    /// Live updates are off (the engine's state is paused).
    var isOff: Bool { activity?.liveOff ?? false }

    /// Nothing is growing: no rows while updates are on.
    var isQuiet: Bool { activity.map { $0.rows.isEmpty && !$0.liveOff } ?? false }

    /// What grew in the last 10 minutes, summed over the rows that grew.
    var last10Minutes: UInt64 {
        (activity?.rows ?? []).reduce(UInt64(0)) { $0.saturatingAdd(UInt64(max($1.last10Min, 0))) }
    }

    /// "+9.4 GB today, mostly Docker" (the quiet state's second line).
    func todayLine(binary: Bool = false) -> String {
        guard let activity else { return "" }
        return Self.todayLine(activity, binary: binary)
    }

    nonisolated static func todayLine(_ activity: Activity, binary: Bool = false) -> String {
        guard activity.todayTotal > 0 else { return "Nothing grew today" }
        var line = "\(GrowthModel.signed(activity.todayTotal, binary: binary)) today"
        if let top = activity.todayRing.first(where: { $0.colourKey != "other" && $0.bytes > 0 }) {
            line += ", mostly \(top.name)"
        }
        return line
    }

    /// Alerts raised since local midnight.
    func alertsToday(calendar: Calendar = .current) -> Int {
        let midnight = Int64(calendar.startOfDay(for: now()).timeIntervalSince1970)
        return alerts.filter { $0.at >= midnight }.count
    }

    /// The colour slot of `name`.
    func slot(_ name: String) -> Int {
        slots[name] ?? (name == Self.everythingElse ? Self.namedSlots : 0)
    }

    /// The one colour of an owner or folder, by the name the engine gives
    /// it in rows, timeline stacks and today's ring alike: the hero, the
    /// timeline, the rows' sparklines and the inspector's ring all use it.
    func rgba(_ name: String, theme: ThemeID) -> RGBA {
        ActivityStyle.rgba(slot(name), theme: theme)
    }

    func colour(_ name: String, _ scheme: ColorScheme) -> Color {
        Color(nsColor: rgba(name, theme: scheme == .dark ? .dark : .light).nsColor)
    }

    nonisolated static func title(_ by: ActivityBy) -> String {
        switch by {
        case .app: "By app"
        case .folder: "By folder"
        }
    }

    nonisolated static func title(_ range: ActivityRange) -> String {
        switch range {
        case .hour: "Hour"
        case .day: "Day"
        case .week: "Week"
        }
    }

    /// The timeline's note.
    nonisolated static func note(_ range: ActivityRange) -> String {
        switch range {
        case .hour: "Growth per minute"
        case .day: "Growth per 10 minutes"
        case .week: "Growth per hour"
        }
    }

    /// Seconds each timeline column covers.
    nonisolated static func step(_ range: ActivityRange) -> Int64 {
        switch range {
        case .hour: 60
        case .day: 600
        case .week: 3_600
        }
    }

    /// "4.8 MB/s", "−210 KB/s"; "under 1 KB/s" for a trickle.
    nonisolated static func rate(_ perMinute: Int64, binary: Bool = false) -> String {
        let perSecond = perMinute.magnitude / 60
        let sign = perMinute < 0 ? "\u{2212}" : ""
        if perSecond < 1_000 { return "under 1 \(binary ? "KiB" : "KB")/s" }
        // A few MB a second keep a decimal ("4.8 MB/s"): the figure moves.
        let mega: UInt64 = binary ? 1 << 20 : 1_000_000
        if perSecond >= mega, perSecond < mega * 10 {
            return sign + String(format: "%.1f %@/s", Double(perSecond) / Double(mega), binary ? "MiB" : "MB")
        }
        return sign + ByteFormat.string(perSecond, binary: binary) + "/s"
    }

    /// A row's 10-minute total: "2.9 GB", "−120 MB" for a shrink.
    nonisolated static func total(_ bytes: Int64, binary: Bool = false) -> String {
        let size = ByteFormat.string(bytes.magnitude, binary: binary)
        return bytes < 0 ? "\u{2212}" + size : size
    }

    /// "Tuesday 24 November, 14:12".
    nonisolated static func when(_ at: Int64) -> String {
        let f = DateFormatter()
        f.locale = Locale(identifier: "en_GB")
        f.dateFormat = "EEEE d MMMM, HH:mm"
        return f.string(from: Date(timeIntervalSince1970: TimeInterval(at)))
    }

    /// The home folder as "~".
    nonisolated static func tilde(_ path: String) -> String {
        let home = NSHomeDirectory()
        if path == home { return "~" }
        return path.hasPrefix(home + "/") ? "~" + path.dropFirst(home.count) : path
    }

    /// "13:32" for the timeline's axis.
    nonisolated static func clock(_ at: Int64) -> String {
        let f = DateFormatter()
        f.locale = Locale(identifier: "en_GB")
        f.dateFormat = "HH:mm"
        return f.string(from: Date(timeIntervalSince1970: TimeInterval(at)))
    }

    /// An axis label for column `at` in `range`: a clock time, or the day
    /// for a week.
    nonisolated static func axisLabel(_ at: Int64, range: ActivityRange) -> String {
        guard range == .week else { return clock(at) }
        let f = DateFormatter()
        f.locale = Locale(identifier: "en_GB")
        f.dateFormat = "EEE"
        return f.string(from: Date(timeIntervalSince1970: TimeInterval(at)))
    }
}
