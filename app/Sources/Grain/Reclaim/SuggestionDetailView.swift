import AppKit
import SwiftUI
@preconcurrency import GrainFFI

/// What the detail view says, apart from its view (tests read it).
enum DetailText {
    /// A disabled tick box's hover text.
    static let adminHelp = "Needs an administrator, which comes with the admin helper"
    /// The header tick box's name and hover text.
    static let tickAll = "Tick all items"
    static let untickAll = "Untick all items"

    /// "Last used": "yesterday", "4 months ago", or "unknown" when no
    /// reliable date exists (never a guess).
    static func lastUsed(_ seconds: Int64?, now: Date = Date()) -> String {
        guard let seconds, seconds > 0 else { return "unknown" }
        let days = Int((now.timeIntervalSince1970 - Double(seconds)) / 86_400)
        func count(_ n: Int, _ unit: String) -> String { "\(n) \(unit)\(n == 1 ? "" : "s") ago" }
        switch days {
        case ..<1: return "today"
        case 1: return "yesterday"
        case ..<30: return count(days, "day")
        case ..<365: return count(days / 30, "month")
        default: return count(days / 365, "year")
        }
    }

    /// A smart rule (stage 3b): its files come from the user's own usage,
    /// and its table has "Times opened".
    static func isSmart(_ d: SuggestionDetail) -> Bool { d.ruleId.hasPrefix("smart.") }

    static let neverOpened = "never opened"
    /// "never opened"'s hover text: what Grain can and can't tell (final
    /// review M3). Browsers stamp a download as opened when it arrives.
    static let neverOpenedHelp = "No open recorded since it arrived. An open in its first 2 minutes can't be told "
        + "apart from the download itself."

    /// A smart item's own words, under its path: its sentence without the
    /// habit every item of the group shares (`sharedHabit`, which the row's
    /// reason in the inspector already says). None for a 3a item.
    static func reason(_ item: DetailItem, dropping habit: String? = nil) -> String? {
        guard var r = item.reason?.trimmingCharacters(in: .whitespacesAndNewlines), !r.isEmpty else { return nil }
        if let habit, r.hasPrefix(habit), r.count > habit.count {
            r = r.dropFirst(habit.count).trimmingCharacters(in: .whitespaces)
        }
        return r
    }

    /// The first sentence of a reason, with its full stop: "You usually
    /// stop opening screenshots after 6 days."
    static func firstSentence(_ reason: String) -> String? {
        guard let end = reason.range(of: ". ") else { return nil }
        return String(reason[..<reason.index(after: end.lowerBound)])
    }

    /// The first sentence every item's reason starts with, when there are
    /// two items or more and they all share it.
    static func sharedHabit(_ items: [DetailItem]) -> String? {
        let reasons = items.compactMap(\.reason)
        guard reasons.count >= 2, let first = firstSentence(reasons[0]) else { return nil }
        return reasons.allSatisfy { $0.hasPrefix(first + " ") } ? first : nil
    }

    /// "Last used" for an item: "never opened" for a smart item opened 0
    /// times, else its date (or "unknown").
    static func lastUsed(_ item: DetailItem, now: Date = Date()) -> String {
        item.timesOpened == 0 ? neverOpened : lastUsed(item.lastUsed, now: now)
    }

    /// "Times opened": the count, "unknown" when nothing counted the opens
    /// (the last-opened fallback, a 3a item), never a guess.
    static func timesOpened(_ n: UInt32?) -> String {
        guard let n else { return "unknown" }
        return n == 0 ? "0" : n.formatted()
    }

    /// "Fairly sure, 2 of 3 signals": the reliable evidence of all of it.
    static func confidenceLine(_ d: SuggestionDetail) -> String {
        let reliable = d.evidence.filter(\.reliable).count
        let all = d.evidence.count
        return "\(d.row.confidence.label), \(reliable) of \(all) signal\(all == 1 ? "" : "s")"
    }

    /// The mono line under an item's name: its path, or for a command item
    /// the tool that lists it.
    static func path(_ item: DetailItem, action: ActionRec) -> String {
        if !item.path.isEmpty { return item.path }
        if case let .command(tool, _) = action { return "Listed by \(tool): \(item.commandItem ?? item.name)" }
        return item.name
    }
}

/// The detail view's footer (design §34): "N of M ticked", "Frees X"
/// (bold) and the action, disabled when nothing is ticked or an app that
/// owns a ticked item is open.
struct DetailFooter: Equatable {
    let state: DetailState
    var binary = false

