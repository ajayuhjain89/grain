import SwiftUI
@preconcurrency import GrainFFI

/// Over time › Storage Health: the page (mockup "Storage Health" and
/// "Storage Health, 2 unusual", spec §5.5) with its inspector beside it.
struct HealthScreen: View {
    let app: AppModel
    let model: HealthModel
    var windowWidth: CGFloat = 1280

    var body: some View {
        let placement = InspectorPlacement(windowWidth: windowWidth)
        HStack(spacing: 0) {
            HealthPage(model: model, disk: app.disk, binary: app.settings.binary) {
                NotificationCardSlot(service: app.notifications)
            }
                .overlay(alignment: .trailing) {
                    if case .overlay = placement { panel(placement) }
                }
            if case .docked = placement { panel(placement) }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(ReclaimStyle.page)
        .toasts(app.toasts)
    }

    private func panel(_ placement: InspectorPlacement) -> some View {
        InspectorPanel(placement: placement, surface: ReclaimStyle.page) {
            HealthInspector(model: model, disk: app.disk, binary: app.settings.binary)
        }
    }
}

/// The page: the hero (status, forecast, a key), then what to look into,
/// what Grain checks, what was dismissed and what was resolved.
struct HealthPage<Slot: View>: View {
    let model: HealthModel
    var disk: DiskInfo?
    var binary = false
    var now: Date = Date()
    /// Above the hero: the one-time notification card (it has its own
    /// 26 pt below).
    @ViewBuilder var slot: () -> Slot

    @Environment(\.colorScheme) private var scheme

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                slot()
                hero.padding(.bottom, 28)
                if let info = model.info { sections(info) }
            }
            .frame(maxWidth: PageLayout.maxWidth, alignment: .leading)
            .padding(EdgeInsets(top: 16, leading: 44, bottom: 56, trailing: 44))
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    // MARK: hero

    private var hero: some View {
        let used = disk.map { $0.capacity.saturatingSubtract($0.free) } ?? 0
        let ring = HeroRing(shares: [HeroShare(bytes: used, colour: Tokens.accent)], total: disk?.capacity)
        return ViewThatFits(in: .horizontal) {
            HStack(alignment: .center, spacing: 26) {
                ring
                heroText
                Spacer(minLength: 12)
                heroSide
            }
            HStack(alignment: .center, spacing: 26) {
                ring
                VStack(alignment: .leading, spacing: 12) {
                    heroText
                    heroSide
                }
            }
        }
    }

    private var heroText: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(statusText).auditText()
                .font(.system(size: 26, weight: .semibold))
                .tracking(-0.5)
                .foregroundStyle(model.info == nil ? Tokens.ink3 : Tokens.ink)
                .lineLimit(1)
                .fixedSize()
                .accessibilityAddTraits(.isHeader)
            ViewThatFits(in: .horizontal) {
                HStack(alignment: .top, spacing: 28) { key }
                VStack(alignment: .leading, spacing: 8) { key }
            }
            .padding(.top, 12)
        }
        .padding(.vertical, 6)
    }

    private var statusText: String {
        model.info == nil ? (model.error ?? SidebarModel.loadingText) : model.statusLine
    }

    @ViewBuilder private var key: some View {
        if let info = model.info {
            if info.forecast.days != nil {
                HeroFact(value: info.forecast.text, label: "forecast")
            } else if let since = info.recordingSince {
                HeroFact(value: since, label: "recording since")
            }
        }
        if let disk {
            HeroFact(value: ByteFormat.string(disk.free, binary: binary), label: "free")
        }
        if let chip = HealthModel.weeklyChip(model.info?.weeklyGrowth, binary: binary) {
            HeroFact(value: chip.value, label: chip.title == "Growing" ? "usual growth" : "shrinking")
        }
    }

    @ViewBuilder private var heroSide: some View {
        VStack(alignment: .trailing, spacing: 6) {
            if let checked = model.checkedAt {
                HStack(spacing: 6) {
                    Image(systemName: "arrow.triangle.2.circlepath").font(.system(size: 11))
                    Text("Checked \(ScanAge.ago(seconds: now.timeIntervalSince(checked)))").auditText()
                }
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink3)
                .fixedSize()
            }
            if model.info != nil, let error = model.error {
                Text(error).auditText()
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink3)
                    .fixedSize()
            }
        }
        .padding(.bottom, 4)
    }

    // MARK: sections

    @ViewBuilder private func sections(_ info: HealthInfo) -> some View {
        if !info.unusual.isEmpty {
            GroupHeader(title: "Look into these", note: "Newest first", size: nil)
            findings(info.unusual).padding(.bottom, 28)
        }
        if !info.other.isEmpty {
            GroupHeader(title: info.unusual.isEmpty ? "Worth knowing" : "Also worth knowing", note: nil, size: nil)
            findings(info.other).padding(.bottom, 28)
        }
        // A calm page shows Grain's work: each check and what it found. With
        // findings on the page, the checks move to the inspector.
        if info.unusual.isEmpty, !info.checks.isEmpty {
            GroupHeader(title: "What Grain checked", note: "Last 30 days", size: nil)
            VStack(alignment: .leading, spacing: 0) {
                ForEach(Array(info.checks.enumerated()), id: \.element.title) { i, check in
                    if i > 0 { CardDivider(leading: 16) }
                    CheckResultRow(check: check)
                }
            }
            .well()
            .padding(.bottom, 28)
        }
        if !info.dismissed.isEmpty {
            GroupHeader(title: "Dismissed", note: "Shown again if it gets worse", size: nil)
            VStack(alignment: .leading, spacing: 0) {
                ForEach(Array(info.dismissed.enumerated()), id: \.element.id) { i, f in
                    if i > 0 { CardDivider() }
                    DismissedRow(finding: f) { Task { await model.restore(f.id) } }
                }
            }
            .well()
            .padding(.bottom, 28)
        }
        if !info.resolved.isEmpty {
            GroupHeader(title: "Recently resolved", note: "Kept for 7 days", size: nil)
            VStack(alignment: .leading, spacing: 0) {
                ForEach(Array(info.resolved.enumerated()), id: \.element.id) { i, f in
                    if i > 0 { CardDivider() }
                    ResolvedRow(finding: f)
                }
            }
            .well()
            .padding(.bottom, 28)
        }
    }

    private func findings(_ list: [FindingInfo]) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(list.enumerated()), id: \.element.id) { i, f in
                if i > 0 { CardDivider(leading: 0) }
                FindingCard(finding: f, perform: { model.perform(f.action) },
                            dismiss: { Task { await model.dismiss(f.id) } })
            }
        }
        .well()
    }
}

