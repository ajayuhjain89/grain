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

/// One suggestion (mockup `confidence-on-rows.html`, C): a 34 pt icon
/// tile; the title (13 pt semibold), the reason (12 pt `ink3`) and the
/// evidence line (11 pt `ink3`, the claim in `ink2` 500 · its source);
/// the confidence dots and the safety tag; the size (15 pt semibold, its
/// on-disk size on hover); and the action. A click anywhere but the action
/// opens it.
struct SuggestionRowView: View {
    let row: SuggestionRow
    var binary = false
    /// Open the detail view.
    let open: () -> Void
    /// The action button: "Move to Trash" opens the detail and asks to move
    /// it at once; "Review" opens the detail.
    let act: () -> Void

    var body: some View {
        let text = SuggestionRowText(row: row, binary: binary)
        HStack(spacing: 12) {
            // A press anywhere but the action opens the row, never more
            // (a VoiceOver press too: the action is an element of its own).
            Button(action: open) {
                summary(text)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            // On macOS the label is the button's AXDescription (System
            // Events `description`). No hint: it would become AXHelp and
            // replace the children's tooltips (final review M1).
            .accessibilityLabel(text.accessibilityLabel)
            .accessibilityIdentifier(row.id)
            Button(action: act) {
                Text(text.actionTitle).auditText()
                    .frame(minWidth: 92)
            }
            .controlSize(.regular)
            .fixedSize()
            .accessibilityLabel("\(text.actionTitle): \(row.title)")
        }
        .padding(.vertical, 12)
        .overlay(alignment: .bottom) {
            Rectangle().fill(Tokens.line).frame(height: 0.5)
        }
    }

    private func summary(_ text: SuggestionRowText) -> some View {
        HStack(spacing: 12) {
            Image(systemName: text.symbol)
                .symbolRenderingMode(.hierarchical)
                .font(.system(size: 16))
                .foregroundStyle(Tokens.ink2)
                .frame(width: 34, height: 34)
                .background(Tokens.hover, in: RoundedRectangle(cornerRadius: 9))
            VStack(alignment: .leading, spacing: 2) {
                Text(row.title).auditText()
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(Tokens.ink)
                    .fixedSize(horizontal: false, vertical: true)
                Text(row.reason).auditText()
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink3)
                    .fixedSize(horizontal: false, vertical: true)
                if text.showsEvidence {
                    HStack(spacing: 0) {
                        Text(text.claim).auditText(allowsTruncation: true)
                            .fontWeight(.medium)
                            .foregroundStyle(Tokens.ink2)
                            .layoutPriority(1)
                        if !text.source.isEmpty {
                            Text(text.source).auditText(allowsTruncation: true)
                                .foregroundStyle(Tokens.ink3)
                        }
                    }
                    .font(.system(size: 11))
                    .lineLimit(1)
                    // One element, so its tooltip reaches the row's AXHelp
                    // once, not once per Text (hand check 2026-11-15).
                    .accessibilityElement(children: .combine)
                    .help(text.evidence)
                    .padding(.top, 1)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            HStack(spacing: 6) {
                ConfidenceDots(confidence: row.confidence)
                SafetyTag(text: row.safety.tag, safety: row.safety.grain)
            }
            .fixedSize()
            .frame(width: 84, alignment: .trailing)
            Text(text.size).auditText()
                .font(.system(size: 15, weight: .semibold))
                .monospacedDigit()
                .foregroundStyle(Tokens.ink)
                .lineLimit(1)
                .fixedSize()
                .frame(minWidth: 64, alignment: .trailing)
                .help(text.sizeHelp ?? "")
        }
    }
}