    private func format(_ b: UInt64) -> String { ByteFormat.string(b, binary: binary) }

    /// "3 of 4 ticked"
    var tickedLine: String { "\(state.ticked.count) of \(state.detail.items.count) ticked" }

    /// "Frees 11.6 GB"; "Frees nothing" with nothing ticked.
    var freesLine: String { state.ticked.isEmpty ? "Frees nothing" : "Frees \(format(state.frees.reclaimable))" }

    /// "500 MB needs an administrator", in `ink3`.
    var adminLine: String? {
        let bytes = state.detail.items.filter(\.needsAdmin).reduce(UInt64(0)) { $0.saturatingAdd($1.reclaimable) }
        return bytes == 0 ? nil : "\(format(bytes)) needs an administrator"
    }

    /// "Slack is open. Quit it first."
    var openLine: String? {
        guard !state.openApps.isEmpty else { return nil }
        let names = SafeClean.list(state.openApps)
        return state.openApps.count == 1 ? "\(names) is open. Quit it first." : "\(names) are open. Quit them first."
    }

    /// "Move to Trash", or "Run docker command…".
    var actionTitle: String {
        switch state.detail.action {
        case .trash: "Move to Trash"
        case let .command(tool, _): "Run \(tool) command…"
        }
    }

    var actionEnabled: Bool { state.canAct }
}

/// A suggestion opened in place (mockup `suggestion-detail.html`, A): the
/// breadcrumb back to Suggestions, the title with its safety tag,
/// confidence dots and wording, the items' table and the footer.
struct SuggestionDetailView: View {
    let model: SuggestionsModel
    let state: DetailState
    /// Fly to an item in the map.
    var fly: (NodeRef) -> Void = { _ in }

    private var binary: Bool { model.reclaim.app.settings.binary }
    private var detail: SuggestionDetail { state.detail }

    @Environment(\.colorScheme) private var scheme

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ScrollView {
                // Lazy: a suggestion can list hundreds of items; only the
                // rows on screen are built. The well is drawn as segments.
                LazyVStack(alignment: .leading, spacing: 0) {
                    backButton
                    header
                        .padding(.top, 18)
                        .padding(.bottom, 26)
                    tableHeader
                        .cardPart(.top)
                    let habit = smart ? DetailText.sharedHabit(detail.items) : nil
                    ForEach(Array(detail.items.enumerated()), id: \.element.key) { i, item in
                        let last = i == detail.items.count - 1
                        itemRow(item, habit: habit)
                            .overlay(alignment: .top) { CardDivider(leading: Self.dividerInset) }
                            .cardPart(last ? .bottom : .middle)
                    }
                }
                .padding(EdgeInsets(top: 16, leading: 44, bottom: 24, trailing: 44))
                .frame(maxWidth: PageLayout.maxWidth + 88, alignment: .leading)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            if let open = DetailFooter(state: state, binary: binary).openLine {
                OpenAppsBanner(text: open, apps: state.openApps)
                    .frame(maxWidth: PageLayout.maxWidth + 32)
                    .padding(.horizontal, 44)
                    .padding(.bottom, 10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
            }
            footer
                .frame(maxWidth: PageLayout.maxWidth, alignment: .leading)
                .padding(EdgeInsets(top: 12, leading: 60, bottom: 14, trailing: 60))
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(ReclaimStyle.page)
                .overlay(alignment: .top) { Rectangle().fill(Tokens.line).frame(height: 0.5) }
        }
    }

