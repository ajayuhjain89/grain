import AppKit
import Observation
import SwiftUI
@preconcurrency import GrainFFI

extension JunkTier {
    /// "Nothing breaks", "Comes back if you need it", "Gone for good"
    /// (spec §5.3).
    var title: String {
        switch self {
        case .nothingBreaks: "Nothing breaks"
        case .comesBack: "Comes back if you need it"
        case .goneForGood: "Gone for good"
        }
    }

    /// The line beside a tier's title.
    var subtitle: String {
        switch self {
        case .nothingBreaks: "Rebuilt or downloaded again automatically."
        case .comesBack: "A command or a download brings it back when you need it."
        case .goneForGood: "Doesn't come back, so check before removing."
        }
    }

    /// The card's note beside its title (design 2026-11-19).
    var note: String {
        switch self {
        case .nothingBreaks: "Rebuilt automatically"
        case .comesBack: "A download brings it back"
        case .goneForGood: "Check before removing"
        }
    }

    /// The card's symbol, in its safety's colour.
    var symbol: String {
        switch self {
        case .nothingBreaks: "checkmark.circle"
        case .comesBack: "arrow.down.circle"
        case .goneForGood: "exclamationmark.circle"
        }
    }

    /// Only "Nothing breaks" is safe; the tiers only group rows.
    var safety: GrainSafety { self == .nothingBreaks ? .safe : .review }

    /// The tiers in the screen's order.
    static let ordered: [JunkTier] = [.nothingBreaks, .comesBack, .goneForGood]
}

extension JunkRule {
    /// Run by a command (`plan_command`), not moved to the Trash.
    var isCommand: Bool {
        if case .command = action { return true }
        return false
    }

    /// The command's tool ("docker"), for a command rule.
    var tool: String? {
        if case let .command(tool, _) = action { return tool }
        return nil
    }

    /// The items a tick can take: not those that need an administrator.
    var tickable: [DetailItem] { items.filter { !$0.needsAdmin } }
}

/// Free up space › Junk files (spec §5.3): its tiers, which items are
/// ticked, which rules are open, what the ticked items free, and the
/// trashes and command runs it starts.
@MainActor
@Observable
final class JunkModel {
    let reclaim: ReclaimModel
    /// Ticked items. An item first seen starts ticked when the engine
    /// ticks it by default (`DetailItem.tickedByDefault`, user decision
    /// D4); a rule's box is ticked while any of its items is.
    private(set) var tickedItems: Set<ItemKeyRec> = []
    /// Rules whose items show.
    private(set) var expanded: Set<String> = []
    /// What the ticked items free, each file once (`Engine.totals`), plus
    /// what the tool says the ticked command items take: when Junk files
    /// opens, the sidebar's Junk value (`SuggestionsPage.junkTicked`, D6).
    private(set) var totals = TotalsRec(onDisk: 0, reclaimable: 0, shared: 0)
    /// A trash this screen started is running.
    private(set) var trashing = false
    /// The command a "Run…" button asks for; the command sheet shows it.
    var commandRequest: CommandRequest? {
        didSet {
            guard commandRequest?.id != oldValue?.id else { return }
            commandSheet = commandRequest.map { CommandSheetModel(request: $0, app: app, launcher: launcher) }
        }
    }
    private(set) var commandSheet: CommandSheetModel?
    /// What runs a command's tool (tests put a fake here).
    @ObservationIgnored var launcher: any ProcessLauncher = SystemProcessLauncher()
    /// Off: the header sums the items itself (the UI audit's seeded junk,
    /// whose nodes the audit's engine doesn't have).
    @ObservationIgnored var totalsFromEngine = true
    @ObservationIgnored private var seen: Set<ItemKeyRec> = []
    @ObservationIgnored private var totalsRun = 0

    static let source = "Junk files"
    static let actions: Set<AppAction> = [.escape]

    init(reclaim: ReclaimModel) {
        self.reclaim = reclaim
        adopt()
    }

    private var app: AppModel { reclaim.app }

    // MARK: - what shows

    /// The tiers with something to free, in order; empty ones are left out.
    var groups: [JunkGroup] { Self.tiers(reclaim.junk) }

