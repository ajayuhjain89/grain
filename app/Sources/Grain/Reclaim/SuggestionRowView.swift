import SwiftUI
@preconcurrency import GrainFFI

/// What a suggestion row says, apart from its view (tests read it).
struct SuggestionRowText: Equatable {
    let row: SuggestionRow
    var binary = false

    private func format(_ b: UInt64) -> String { ByteFormat.string(b, binary: binary) }

    /// The strongest evidence's claim (`ink2`, 500)…
    var claim: String { row.topEvidence.claim }
    /// …and its source after it: " · Spotlight".
    var source: String { row.topEvidence.source.isEmpty ? "" : " · \(row.topEvidence.source)" }
    /// The whole evidence line.
    var evidence: String { claim + source }

    /// Whether the evidence line shows: not when it says what the reason
    /// already says (a "Couldn't tell" app's "Last used: unknown" under
    /// "Couldn't tell when it was last opened").
    var showsEvidence: Bool {
        let c = claim.lowercased()
        guard !c.isEmpty, c != row.reason.lowercased() else { return false }
        return !(row.couldntTell && c.contains("unknown"))
    }

    /// What VoiceOver reads for the row (its open button): "App caches,
    /// 14 GB, Safe, Sure. Apps rebuild them when needed. Cache folders ·
    /// Caches rule".
    var accessibilityLabel: String {
        var out = "\(row.title), \(size), \(row.safety.tag), \(row.confidence.label). \(row.reason)."
        if showsEvidence { out += " \(evidence)" }
        return out
    }

    /// The row's short note under its title: the reason's first short
    /// clause that isn't the title, else the evidence's claim when short.
    /// None rather than a sentence cut off mid-word: the reason is the
    /// note's tooltip, the detail and what VoiceOver reads.
    var note: String? {
        if let short = SystemDataItem.shortNote(row.reason, besides: row.title, maxWords: 9) { return short }
        if showsEvidence, let short = SystemDataItem.shortNote(claim, besides: row.title, maxWords: 9) { return short }
        return nil
    }

    /// What it frees: the size the row shows.
    var size: String { format(row.reclaimable) }

    /// "61 GB on disk · 58 GB freed", when the two differ.
    var sizeHelp: String? {
        row.onDisk == row.reclaimable ? nil : "\(format(row.onDisk)) on disk · \(format(row.reclaimable)) freed"
    }

    /// "Move to Trash" for a safe row (straight to the confirmation),
    /// "Review" otherwise (the detail view).
    var actionTitle: String { row.safety == .safe ? "Move to Trash" : "Review" }

    /// The rule's id: the part of the row's id before its root.
    var ruleId: String { String(row.id.prefix { $0 != ":" }) }

    /// The icon tile's symbol, by the rule's pack.
    var symbol: String {
        let id = ruleId
        func has(_ p: String) -> Bool { id.hasPrefix(p) }
        if has("xcode") || has("simulators") { return "hammer" }
        if has("docker") { return "shippingbox" }
        if has("apps.") { return "app.dashed" }
        if has("projects") { return "folder" }
        if has("browser") { return "globe" }
        if has("ai") || has("models") { return "cpu" }
        if has("downloads") || has("installers") { return "arrow.down.circle" }
        if has("caches") || has("devtools") || has("packages") { return "archivebox" }
        if has("logs") { return "doc.text" }
        return "sparkles"
    }
}

/// One suggestion (design 2026-11-18, option B, refined): a plain 15 pt
/// `ink3` icon; the title (13 pt medium) over the reason (12 pt `ink3`, one
/// line, the whole reason on hover); a slot with the confidence word when
/// Grain isn't sure ("Fairly sure", "Not sure"), or the action while the row
/// is hovered or the action has focus; the size (13 pt medium, its on-disk
/// size on hover); and a chevron. No lines between rows: a hovered row
/// takes the `hover` fill. The action is always in the accessibility tree;
/// a hidden one takes no clicks. The group heading says safe or review;
/// the evidence is in the detail's inspector. A click anywhere but the
/// action opens it.
struct SuggestionRowView: View {
    let row: SuggestionRow
    var binary = false
    /// Open the detail view.
    let open: () -> Void
    /// The action button: "Move to Trash" opens the detail and asks to move
    /// it at once; "Review" opens the detail.
    let act: () -> Void
    /// "Fairly sure" is said once by the group (Spotlight is off, so it is
    /// every row's): the row shows only "Not sure".
    var groupSaysFairlySure = false
    @State private var hovered = false
    @FocusState private var actionFocused: Bool
    /// With VoiceOver on the action always shows: its cursor sets neither
    /// hover nor focus.
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver

    /// The slot's width: the small "Move to Trash" button's.
    static let actionWidth: CGFloat = 104

    var body: some View {
        let text = SuggestionRowText(row: row, binary: binary)
        let showAction = hovered || actionFocused || voiceOver
        HStack(spacing: 12) {
            // A press anywhere but the action opens the row, never more
            // (a VoiceOver press too: the action is an element of its own).
            Button(action: open) {
                lead(text)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            // On macOS the label is the button's AXDescription (System
            // Events `description`). No hint: it would become AXHelp and
            // replace the children's tooltips (final review M1).
            .accessibilityLabel(text.accessibilityLabel)
            .accessibilityIdentifier(row.id)
            ZStack(alignment: .trailing) {
                // The slot itself opens the row, like the rest of it; only
                // the shown action acts.
                Color.clear
                    .contentShape(Rectangle())
                    .onTapGesture(perform: open)
                    .accessibilityHidden(true)
                if let word = row.confidence.rowWord, !(groupSaysFairlySure && row.confidence == .medium) {
                    Text(word).auditText()
                        .font(.system(size: 11))
                        .foregroundStyle(Tokens.ink3)
                        .fixedSize()
                        .opacity(showAction ? 0 : 1)
                        .allowsHitTesting(false)
                        .help(row.confidence.help)
                        // VoiceOver reads it in the row's label already.
                        .accessibilityHidden(true)
                }
                Button(action: act) {
                    Text(text.actionTitle).auditText()
                }
                .controlSize(.small)
                .fixedSize()
                .focused($actionFocused)
                // Not 0: a fully clear view can drop out of the
                // accessibility tree; 0.001 is invisible but stays in it.
                .opacity(showAction ? 1 : 0.001)
                .allowsHitTesting(showAction)
                .accessibilityLabel("\(text.actionTitle): \(row.title)")
            }
            .frame(width: Self.actionWidth, height: 24, alignment: .trailing)
            Button(action: open) {
                HStack(spacing: 12) {
                    SizeText(text: text.size)
                        .frame(width: 64, alignment: .trailing)
                        .help(text.sizeHelp ?? "")
                    Image(systemName: "chevron.right")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(Tokens.ink3)
                        .frame(width: 8)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityHidden(true)
        }
        .padding(.vertical, 9)
        .padding(.leading, 12)
        .padding(.trailing, 16)
        .background(hovered ? Tokens.hover : Color.clear)
        .onHover { hovered = $0 }
        .onDisappear { hovered = false }
        .animation(Motion.reduceMotion ? Motion.reduced : Motion.snap, value: showAction)
    }

    private func lead(_ text: SuggestionRowText) -> some View {
        HStack(spacing: 12) {
            ItemIconView(id: row.id, name: row.title, size: 32)
            VStack(alignment: .leading, spacing: 2) {
                Text(row.title).auditText(allowsTruncation: true)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(Tokens.ink)
                    .lineLimit(1)
                if let note = text.note {
                    Text(note).auditText(allowsTruncation: true)
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink3)
                        .lineLimit(1)
                        .help(row.reason)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}
