import Foundation
import Observation
@preconcurrency import GrainFFI

/// Over time › Storage Health (spec §5.5, §5.6): the engine's findings and
/// forecast, read again when the index changes (at most once per 10 s) and
/// every 60 s, and what the page does with them: dismiss, restore, and open
/// the place a finding's action points to.
@MainActor
@Observable
final class HealthModel {
    /// The engine's last answer; `nil` until the first read.
    private(set) var info: HealthInfo?
    /// When `info` was read.
    private(set) var checkedAt: Date?
    /// Why the last read failed, shown inline (the old answer stays).
    private(set) var error: String?

    @ObservationIgnored let app: AppModel
    /// Where an action goes: the sidebar's selection (set by `SidebarModel`).
    @ObservationIgnored var select: (SidebarItem) -> Void = { _ in }
    @ObservationIgnored private let now: () -> Date
    @ObservationIgnored private let sleeper: any Sleeper
    @ObservationIgnored private var watching = false
    @ObservationIgnored private var loads = 0
    @ObservationIgnored private var lastLoad: Date?
    @ObservationIgnored private var trailing: Task<Void, Never>?
    @ObservationIgnored private var ticker: Task<Void, Never>?

    /// The fastest it reads again after a content change.
    static let minGap: TimeInterval = 10
    /// How often it reads again regardless.
    static let period: Duration = .seconds(60)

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

    /// Read the findings and the forecast. A read that a newer one
    /// overtook drops its answer.
    func load() async {
        // The demo disk's screens are seeded (`DemoDisk`): nothing reads over them.
        if app.launchArgs.demo { return }
        guard let engine = app.engine else { return }
        loads += 1
        let mine = loads
        lastLoad = now()
        do {
            let fresh = try await engine.health()
            guard mine == loads else { return }
            info = fresh
            checkedAt = now()
            error = nil
        } catch {
            guard mine == loads else { return }
            self.error = Self.unreadable
            FileHandle.standardError.write(Data("Grain: couldn't read Storage Health: \(error)\n".utf8))
        }
    }

    /// Show `info` as if read at `at` (the UI audit's and the previews').
    func seed(_ info: HealthInfo, at: Date? = nil) {
        self.info = info
        checkedAt = at ?? now()
        error = nil
    }

    static let unreadable = "Storage Health couldn't be read."

    // MARK: - what the page says

    /// "Storage is behaving normally", "1 thing looks unusual", "2 things
    /// look unusual".
    nonisolated static func statusLine(unusual: Int) -> String {
        switch unusual {
        case 0: "Storage is behaving normally"
        case 1: "1 thing looks unusual"
        default: "\(unusual) things look unusual"
        }
    }

    /// How many things look unusual (the sidebar's amber count).
    var unusualCount: Int { info?.unusual.count ?? 0 }

    var statusLine: String { Self.statusLine(unusual: unusualCount) }

    /// The evidence rows a card shows: those the explanation doesn't
    /// already say ("Docker grew 15 GB since Tuesday" makes a "15 GB" row
    /// a repeat).
    nonisolated static func shownEvidence(_ finding: FindingInfo) -> [FindingEvidence] {
        let headline = amount(finding)
        return finding.evidence.filter { e in
            let value = e.value.hasPrefix("about ") ? String(e.value.dropFirst(6)) : e.value
            // Not what the sentence says, and not the figure beside the title.
            return !finding.explanation.contains(value) && e.value != headline
        }
    }

    /// "No baseline yet" for a finding made without one (spec §5.5: never
    /// claim a baseline that isn't there).
    nonisolated static func baselineNote(_ finding: FindingInfo) -> String? {
        // A cache coming back is measured against its cleanup, never a baseline.
        finding.hasBaseline || finding.kind == .cacheComesBack ? nil : "No baseline yet"
    }

    /// Where a finding's numbers come from: "From recorded daily sizes and
    /// Cleanup history, since Tuesday".
    nonisolated static func sourceLine(_ finding: FindingInfo) -> String? {
        var names: [String] = []
        for e in finding.evidence {
            let name: String = switch e.source {
            case .dailySizes: "recorded daily sizes"
            case .liveGrowth: "live growth"
            case .cleanupHistory: "Cleanup history"
            case .freeSpace: "recorded free space"
            }
            if !names.contains(name) { names.append(name) }
        }
        guard !names.isEmpty else { return nil }
        let list = names.count == 1 ? names[0] : names.dropLast().joined(separator: ", ") + " and " + names[names.count - 1]
        let window = finding.evidence.first.map(\.window).flatMap { $0.isEmpty ? nil : $0 }
        return "From " + list + (window.map { ", \($0)" } ?? "")
    }