    /// `groups` in the screen's order, each rule that frees nothing (all
    /// its items need an administrator) left out, empty tiers hidden.
    static func tiers(_ groups: [JunkGroup]) -> [JunkGroup] {
        JunkTier.ordered.compactMap { tier in
            let rules = groups.filter { $0.tier == tier }.flatMap(\.rules).filter { $0.totals.reclaimable > 0 }
            return rules.isEmpty ? nil : JunkGroup(tier: tier, rules: rules)
        }
    }

    /// Rules whose every item needs an administrator.
    var adminOnlyRules: [JunkRule] {
        reclaim.junk.flatMap(\.rules).filter { $0.totals.reclaimable == 0 && !$0.items.isEmpty }
    }

    var rules: [JunkRule] { groups.flatMap(\.rules) }

    /// A rule's box: ticked while any of its items is.
    func isTicked(_ rule: JunkRule) -> Bool { rule.tickable.contains { tickedItems.contains($0.key) } }

    /// The ids of the rules whose box is ticked.
    var tickedRules: Set<String> { Set(rules.filter(isTicked).map(\.id)) }

    /// A rule's ticked items (an all-or-nothing command's: all or none).
    func ticked(in rule: JunkRule) -> [DetailItem] { rule.tickable.filter { tickedItems.contains($0.key) } }

    /// The ticked trash rules' items that can move now: not those that
    /// need an administrator, not those of an open app.
    var movable: [DetailItem] {
        let items = rules.filter { !$0.isCommand }.flatMap(ticked(in:)).filter { $0.node != nil }
        let open = Set(reclaim.openApps(items))
        return items.filter { item in
            guard let owner = item.ownerBundleId else { return true }
            return !open.contains(item.ownerName ?? owner)
        }
    }

    /// "Move 6 items to Trash"
    var actionTitle: String {
        let n = Set(movable.compactMap(\.node)).count
        return n == 1 ? "Move 1 item to Trash" : "Move \(n) items to Trash"
    }

    /// "Slim GarageBand needs an administrator · …"
    var adminNote: String? {
        let rules = adminOnlyRules
        guard !rules.isEmpty else { return nil }
        let names = SafeClean.list(rules.map(\.title))
        return "\(names) \(rules.count == 1 ? "needs" : "need") an administrator · Comes with the admin helper "
            + "(milestone 4)"
    }

    // MARK: - ticks

    /// Items first seen take the engine's default; known ones keep the
    /// user's choice; gone ones are forgotten. Call after every reload.
    func adopt() {
        var fresh = Set<ItemKeyRec>()
        var rules = Set<String>()
        for rule in self.rules {
            rules.insert(rule.id)
            for item in rule.tickable {
                fresh.insert(item.key)
                if !seen.contains(item.key), item.tickedByDefault { tickedItems.insert(item.key) }
            }
        }
        seen = fresh
        tickedItems.formIntersection(fresh)
        expanded.formIntersection(rules)
    }

    /// A tier's box: on when every rule in it is ticked, mixed when some are.
    enum TierTick: Equatable { case all, some, none }

    func tierTick(_ group: JunkGroup) -> TierTick {
        let n = group.rules.filter(isTicked).count
        return n == 0 ? .none : n == group.rules.count ? .all : .some
    }

    /// A tier's box: unticks every rule while all are ticked, else ticks
    /// every rule's tickable items.
    func toggleTier(_ group: JunkGroup) {
        let keys = group.rules.flatMap { $0.tickable.map(\.key) }
        if tierTick(group) == .all { tickedItems.subtract(keys) } else { tickedItems.formUnion(keys) }
    }

    /// A rule's box: unticks every item while any is ticked, else ticks
    /// them all.
    func toggle(_ rule: JunkRule) {
        let keys = rule.tickable.map(\.key)
        if isTicked(rule) { tickedItems.subtract(keys) } else { tickedItems.formUnion(keys) }
        Task { await refreshTotals() }
    }

    /// An item's own box (not for an all-or-nothing command's items).
    func toggleItem(_ item: DetailItem, in rule: JunkRule) {
        guard !item.needsAdmin, !rule.allOrNothing else { return }
        if tickedItems.contains(item.key) { tickedItems.remove(item.key) } else { tickedItems.insert(item.key) }
        Task { await refreshTotals() }
    }

    func toggleExpanded(_ rule: JunkRule) {
        if expanded.contains(rule.id) { expanded.remove(rule.id) } else { expanded.insert(rule.id) }
    }

