import Foundation
import Observation
@preconcurrency import GrainFFI

/// The sidebar's rows, in the sidebar's order (design §30). Later rows
/// (Growth, …) arrive with their milestone.
enum SidebarItem: CaseIterable, Hashable, Sendable {
    /// Storage › Macintosh HD: the map.
    case disk
    /// Free up space › Suggestions.
    case suggestions
    /// Free up space › Duplicates (stage 3c).
    case duplicates
    /// Free up space › Junk files.
    case junk
    /// Your Mac › macOS.
    case macOS
    /// Your Mac › System Data.
    case systemData
    /// Over time › Storage Health (spec §5.11: before Cleanup history).
    case health
    /// Over time › Growth.
    case growth
    /// Over time › Live activity.
    case liveActivity
    /// Over time › Cleanup history.
    case history

    /// Its name in Settings' "last place".
    var place: String {
        switch self {
        case .disk: "disk"
        case .suggestions: "suggestions"
        case .duplicates: "duplicates"
        case .junk: "junk"
        case .macOS: "macos"
        case .systemData: "systemData"
        case .health: "health"
        case .growth: "growth"
        case .liveActivity: "liveActivity"
        case .history: "history"
        }
    }

    /// The item whose place name is `place`.
    init?(place: String) {
        guard let item = Self.allCases.first(where: { $0.place == place }) else { return nil }
        self = item
    }

    /// Its row's title.
    var title: String {
        switch self {
        case .disk: "Macintosh HD"
        case .suggestions: "Suggestions"
        case .duplicates: "Duplicates"
        case .junk: "Junk files"
        case .macOS: "macOS"
        case .systemData: "System Data"
        case .health: "Storage Health"
        case .growth: "Growth"
        case .liveActivity: "Live activity"
        case .history: "Cleanup history"
        }
    }

    /// Its row's SF Symbol (the mockup's Tabler icons' nearest).
    var symbol: String {
        switch self {
        case .disk: "laptopcomputer"
        case .suggestions: "lightbulb"
        case .duplicates: "doc.on.doc"
        case .junk: "arrow.3.trianglepath"
        case .macOS: "apple.logo"
        case .systemData: "cpu"
        case .health: "heart.text.square"
        case .growth: "chart.line.uptrend.xyaxis"
        case .liveActivity: "waveform.path.ecg"
        case .history: "clock.arrow.circlepath"
        }
    }
}

/// A titled group of sidebar rows ("Free up space").
struct SidebarSection: Equatable, Sendable {
    let title: String
    let items: [SidebarItem]
}

/// What the main window's detail shows.
enum DetailScreen: Hashable, Sendable {
    case map, history, suggestions, duplicates, junk, macOS, systemData, health, growth, liveActivity
}

/// What the sidebar shows, derived from the app model, plus its selection.
@MainActor
@Observable
final class SidebarModel {
    var selection: SidebarItem = .disk

    @ObservationIgnored let app: AppModel
    /// Suggestions, Junk files, System Data and macOS: the sections' values
    /// and their screens.
    @ObservationIgnored let reclaim: ReclaimModel
    /// Duplicates: its sidebar spinner and its screen.
    @ObservationIgnored let dupes: DuplicatesModel
    /// Storage Health: its amber count, the forecast card and its screen.
    @ObservationIgnored let health: HealthModel
    /// Growth: its screen, the since-you-last-opened card and the inspector.
    @ObservationIgnored let growth: GrowthModel
    /// Live activity: its screen and inspector.
    @ObservationIgnored let activity: ActivityModel
    /// Smart suggestions' background passes (ruling F42): made here beside
    /// `reclaim`, started only by the app (`GrainApp`), never by tests.
    @ObservationIgnored let relevance: RelevanceScheduler
    @ObservationIgnored private let now: () -> Date

    init(app: AppModel, reclaim: ReclaimModel? = nil, dupes: DuplicatesModel? = nil, health: HealthModel? = nil,
         growth: GrowthModel? = nil, activity: ActivityModel? = nil, now: @escaping () -> Date = Date.init) {
        self.app = app
        let health = health ?? HealthModel(app: app)
        self.health = health
        let growth = growth ?? GrowthModel(app: app)
        self.growth = growth
        let activity = activity ?? ActivityModel(app: app)
        self.activity = activity
        let reclaim = reclaim ?? ReclaimModel(app: app)
        self.reclaim = reclaim
        self.dupes = dupes ?? DuplicatesModel(app: app, reclaim: reclaim)
        relevance = RelevanceScheduler(app: app, reclaim: reclaim)
        self.now = now
        // A finding's action opens Suggestions, Junk files or the map.
        health.select = { [weak self] item in self?.selection = item }
        // A "What grew" row flies to its folder in the map.
        growth.select = { [weak self] item in self?.selection = item }
        // A growing folder or an alert flies to its folder in the map.
        activity.select = { [weak self] item in self?.selection = item }
    }

