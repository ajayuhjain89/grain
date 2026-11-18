import AppKit
import SwiftUI
@preconcurrency import GrainFFI

/// The three numbers of a reclaim header (three-numbers option A, spec
/// §5.2): one headline, always what removing frees; on-disk beside it only
/// when it differs; purgeable and the Trash in pills of their own, never
/// added to the headline.
struct ReclaimNumbers: Equatable {
    var totals: TotalsRec
    /// What macOS frees by itself.
    var purgeable: UInt64 = 0
    /// The size of `~/.Trash`.
    var inTrash: UInt64 = 0
    var binary = false

    private func format(_ bytes: UInt64) -> String { ByteFormat.string(bytes, binary: binary) }

    static let label = "You could free"

    /// "58 GB": reclaimable, nothing else.
    var headline: String { format(totals.reclaimable) }

    /// "of 61 GB on disk · 3 GB is shared with other files", only when the
    /// on-disk size differs.
    var onDiskLine: String? {
        guard totals.onDisk != totals.reclaimable else { return nil }
        let shared = totals.onDisk.saturatingSubtract(totals.reclaimable)
        guard shared > 0 else { return "of \(format(totals.onDisk)) on disk" }
        return "of \(format(totals.onDisk)) on disk · \(format(shared)) is shared with other files"
    }

    /// "Also 4.0 GB purgeable · macOS frees it by itself"; none at zero.
    var purgeablePill: String? {
        purgeable == 0 ? nil : "Also \(format(purgeable)) purgeable · macOS frees it by itself"
    }

    /// "6.2 GB in the Trash · empty it to free the space"; none when the
    /// Trash is empty.
    var trashPill: String? {
        inTrash == 0 ? nil : "\(format(inTrash)) in the Trash · empty it to free the space"
    }

    // MARK: the compact style (Suggestions, design 2026-11-18)

    /// "of 61 GB on disk", only when the on-disk size differs.
    var onDiskShort: String? {
        totals.onDisk == totals.reclaimable ? nil : "of \(format(totals.onDisk)) on disk"
    }

    /// "3.0 GB is shared with other files": the short line's tooltip.
    var sharedHelp: String? {
        let shared = totals.onDisk.saturatingSubtract(totals.reclaimable)
        return shared == 0 ? nil : "\(format(shared)) is shared with other files"
    }

    /// "Also 4.0 GB purgeable · 6.2 GB in the Trash": one quiet line for
    /// both pills, either part alone; none when both are zero.
    var quietLine: String? {
        var parts: [String] = []
        if purgeable > 0 { parts.append("\(format(purgeable)) purgeable") }
        if inTrash > 0 { parts.append("\(format(inTrash)) in the Trash") }
        return parts.isEmpty ? nil : "Also " + parts.joined(separator: " · ")
    }

    /// The quiet line's tooltip: what the pills explained.
    var quietHelp: String {
        var parts: [String] = []
        if purgeable > 0 { parts.append("macOS frees purgeable space by itself.") }
        if inTrash > 0 { parts.append("Empty the Trash to free its space.") }
        return parts.joined(separator: " ")
    }
}

/// The header of Suggestions and Junk files (mockup `three-numbers.html`,
/// A): "You could free" in 12 pt `ink2`, the number in 30 pt semibold
/// tabular with the on-disk line beside it in 12 pt `ink3`, then the
/// primary action and, apart from it, the grey purgeable and Trash pills.
struct ReclaimHeader<Action: View>: View {
    /// `.pills`: the three-numbers layout (Junk files). `.compact`: the
    /// number, a short on-disk line and one quiet line for purgeable and the
    /// Trash; the action is drawn elsewhere (Suggestions, design 2026-11-18).
    enum Style { case pills, compact }

    let numbers: ReclaimNumbers
    var style: Style = .pills
    @ViewBuilder let action: () -> Action
    /// "Show Trash": opens `~/.Trash` in Finder.
    var showTrash: @MainActor () -> Void = { ReclaimHeaderActions.showTrash() }

    init(numbers: ReclaimNumbers, style: Style = .pills, @ViewBuilder action: @escaping () -> Action,
         showTrash: @escaping @MainActor () -> Void = { ReclaimHeaderActions.showTrash() }) {
        self.numbers = numbers
        self.style = style
        self.action = action
        self.showTrash = showTrash
    }

    var body: some View {
        switch style {
        case .pills: pills
        case .compact: compact
        }
    }