    /// The header's numbers again: `Engine.totals` over the ticked items'
    /// nodes (each file once) plus the ticked command items' sizes. Zero at
    /// once with nothing ticked.
    func refreshTotals() async {
        totalsRun += 1
        let mine = totalsRun
        let items = rules.flatMap(ticked(in:))
        let fresh: TotalsRec
        if totalsFromEngine, let engine = app.engine {
            fresh = await ReclaimModel.frees(of: items, engine: engine)
        } else {
            fresh = ReclaimModel.sums(items)
        }
        if mine == totalsRun { totals = fresh }
    }

    // MARK: - actions

    /// "Move N items to Trash": the ticked trash rules' items, asked with
    /// "Frees", "Size on disk", the rules' "Stays" lines and what was left
    /// out.
    func moveTicked() async {
        guard !trashing, let service = app.trash else { return }
        let chosenRules = rules.filter { !$0.isCommand && isTicked($0) }
        let chosen = chosenRules.flatMap(ticked(in:)).filter { $0.node != nil }
        let moving = movable
        var seenNodes = Set<NodeRef>()
        let nodes = moving.compactMap(\.node).filter { seenNodes.insert($0).inserted }
        guard !nodes.isEmpty else { return }
        let admin = chosenRules.flatMap(\.items).filter { $0.node != nil && $0.needsAdmin }.count
        let openItems = chosen.count - moving.count
        let openApps = reclaim.openApps(chosen)
        let leftOut = SafeClean(nodes: [], frees: totals, openApps: openApps, openAppItems: openItems,
                                needsAdminItems: admin).leftOutLine
        var stays: [String] = []
        for rule in chosenRules { if let s = rule.stays, !stays.contains(s) { stays.append(s) } }
        trashing = true
        defer { trashing = false }
        nonisolated(unsafe) let asked = nodes
        let onDisk = totalsFromEngine ? ((try? await app.engine?.totals(nodes: asked))?.onDisk ?? totals.onDisk)
            : totals.onDisk
        await service.trash(nodes, source: Self.source, shown: onDisk, ask: TrashAsk(stays: stays, leftOut: leftOut))
    }

    /// "Run…" on a command rule: the command sheet, for its ticked items
    /// (an all-or-nothing command's: all of them).
    func run(_ rule: JunkRule) {
        guard let tool = rule.tool else { return }
        let ids = (rule.allOrNothing ? rule.tickable : ticked(in: rule)).compactMap(\.commandItem)
        guard !ids.isEmpty else { return }
        commandRequest = CommandRequest(ruleId: rule.ruleId, title: rule.title, tool: tool, items: ids,
                                        allOrNothing: rule.allOrNothing, stays: rule.stays)
    }

    /// Whether "Run…" can run anything: an item is ticked.
    func canRun(_ rule: JunkRule) -> Bool { rule.isCommand && isTicked(rule) }

    func closeCommand() {
        guard let sheet = commandSheet, sheet.canClose else { return }
        commandRequest = nil
    }

    // MARK: - keys