    /// The sections, in the mockup's order: Storage, Free up space, Your
    /// Mac, Over time.
    static let sections = [
        SidebarSection(title: "Storage", items: [.disk]),
        SidebarSection(title: "Free up space", items: [.suggestions, .duplicates, .junk]),
        SidebarSection(title: "Your Mac", items: [.macOS, .systemData]),
        SidebarSection(title: "Over time", items: [.health, .growth, .liveActivity, .history]),
    ]

    /// The screen the selection shows.
    var screen: DetailScreen {
        switch selection {
        case .disk: .map
        case .suggestions: .suggestions
        case .duplicates: .duplicates
        case .junk: .junk
        case .macOS: .macOS
        case .systemData: .systemData
        case .health: .health
        case .growth: .growth
        case .liveActivity: .liveActivity
        case .history: .history
        }
    }

    /// A row's trailing value: what Suggestions, Duplicates and Junk files
    /// free (reclaimable), the size of macOS and of System Data; `nil` until
    /// it is known, while Duplicates checks, and for rows without one.
    func value(for item: SidebarItem) -> String? {
        let bytes: UInt64?
        switch item {
        case .suggestions: bytes = reclaim.page?.totals.reclaimable
        // Every removable copy, ticked or not (spec §A3). While a re-check
        // runs the last total stays, a spinner beside it; before the first
        // check is done (or with nothing found yet), the spinner alone.
        case .duplicates:
            let total = reclaim.page?.duplicates.reclaimable
            bytes = !dupes.checking ? total : dupes.finishedOnce ? total.flatMap { $0 > 0 ? $0 : nil } : nil
        // What Junk files ticks when it opens (its header), not all it lists (D6).
        case .junk: bytes = reclaim.page?.junkTicked.reclaimable
        case .macOS: bytes = app.disk.map(\.macos)
        case .systemData: bytes = reclaim.systemData?.total ?? app.disk.map(\.systemData)
        case .disk, .history, .health, .growth, .liveActivity: bytes = nil
        }
        // Nothing there shows nothing: "Zero KB" beside a row is noise.
        return bytes.map { $0 == 0 ? "" : ByteFormat.string($0, binary: app.settings.binary) }
    }

    /// A row's small amber count: Storage Health's unusual findings, only
    /// when there are some (spec §5.11).
    func badge(for item: SidebarItem) -> Int? {
        guard item == .health else { return nil }
        let n = health.unusualCount
        return n > 0 ? n : nil
    }

    /// The forecast card above the footer: the forecast and, before it
    /// has two weeks to go on, when recording started. `nil` until Storage
    /// Health has been read.
    var forecastCard: (title: String, detail: String?)? {
        guard let info = health.info else { return nil }
        let young = info.forecast.text.hasPrefix("Forecast after")
        return (info.forecast.text, young ? info.recordingSince.map { "Grain started recording on \($0)" } : nil)
    }

    /// The forecast card opens Storage Health.
    func openForecast() {
        selection = .health
    }

    /// A live state shown in place of the app's (the UI audit and the
    /// renders show "Needs a rescan" with no stream).
    var liveStateOverride: LiveState?

    /// What live updates are doing now.
    var liveState: LiveState { liveStateOverride ?? app.liveState }

    /// The live status line under the disk card ("Watching").
    var liveLine: String { AppModel.statusLine(liveState) }

    /// The copy under "Needs a rescan".
    static let rescanPromptText = "Changes while Grain was closed couldn't be read. Scan again for an exact picture."

    /// The "Scan again" offer, only while live updates need a rescan.
    var rescanPrompt: String? {
        if case .needsRescan = liveState { Self.rescanPromptText } else { nil }
    }

    /// The snapshot is still loading: the disk card says so and the rows'
    /// values show placeholders.
    var isLoading: Bool { app.isLoadingSnapshot }

    /// The disk card's line while the snapshot loads.
    static let loadingText = "Loading…"

