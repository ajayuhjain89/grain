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

    /// Only "Nothing breaks" is safe; the tiers only group rows.
    var safety: GrainSafety { self == .nothingBreaks ? .safe : .review }

    /// The tiers in the screen's order.
    static let ordered: [JunkTier] = [.nothingBreaks, .comesBack, .goneForGood]
}

extension JunkRule {
    /// Run by a command (its items are the tool's, with no node), not
    /// moved to the Trash.
    var isCommand: Bool { !items.isEmpty && items.allSatisfy { $0.node == nil } }
}

/// Free up space › Junk files (spec §5.3): its tiers, which rules are
/// ticked, which are open, what the ticked ones free, and the trashes and
/// command runs it starts.
@MainActor
@Observable
final class JunkModel {
    let reclaim: ReclaimModel
    /// Ticked rule ids. A rule first seen in "Nothing breaks" starts
    /// ticked; the review tiers start unticked (mockup `junkOff`).
    private(set) var ticked: Set<String> = []
    /// Rules whose items show.
    private(set) var expanded: Set<String> = []
    /// What the ticked rules free, each file once (`Engine.totals`).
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
    @ObservationIgnored private var seen: Set<String> = []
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

    func isTicked(_ rule: JunkRule) -> Bool { !rule.isCommand && ticked.contains(rule.id) }