    /// Esc closes the command sheet, then the confirmation.
    @discardableResult
    func perform(_ action: AppAction) -> Bool {
        guard action == .escape else { return false }
        if commandSheet != nil {
            closeCommand()
            return true
        }
        if let trash = app.trash, trash.confirmation != nil {
            trash.answer(false)
            return true
        }
        return false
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

/// Free up space › Junk files (spec §5.3, design §18, mockup `drawJunk`):
/// the header with the three numbers of the ticked rules, the three tiers
/// of rules (each with a tick box, or "Run…" for a command), each opening
/// to its items, and the inspector.
struct JunkScreen: View {
    let reclaim: ReclaimModel
    var windowWidth: CGFloat = 1280
    @State private var model: JunkModel
    @State private var commandsOwner: UUID?
    @State private var overlayShown = false

    init(reclaim: ReclaimModel, windowWidth: CGFloat = 1280, model: JunkModel? = nil) {
        self.reclaim = reclaim
        self.windowWidth = windowWidth
        _model = State(initialValue: model ?? JunkModel(reclaim: reclaim))
    }

    private var app: AppModel { reclaim.app }

    var body: some View {
        let placement = InspectorPlacement(windowWidth: windowWidth)
        HStack(spacing: 0) {
            JunkList(model: model)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                .overlay(alignment: .trailing) {
                    if case .overlay = placement, overlayShown {
                        panel(placement)
                            .transition(.move(edge: .trailing).combined(with: .opacity))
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
        .background(Tokens.sheet)
        .overlay {
            if let trash = app.trash, let ask = trash.confirmation {
                ConfirmSheet(confirmation: ask, progress: trash.progress) { trash.answer($0) }
                    .transition(.opacity)
            }
        }
        .animation(Motion.reduceMotion ? Motion.reduced : Motion.snap, value: app.trash?.confirmation)
        .overlay {
            if let sheet = model.commandSheet {
                CommandSheet(model: sheet, binary: app.settings.binary) { model.closeCommand() }
                    .id(sheet.id)
                    .transition(.opacity)
            }
        }
        .animation(Motion.reduceMotion ? Motion.reduced : Motion.snap, value: model.commandSheet?.id)
        .toasts(app.toasts)
        .background(WindowKeyMonitor { model.handleKey($0) })
        .task(id: Self.signature(reclaim.junk)) {
            model.adopt()
            await model.refreshTotals()
        }
        .onAppear {
            commandsOwner = app.commands.attach({ action in
                if action == .inspector { overlayShown.toggle() } else { model.perform(action) }
            }, actions: JunkModel.actions.union([.inspector]))
        }
        .onDisappear { app.commands.detach(commandsOwner) }
    }

    /// Changes whenever the listed junk does.
    static func signature(_ groups: [JunkGroup]) -> [String] {
        groups.flatMap { g in g.rules.map { "\($0.id):\($0.items.count):\($0.totals.reclaimable)" } }
    }

    private func panel(_ placement: InspectorPlacement) -> some View {
        InspectorPanel(placement: placement) {
            JunkInspector(model: model, binary: app.settings.binary)
        }
    }
}

/// The list: header, tiers, the admin-only note or the empty state.
struct JunkList: View {
    let model: JunkModel

    static let emptyTitle = "No junk left"
    static let emptyText = "Caches build up again over time. Grain will tell you when it's worth another look."

    private var reclaim: ReclaimModel { model.reclaim }
    private var binary: Bool { reclaim.app.settings.binary }
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                let groups = model.groups
                if groups.isEmpty {
                    empty
                } else {
                    header
                        .padding(.bottom, 18)
                    ForEach(groups, id: \.tier) { group in
                        tierCard(group)
                    }
                }
                if let note = model.adminNote {
                    Text(note).auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink3)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.top, 14)
                }
            }
            .frame(maxWidth: 860, alignment: .leading)
            .padding(EdgeInsets(top: 16, leading: 44, bottom: 56, trailing: 44))
            .frame(maxWidth: .infinity, alignment: .leading)
            .animation(Motion.Rows.animation,
                       value: [String(describing: reclaim.junkState)] + JunkScreen.signature(reclaim.junk))
        }
    }

