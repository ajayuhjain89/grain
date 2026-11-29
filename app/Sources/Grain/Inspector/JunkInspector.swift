import SwiftUI
@preconcurrency import GrainFFI

/// Junk files' inspector (mockup `refinedInsp` "junk"): a donut of the
/// selected safe and review rules over all the junk (what isn't selected
/// stays the bare track), the selection in its centre labelled "selected",
/// and what counts as junk.
struct JunkInspector: View {
    let model: JunkModel
    var binary = false

    static let about = "Junk is data that exists only to make things faster, or is left over from something you no "
        + "longer have. Every finding comes from a rule you can read and turn off in Settings › Cleanup."

    private func format(_ b: UInt64) -> String { ByteFormat.string(b, binary: binary) }

    /// The rules with their tier's safety and whether they are selected.
    struct Share: Equatable {
        var title: String
        var bytes: UInt64
        var safety: GrainSafety
        var selected: Bool
    }

    static func shares(_ model: JunkModel) -> [Share] {
        model.groups.flatMap { g in
            g.rules.map { Share(title: $0.title, bytes: $0.totals.reclaimable, safety: g.tier.safety,
                                selected: model.isTicked($0)) }
        }
    }

    /// Selected safe, selected review, and not selected (the rules' sums).
    static func split(_ shares: [Share]) -> (safe: UInt64, review: UInt64, off: UInt64) {
        var out: (safe: UInt64, review: UInt64, off: UInt64) = (0, 0, 0)
        for s in shares {
            if !s.selected { out.off = out.off.saturatingAdd(s.bytes) } else if s.safety == .safe {
                out.safe = out.safe.saturatingAdd(s.bytes)
            } else { out.review = out.review.saturatingAdd(s.bytes) }
        }
        return out
    }

    static let after = "Everything goes to the Trash first. Put anything back from Cleanup history until you "
        + "empty it."

    static let loadingText = "Finding junk…"
    static let emptyText = "No junk right now."

    /// The line instead of the donut: while Junk files is read for the
    /// first time, or when there really is none; `nil` when there is.
    static func status(loading: Bool, empty: Bool) -> String? {
        if loading { return loadingText }
        return empty ? emptyText : nil
    }

    var body: some View {
        let shares = Self.shares(model)
        let loading = model.reclaim.junkState == .loading
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                if let status = Self.status(loading: loading, empty: shares.isEmpty) {
                    Text(status).auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink2)
                        .padding(.bottom, 8)
                } else {
                    // The selection by tier is the page's hero ring; the
                    // inspector says what is left out (design 2026-11-20).
                    let off = Self.split(shares).off
                    let admin = model.adminOnlyRules.count
                    if let disk = model.reclaim.app.disk {
                        AfterCleanupCard(capacity: disk.capacity, free: disk.free,
                                         freeing: model.totals.reclaimable, binary: binary)
                            .padding(.bottom, 28)
                    }
                    Text("Left out").auditText()
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(Tokens.ink)
                        .accessibilityAddTraits(.isHeader)
                        .padding(.bottom, 8)
                    InspectorFact(title: "Not selected", note: "Untick a rule to leave it", value: format(off))
                    if admin > 0 {
                        InspectorFact(title: "Needs an administrator", note: "Comes with the admin helper",
                                      value: admin == 1 ? "1 rule" : "\(admin) rules")
                    }
                    let picked = shares.filter(\.selected).sorted { $0.bytes > $1.bytes }
                    if !picked.isEmpty {
                        InspectorHeading("Largest selected")
                        ForEach(Array(picked.prefix(5).enumerated()), id: \.offset) { i, share in
                            PanelRow(title: share.title, value: format(share.bytes), first: i == 0)
                        }
                    }
                    Text("After you move them").auditText()
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(Tokens.ink)
                        .accessibilityAddTraits(.isHeader)
                        .padding(.top, 28)
                        .padding(.bottom, 8)
                    Text(Self.after).auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink2)
                        .fixedSize(horizontal: false, vertical: true)
                }
                InspectorAbout(title: "What counts as junk", text: Self.about)
                    .padding(.top, 30)
            }
            .padding(EdgeInsets(top: 26, leading: 26, bottom: 30, trailing: 26))
            .frame(maxWidth: .infinity, alignment: .leading)
            .animation(Motion.Rows.animation, value: loading)
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Inspector")
    }

    private func donut(_ shares: [Share]) -> some View {
        let s = Self.split(shares)
        let selected = s.safe.saturatingAdd(s.review)
        let total = selected.saturatingAdd(s.off)
        let arcs = Ring.arcs([Ring.Share(key: 0, category: nil, bytes: s.safe, safety: .safe),
                              Ring.Share(key: 1, category: nil, bytes: s.review, safety: .review)],
                             total: total, style: .donut)
        let legend = [Ring.LegendItem(name: "Selected, safe", bytes: s.safe, safety: .safe),
                      Ring.LegendItem(name: "Selected, review", bytes: s.review, safety: .review),
                      Ring.LegendItem(name: "Not selected", bytes: s.off, isRest: true)]
            .filter { $0.bytes > 0 }
        return DonutChart(arcs: arcs, value: format(selected), caption: "selected", legend: legend,
                          accessibilityLabel: "\(format(selected)) selected of \(format(total)): "
                              + "\(format(s.safe)) safe, \(format(s.review)) to review, \(format(s.off)) not selected",
                          binary: binary)
    }
}

/// "By rule": each rule's title and size over a bar of its share of the
/// largest, in its tier's safety colour, `line2` when not selected.
struct RuleBars: View {
    let shares: [JunkInspector.Share]
    var binary = false
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let theme: ThemeID = colorScheme == .dark ? .dark : .light
        let top = max(1, shares.map(\.bytes).max() ?? 1)
        VStack(alignment: .leading, spacing: 10) {
            ForEach(Array(shares.enumerated()), id: \.offset) { _, share in
                VStack(alignment: .leading, spacing: 4) {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(share.title).auditText()
                            .font(.system(size: 12))
                            .foregroundStyle(share.selected ? Tokens.ink : Tokens.ink2)
                            .fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 4)
                        Text(ByteFormat.string(share.bytes, binary: binary)).auditText()
                            .font(.system(size: 12, weight: .semibold))
                            .monospacedDigit()
                            .foregroundStyle(Tokens.ink)
                            .fixedSize()
                    }
                    GeometryReader { geo in
                        Capsule().fill(Tokens.hover)
                            .overlay(alignment: .leading) {
                                Capsule()
                                    .fill(share.selected
                                        ? Color(nsColor: Palette.chartSafety(share.safety, theme: theme).nsColor)
                                        : Tokens.line2)
                                    .frame(width: max(4, geo.size.width * CGFloat(Double(share.bytes) / Double(top))))
                            }
                    }
                    .frame(height: 5)
                }
                .accessibilityElement(children: .combine)
            }
        }
    }
}
