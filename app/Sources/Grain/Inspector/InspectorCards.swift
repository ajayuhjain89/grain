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

    var body: some View {
        let style = Self.style
        let stays = used - frees
        let arcs = Ring.arcs([Ring.Share(key: 0, bytes: stays), Ring.Share(key: 1, bytes: frees)],
                             total: max(capacity, 1), style: style)
        VStack(alignment: .leading, spacing: 12) {
            Text(title).auditText()
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(Tokens.ink)
                .accessibilityAddTraits(.isHeader)
            HStack(spacing: 14) {
                ZStack {
                    Circle().stroke(Tokens.line, lineWidth: style.lineWidth)
                    ForEach(arcs) { arc in
                        Circle()
                            .trim(from: arc.start, to: arc.start + max(arc.length, 0.0005))
                            .stroke(arc.key == 1 ? AnyShapeStyle(SafetyTint.gradient(.safe, scheme))
                                        : AnyShapeStyle(Tokens.ink3.opacity(scheme == .dark ? 0.55 : 0.35)),
                                    style: StrokeStyle(lineWidth: style.lineWidth, lineCap: .butt))
                            .rotationEffect(.degrees(-90))
                    }
                    VStack(spacing: 0) {
                        Text(percent(freeAfter)).auditText()
                            .font(.system(size: 15, weight: .semibold))
                            .monospacedDigit()
                            .foregroundStyle(Tokens.ink)
                        Text("free").auditText()
                            .font(.system(size: 10))
                            .foregroundStyle(Tokens.ink3)
                    }
                }
                .frame(width: style.radius * 2, height: style.radius * 2)
                .frame(width: style.size, height: style.size)
                .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 8) {
                    line(dot: AnyShapeStyle(Tokens.line2), title: "Free now", value: free)
                    line(dot: AnyShapeStyle(SafetyTint.color(.safe, scheme)), title: "Freed", value: frees,
                         prefix: "+")
                    Rectangle().fill(Tokens.line).frame(height: 0.5)
                    HStack(alignment: .firstTextBaseline) {
                        Text("Free after").auditText()
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(Tokens.ink)
                            .fixedSize()
                        Spacer(minLength: 6)
                        SizeText(text: format(freeAfter), size: 15)
                    }
                }
            }
            .padding(12)
            .background(Tokens.hover, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(Tokens.line, lineWidth: 0.5))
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

    private func line(dot: AnyShapeStyle, title: String, value: UInt64, prefix: String = "") -> some View {
        HStack(spacing: 7) {
            Circle().fill(dot).frame(width: 7, height: 7)
            Text(title).auditText()
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink2)
                .fixedSize()
            Spacer(minLength: 6)
            Text(prefix + format(value)).auditText()
                .font(.system(size: 12, weight: .semibold))
                .monospacedDigit()
                .foregroundStyle(Tokens.ink)
                .fixedSize()
        }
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