    @ViewBuilder private var empty: some View {
        if reclaim.junkState == .loading {
            PlaceholderHeader()
                .padding(.bottom, 10)
            PlaceholderRows(style: .junk, label: JunkInspector.loadingText)
                .transition(.opacity)
        } else {
            VStack(spacing: 8) {
                Image(systemName: "sparkles")
                    .font(.system(size: 28))
                    .foregroundStyle(Tokens.ink3)
                Text(Self.emptyTitle).auditText()
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(Tokens.ink)
                Text(Self.emptyText).auditText()
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink2)
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity)
            .padding(.top, 120)
        }
    }

    private var header: some View {
        let page = reclaim.page
        let numbers = ReclaimNumbers(totals: model.totals, purgeable: page?.purgeable ?? 0,
                                     inTrash: page?.inTrash ?? 0, binary: binary)
        let shares = model.groups.enumerated().map { i, g in
            Ring.Share(key: i, category: nil, bytes: Self.bytes(g), safety: g.tier.safety)
        }
        return ReclaimHero(shares: shares, label: Self.heroLabel, headline: numbers.headline,
                           line: SuggestionsList.heroLine(numbers),
                           lineHelp: [numbers.sharedHelp, numbers.quietLine.map { _ in numbers.quietHelp }]
                               .compactMap { $0 }.joined(separator: " ")) {
            if numbers.inTrash > 0 {
                Button(action: ReclaimHeaderActions.showTrash) {
                    Text("Show Trash").auditText()
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(Tokens.accent)
                }
                .buttonStyle(.plain)
                .help("Open the Trash in Finder")
            }
        } action: {
            Button { Task { await model.moveTicked() } } label: {
                Text(model.actionTitle).auditText()
            }
            .buttonStyle(.borderedProminent)
            .controlSize(.regular)
            .disabled(model.movable.isEmpty || model.trashing)
            .fixedSize()
        }
    }

    /// The hero's label: what the number is.
    static let heroLabel = "Selected to remove"

    /// What a tier's rules free together.
    static func bytes(_ group: JunkGroup) -> UInt64 {
        group.rules.reduce(UInt64(0)) { $0.saturatingAdd($1.totals.reclaimable) }
    }

    private func tierCard(_ group: JunkGroup) -> some View {
        let tick = model.tierTick(group)
        let slot = group.rules.contains(where: \.isCommand) ? JunkRuleRow.runSlot : JunkRuleRow.tickSlot
        return GroupCard(symbol: group.tier.symbol, tint: SafetyTint.color(group.tier.safety, scheme),
                         title: group.tier.title, note: group.tier.note,
                         size: ByteFormat.string(Self.bytes(group), binary: binary)) {
            Toggle(group.tier.title, isOn: Binding(get: { tick == .all }, set: { _ in model.toggleTier(group) }))
                .toggleStyle(.checkbox)
                .labelsHidden()
                .help(tick == .all ? "Untick everything in \(group.tier.title)" : "Tick everything in \(group.tier.title)")
                .accessibilityLabel("All of \(group.tier.title)")
                .accessibilityValue(tick == .some ? "mixed" : tick == .all ? "on" : "off")
                // The header's spacing is 10 and the row's 12: this lines
                // the total up with the rows' sizes.
                .frame(width: slot + 2, alignment: .trailing)
        } content: {
            ForEach(Array(group.rules.enumerated()), id: \.element.id) { i, rule in
                if i > 0 { CardDivider() }
                JunkRuleRow(model: model, rule: rule, binary: binary, slotWidth: slot)
                    .transition(Motion.Rows.transition)
            }
        }
        .help(group.tier.subtitle)
        .padding(.bottom, 14)
    }
}

/// A tier's square, in its safety's chart colour.
private struct TierSquare: View {
    let safety: GrainSafety
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        RoundedRectangle(cornerRadius: 3)
            .fill(Color(nsColor: Palette.chartSafety(safety, theme: colorScheme == .dark ? .dark : .light).nsColor))
            .frame(width: 9, height: 9)
    }
}

/// A rule's row: tick box (or "Run…" for a command), title and
/// explanation, size, and a disclosure that opens its items.
struct JunkRuleRow: View {
    let model: JunkModel
    let rule: JunkRule
    var binary = false
    /// The trailing slot: room for "Run…" when the card has a command,
    /// else just enough that sizes line up with the card's total.
    var slotWidth: CGFloat = JunkRuleRow.runSlot

    static let runSlot: CGFloat = 64
    static let tickSlot: CGFloat = 12

    private func format(_ b: UInt64) -> String { ByteFormat.string(b, binary: binary) }

