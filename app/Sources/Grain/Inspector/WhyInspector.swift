import SwiftUI
@preconcurrency import GrainFFI

/// The detail view's inspector (mockup `suggestion-detail.html`, A; spec
/// §5.2): "Why Grain suggests this" with the evidence (✓ reliable, ?
/// missing, the source right-aligned in `ink3`), "If you remove it",
/// "Stays", "Comes back" (with the command in a mono box) and the rule
/// with a link to Settings › Cleanup.
struct WhyInspector: View {
    let detail: SuggestionDetail
    /// "turn off in Settings › Cleanup".
    var openSettings: () -> Void = {}

    static let title = "Why Grain suggests this"

    /// "Comes back": what it says, and the command when there is one.
    static func comesBack(_ c: ComesBackRec) -> (String, String?) {
        switch c {
        case .automatically: ("Automatically", nil)
        case let .byCommand(command): ("By command, when needed", command)
        case .no: ("No", nil)
        }
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                Text(Self.title).auditText()
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(Tokens.ink)
                InspectorHeading("Evidence")
                VStack(alignment: .leading, spacing: 6) {
                    ForEach(Array(detail.evidence.enumerated()), id: \.offset) { _, e in
                        // The source goes under the claim: beside it, a long
                        // source squeezed the claim until it broke mid-word.
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            Text(e.reliable ? "✓" : "?").auditText()
                                .foregroundStyle(e.reliable ? Tokens.ok : Tokens.ink3)
                            VStack(alignment: .leading, spacing: 1) {
                                Text(e.claim).auditText()
                                    .foregroundStyle(e.reliable ? Tokens.ink : Tokens.ink3)
                                    .fixedSize(horizontal: false, vertical: true)
                                if !e.source.isEmpty {
                                    Text(e.source).auditText()
                                        .font(.system(size: 11))
                                        .foregroundStyle(Tokens.ink3)
                                        .fixedSize(horizontal: false, vertical: true)
                                }
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                        }
                        .font(.system(size: 12))
                        .accessibilityElement(children: .combine)
                    }
                }
                InspectorHeading("If you remove it")
                paragraph(detail.consequence)
                if let stays = detail.stays, !stays.isEmpty {
                    InspectorHeading("Stays")
                    paragraph(stays)
                }
                InspectorHeading("Comes back")
                let (back, command) = Self.comesBack(detail.comesBack)
                paragraph(back)
                if let command {
                    Text(command).auditText()
                        .font(.system(size: 11, design: .monospaced))
                        .foregroundStyle(Tokens.ink)
                        .textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.vertical, 6)
                        .padding(.horizontal, 8)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(Tokens.hover, in: RoundedRectangle(cornerRadius: 6))
                        .padding(.top, 6)
                }
                InspectorHeading("Rule")
                VStack(alignment: .leading, spacing: 2) {
                    Text("\(detail.ruleTitle) (\(detail.row.safety.tag))").auditText()
                        .foregroundStyle(Tokens.ink3)
                    Button(action: openSettings) {
                        Text("turn off in Settings › Cleanup").auditText()
                            .foregroundStyle(Tokens.accent)
                    }
                    .buttonStyle(.plain)
                }
                .font(.system(size: 12))
            }
            .padding(EdgeInsets(top: 26, leading: 26, bottom: 30, trailing: 26))
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Inspector")
    }

    private func paragraph(_ text: String) -> some View {
        Text(text).auditText()
            .font(.system(size: 12))
            .lineSpacing(2)
            .foregroundStyle(Tokens.ink)
            .fixedSize(horizontal: false, vertical: true)
    }
}
