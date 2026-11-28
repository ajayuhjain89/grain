import AppKit
import Observation
import SwiftUI
@preconcurrency import GrainFFI

/// A one-time line in the popover with one action (Task 16's notification
/// offer: "Get a heads-up when space runs low or something grows fast" ·
/// Turn on).
struct MenuBarNotice {
    var text: String
    var action: String
    var perform: @MainActor () -> Void
}

/// The menu bar extra (spec §5.7, mockup "Menu bar"): what the popover and
/// the icon show, read from the app's models (the sidebar's, so it is the
/// same with or without a window), and where its rows lead. Clean and
/// Review open the main window on Suggestions: a trash is only ever asked
/// there, through the existing confirmation.
@MainActor
@Observable
final class MenuBarModel {
    @ObservationIgnored let app: AppModel
    @ObservationIgnored let sidebar: SidebarModel
    /// This week's growth by app ("Grew this week"), read when the popover
    /// opens; `nil` until then or with no history.
    private(set) var week: Growth?
    /// Task 16's one-time notification line, while it is pending.
    var notice: MenuBarNotice?
    /// Free space under this share of the disk turns the icon's dot amber
    /// (Settings › Notifications › Low space means).
    var lowSpaceRatio: Double { app.settings.lowSpaceRatio }

    /// The line the popover shows: Task 15's `notice`, else the one-time
    /// notification offer while it is pending.
    var activeNotice: MenuBarNotice? {
        if let notice { return notice }
        guard app.notifications.offersCard else { return nil }
        let service = app.notifications!
        return MenuBarNotice(text: NotificationService.offerText, action: NotificationCard.turnOnTitle) {
            Task { await service.turnOn() }
        }
    }

    /// A notification was clicked: the main window on that screen.
    func open(route: Route) {
        sidebar.selection = SidebarItem(route: route)
        openGrain()
    }

    /// Opens (or brings to the front) the main window: the scene's
    /// `openWindow`, set by the popover.
    @ObservationIgnored var openMain: () -> Void = {}
    /// Shows the Dock icon again and activates the app (`Lifecycle`).
    @ObservationIgnored var bringForward: () -> Void = {}
    /// Puts the main window in front once it is open, even when macOS keeps
    /// another app active: a press through Accessibility (VoiceOver)
    /// activates nothing, unlike a click (`Lifecycle`).
    @ObservationIgnored var revealMain: () -> Void = {}

    /// How many suggestions the popover lists.
    nonisolated static let suggestionCount = 3

    init(app: AppModel, sidebar: SidebarModel) {
        self.app = app
        self.sidebar = sidebar
    }

    private var binary: Bool { app.settings.binary }
    private func size(_ bytes: UInt64) -> String { ByteFormat.string(bytes, binary: binary) }

    // MARK: - the icon

    /// The share of the disk in use (the gauge's arc), 0 before an index.
    var fill: Double {
        guard let disk = app.disk, disk.capacity > 0 else { return 0 }
        return min(1, Double(disk.used) / Double(disk.capacity))
    }

    /// The amber dot: free space is low or Storage Health finds something
    /// unusual.
    var amber: Bool {
        Self.amber(free: app.disk?.free, capacity: app.disk?.capacity ?? 0, unusual: sidebar.health.unusualCount,
                   lowSpaceRatio: lowSpaceRatio)
    }

    nonisolated static func amber(free: UInt64?, capacity: UInt64, unusual: Int, lowSpaceRatio: Double) -> Bool {
        if unusual > 0 { return true }
        guard let free, capacity > 0 else { return false }
        return Double(free) / Double(capacity) < lowSpaceRatio
    }

    // MARK: - the popover's lines

    /// "72 GB free"; during a scan or before an index, the disk card's line.
    var freeTitle: String {
        if case .scanning = app.phase { return sidebar.diskSubtitle }
        guard let disk = app.disk else { return sidebar.diskSubtitle }
        return "\(size(disk.free)) free"
    }

    /// "of 494 GB on Macintosh HD".
    var diskDetail: String {
        guard let disk = app.disk else { return sidebar.diskName }
        return "of \(size(disk.capacity)) on \(disk.name)"
    }