    var body: some View {
        let open = model.expanded.contains(rule.id)
        let ticked = model.isTicked(rule)
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 12) {
                Button { model.toggleExpanded(rule) } label: {
                    Image(systemName: "chevron.right")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(Tokens.ink3)
                        .rotationEffect(.degrees(open ? 90 : 0))
                        .frame(width: 14, height: 14)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .help(open ? "Hide its items" : "Show its items")
                .accessibilityLabel(open ? "Hide items of \(rule.title)" : "Show items of \(rule.title)")
                Toggle(rule.title, isOn: Binding(get: { ticked }, set: { _ in model.toggle(rule) }))
                    .toggleStyle(.checkbox)
                    .labelsHidden()
                Text(rule.title).auditText(allowsTruncation: true)
                    .font(.system(size: 13))
                    .foregroundStyle(ticked ? Tokens.ink : Tokens.ink2)
                    .lineLimit(1)
                    .help(rule.explanation)
                    .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
                .onTapGesture { model.toggleExpanded(rule) }
                Text(format(rule.totals.reclaimable)).auditText()
                    .font(.system(size: 13, weight: .medium))
                    .monospacedDigit()
                    .foregroundStyle(ticked ? Tokens.ink : Tokens.ink3)
                    .help(rule.totals.onDisk != rule.totals.reclaimable
                        ? "\(format(rule.totals.onDisk)) on disk · \(format(rule.totals.reclaimable)) freed" : "")
                    .frame(minWidth: 70, alignment: .trailing)
                    .fixedSize()
                Group {
                    if rule.isCommand {
                        Button { model.run(rule) } label: { Text("Run…").auditText() }
                            .controlSize(.small)
                            .disabled(!model.canRun(rule))
                            .help("Shows the exact command first")
                            .accessibilityLabel("Run \(rule.title)…")
                    } else {
                        Color.clear.frame(height: 1)
                    }
                }
                .frame(width: slotWidth, alignment: .trailing)
            }
            .padding(.vertical, 9)
            .padding(.horizontal, 14)
            if open {
                VStack(alignment: .leading, spacing: 0) {
                    if let stays = rule.stays {
                        Text("Stays: \(stays)").auditText()
                            .font(.system(size: 11))
                            .foregroundStyle(Tokens.ink3)
                            .padding(.bottom, 4)
                    }
                    // Lazy: a rule can list hundreds of items.
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(rule.items, id: \.key) { item in
                            JunkItemRow(model: model, rule: rule, item: item, binary: binary)
                        }
                    }
                }
                .padding(.leading, 40)
                .padding(.trailing, 14)
                .padding(.bottom, 8)
            }
        }
    }
}

/// An item of an open rule: its tick box (none for an all-or-nothing
/// command's), name, mono path, size, Keep · Not now (when it can be kept).
struct JunkItemRow: View {
    let model: JunkModel
    let rule: JunkRule
    let item: DetailItem
    var binary = false

    var body: some View {
        let ink = item.needsAdmin ? Tokens.ink3 : Tokens.ink
        HStack(spacing: 10) {
            if rule.allOrNothing {
                Color.clear.frame(width: 18, height: 1)
            } else {
                Toggle(item.name, isOn: Binding(get: { model.tickedItems.contains(item.key) },
                                                set: { _ in model.toggleItem(item, in: rule) }))
                    .toggleStyle(.checkbox)
                    .labelsHidden()
                    .disabled(item.needsAdmin)
                    .help(item.needsAdmin ? DetailText.adminHelp : "")
                    .frame(width: 18)
            }
            VStack(alignment: .leading, spacing: 1) {
                Text(item.name).auditText(allowsTruncation: true)
                    .foregroundStyle(ink)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .help(item.needsAdmin ? DetailText.adminHelp : item.name)
                let path = item.path.isEmpty ? (item.commandItem ?? item.name) : item.path
                Text(path).auditText(allowsTruncation: true)
                    .font(.system(size: 11, design: .monospaced))
                    .foregroundStyle(Tokens.ink3)
                    .lineLimit(1)
                    .truncationMode(.head)
                    .help(path)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Text(ByteFormat.string(item.reclaimable, binary: binary)).auditText()
                .monospacedDigit()
                .foregroundStyle(ink)
                .frame(width: 76, alignment: .trailing)
            HStack(spacing: 4) {
                if item.canKeep {
                    link("Keep", help: "Never suggest this item again", label: "Keep \(item.name)") {
                        await model.reclaim.keep(item.key)
                    }
                    Text("·").auditText().foregroundStyle(Tokens.ink3).accessibilityHidden(true)
                    link("Not now", help: "Hide it for 30 days", label: "Not now: \(item.name)") {
                        await model.reclaim.notNow(item.key)
                    }
                }
            }
            .font(.system(size: 11))
            .frame(width: 112, alignment: .trailing)
        }
        .font(.system(size: 12))
        .padding(.vertical, 5)
    }

    private func link(_ title: String, help: String, label: String,
                      _ run: @escaping @MainActor () async -> Void) -> some View {
        Button { Task { await run() } } label: {
            Text(title).auditText().foregroundStyle(Tokens.accent)
        }
        .buttonStyle(.plain)
        .help(help)
        .accessibilityLabel(label)
    }
}