    /// Whether `item`'s value is on its way (a grey placeholder where it
    /// will be): every value while the snapshot loads, and Suggestions' and
    /// Junk files' until their first page arrives (or fails).
    func valuePending(for item: SidebarItem) -> Bool {
        guard value(for: item) == nil else { return false }
        switch item {
        case .suggestions, .junk: return isLoading || (app.hasIndex && reclaim.suggestionsState == .loading)
        case .duplicates:
            return !isChecking(item) && (isLoading || (app.hasIndex && reclaim.suggestionsState == .loading))
        case .macOS, .systemData: return isLoading
        case .disk, .history, .health, .growth, .liveActivity: return false
        }
    }

    /// Whether `item` shows a spinner where its value goes: Duplicates while
    /// its check runs (spec §A6).
    func isChecking(_ item: SidebarItem) -> Bool {
        item == .duplicates && app.hasIndex && !isLoading && dupes.checking
    }

    /// What the spinner says (its tooltip and VoiceOver): "Checking for
    /// duplicates… 40 %".
    func checkingText(for item: SidebarItem) -> String? {
        guard isChecking(item) else { return nil }
        return dupes.checkingLine
    }

    /// The disk card's title.
    var diskName: String {
        app.disk?.name ?? "Macintosh HD"
    }

    /// "Scanning · 42%" during a scan, "103 GB free of 994 GB" after one.
    var diskSubtitle: String {
        if case .scanning = app.phase {
            guard let fraction = app.scanFraction else { return "Scanning…" }
            return "Scanning · \(Int((fraction * 100).rounded()))%"
        }
        if isLoading { return Self.loadingText }
        guard let disk = app.disk else { return "Not scanned yet" }
        let binary = app.settings.binary
        return "\(ByteFormat.string(disk.free, binary: binary)) free of \(ByteFormat.string(disk.capacity, binary: binary))"
    }

    /// The Rescan button's tooltip: "Rescan · 2.3M files, scanned 2 days ago".
    var rescanHelp: String {
        if case .scanning = app.phase { return "Scanning…" }
        guard let disk = app.disk, let lastScanned = app.lastScanned else { return "Scan" }
        let age = ScanAge.ago(seconds: now().timeIntervalSince(lastScanned))
        return "Rescan · \(Self.fileCount(disk.files)) files, scanned \(age)"
    }

    /// The capacity bar: each category's bytes as a share of capacity,
    /// largest first, empty categories left out. During a scan it fills by
    /// category with the bytes read so far, in the last index's order when
    /// there is one, so segments grow in place instead of trading places.
    var barSegments: [(GrainCategory, Double)] {
        let bytes: [UInt64]
        let capacity: UInt64
        var order: [UInt64]?
        if case .scanning = app.phase {
            guard let progress = app.progress, let estimate = app.scanEstimate else { return [] }
            (bytes, capacity) = (progress.categoryBytes, estimate.capacity)
            order = app.disk?.categoryBytes
        } else {
            guard let disk = app.disk else { return [] }
            (bytes, capacity) = (disk.categoryBytes, disk.capacity)
        }
        guard capacity > 0 else { return [] }
        func rank(_ i: Int, _ b: UInt64) -> UInt64 {
            guard let order, i < order.count, order[i] > 0 else { return b }
            return order[i]
        }
        return bytes.enumerated()
            .compactMap { i, b -> (GrainCategory, UInt64, UInt64)? in
                guard b > 0, let c = GrainCategory(rawValue: UInt8(i + 1)) else { return nil }
                return (c, b, rank(i, b))
            }
            .sorted { $0.2 != $1.2 ? $0.2 > $1.2 : $0.0.rawValue < $1.0.rawValue }
            .map { ($0.0, Double($0.1) / Double(capacity)) }
    }

    /// Whether Rescan can start a scan now.
    var canRescan: Bool {
        if case .scanning = app.phase { return false }
        return app.phase != .launching
    }

    func rescan() {
        Task { await app.scanTapped() }
    }

    /// A file count as the mockup's `fnum`: "999", "48K", "2.3M".
    nonisolated static func fileCount(_ n: UInt64) -> String {
        switch n {
        case 1_000_000...: String(format: "%.1fM", Double(n) / 1e6)
        case 1_000...: "\(Int((Double(n) / 1e3).rounded()))K"
        default: "\(n)"
        }
    }
}
