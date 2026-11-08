import SwiftUI

/// What the confirmation asks about: a trash of `bytes` and its items.
struct TrashConfirmation: Identifiable, Equatable {
    let id = UUID()
    let bytes: UInt64
    let names: [String]
    var binary = false
    /// The size the block or row asked from showed, when the trash moves
    /// well more (a folder seen in a scope).
    var shown: UInt64?

    /// "Move 121 GB to the Trash?"
    var title: String { "Move \(ByteFormat.string(bytes, binary: binary)) to the Trash?" }

    /// Up to three names, then "…".
    var itemsLine: String {
        let shown = names.prefix(3).joined(separator: ", ")
        return names.count > 3 ? "\(shown), …" : shown
    }

    /// "Shown here as 80 MB: the whole folder moves." when the block or
    /// row showed less than what moves.
    var shownLine: String? {
        shown.map { "Shown here as \(ByteFormat.string($0, binary: binary)): the whole folder moves." }
    }

    static let note = "You can put everything back from Cleanup history."

    static func == (a: TrashConfirmation, b: TrashConfirmation) -> Bool { a.id == b.id }
}

/// The confirmation before a big trash (design §32, mockup `.csheet`): a
/// 420 pt card on `pop`, radius 16, padding 24; a 52 pt `hover` circle with
/// a 24 pt `trash` in `ink2`; the title in 16 pt semibold; the items in
/// 12 pt `ink2`; the note in 11 pt `ink3`; Cancel and the focused, default
/// "Move to Trash", 10 pt apart, equal widths. It sits over a veil in the
/// content area, so toasts still show above it.
struct ConfirmSheet: View {
    let confirmation: TrashConfirmation
    let answer: (Bool) -> Void
    @FocusState private var moveFocused: Bool

    var body: some View {
        ZStack(alignment: .top) {
            Color.black.opacity(0.24)
                .ignoresSafeArea()
                .contentShape(Rectangle())
                .onTapGesture { answer(false) }
                .accessibilityHidden(true)
            card
                .padding(.top, 150)
        }
    }

    private var card: some View {
        VStack(spacing: 0) {
            Image(systemName: "trash")
                .symbolRenderingMode(.hierarchical)
                .font(.system(size: 24))
                .foregroundStyle(Tokens.ink2)
                .frame(width: 52, height: 52)
                .background(Tokens.hover, in: Circle())
                .padding(.bottom, 14)
            Text(confirmation.title).auditText()
                .font(.system(size: 16, weight: .semibold))
                .monospacedDigit()
                .foregroundStyle(Tokens.ink)
                .multilineTextAlignment(.center)
            if !confirmation.names.isEmpty {
                Text(confirmation.itemsLine).auditText()
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink2)
                    .multilineTextAlignment(.center)
                    .lineLimit(2)
                    .padding(.top, 6)
            }
            if let line = confirmation.shownLine {
                Text(line).auditText()
                    .font(.system(size: 12, weight: .medium))
                    .monospacedDigit()
                    .foregroundStyle(Tokens.ink)
                    .multilineTextAlignment(.center)
                    .padding(.top, 6)
            }
            Text(TrashConfirmation.note).auditText()
                .font(.system(size: 11))
                .foregroundStyle(Tokens.ink3)
                .multilineTextAlignment(.center)
                .padding(.top, 10)
            HStack(spacing: 10) {
                Button { answer(false) } label: {
                    Text("Cancel").auditText().frame(maxWidth: .infinity)
                }
                .controlSize(.large)
                .keyboardShortcut(.cancelAction)
                Button { answer(true) } label: {
                    Text("Move to Trash").auditText().frame(maxWidth: .infinity)
                }
                .controlSize(.large)
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.defaultAction)
                .focused($moveFocused)
            }
            .padding(.top, 20)
        }
        .padding(24)
        .frame(width: 420)
        .background(Tokens.pop.opacity(0.94), in: RoundedRectangle(cornerRadius: 16))
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 16))
        .overlay(RoundedRectangle(cornerRadius: 16).strokeBorder(Tokens.line2, lineWidth: 0.5))
        .shadow(color: .black.opacity(0.3), radius: 40, y: 30)
        .onAppear { moveFocused = true }
        .accessibilityElement(children: .contain)
        .accessibilityAddTraits(.isModal)
    }
}
