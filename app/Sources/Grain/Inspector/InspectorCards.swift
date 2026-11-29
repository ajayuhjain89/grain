import SwiftUI
@preconcurrency import GrainFFI

// Inspector cards that use the panel's room for what the page can't show
// (design 2026-11-20, follow-up "use the vacant space"): the disk after a
// cleanup, and on the map the ways to free space.

/// "After this cleanup": a ring of the disk (what stays used in grey, what
/// this page frees in green, the free space as the track), free space now
/// and after.
struct AfterCleanupCard: View {
    let capacity: UInt64
    let free: UInt64
    /// What this page's cleanup frees.
    let freeing: UInt64
    var title = "After this cleanup"
    var binary = false
    @Environment(\.colorScheme) private var scheme

    static let style = Ring.Style(size: 74, radius: 30, lineWidth: 10, gap: 2)

    var used: UInt64 { capacity > free ? capacity - free : 0 }
    var frees: UInt64 { min(freeing, used) }
    var freeAfter: UInt64 { free.saturatingAdd(frees) }

    // Option A (2026-11-29): the disk as one bar (what stays, what this frees,
    // what is free already) over plain rows; no second ring on the page.
    var body: some View {
        let theme: ThemeID = scheme == .dark ? .dark : .light
        let stays = used - frees
        VStack(alignment: .leading, spacing: 0) {
            Text(title).auditText()
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(Tokens.ink)
                .accessibilityAddTraits(.isHeader)
                .padding(.bottom, 8)
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Text(format(freeAfter)).auditText()
                    .font(.system(size: 20, weight: .semibold))
                    .monospacedDigit()
                    .tracking(-0.4)
                    .foregroundStyle(Tokens.ink)
                    .fixedSize()
                Text("free, \(percent(freeAfter)) of the disk").auditText()
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink3)
                    .lineLimit(1)
            }
            PanelBar(parts: [({ var c = Tokens.rgba(.ink3, theme: theme); c.a = 0.45; return c }(), stays),
                             (Palette.chartSafety(.safe, theme: theme), frees),
                             (Tokens.rgba(.line2, theme: theme), free)])
                .padding(.top, 10)
                .padding(.bottom, 6)
            PanelRow(title: "Free now", value: format(free), first: true)
            PanelRow(title: "This frees", value: "+" + format(frees))
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(title): \(format(free)) free now, \(format(freeAfter)) free after, of "
            + format(capacity))
    }

    private func format(_ b: UInt64) -> String { ByteFormat.string(b, binary: binary) }

    private func percent(_ b: UInt64) -> String {
        guard capacity > 0 else { return "0%" }
        return "\(Int((Double(b) / Double(capacity) * 100).rounded()))%"
    }
}

/// A way to free space, on the map's inspector: its sidebar symbol, name,
/// what it frees and a chevron; a click opens it.
struct FreeUpRow: Identifiable {
    var id: String { title }
    let title: String
    let symbol: String
    let value: String?
    let open: () -> Void
}

/// "Free up space" on the map's inspector: Suggestions, Junk files and
/// Duplicates with what each frees, one click from here.
struct FreeUpCard: View {
    let rows: [FreeUpRow]

    static let title = "Free up space"

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(Self.title).auditText()
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(Tokens.ink)
                .accessibilityAddTraits(.isHeader)
            VStack(spacing: 0) {
                ForEach(Array(rows.enumerated()), id: \.element.id) { i, row in
                    if i > 0 { Rectangle().fill(Tokens.line).frame(height: 0.5).padding(.leading, 40) }
                    Button(action: row.open) {
                        HStack(spacing: 10) {
                            Image(systemName: row.symbol)
                                .font(.system(size: 13, weight: .medium))
                                .foregroundStyle(Tokens.accent)
                                .frame(width: 18)
                            Text(row.title).auditText()
                                .font(.system(size: 13))
                                .foregroundStyle(Tokens.ink)
                            Spacer(minLength: 6)
                            if let value = row.value {
                                SizeText(text: value)
                            }
                            Image(systemName: "chevron.right")
                                .font(.system(size: 9, weight: .semibold))
                                .foregroundStyle(Tokens.ink3)
                        }
                        .frame(minHeight: 22)
                        .padding(.vertical, 8)
                        .padding(.horizontal, 12)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(row.value.map { "\(row.title), \($0)" } ?? row.title)
                }
            }
            .background(Tokens.hover, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Tokens.line, lineWidth: 0.5))
        }
    }
}
