import AppKit
import Observation
import SwiftUI
@preconcurrency import GrainFFI

extension SystemGroup {
    /// "Shrinks on its own", "Safe to clear", "Worth reviewing", "Needs an
    /// administrator" (design §23).
    var title: String {
        switch self {
        case .shrinksOnItsOwn: "Shrinks on its own"
        case .safeToClear: "Safe to clear"
        case .worthReviewing: "Worth reviewing"
        case .needsAdmin: "Needs an administrator"
        }
    }

    /// The line beside a group's title (mockup `drawSysData`).
    var subtitle: String {
        switch self {
        case .shrinksOnItsOwn: "macOS frees these automatically when space runs low."
        case .safeToClear: "Rebuilt or downloaded again when needed."
        case .worthReviewing: "Probably yours to decide."
        case .needsAdmin: "Grain shows these but can't touch them without an administrator."
        }
    }

    /// The group's name in the hero's colour key.
    var keyTitle: String {
        switch self {
        case .shrinksOnItsOwn: "Shrinks on its own"
        case .safeToClear: "Safe"
        case .worthReviewing: "Review"
        case .needsAdmin: "Administrator"
        }
    }

    /// The card header's 2–4 word note, only where it adds to the title
    /// (2026-11-29: "Administrator only" beside "Needs an administrator" said
    /// it twice); `subtitle` is its tooltip.
    var note: String? {
        switch self {
        case .safeToClear: "Rebuilt when needed"
        case .shrinksOnItsOwn, .worthReviewing, .needsAdmin: nil
        }
    }

    var symbol: String {
        switch self {
        case .shrinksOnItsOwn: "arrow.triangle.2.circlepath"
        case .safeToClear: "checkmark.circle"
        case .worthReviewing: "eye"
        case .needsAdmin: "lock"
        }
    }

    /// The group's colour: what you can do with it (design §27, "Safety").
    var safety: GrainSafety {
        switch self {
        case .shrinksOnItsOwn: .managed
        case .safeToClear: .safe
        case .worthReviewing: .review
        case .needsAdmin: .protected
        }
    }

    /// How macOS frees an item of this group (the Details popover).
    var howFreed: String {
        switch self {
        case .shrinksOnItsOwn: "macOS frees this by itself when space runs low. Grain only explains it."
        case .safeToClear: "macOS doesn't free it, but apps and tools rebuild it when they need it. Move to Trash "
            + "opens its items in Suggestions, where you choose what goes."
        case .worthReviewing: "macOS doesn't free this by itself. Show it in the map to decide what to keep."
        case .needsAdmin: "Only an administrator can remove it. Comes with the admin helper."
        }
    }

    static let ordered: [SystemGroup] = [.shrinksOnItsOwn, .safeToClear, .worthReviewing, .needsAdmin]
}

extension SystemDataItem {
    /// A row's identity in a list.
    var rowID: String { "\(name)\u{0}\(path)" }

    /// The row's short note: the explanation's first clause when it is
    /// short (up to 7 words), else none; the whole explanation is the
    /// row's tooltip and is in Details.
    var shortNote: String? { Self.shortNote(explanation, besides: name) }

    static func shortNote(_ explanation: String, besides title: String? = nil, maxWords: Int = 7,
                          maxCharacters: Int = 56) -> String? {
        clauses(explanation).first { clause in
            let words = clause.split(separator: " ").count
            guard words > 0, words <= maxWords, clause.count <= maxCharacters else { return false }
            // Never the title again ("App caches" under "App caches").
            guard let title else { return true }
            return clause.lowercased() != title.lowercased() && !title.lowercased().hasPrefix(clause.lowercased())
        }
    }

    /// The explanation's clauses, in order, without their stops.
    static func clauses(_ text: String) -> [String] {
        var parts = [text]
        for stop in [". ", "; ", ", ", " — ", " ("] {
            parts = parts.flatMap { $0.components(separatedBy: stop) }
        }
        return parts.map { part in
            var c = part.trimmingCharacters(in: .whitespaces)
            while c.hasSuffix(".") || c.hasSuffix(")") { c.removeLast() }
            return c
        }.filter { !$0.isEmpty }
    }
}

/// What a System Data or macOS row's one button says and does.
struct SystemActionSpec: Equatable {
    var title: String
    var enabled: Bool
    var help: String