extension HealthPage where Slot == EmptyView {
    init(model: HealthModel, disk: DiskInfo? = nil, binary: Bool = false, now: Date = Date()) {
        self.init(model: model, disk: disk, binary: binary, now: now, slot: { EmptyView() })
    }
}

// MARK: - rows

/// A 20 pt tile (mockup `.ic`): a symbol in white on a gradient.
private struct StatusTile: View {
    let symbol: String
    let fill: AnyShapeStyle

    var body: some View {
        RoundedRectangle(cornerRadius: 6, style: .continuous)
            .fill(fill)
            .frame(width: 20, height: 20)
            .overlay {
                Image(systemName: symbol)
                    .font(.system(size: 10, weight: .bold))
                    .foregroundStyle(.white)
            }
            .accessibilityHidden(true)
    }
}

/// A check and what it found: the check, the finding in a line under it,
/// and the figure (amber when it flags something).
private struct CheckResultRow: View {
    let check: HealthCheck
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(check.title).auditText(allowsTruncation: true)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(Tokens.ink)
                    .lineLimit(1)
                Text(check.detail).auditText(allowsTruncation: true)
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink3)
                    .lineLimit(1)
                    .help(check.detail)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Text(check.result).auditText()
                .font(.system(size: 13, weight: .medium))
                .monospacedDigit()
                .foregroundStyle(check.flagged ? HealthStyle.amber(scheme) : Tokens.ink)
                .fixedSize()
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .accessibilityElement(children: .combine)
    }
}

/// A dismissed finding and its Restore button.
private struct DismissedRow: View {
    let finding: FindingInfo
    let restore: () -> Void

    var body: some View {
        HStack(spacing: 12) {
            StatusTile(symbol: "eye.slash", fill: AnyShapeStyle(Color(white: 0.6)))
            VStack(alignment: .leading, spacing: 2) {
                Text(finding.title).auditText(allowsTruncation: true)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(Tokens.ink)
                    .lineLimit(1)
                    .help(finding.title)
                Text(HealthModel.dismissedLine(finding)).auditText()
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink3)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Button(action: restore) { Text("Restore").auditText() }
                .controlSize(.small)
                .accessibilityLabel("Restore \(finding.title)")
        }
        .padding(.leading, 16)
        .padding(.trailing, 16)
        .frame(minHeight: 50)
    }
}

/// A recently resolved finding: what it was, and that it's over.
private struct ResolvedRow: View {
    let finding: FindingInfo