    /// The live status line (as under the sidebar's disk card).
    var liveLine: String { sidebar.liveLine }
    var liveState: LiveState { sidebar.liveState }

    nonisolated static let grewTitle = "Grew this week"
    nonisolated static let shrankTitle = "Shrank this week"
    nonisolated static let noHistoryLine = "Grain will chart your disk as it records it."

    /// "Grew this week", or "Shrank this week" when the week's change is
    /// negative (on-screen finding F4: "Grew this week −29 MB").
    var grewTitle: String { Self.title(week) }

    nonisolated static func title(_ week: Growth?) -> String {
        guard let week, week.change < 0 else { return grewTitle }
        return shrankTitle
    }

    /// "+19 GB, mostly Docker (+15 GB)"; under "Shrank this week", "29 MB,
    /// mostly Xcode (−40 MB)"; `nil` until this week is read.
    var grewLine: String? {
        guard let week else { return nil }
        return Self.grewLine(week, binary: binary)
    }

    nonisolated static func grewLine(_ week: Growth, binary: Bool = false) -> String {
        guard week.change != 0 || !week.rows.isEmpty else { return noHistoryLine }
        if week.change < 0 {
            // The title says it shrank: the amount without its sign, and the
            // folder that shrank most.
            let change = ByteFormat.string(week.change.magnitude, binary: binary)
            guard let top = week.rows.filter({ $0.delta < 0 }).min(by: { $0.delta < $1.delta }) else {
                return change
            }
            return "\(change), mostly \(top.name) (\(GrowthModel.signed(top.delta, binary: binary)))"
        }
        let change = GrowthModel.signed(week.change, binary: binary)
        guard let top = week.rows.first(where: { $0.delta > 0 }) else { return change }
        return "\(change), mostly \(top.name) (\(GrowthModel.signed(top.delta, binary: binary)))"
    }

    /// Storage Health's status line and forecast; `nil` before it is read.
    var healthTitle: String? { sidebar.health.info?.statusLine }
    var healthDetail: String? { sidebar.health.info?.forecast.text }
    var unusual: Bool { sidebar.health.unusualCount > 0 }

    /// The largest suggestions that free something, at most 3.
    var suggestions: [SuggestionRow] {
        Array(sidebar.reclaim.rows.sorted { $0.reclaimable > $1.reclaimable }.prefix(Self.suggestionCount))
    }

    /// "Clean" on a safe suggestion, "Review" on the others.
    nonisolated static func actionTitle(_ row: SuggestionRow) -> String {
        row.safety == .safe ? "Clean" : "Review"
    }

    func size(of row: SuggestionRow) -> String { size(row.reclaimable) }

    // MARK: - reading

    /// Read this week's growth (when the popover opens).
    func refresh() async {
        // The demo disk's screens are seeded (`DemoDisk`): nothing reads over them.
        if app.launchArgs.demo { return }
        guard app.hasIndex, let engine = app.engine else { return }
        if let fresh = try? await engine.growth(range: .week, by: .app) { week = fresh }
    }

    /// Show `week` without the engine (the UI audit, renders).
    func seed(week: Growth?) {
        self.week = week
    }

    // MARK: - doing

    /// Open Grain: the main window, in front.
    func openGrain() {
        bringForward()
        openMain()
        revealMain()
    }

    /// Clean on a safe suggestion, Review on the others: the main window on
    /// Suggestions with its detail open; Clean then asks to move its items
    /// to the Trash through the confirmation (never trashes from here).
    func act(on row: SuggestionRow) {
        sidebar.selection = .suggestions
        sidebar.reclaim.requestOpen(row, act: row.safety == .safe)
        openGrain()
    }

    /// "Grew this week": Growth.
    func openGrowth() {
        sidebar.selection = .growth
        openGrain()
    }

    /// The Health line: Storage Health.
    func openHealth() {
        sidebar.selection = .health
        openGrain()
    }

    /// Settings…: the Dock icon back and the app in front first, so the
    /// Settings window shows above other apps.
    func openSettings(_ open: () -> Void) {
        bringForward()
        open()
    }

    func quit() {
        NSApp.terminate(nil)
    }
}