    /// The copy for these rows (common contract).
    static let adminHelp = "Comes with the admin helper"
    /// A Safe-to-clear row's action: it opens a view first.
    static let trashTitle = "Move to Trash…"
    static let managedNote = "macOS frees this"
    /// How macOS frees a part of the sealed system (the macOS screen).
    static let macOSHowFreed = "macOS replaces this as a whole on every update. Removing anything would break the "
        + "seal, so nothing here can be removed."

    /// The row's action. `readOnly` (the macOS screen) is always Details.
    static func of(_ item: SystemDataItem, readOnly: Bool = false) -> SystemActionSpec {
        if readOnly { return SystemActionSpec(title: "Details", enabled: true, help: "What it is") }
        switch item.action {
        case .details:
            return SystemActionSpec(title: "Details", enabled: true, help: "What it is and how macOS frees it")
        case .trash:
            // Never a one-press trash: it opens the items in Suggestions,
            // with their ticks, the open-app guard and "Stays" (review C2).
            return SystemActionSpec(title: trashTitle, enabled: !item.suggestionIds.isEmpty,
                                    help: item.suggestionIds.isEmpty ? "Nothing here can move on its own"
                                        : "Opens its items in Suggestions, to choose what moves to the Trash")
        case .showInMap:
            return SystemActionSpec(title: "Show in map", enabled: item.node != nil, help: "Opens it in the map")
        case .unlock:
            return SystemActionSpec(title: "Unlock", enabled: false, help: adminHelp)
        }
    }
}

/// Your Mac › System Data (design §23, §27; mockup `drawSysData`): the
/// items macOS lumps into "System Data", grouped by what you can do, and
/// the Trash and fly-to they start. `ReclaimModel` reads the page once per
/// content change (`system_data()` is uncached: two index passes).
@MainActor
@Observable
final class SystemDataModel {
    let reclaim: ReclaimModel
    /// A trash this screen started is running.
    private(set) var trashing = false
    /// Show in map: fly to a node (switches to the map).
    @ObservationIgnored var fly: (NodeRef) -> Void
    /// Switch to Suggestions, where the detail `trash` opened shows.
    @ObservationIgnored var review: () -> Void

    static let source = "System Data"
    static let actions: Set<AppAction> = [.escape]

    init(reclaim: ReclaimModel, fly: @escaping (NodeRef) -> Void = { _ in }, review: @escaping () -> Void = {}) {
        self.reclaim = reclaim
        self.fly = fly
        self.review = review
    }

    private var app: AppModel { reclaim.app }

    var page: SystemDataPage? { reclaim.systemData }

    /// The groups with items, in order, each largest first.
    var groups: [(group: SystemGroup, items: [SystemDataItem])] { Self.grouped(page?.items ?? []) }

    static func grouped(_ items: [SystemDataItem]) -> [(group: SystemGroup, items: [SystemDataItem])] {
        SystemGroup.ordered.compactMap { g in
            let these = items.filter { $0.group == g }.sorted { $0.bytes > $1.bytes }
            return these.isEmpty ? nil : (g, these)
        }
    }

    /// What a group's items take.
    static func bytes(_ items: [SystemDataItem], in group: SystemGroup) -> UInt64 {
        items.filter { $0.group == group }.reduce(UInt64(0)) { $0.saturatingAdd($1.bytes) }
    }

    /// "22 items, each measured and explained"
    static func countLine(_ n: Int) -> String {
        n == 1 ? "1 item, measured and explained" : "\(n) items, each measured and explained"
    }

    /// Move to Trash…: the detail of the suggestion the row's items come
    /// from, in Suggestions: per-item ticks, the open-app guard, "Stays",
    /// Keep and the rules' switches all apply there, as they do to every
    /// other trash of a suggestion (review C2). Several suggestions: the
    /// first (the engine's order).
    func trash(_ item: SystemDataItem) async {
        guard !trashing, case .trash = item.action, let id = item.suggestionIds.first else { return }
        trashing = true
        defer { trashing = false }
        await reclaim.open(id)
        guard reclaim.detail?.detail.row.id == id else { return }
        review()
    }

    /// Show in map: fly to the item.
    func show(_ item: SystemDataItem) {
        guard let node = item.node else { return }
        fly(node)
    }