    /// "‹ Suggestions": back to the list (⌘[).
    private var backButton: some View {
        Button { model.back() } label: {
            HStack(spacing: 4) {
                Image(systemName: "chevron.left").font(.system(size: 10, weight: .semibold))
                Text("Suggestions").auditText()
            }
            .font(.system(size: 12, weight: .medium))
            .foregroundStyle(Tokens.ink2)
            .padding(.leading, 8)
            .padding(.trailing, 10)
            .padding(.vertical, 4)
            .background(Tokens.hover, in: Capsule())
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .help("Back to Suggestions (⌘[)")
    }

    /// The item's icon, its title, its safety and how sure Grain is; what
    /// it frees at the right.
    private var header: some View {
        HStack(alignment: .center, spacing: 16) {
            ItemIconView(id: detail.row.id, name: detail.row.title, size: 48)
            VStack(alignment: .leading, spacing: 6) {
                Text(detail.row.title).auditText()
                    .font(.system(size: 22, weight: .semibold))
                    .tracking(-0.3)
                    .foregroundStyle(Tokens.ink)
                    .fixedSize(horizontal: false, vertical: true)
                HStack(spacing: 8) {
                    KeyChip(dot: AnyShapeStyle(SafetyTint.color(detail.row.safety.grain, scheme)),
                            title: detail.row.safety.tag, value: "")
                    ConfidenceDots(confidence: detail.row.confidence)
                    Text(DetailText.confidenceLine(detail)).auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink3)
                }
            }
            Spacer(minLength: 12)
            VStack(alignment: .trailing, spacing: 0) {
                Text("Frees up to").auditText()
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink3)
                SizeText(text: ByteFormat.string(detail.row.reclaimable, binary: binary), size: 30)
            }
        }
    }

    // MARK: - the table

    private static let lastUsedWidth: CGFloat = 104
    private static let timesWidth: CGFloat = 88
    private var smart: Bool { DetailText.isSmart(detail) }
    private static let freesWidth: CGFloat = 76
    private static let linksWidth: CGFloat = 112
    /// Tick box (18) and icon (20) past the row's 14 pt edge.
    private static let dividerInset: CGFloat = 14 + 18 + 10 + 20 + 10

    /// The table's column titles, the well's first segment; its rows
    /// follow in the lazy stack.
    private var tableHeader: some View {
        HStack(spacing: 10) {
            tickAllBox
                .frame(width: 18)
            Text(detail.items.count == 1 ? "1 item" : "\(detail.items.count) items").auditText()
                .padding(.leading, 30)
                .frame(maxWidth: .infinity, alignment: .leading)
            Text("Last used").auditText().frame(width: Self.lastUsedWidth, alignment: .leading)
            if smart {
                Text("Times opened").auditText().frame(width: Self.timesWidth, alignment: .trailing)
            }
            Text("Frees").auditText().frame(width: Self.freesWidth, alignment: .trailing)
            Color.clear.frame(width: Self.linksWidth, height: 1)
        }
        .font(.system(size: 11, weight: .medium))
        .foregroundStyle(Tokens.ink3)
        .padding(.vertical, 10)
        .padding(.horizontal, 14)
    }

    private func itemRow(_ item: DetailItem, habit: String?) -> some View {
        let ticked = state.ticked.contains(item.key)
        let ink = ticked || detail.allOrNothing ? Tokens.ink : Tokens.ink3
        return HStack(spacing: 10) {
            tickBox(item, ticked: ticked)
                .frame(width: 18)
            ItemIconView(path: item.path.isEmpty ? nil : SuggestionsModel.expanded(item.path), name: item.name,
                         size: 20, dimmed: !(ticked || detail.allOrNothing))
            VStack(alignment: .leading, spacing: 2) {
                if let node = item.node {
                    Button { fly(node) } label: {
                        Text(item.name).auditText(allowsTruncation: true)
                            .font(.system(size: 13, weight: .medium))
                            .foregroundStyle(ink)
                            .lineLimit(1)
                            .truncationMode(.middle)
                    }
                    .buttonStyle(.plain)
                    .help("Show \(item.name) in the map")
                } else {
                    Text(item.name).auditText(allowsTruncation: true)
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(ink)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .help(item.name)
                }
                let path = DetailText.path(item, action: detail.action)
                Text(path).auditText(allowsTruncation: true)
                    .font(.system(size: 11))
                    .foregroundStyle(Tokens.ink3)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .help(path)
                // A smart item's own words ("This one is 4 months old and
                // was never reopened."); the row's reason describes the
                // whole group (final review I4).
                if let reason = DetailText.reason(item, dropping: habit) {
                    Text(reason).auditText()
                        .font(.system(size: 11))
                        .foregroundStyle(Tokens.ink2)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            let used = DetailText.lastUsed(item)
            Text(used).auditText()
                .foregroundStyle(item.lastUsed == nil ? Tokens.ink3 : Tokens.ink2)
                .frame(width: Self.lastUsedWidth, alignment: .leading)
                .help(item.timesOpened == 0 ? DetailText.neverOpenedHelp : "")
            if smart {
                Text(DetailText.timesOpened(item.timesOpened)).auditText()
                    .monospacedDigit()
                    .foregroundStyle(item.timesOpened == nil ? Tokens.ink3 : ink)
                    .frame(width: Self.timesWidth, alignment: .trailing)
            }
            SizeText(text: ByteFormat.string(item.reclaimable, binary: binary), colour: ink)
                .frame(width: Self.freesWidth, alignment: .trailing)
            HStack(spacing: 12) {
                // An all-or-nothing command removes every item anyway.
                if item.canKeep {
                    link("Keep", help: "Never suggest this item again", label: "Keep \(item.name)") {
                        await model.reclaim.keep(item.key)
                    }
                    link("Not now", help: "Hide it for 30 days", label: "Not now: \(item.name)") {
                        await model.reclaim.notNow(item.key)
                    }
                }
            }
            .font(.system(size: 11))
            .frame(width: Self.linksWidth, alignment: .trailing)
        }
        .font(.system(size: 12))
        .padding(.vertical, 9)
        .padding(.horizontal, 14)
        .onHover { inside in
            // Space previews the file under the pointer.
            if inside { model.hoveredPath = item.path } else if model.hoveredPath == item.path { model.hoveredPath = nil }
        }
    }

    @ViewBuilder private func tickBox(_ item: DetailItem, ticked: Bool) -> some View {
        if detail.allOrNothing {
            // The command removes every item or none: no tick boxes.
            Color.clear.frame(width: 14, height: 14)
        } else {
            // The item's name is the box's label (hidden): VoiceOver reads it.
            Toggle(item.name, isOn: Binding(get: { ticked }, set: { _ in model.reclaim.toggle(item.key) }))
                .toggleStyle(.checkbox)
                .labelsHidden()
                .disabled(!state.isTickable(item))
                .help(item.needsAdmin ? DetailText.adminHelp : "")
        }
    }

    /// The header's box: ticks every tickable item, or none; mixed while
    /// some are ticked.
    @ViewBuilder private var tickAllBox: some View {
        let tickable = detail.items.filter(state.isTickable)
        if detail.allOrNothing || tickable.isEmpty {
            Color.clear.frame(width: 14, height: 1)
        } else {
            let sources = tickable.map { item in
                Binding(get: { state.ticked.contains(item.key) },
                        set: { on in if on != state.ticked.contains(item.key) { model.reclaim.toggle(item.key) } })
            }
            Toggle(sources: sources, isOn: \.self) { Text(DetailText.tickAll) }
                .toggleStyle(.checkbox)
                .labelsHidden()
                .help(state.allTicked == .none ? DetailText.tickAll : DetailText.untickAll)
        }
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

    // MARK: - the footer

    private var footer: some View {
        let f = DetailFooter(state: state, binary: binary)
        return HStack(spacing: 10) {
            Text(f.tickedLine).auditText()
                .foregroundStyle(Tokens.ink3)
                .fixedSize()
            if let admin = f.adminLine {
                Text(admin).auditText()
                    .foregroundStyle(Tokens.ink3)
                    .fixedSize()
            }
            Spacer(minLength: 8)
            Text(f.freesLine).auditText()
                .font(.system(size: 15, weight: .semibold))
                .monospacedDigit()
                .foregroundStyle(Tokens.ink)
                .fixedSize()
            Button { Task { await model.act() } } label: {
                Text(f.actionTitle).auditText()
            }
            .buttonStyle(.borderedProminent)
            .disabled(!f.actionEnabled || model.trashing)
            .fixedSize()
        }
        .font(.system(size: 12))
    }
}

/// Over the detail's footer while an app that owns ticked items is open:
/// why the action waits, and a button that asks the app to quit (as the
/// Dock's Quit does; the app may ask to save first).
struct OpenAppsBanner: View {
    let text: String
    let apps: [String]

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: "exclamationmark.triangle.fill")
                .font(.system(size: 12))
                .foregroundStyle(Color(nsColor: .systemOrange))
            Text(text).auditText()
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 8)
            Button { Self.quit(apps) } label: {
                Text(apps.count == 1 ? "Quit \(apps[0])" : "Quit them").auditText()
            }
            .controlSize(.small)
            .help("Asks the app to quit, as the Dock does; it may ask you to save first")
        }
        .padding(.vertical, 8)
        .padding(.horizontal, 12)
        .background(Color(nsColor: .systemOrange).opacity(0.12),
                    in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous)
            .strokeBorder(Color(nsColor: .systemOrange).opacity(0.3), lineWidth: 0.5))
        .accessibilityElement(children: .contain)
    }

    /// Asks each named app to quit (never a force quit).
    static func quit(_ names: [String]) {
        for app in NSWorkspace.shared.runningApplications where names.contains(app.localizedName ?? "") {
            app.terminate()
        }
    }
}