    /// The finding's headline figure ("15 GB"): its first evidence when it
    /// is one number and one unit.
    nonisolated static func amount(_ finding: FindingInfo) -> String? {
        // A cache coming back leads with what came back, not what was cleared.
        let pick = finding.kind == .cacheComesBack ? finding.evidence.last : finding.evidence.first
        guard let value = pick?.value else { return nil }
        let parts = value.split(separator: " ")
        guard parts.count == 2, parts[0].contains(where: \.isNumber) else { return nil }
        return value
    }

    /// The caption over a finding's chart: "Weekly growth, last 12 weeks",
    /// "Size, last 21 days".
    nonisolated static func chartCaption(_ finding: FindingInfo) -> String? {
        guard let chart = finding.chart else { return nil }
        switch chart.kind {
        case .weeklyBars:
            let what = finding.kind == .freeSpaceFalling ? "Free space used" : "Weekly growth"
            return "\(what), last \(chart.points.count) weeks"
        case .dailyLine:
            let days = "last \(chart.points.count) days"
            switch finding.kind {
            case .lowSpace: return "Free space, \(days)"
            default: return "Size, \(days)"
            }
        }
    }

    /// The hero's second chip: ("Growing", "4.2 GB a week") or
    /// ("Shrinking", "1.1 GB a week"); `nil` before 2 weeks of recording.
    nonisolated static func weeklyChip(_ weekly: Int64?, binary: Bool = false) -> (title: String, value: String)? {
        guard let weekly else { return nil }
        let value = ByteFormat.string(weekly.magnitude, binary: binary) + " a week"
        return (weekly < 0 ? "Shrinking" : "Growing", value)
    }

    /// The Dismissed row's line: "Dismissed on Wednesday".
    nonisolated static func dismissedLine(_ finding: FindingInfo) -> String {
        finding.dismissedText ?? "Dismissed"
    }

    /// The button a finding's action gives, or `nil` for none.
    nonisolated static func actionTitle(_ action: FindingAction) -> String? {
        switch action {
        case .openSuggestion, .openSuggestions: "Review in Suggestions"
        case .openJunkRule: "Review in Junk files"
        case .showInMap: "Show in map"
        case .nothing: nil
        }
    }

    // MARK: - doing

    /// Dismiss a finding: it moves to "Dismissed" at once, then the
    /// engine's answer replaces it.
    func dismiss(_ id: String) async {
        if var current = info {
            if let at = current.unusual.firstIndex(where: { $0.id == id }) {
                current.dismissed.insert(current.unusual.remove(at: at), at: 0)
                current.statusLine = Self.statusLine(unusual: current.unusual.count)
                info = current
            } else if let at = current.other.firstIndex(where: { $0.id == id }) {
                current.dismissed.insert(current.other.remove(at: at), at: 0)
                info = current
            }
        }
        guard let engine = app.engine else { return }
        do {
            try await engine.dismissFinding(id: id)
        } catch {
            FileHandle.standardError.write(Data("Grain: couldn't dismiss a finding: \(error)\n".utf8))
        }
        await load()
    }

    /// Bring a dismissed finding back.
    func restore(_ id: String) async {
        guard let engine = app.engine else { return }
        do {
            try await engine.restoreFinding(id: id)
        } catch {
            FileHandle.standardError.write(Data("Grain: couldn't restore a finding: \(error)\n".utf8))
        }
        await load()
    }

    /// Open what a finding's action points to: Suggestions or Junk files,
    /// or the folder in the map (Show in map flies to it).
    func perform(_ action: FindingAction) {
        switch action {
        case .openSuggestion, .openSuggestions:
            select(.suggestions)
        case .openJunkRule:
            select(.junk)
        case let .showInMap(_, node):
            if let node { app.requestFly(to: node) }
            select(.disk)
        case .nothing:
            break
        }
    }
}