    /// Esc answers the confirmation "Cancel".
    @discardableResult
    func perform(_ action: AppAction) -> Bool {
        guard action == .escape, let trash = app.trash, trash.confirmation != nil else { return false }
        trash.answer(false)
        return true
    }

    func handleKey(_ event: NSEvent) -> Bool {
        let modified = !event.modifierFlags.intersection([.command, .option, .control, .shift]).isEmpty
        let editing = event.window?.firstResponder is NSText
        guard KeyRoute.window(KeyRoute.key(event), modified: modified, editingText: editing) == .escape else {
            return false
        }
        return perform(.escape)
    }
}

/// The System Data screen: the list and its inspector, the trash
/// confirmation over them.
struct SystemDataScreen: View {
    let reclaim: ReclaimModel
    var windowWidth: CGFloat = 1280
    @State private var model: SystemDataModel
    @State private var commandsOwner: UUID?
    @State private var overlayShown = false

    init(reclaim: ReclaimModel, windowWidth: CGFloat = 1280, model: SystemDataModel? = nil,
         fly: @escaping (NodeRef) -> Void = { _ in }, review: @escaping () -> Void = {}) {
        self.reclaim = reclaim
        self.windowWidth = windowWidth
        _model = State(initialValue: model ?? SystemDataModel(reclaim: reclaim, fly: fly, review: review))
    }

    private var app: AppModel { reclaim.app }

    var body: some View {
        let placement = InspectorPlacement(windowWidth: windowWidth)
        HStack(spacing: 0) {
            SystemDataList(model: model)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                .overlay(alignment: .trailing) {
                    if case .overlay = placement, overlayShown {
                        panel(placement).transition(.move(edge: .trailing).combined(with: .opacity))
                    }
                }
                .overlay(alignment: .topTrailing) {
                    if case .overlay = placement {
                        InspectorToggle(isOn: $overlayShown)
                            .help("Inspector (⌥⌘I)")
                            .padding(.top, 10)
                            .padding(.trailing, 12)
                    }
                }
                .animation(Motion.reduceMotion ? Motion.reduced : .spring(duration: 0.3), value: overlayShown)
            if case .docked = placement { panel(placement) }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(ReclaimStyle.page)
        .overlay {
            if let trash = app.trash, let ask = trash.confirmation {
                ConfirmSheet(confirmation: ask, progress: trash.progress) { trash.answer($0) }
                    .transition(.opacity)
            }
        }
        .animation(Motion.reduceMotion ? Motion.reduced : Motion.snap, value: app.trash?.confirmation)
        .toasts(app.toasts)
        .background(WindowKeyMonitor { model.handleKey($0) })
        .onAppear {
            commandsOwner = app.commands.attach({ action in
                if action == .inspector { overlayShown.toggle() } else { model.perform(action) }
            }, actions: SystemDataModel.actions.union([.inspector]))
        }
        .onDisappear { app.commands.detach(commandsOwner) }
    }

    private func panel(_ placement: InspectorPlacement) -> some View {
        InspectorPanel(placement: placement, surface: ReclaimStyle.page) {
            SystemDataInspector(page: reclaim.systemData, binary: app.settings.binary,
                                settingsFigure: app.disk?.systemData)
        }
    }
}

/// The list: the hero (System Settings' figure beside a ring of the
/// groups), a card per group and the unattributed line.
struct SystemDataList: View {
    let model: SystemDataModel

    static let label = "What macOS Storage calls “System Data”"
    /// What VoiceOver reads for the placeholder rows before the first page.
    static let loadingText = "Measuring System Data…"