/// The menu bar popover (320 pt, mockup "Menu bar"): the disk ring and
/// free space with the live status, "Grew this week", Storage Health, the
/// one-time notification line, the top 3 suggestions, then Open Grain,
/// Settings… and Quit Grain.
struct MenuBarContent: View {
    let model: MenuBarModel
    /// Read this week's growth when it opens (not in the audit).
    var refreshes = true
    @Environment(\.openWindow) private var openWindow
    @Environment(\.openSettings) private var openSettings
    @Environment(\.colorScheme) private var scheme
    @Environment(\.dismiss) private var dismiss

    nonisolated static let width: CGFloat = 320

    /// Run a row's action after the press returns, with the popover
    /// closed: an Accessibility press (VoiceOver's) waits for the action,
    /// and opening the main window inside it timed out with no window
    /// (on-screen finding F6); a click closed the popover by activating
    /// the app, which such a press doesn't.
    private func fromPopover(_ body: @escaping @MainActor () -> Void) {
        dismiss()
        DispatchQueue.main.async { MainActor.assumeIsolated(body) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            header
            PopoverDivider()
            if let line = model.grewLine {
                PopoverRow(tile: Tokens.accent, symbol: "chart.line.uptrend.xyaxis", title: model.grewTitle,
                           detail: line, chevron: true) { fromPopover { model.openGrowth() } }
            }
            if let title = model.healthTitle {
                PopoverRow(tile: model.unusual ? HealthStyle.amber(scheme) : SafetyTint.color(.safe, scheme),
                           symbol: "waveform.path.ecg", title: title, detail: model.healthDetail,
                           chevron: true) { fromPopover { model.openHealth() } }
            }
            if let notice = model.activeNotice {
                noticeRow(notice)
            }
            let rows = model.suggestions
            if !rows.isEmpty {
                PopoverDivider()
                Text("Suggestions").auditText()
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(Tokens.ink3)
                    .padding(.bottom, 6)
                ForEach(rows, id: \.id) { row in suggestion(row) }
            }
            PopoverDivider()
            PopoverMenuItem(title: "Open Grain") { fromPopover { model.openGrain() } }
            PopoverMenuItem(title: "Settings…", shortcut: "⌘,") {
                fromPopover { model.openSettings { openSettings() } }
            }
            PopoverMenuItem(title: "Quit Grain", shortcut: "⌘Q") { model.quit() }
        }
        .padding(14)
        .frame(width: Self.width, alignment: .leading)
        .onAppear { model.openMain = { [openWindow] in openWindow(id: MainWindow.sceneID) } }
        .task {
            guard refreshes else { return }
            await model.refresh()
        }
    }

    private var header: some View {
        HStack(spacing: 12) {
            PopoverRing(fill: model.fill)
            VStack(alignment: .leading, spacing: 1) {
                Text(model.freeTitle).auditText()
                    .font(.system(size: 15, weight: .semibold))
                    .monospacedDigit()
                    .foregroundStyle(Tokens.ink)
                    .lineLimit(1)
                Text(model.diskDetail).auditText()
                    .font(.system(size: 11))
                    .foregroundStyle(Tokens.ink3)
                    .lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            HStack(spacing: 7) {
                Circle().fill(liveDot).frame(width: 7, height: 7).accessibilityHidden(true)
                Text(model.liveLine).auditText()
                    .font(.system(size: 11))
                    .foregroundStyle(Tokens.ink3)
                    .lineLimit(1)
            }
            .fixedSize()
            .accessibilityElement(children: .combine)
            .accessibilityLabel("Live updates: \(model.liveLine)")
        }
    }

    private var liveDot: Color {
        switch model.liveState {
        case .watching: SafetyTint.color(.safe, scheme)
        case .catchingUp: Tokens.accent
        case .paused: Tokens.line2
        case .needsRescan: HealthStyle.amber(scheme)
        }
    }

    private func noticeRow(_ notice: MenuBarNotice) -> some View {
        HStack(spacing: 10) {
            PopoverTile(color: Color(nsColor: Palette.chartSafety(.protected, theme: scheme == .dark ? .dark : .light)
                                        .nsColor),
                        symbol: "bell")
            Text(notice.text).auditText()
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink2)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
            Button { notice.perform() } label: { Text(notice.action).auditText() }
                .controlSize(.small)
        }
        .padding(.vertical, 5)
    }