    private var compact: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(ReclaimNumbers.label).auditText()
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink2)
            ViewThatFits(in: .horizontal) {
                HStack(alignment: .firstTextBaseline, spacing: 10) {
                    headline
                    onDiskShort
                }
                VStack(alignment: .leading, spacing: 2) {
                    headline
                    onDiskShort
                }
            }
            if numbers.quietLine != nil {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 8) { quiet; showTrashLink }
                    VStack(alignment: .leading, spacing: 4) { quiet; showTrashLink }
                }
                .padding(.top, 4)
            }
        }
    }

    @ViewBuilder private var onDiskShort: some View {
        if let line = numbers.onDiskShort {
            let text = Text(line).auditText()
                .font(.system(size: 12))
                .monospacedDigit()
                .foregroundStyle(Tokens.ink3)
                .fixedSize(horizontal: false, vertical: true)
            if let help = numbers.sharedHelp { text.help(help) } else { text }
        }
    }

    @ViewBuilder private var quiet: some View {
        if let line = numbers.quietLine {
            Text(line).auditText()
                .font(.system(size: 12))
                .monospacedDigit()
                .foregroundStyle(Tokens.ink3)
                .fixedSize(horizontal: false, vertical: true)
                .help(numbers.quietHelp)
        }
    }

    @ViewBuilder private var showTrashLink: some View {
        if numbers.inTrash > 0 {
            Button(action: showTrash) {
                Text("Show Trash").auditText()
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(Tokens.accent)
            }
            .buttonStyle(.plain)
            .help("Open the Trash in Finder")
        }
    }

    private var pills: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(ReclaimNumbers.label).auditText()
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink2)
            ViewThatFits(in: .horizontal) {
                HStack(alignment: .firstTextBaseline, spacing: 10) {
                    headline
                    onDisk
                }
                VStack(alignment: .leading, spacing: 2) {
                    headline
                    onDisk
                }
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) {
                    action()
                    Spacer(minLength: 8)
                    purgeable
                }
                VStack(alignment: .leading, spacing: 8) {
                    action()
                    purgeable
                }
            }
            .padding(.top, 10)
            if numbers.trashPill != nil {
                HStack {
                    Spacer(minLength: 0)
                    trash
                }
                .padding(.top, 6)
            }
        }
    }

    private var headline: some View {
        Text(numbers.headline).auditText()
            .font(.system(size: 30, weight: .semibold))
            .monospacedDigit()
            .tracking(-0.3)
            .foregroundStyle(Tokens.ink)
            .fixedSize()
    }

    @ViewBuilder private var onDisk: some View {
        if let line = numbers.onDiskLine {
            Text(line).auditText()
                .font(.system(size: 12))
                .monospacedDigit()
                .foregroundStyle(Tokens.ink3)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    @ViewBuilder private var purgeable: some View {
        if let text = numbers.purgeablePill {
            ReclaimPill(symbol: "circle.dashed", text: text)
        }
    }

    @ViewBuilder private var trash: some View {
        if let text = numbers.trashPill {
            ReclaimPill(symbol: "trash", text: text) {
                Button(action: showTrash) {
                    Text("Show Trash").auditText()
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(Tokens.accent)
                }
                .buttonStyle(.plain)
                .help("Open the Trash in Finder")
            }
        }
    }
}

/// What the header's links do.
enum ReclaimHeaderActions {
    /// Opens the Trash in Finder (Grain never empties it).
    @MainActor static func showTrash() {
        let trash = FileManager.default.homeDirectoryForCurrentUser.appending(path: ".Trash", directoryHint: .isDirectory)
        NSWorkspace.shared.open(trash)
    }
}

/// A grey pill (mockup `.pill`): 12 pt `ink2` on `hover`, radius 7,
/// padding 4 / 9, its icon 6 pt before the text, and an optional link.
struct ReclaimPill<Trailing: View>: View {
    let symbol: String
    let text: String
    @ViewBuilder var trailing: () -> Trailing

    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: symbol)
                .font(.system(size: 11))
                .foregroundStyle(Tokens.ink3)
            Text(text).auditText()
                .font(.system(size: 12))
                .monospacedDigit()
                .foregroundStyle(Tokens.ink2)
                .fixedSize()
            trailing()
        }
        .padding(.vertical, 4)
        .padding(.horizontal, 9)
        .background(Tokens.hover, in: RoundedRectangle(cornerRadius: 7))
        .accessibilityElement(children: .combine)
    }
}

extension ReclaimPill where Trailing == EmptyView {
    init(symbol: String, text: String) {
        self.init(symbol: symbol, text: text) { EmptyView() }
    }
}
