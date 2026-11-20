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
    /// A reclaim screen's trash (`TrashAsk`): what it frees, its size on
    /// disk, the rules' "Stays" lines and what was left out.
    var frees: UInt64?
    var onDisk: UInt64?
    var stays: [String] = []
    var leftOut: String?

    private func format(_ b: UInt64) -> String { ByteFormat.string(b, binary: binary) }

    /// "Move 121 GB to the Trash?"; from a reclaim screen, "Move 6 items to
    /// the Trash?" (its sizes follow in rows).
    var title: String {
        guard frees != nil else { return "Move \(format(bytes)) to the Trash?" }
        return names.count == 1 ? "Move \(names[0]) to the Trash?" : "Move \(names.count) items to the Trash?"
    }

    /// "Frees" and its size, bold.
    var freesText: String? { frees.map(format) }

    /// "Size on disk", only when it differs from what is freed.
    var onDiskText: String? {
        guard let frees, let onDisk, onDisk != frees else { return nil }
        return format(onDisk)
    }

    /// "2 GB is shared with files that stay, so it isn't freed."
    var sharedLine: String? {
        guard let frees, let onDisk, onDisk > frees else { return nil }
        return "\(format(onDisk - frees)) is shared with files that stay, so it isn't freed."
    }

    /// "Stays: Homebrew and your packages", one per rule.
    var staysLines: [String] { stays.map { "Stays: \($0)" } }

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

    /// Return answers "Move to Trash" (the map's trash, design §32). Not
    /// for a reclaim screen's trash (`frees` set): there a press that
    /// reached the sheet by accident (a VoiceOver press on a row, ⌘⌫) must
    /// not be one Return away from trashing; Cancel has the focus.
    var returnMoves: Bool { frees == nil }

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
    /// The trash running after "Move to Trash": its progress line and Stop
    /// replace the buttons.
    var progress: TrashProgress?
    let answer: (Bool) -> Void
    @FocusState private var moveFocused: Bool

    var body: some View {
        ZStack(alignment: .top) {
            Color.black.opacity(0.24)
                .ignoresSafeArea()
                .contentShape(Rectangle())
                .onTapGesture { if progress == nil { answer(false) } }
                .accessibilityHidden(true)
            card
                .padding(.top, 150)
        }
    }

    private var card: some View {
        VStack(spacing: 0) {
            // The reclaim pages' tile language (design 2026-11-20).
            SymbolTile(symbol: "trash.fill", fill: AnyShapeStyle(Tokens.accent.gradient), size: 52)
                .shadow(color: Tokens.accent.opacity(0.35), radius: 8, y: 4)
                .padding(.bottom, 14)
            Text(confirmation.title).auditText()
                .font(.system(size: 17, weight: .semibold))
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
            if let frees = confirmation.freesText {
                numbers(frees)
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
            if let progress, progress.total > 1 {
                running(progress)
            } else {
                buttons
                    .disabled(progress != nil)
            }
        }
        .padding(26)
        .frame(width: 420)
        .background(Tokens.pop.opacity(0.94), in: RoundedRectangle(cornerRadius: 20, style: .continuous))
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 20, style: .continuous).strokeBorder(Tokens.line2, lineWidth: 0.5))
        .shadow(color: .black.opacity(0.3), radius: 40, y: 30)
        .onAppear { moveFocused = confirmation.returnMoves }
        .accessibilityElement(children: .contain)
        .accessibilityAddTraits(.isModal)
    }

    /// "Frees" (bold), "Size on disk" and the shared line when they differ,
    /// the "Stays" lines, and what was left out (three-numbers option A).
    private func numbers(_ frees: String) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(alignment: .firstTextBaseline) {
                Text("Frees").auditText().foregroundStyle(Tokens.ink2)
                Spacer()
                Text(frees).auditText()
                    .font(.system(size: 17, weight: .semibold))
                    .monospacedDigit()
                    .foregroundStyle(Tokens.ink)
            }
            if let onDisk = confirmation.onDiskText {
                HStack {
                    Text("Size on disk").auditText().foregroundStyle(Tokens.ink2)
                    Spacer()
                    Text(onDisk).auditText().monospacedDigit().foregroundStyle(Tokens.ink2)
                }
            }
            if let shared = confirmation.sharedLine {
                Text(shared).auditText()
                    .foregroundStyle(Tokens.ink3)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.top, 3)
            }
            ForEach(confirmation.staysLines, id: \.self) { line in
                Text(line).auditText()
                    .foregroundStyle(Tokens.ink2)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.top, 3)
            }
            if let leftOut = confirmation.leftOut {
                Text(leftOut).auditText()
                    .foregroundStyle(Tokens.ink3)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.top, 3)
            }
        }
        .font(.system(size: 12))
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(12)
        .background(Tokens.hover, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Tokens.line, lineWidth: 0.5))
        .padding(.top, 14)
    }

    /// While it runs: "Moving 3 of 8…" and Stop.
    private func running(_ progress: TrashProgress) -> some View {
        HStack(spacing: 10) {
            ProgressView()
                .controlSize(.small)
            Text(progress.line).auditText()
                .font(.system(size: 12))
                .monospacedDigit()
                .foregroundStyle(Tokens.ink2)
            Spacer()
            Button { answer(false) } label: {
                Text("Stop").auditText()
            }
            .controlSize(.large)
            .keyboardShortcut(.cancelAction)
            .disabled(progress.stopping)
        }
        .padding(.top, 20)
    }

    private var buttons: some View {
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
            .keyboardShortcut(confirmation.returnMoves ? .defaultAction : nil)
            .focused($moveFocused)
        }
        .padding(.top, 20)
    }
}