    private var binary: Bool { model.reclaim.app.settings.binary }
    private func format(_ b: UInt64) -> String { ByteFormat.string(b, binary: binary) }
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        ScrollViewReader { proxy in
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                if let page = model.page {
                    hero(page) { group in
                        withAnimation(Motion.reduceMotion ? Motion.reduced : .spring(duration: 0.4)) {
                            proxy.scrollTo(group, anchor: .top)
                        }
                    }
                    .padding(.bottom, 28)
                    ForEach(model.groups, id: \.group) { entry in
                        card(entry.group, entry.items)
                            .id(entry.group)
                    }
                    if page.unattributed > 0 {
                        Text("Plus \(format(page.unattributed)) unattributed · space the disk reports as used that "
                            + "no file accounts for, usually APFS metadata").auditText()
                            .font(.system(size: 12))
                            .foregroundStyle(Tokens.ink3)
                            .fixedSize(horizontal: false, vertical: true)
                            .padding(.horizontal, 4)
                            .padding(.top, 2)
                    }
                } else {
                    PlaceholderHeader()
                        .padding(.bottom, 6)
                    PlaceholderRows(style: .system, label: Self.loadingText)
                        .transition(.opacity)
                }
            }
            .frame(maxWidth: PageLayout.maxWidth, alignment: .leading)
            .padding(EdgeInsets(top: 16, leading: 44, bottom: 56, trailing: 44))
            .frame(maxWidth: .infinity, alignment: .leading)
            .animation(Motion.Rows.animation, value: model.page == nil)
        }
        }
    }

    /// The ring of the groups over System Settings' figure (unattributed
    /// stays the bare track), and their colour key.
    private func hero(_ page: SystemDataPage, jump: @escaping (SystemGroup) -> Void) -> some View {
        let groups = model.groups.map { ($0.group, SystemDataModel.bytes(page.items, in: $0.group)) }
        return ReclaimHero(shares: groups.map { HeroShare(bytes: $0.1, safety: $0.0.safety) }, total: page.total,
                           label: Self.label, headline: format(page.total)) {
            ForEach(groups, id: \.0) { group, bytes in
                if group != .needsAdmin {
                    KeyChip(dot: AnyShapeStyle(SafetyTint.color(group.safety, scheme)), title: group.keyTitle,
                            value: format(bytes)) { jump(group) }
                }
            }
        }
        .help(SystemDataModel.countLine(page.items.count))
    }

    private func card(_ group: SystemGroup, _ items: [SystemDataItem]) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            // The rows carry the icons; the heading is words, like every other list.
            GroupHeader(title: group.title, note: group.note,
                        size: format(items.reduce(UInt64(0)) { $0.saturatingAdd($1.bytes) }))
            .help(group.subtitle)
            VStack(alignment: .leading, spacing: 0) {
                ForEach(Array(items.enumerated()), id: \.element.rowID) { i, item in
                    if i > 0 { CardDivider(leading: SystemItemRow.dividerInset) }
                    SystemItemRow(item: item, binary: binary, trashing: model.trashing,
                                  trash: { await model.trash(item) }, show: { model.show(item) })
                        .transition(Motion.Rows.transition)
                }
            }
            .well()
        }
        .padding(.bottom, 28)
    }
}

/// A System Data or macOS row, one line inside its well: its real icon,
/// the name and its short note, the size and one action. The whole
/// explanation and the path are the tooltip, Details and what VoiceOver
/// reads; the group's header says whether macOS frees it. `readOnly`
/// (macOS): Details only.
struct SystemItemRow: View {
    let item: SystemDataItem
    var binary = false
    var readOnly = false
    var trashing = false
    var trash: @MainActor () async -> Void = {}
    var show: @MainActor () -> Void = {}
    @State private var detailsShown = false

    private var spec: SystemActionSpec { SystemActionSpec.of(item, readOnly: readOnly) }

    /// The icon (20) past the row's 16 pt edge.
    static let dividerInset: CGFloat = 16 + 20 + 12

    var body: some View {
        HStack(alignment: .center, spacing: 12) {
            if let symbol = Self.symbol(item.name) {
                // What it is, in one quiet symbol: these are system parts and
                // folders, and a blue Finder folder on every row said nothing.
                Image(systemName: symbol)
                    .font(.system(size: 14))
                    .foregroundStyle(Tokens.ink2)
                    .frame(width: 20, height: 20)
                    .accessibilityHidden(true)
            } else {
                ItemIconView(path: item.path, name: item.name, size: 20)
            }
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(item.name).auditText(allowsTruncation: true)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(Tokens.ink)
                    .lineLimit(1)
                    .layoutPriority(1)
                if let note = item.shortNote {
                    Text(note).auditText(allowsTruncation: true)
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink3)
                        .lineLimit(1)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .contentShape(Rectangle())
            .help("\(item.explanation)\n\(item.path)")
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(item.name)
            .accessibilityValue("\(item.explanation) \(item.path)")
            SizeText(text: ByteFormat.string(item.bytes, binary: binary))
                .frame(width: 64, alignment: .trailing)
            action
                .frame(width: 104, alignment: .trailing)
        }
        .frame(minHeight: 28)
        .padding(.vertical, 9)
        .padding(.horizontal, 16)
    }