    private func suggestion(_ row: SuggestionRow) -> some View {
        HStack(spacing: 10) {
            Image(systemName: SuggestionRowText(row: row).symbol)
                .font(.system(size: 14))
                .foregroundStyle(Tokens.ink3)
                .frame(width: 20, height: 20)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                Text(row.title).auditText()
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink)
                    .lineLimit(1)
                Text(model.size(of: row)).auditText()
                    .font(.system(size: 11))
                    .monospacedDigit()
                    .foregroundStyle(Tokens.ink3)
                    .lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Button { fromPopover { model.act(on: row) } } label: { Text(MenuBarModel.actionTitle(row)).auditText() }
                .controlSize(.small)
                .help(row.safety == .safe ? "Opens Grain to confirm moving it to the Trash" : "Opens it in Grain")
        }
        .padding(.vertical, 5)
        .accessibilityElement(children: .contain)
    }
}

/// The popover's 44 pt ring: the share of the disk in use, in the accent.
struct PopoverRing: View {
    let fill: Double

    var body: some View {
        ZStack {
            Circle().stroke(Tokens.line, lineWidth: 6)
            Circle()
                .trim(from: 0, to: max(0, min(1, fill)))
                .stroke(Tokens.accent, style: StrokeStyle(lineWidth: 6, lineCap: .round))
                .rotationEffect(.degrees(-90))
        }
        .frame(width: 34, height: 34)
        .frame(width: 44, height: 44)
        .accessibilityHidden(true)
    }
}

/// A 20 pt rounded tile with a white symbol (mockup `.ic`).
struct PopoverTile: View {
    let color: Color
    let symbol: String

    var body: some View {
        RoundedRectangle(cornerRadius: 6)
            .fill(color.gradient)
            .frame(width: 20, height: 20)
            .overlay {
                Image(systemName: symbol)
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(.white)
            }
            .accessibilityHidden(true)
    }
}

/// A row with a tile, a title over a detail, and a chevron (mockup `.pr`).
struct PopoverRow: View {
    let tile: Color
    let symbol: String
    let title: String
    var detail: String?
    var chevron = false
    let action: () -> Void
    @State private var hovered = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 10) {
                PopoverTile(color: tile, symbol: symbol)
                VStack(alignment: .leading, spacing: 1) {
                    Text(title).auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink)
                        .lineLimit(1)
                    if let detail {
                        Text(detail).auditText()
                            .font(.system(size: 11))
                            .foregroundStyle(Tokens.ink3)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                if chevron {
                    Image(systemName: "chevron.right")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(Tokens.ink3)
                        .accessibilityHidden(true)
                }
            }
            .padding(.vertical, 5)
            .padding(.horizontal, 6)
            .background(RoundedRectangle(cornerRadius: 6).fill(hovered ? Tokens.hover : .clear))
            .padding(.horizontal, -6)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovered = $0 }
        .accessibilityElement(children: .combine)
    }
}

/// A menu-like item: highlighted in the accent under the pointer, with its
/// shortcut on the right (mockup `.pm`).
struct PopoverMenuItem: View {
    let title: String
    var shortcut: String?
    let action: () -> Void
    @State private var hovered = false

    var body: some View {
        Button(action: action) {
            HStack {
                Text(title).auditText()
                    .font(.system(size: 13))
                    .foregroundStyle(hovered ? Color.white : Tokens.ink)
                Spacer(minLength: 8)
                if let shortcut {
                    Text(shortcut).auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(hovered ? Color.white.opacity(0.8) : Tokens.ink3)
                }
            }
            .padding(.vertical, 5)
            .padding(.horizontal, 8)
            .background(RoundedRectangle(cornerRadius: 6).fill(hovered ? Tokens.accent : .clear))
            .padding(.horizontal, -8)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovered = $0 }
    }
}

/// The popover's hairline between groups.
struct PopoverDivider: View {
    var body: some View {
        Rectangle().fill(Tokens.line).frame(height: 0.5).padding(.vertical, 12)
    }
}