    var body: some View {
        HStack(spacing: 12) {
            StatusTile(symbol: "checkmark", fill: AnyShapeStyle(Color(white: 0.6)))
            VStack(alignment: .leading, spacing: 2) {
                Text(finding.title).auditText(allowsTruncation: true)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(Tokens.ink)
                    .lineLimit(1)
                    .help(finding.title)
                if !finding.explanation.isEmpty {
                    Text(finding.explanation).auditText(allowsTruncation: true)
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink3)
                        .lineLimit(1)
                        .help(finding.explanation)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.leading, 16)
        .padding(.trailing, 16)
        .frame(minHeight: 50)
        .accessibilityElement(children: .combine)
    }
}

/// One unusual finding (mockup `.fd`): its tile, title and one sentence, the
/// headline figure, the evidence with its source, and what to do.
struct FindingCard: View {
    let finding: FindingInfo
    let perform: () -> Void
    let dismiss: () -> Void
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .top, spacing: 12) {
                OwnerIconView(bundleId: finding.bundleId, path: finding.path) {
                    SymbolTile(symbol: HealthStyle.symbol(finding.kind),
                               fill: AnyShapeStyle(SafetyTint.gradient(.review, scheme)), size: 32)
                }
                VStack(alignment: .leading, spacing: 2) {
                    Text(finding.title).auditText()
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(Tokens.ink)
                        .fixedSize(horizontal: false, vertical: true)
                    Text(finding.explanation).auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink2)
                        .lineSpacing(2)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                if let amount = HealthModel.amount(finding) {
                    SizeText(text: amount, size: 15)
                }
            }
            if finding.chart != nil || !HealthModel.shownEvidence(finding).isEmpty {
                evidenceBox.padding(.top, 12).padding(.leading, 44)
            } else if let source = HealthModel.sourceLine(finding) {
                // Nothing left to box: where the figure comes from, as a caption.
                Text(source).auditText()
                    .font(.system(size: 11))
                    .foregroundStyle(Tokens.ink3)
                    .padding(.top, 6)
                    .padding(.leading, 44)
            }
            HStack(spacing: 8) {
                if let title = HealthModel.actionTitle(finding.action) {
                    // Looking is a quiet text action, like System Data's rows.
                    Button(action: perform) { Text(title).auditText() }
                        .buttonStyle(QuietOrBordered(quiet: true))
                        .accessibilityLabel("\(title): \(finding.title)")
                }
                Spacer()
                Button(action: dismiss) { Text("Dismiss").auditText() }
                    .buttonStyle(.plain)
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink3)
                    .accessibilityLabel("Dismiss: \(finding.title)")
            }
            .padding(.top, 12)
            .padding(.leading, 44)
        }
        .padding(EdgeInsets(top: 14, leading: 12, bottom: 14, trailing: 16))
        .accessibilityElement(children: .contain)
    }

    /// The chart (mockup `.ev`, left) beside the evidence rows; the chart
    /// over them when the card is narrow.
    private var evidenceBox: some View {
        Group {
            if HealthModel.shownEvidence(finding).isEmpty {
                // Nothing beside the chart: its source goes under it.
                VStack(alignment: .leading, spacing: 8) {
                    chartColumn
                    evidence
                }
            } else {
                ViewThatFits(in: .horizontal) {
                    HStack(alignment: .top, spacing: 18) {
                        chartColumn
                        evidence
                    }
                    VStack(alignment: .leading, spacing: 10) {
                        chartColumn
                        evidence
                    }
                }
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Tokens.hover, in: RoundedRectangle(cornerRadius: 11, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 11, style: .continuous).strokeBorder(Tokens.line, lineWidth: 0.5))
    }

    @ViewBuilder private var chartColumn: some View {
        if let chart = finding.chart {
            VStack(alignment: .leading, spacing: 6) {
                if let caption = HealthModel.chartCaption(finding) {
                    Text(caption).auditText()
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(Tokens.ink2)
                }
                FindingChartView(chart: chart, caption: HealthModel.chartCaption(finding) ?? "Evidence")
            }
        }
    }

    private var evidence: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(HealthModel.shownEvidence(finding).enumerated()), id: \.offset) { _, e in
                HStack(alignment: .firstTextBaseline, spacing: 10) {
                    VStack(alignment: .leading, spacing: 0) {
                        Text(e.label).auditText()
                            .font(.system(size: 12))
                            .foregroundStyle(Tokens.ink2)
                        if !e.window.isEmpty {
                            Text(e.window).auditText()
                                .font(.system(size: 11))
                                .foregroundStyle(Tokens.ink3)
                        }
                    }
                    Spacer(minLength: 8)
                    Text(e.value).auditText()
                        .font(.system(size: 12, weight: .semibold))
                        .monospacedDigit()
                        .foregroundStyle(Tokens.ink)
                        .multilineTextAlignment(.trailing)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .padding(.vertical, 4)
            }
            VStack(alignment: .leading, spacing: 2) {
                if let note = HealthModel.baselineNote(finding) {
                    Text(note).auditText()
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(Tokens.ink2)
                }
                if let source = HealthModel.sourceLine(finding) {
                    Text(source).auditText()
                        .font(.system(size: 11))
                        .foregroundStyle(Tokens.ink3)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .padding(.top, HealthModel.shownEvidence(finding).isEmpty ? 0 : 6)
        }
        .frame(minWidth: 180, maxWidth: .infinity, alignment: .leading)
    }
}