    /// A symbol for a system item by its name; `nil` keeps its own icon
    /// (an app's data, Docker).
    nonisolated static func symbol(_ name: String) -> String? {
        let n = name.lowercased()
        let table: [(String, String)] = [
            ("swap", "memorychip"), ("sleep image", "memorychip"), ("vm", "memorychip"),
            ("intelligence", "cpu"), ("speech", "waveform"), ("ai models", "cpu"),
            ("spotlight", "magnifyingglass"), ("cache", "archivebox"), ("log", "doc.text"),
            ("diagnostic", "doc.text"), ("crash", "doc.text"), ("temporary", "clock.arrow.circlepath"),
            ("package", "shippingbox"), ("toolchain", "hammer"), ("editors", "chevron.left.forwardslash.chevron.right"),
            ("database", "cylinder.split.1x2"), ("snapshot", "camera"), ("update", "arrow.down.circle"),
            ("recovery", "lifepreserver"), ("preboot", "power"), ("macos", "apple.logo"),
            ("other accounts", "person.2"), ("settings", "gearshape"), ("app data", "gearshape"),
            ("other", "questionmark.folder"),
        ]
        if n.contains("docker") { return nil }
        return table.first { n.contains($0.0) }?.1
    }

    @ViewBuilder private var action: some View {
        let spec = spec
        let button = Button {
            if readOnly { detailsShown = true; return }
            switch item.action {
            case .details: detailsShown = true
            case .trash: Task { await trash() }
            case .showInMap: show()
            case .unlock: break
            }
        } label: {
            HStack(spacing: 4) {
                if !readOnly, case .unlock = item.action { Image(systemName: "lock").font(.system(size: 10)) }
                Text(spec.title).auditText()
            }
        }
        .controlSize(.small)
        // Only Move to Trash keeps a real button; looking (Details, Show in
        // map) is a quiet text action.
        .buttonStyle(QuietOrBordered(quiet: readOnly || item.action != .trash))
        .disabled(!spec.enabled || (!readOnly && item.action == .trash && trashing))
        .popover(isPresented: $detailsShown, arrowEdge: .trailing) {
            SystemDetailsPopover(item: item, readOnly: readOnly)
        }
        // A disabled button shows no tooltip of its own: the help sits on
        // a wrapper.
        HStack { button }
            .contentShape(Rectangle())
            .help(spec.help)
    }
}

/// Details: what the item is and how macOS frees it.
struct SystemDetailsPopover: View {
    let item: SystemDataItem
    var readOnly = false

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(item.name).auditText()
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(Tokens.ink)
            Text(item.explanation).auditText()
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink2)
                .fixedSize(horizontal: false, vertical: true)
            Text(readOnly ? "Can it get smaller?" : "How macOS frees it").auditText()
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(Tokens.ink3)
                .padding(.top, 4)
            Text(readOnly ? SystemActionSpec.macOSHowFreed : item.group.howFreed).auditText()
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink2)
                .fixedSize(horizontal: false, vertical: true)
            Text(item.path).auditText(allowsTruncation: true)
                .font(.system(size: 11, design: .monospaced))
                .foregroundStyle(Tokens.ink3)
                .lineLimit(1)
                .truncationMode(.head)
        }
        .padding(14)
        .frame(width: 280, alignment: .leading)
    }
}

/// A row's action: bordered for one that changes something, a plain
/// accent-coloured word for one that only looks.
struct QuietOrBordered: PrimitiveButtonStyle {
    let quiet: Bool

    func makeBody(configuration: Configuration) -> some View {
        if quiet {
            QuietAction(configuration: configuration)
        } else {
            Button(configuration).buttonStyle(.bordered)
        }
    }
}

/// The quiet action itself: accent when it can be pressed, `ink3` when not.
private struct QuietAction: View {
    let configuration: PrimitiveButtonStyleConfiguration
    @Environment(\.isEnabled) private var enabled

    var body: some View {
        Button(configuration).buttonStyle(.plain)
            .font(.system(size: 12, weight: .medium))
            .foregroundStyle(enabled ? Tokens.accentInk : Tokens.ink3)
    }
}