    /// The ticked trash rules' items that can move now: not those that
    /// need an administrator, not those of an open app.
    var movable: [DetailItem] {
        let items = rules.filter(isTicked).flatMap(\.items).filter { $0.node != nil && !$0.needsAdmin }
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

    /// New rules take their tier's default; known ones keep the user's
    /// choice; gone ones are forgotten. Call after every reload.
    func adopt() {
        var fresh = Set<String>()
        for group in groups {
            for rule in group.rules {
                fresh.insert(rule.id)
                if !seen.contains(rule.id), group.tier == .nothingBreaks, !rule.isCommand { ticked.insert(rule.id) }
            }
        }
        seen = fresh
        ticked.formIntersection(fresh)
        expanded.formIntersection(fresh)
    }

    func toggle(_ rule: JunkRule) {
        guard !rule.isCommand else { return }
        if ticked.contains(rule.id) { ticked.remove(rule.id) } else { ticked.insert(rule.id) }
        Task { await refreshTotals() }
    }

    func toggleExpanded(_ rule: JunkRule) {
        if expanded.contains(rule.id) { expanded.remove(rule.id) } else { expanded.insert(rule.id) }
    }

    /// The header's numbers again: `Engine.totals` over the ticked rules'
    /// nodes (each file once). Zero at once with nothing ticked.
    func refreshTotals() async {
        totalsRun += 1
        let mine = totalsRun
        let items = rules.filter(isTicked).flatMap(\.items).filter { !$0.needsAdmin }
        nonisolated(unsafe) let nodes = Array(Set(items.compactMap(\.node)))
        guard !nodes.isEmpty, totalsFromEngine, let engine = app.engine else {
            let r = items.reduce(UInt64(0)) { $0.saturatingAdd($1.reclaimable) }
            let d = items.reduce(UInt64(0)) { $0.saturatingAdd($1.onDisk) }
            if mine == totalsRun { totals = TotalsRec(onDisk: d, reclaimable: r, shared: d.saturatingSubtract(r)) }
            return
        }
        let fresh: TotalsRec
        if let t = try? await engine.totals(nodes: nodes) {
            fresh = t
        } else {
            let r = items.reduce(UInt64(0)) { $0.saturatingAdd($1.reclaimable) }
            let d = items.reduce(UInt64(0)) { $0.saturatingAdd($1.onDisk) }
            fresh = TotalsRec(onDisk: d, reclaimable: r, shared: d.saturatingSubtract(r))
        }
        if mine == totalsRun { totals = fresh }
    }

    // MARK: - actions

    /// "Move N items to Trash": the ticked trash rules' items, asked with
    /// "Frees", "Size on disk", the rules' "Stays" lines and what was left
    /// out.
    func moveTicked() async {
        guard !trashing, let service = app.trash else { return }
        let ticked = rules.filter(isTicked)
        let all = ticked.flatMap(\.items).filter { $0.node != nil }
        let moving = movable
        var seenNodes = Set<NodeRef>()
        let nodes = moving.compactMap(\.node).filter { seenNodes.insert($0).inserted }
        guard !nodes.isEmpty else { return }
        let admin = all.filter(\.needsAdmin).count
        let openItems = all.filter { !$0.needsAdmin }.count - moving.count
        let openApps = reclaim.openApps(all.filter { !$0.needsAdmin })
        let leftOut = SafeClean(nodes: [], frees: totals, openApps: openApps, openAppItems: openItems,
                                needsAdminItems: admin).leftOutLine
        var stays: [String] = []
        for rule in ticked { if let s = rule.stays, !stays.contains(s) { stays.append(s) } }
        trashing = true
        defer { trashing = false }
        nonisolated(unsafe) let asked = nodes
        let onDisk = totalsFromEngine ? ((try? await app.engine?.totals(nodes: asked))?.onDisk ?? totals.onDisk)
            : totals.onDisk
        await service.trash(nodes, source: Self.source, shown: onDisk, ask: TrashAsk(stays: stays, leftOut: leftOut))
    }

    /// "Run…" on a command rule: the command sheet, for all its items.
    func run(_ rule: JunkRule) {
        let items = rule.items.filter { !$0.needsAdmin }
        let ids = items.compactMap(\.commandItem)
        guard rule.isCommand, !ids.isEmpty else { return }
        commandRequest = CommandRequest(ruleId: rule.id, title: rule.title, tool: Self.tool(rule.id), items: ids,
                                        allOrNothing: false, stays: rule.stays)
    }

    /// The tool's name until the plan names it.
    static func tool(_ ruleId: String) -> String {
        ruleId.hasPrefix("simulators.") ? "xcrun" : String(ruleId.prefix { $0 != "." })
    }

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

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                let groups = model.groups
                if groups.isEmpty {
                    empty
                } else {
                    header
                        .padding(.bottom, 10)
                    ForEach(groups, id: \.tier) { group in
                        tierHeader(group.tier)
                        ForEach(group.rules, id: \.id) { rule in
                            JunkRuleRow(model: model, rule: rule, binary: binary)
                        }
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
        }
    }

    @ViewBuilder private var empty: some View {
        if reclaim.junkTotals == nil, reclaim.junk.isEmpty {
            Text("Finding junk…").auditText()
                .font(.system(size: 13))
                .foregroundStyle(Tokens.ink2)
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
        return ReclaimHeader(numbers: numbers) {
            Button { Task { await model.moveTicked() } } label: {
                Text(model.actionTitle).auditText()
            }
            .buttonStyle(.borderedProminent)
            .controlSize(.regular)
            .disabled(model.movable.isEmpty || model.trashing)
            .fixedSize()
        }
    }

    private func tierHeader(_ tier: JunkTier) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            TierSquare(safety: tier.safety)
            Text(tier.title).auditText()
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(Tokens.ink)
                .fixedSize()
            Text(tier.subtitle).auditText(allowsTruncation: true)
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink3)
                .lineLimit(1)
                .truncationMode(.tail)
        }
        .padding(.top, 18)
        .padding(.bottom, 4)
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
                if rule.isCommand {
                    Color.clear.frame(width: 16, height: 16)
                } else {
                    Toggle(isOn: Binding(get: { ticked }, set: { _ in model.toggle(rule) })) { EmptyView() }
                        .toggleStyle(.checkbox)
                        .labelsHidden()
                        .accessibilityLabel(rule.title)
                }
                VStack(alignment: .leading, spacing: 2) {
                    Text(rule.title).auditText(allowsTruncation: true)
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(ticked || rule.isCommand ? Tokens.ink : Tokens.ink2)
                        .lineLimit(1)
                    Text(rule.explanation).auditText(allowsTruncation: true)
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink3)
                        .lineLimit(2)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
                .onTapGesture { model.toggleExpanded(rule) }
                Text(format(rule.totals.reclaimable)).auditText()
                    .font(.system(size: 15, weight: .semibold))
                    .monospacedDigit()
                    .foregroundStyle(ticked || rule.isCommand ? Tokens.ink : Tokens.ink3)
                    .help(rule.totals.onDisk != rule.totals.reclaimable
                        ? "\(format(rule.totals.onDisk)) on disk · \(format(rule.totals.reclaimable)) freed" : "")
                    .frame(minWidth: 70, alignment: .trailing)
                    .fixedSize()
                Group {
                    if rule.isCommand {
                        Button { model.run(rule) } label: { Text("Run…").auditText() }
                            .controlSize(.small)
                            .help("Shows the exact command first")
                    } else {
                        Color.clear.frame(height: 1)
                    }
                }
                .frame(width: 64, alignment: .trailing)
            }
            .padding(.vertical, 10)
            if open {
                VStack(alignment: .leading, spacing: 0) {
                    if let stays = rule.stays {
                        Text("Stays: \(stays)").auditText()
                            .font(.system(size: 11))
                            .foregroundStyle(Tokens.ink3)
                            .padding(.bottom, 4)
                    }
                    ForEach(rule.items, id: \.key) { item in
                        JunkItemRow(model: model, item: item, binary: binary)
                    }
                }
                .padding(.leading, 54)
                .padding(.bottom, 8)
            }
        }
        .overlay(alignment: .bottom) { Rectangle().fill(Tokens.line).frame(height: 0.5) }
    }
}

/// An item of an open rule: name, mono path, size, Keep · Not now.
struct JunkItemRow: View {
    let model: JunkModel
    let item: DetailItem
    var binary = false

    var body: some View {
        let ink = item.needsAdmin ? Tokens.ink3 : Tokens.ink
        HStack(spacing: 10) {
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
                link("Keep", help: "Never suggest this item again") { await model.reclaim.keep(item.key) }
                Text("·").auditText().foregroundStyle(Tokens.ink3)
                link("Not now", help: "Hide it for 30 days") { await model.reclaim.notNow(item.key) }
            }
            .font(.system(size: 11))
            .frame(width: 112, alignment: .trailing)
        }
        .font(.system(size: 12))
        .padding(.vertical, 5)
    }

    private func link(_ title: String, help: String, _ run: @escaping @MainActor () async -> Void) -> some View {
        Button { Task { await run() } } label: {
            Text(title).auditText().foregroundStyle(Tokens.accent)
        }
        .buttonStyle(.plain)
        .help(help)
    }
}
