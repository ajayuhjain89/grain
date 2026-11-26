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
            HealthPage(model: model, disk: app.disk, binary: app.settings.binary)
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

/// One line of "What Grain checks".
struct HealthCheck: Equatable, Identifiable {
    var kind: FindingKindRec
    var title: String
    var note: String
    var value: String
    /// Something to look at (a finding that isn't unusual).
    var flagged: Bool

    var id: String { title }

    /// The six checks of spec §5.5, each with what it found: "None", the
    /// figure of a finding worth knowing about, or its own number.
    static func all(_ info: HealthInfo, freePercent: Int?) -> [HealthCheck] {
        func flagged(_ kind: FindingKindRec) -> FindingInfo? { info.other.first { $0.kind == kind } }
        func check(_ kind: FindingKindRec, _ title: String, _ note: String, none: String) -> HealthCheck {
            guard let f = flagged(kind) else {
                return HealthCheck(kind: kind, title: title, note: note, value: none, flagged: false)
            }
            return HealthCheck(kind: kind, title: title, note: note, value: HealthModel.amount(f) ?? "Worth a look",
                               flagged: true)
        }
        return [
            check(.jump, "Sudden jumps", "No app or top folder grew unusually", none: "None"),
            check(.cacheComesBack, "Caches that keep coming back", "Checked against your cleanups", none: "None"),
            check(.buildArtifacts, "Build artifacts", "Build output and dependencies", none: "None"),
            check(.freeSpaceFalling, "Free space", "Not falling unusually fast", none: "Normal"),
            check(.lowSpace, "Low space", "Grain tells you when space runs low",
                  none: freePercent.map { "\($0)% free" } ?? "Fine"),
            check(.backgroundWriter, "Background writers", "Apps writing a lot while you're away",
                  none: "Nothing unusual"),
        ]
    }
}

/// The page: the hero (status, forecast, a key), then what to look into,
/// what Grain checks, what was dismissed and what was resolved.
struct HealthPage<Slot: View>: View {
    let model: HealthModel
    var disk: DiskInfo?
    var binary = false
    var now: Date = Date()
    /// Above the hero: the one-time notification card (Task 16).
    @ViewBuilder var slot: () -> Slot

    @Environment(\.colorScheme) private var scheme

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                slot().padding(.bottom, 26)
                hero.padding(.bottom, 28)
                if let info = model.info { sections(info) }
            }
            .frame(maxWidth: 860, alignment: .leading)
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
            HStack(spacing: 10) {
                if let info = model.info {
                    if info.unusual.isEmpty {
                        Image(systemName: "checkmark")
                            .font(.system(size: 11, weight: .bold))
                            .foregroundStyle(.white)
                            .frame(width: 22, height: 22)
                            .background(SafetyTint.gradient(.safe, scheme), in: Circle())
                            .accessibilityHidden(true)
                    } else {
                        Circle().fill(HealthStyle.amber(scheme)).frame(width: 10, height: 10)
                            .accessibilityHidden(true)
                    }
                }
                Text(statusText).auditText()
                    .font(.system(size: 26, weight: .semibold))
                    .tracking(-0.5)
                    .foregroundStyle(model.info == nil ? Tokens.ink3 : Tokens.ink)
                    .lineLimit(1)
                    .fixedSize()
                    .accessibilityAddTraits(.isHeader)
            }
            if let info = model.info {
                Text(info.forecast.text).auditText()
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(Tokens.ink)
                    .padding(.top, 6)
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) { key }
                VStack(alignment: .leading, spacing: 6) { key }
            }
            .padding(.top, 10)
        }
        .padding(.vertical, 6)
    }

    private var statusText: String {
        model.info == nil ? (model.error ?? SidebarModel.loadingText) : model.statusLine
    }

    @ViewBuilder private var key: some View {
        if let disk {
            KeyChip(dot: AnyShapeStyle(Tokens.accent), title: "Free",
                    value: ByteFormat.string(disk.free, binary: binary))
        }
        if let since = model.info?.recordingSince {
            KeyChip(dot: AnyShapeStyle(Tokens.line2), title: "Recording since", value: since)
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
            if !info.other.isEmpty {
                GroupHeader(title: "Also worth knowing", note: nil, size: nil)
                findings(info.other).padding(.bottom, 28)
            }
        } else {
            GroupHeader(title: "What Grain checks", note: "Last 30 days", size: nil)
            let checks = HealthCheck.all(info, freePercent: freePercent)
            VStack(alignment: .leading, spacing: 0) {
                ForEach(Array(checks.enumerated()), id: \.element.id) { i, check in
                    if i > 0 { CardDivider() }
                    CheckRow(check: check)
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

    private var freePercent: Int? {
        guard let disk, disk.capacity > 0 else { return nil }
        return Int((Double(disk.free) / Double(disk.capacity) * 100).rounded())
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

/// A check of "What Grain checks": a tile, the check and what it found.
private struct CheckRow: View {
    let check: HealthCheck
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        HStack(spacing: 12) {
            StatusTile(symbol: check.flagged ? HealthStyle.symbol(check.kind) : "checkmark",
                       fill: AnyShapeStyle(SafetyTint.gradient(check.flagged ? .review : .safe, scheme)))
            VStack(alignment: .leading, spacing: 2) {
                Text(check.title).auditText(allowsTruncation: true)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(Tokens.ink)
                    .lineLimit(1)
                Text(check.note).auditText(allowsTruncation: true)
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink3)
                    .lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Text(check.value).auditText()
                .font(.system(size: 13, weight: .semibold))
                .monospacedDigit()
                .foregroundStyle(Tokens.ink)
                .fixedSize()
        }
        .padding(.leading, 16)
        .padding(.trailing, 16)
        .frame(minHeight: 46)
        .accessibilityElement(children: .combine)
    }
}

/// A dismissed finding and its Restore button.
private struct DismissedRow: View {
    let finding: FindingInfo
    let restore: () -> Void

    var body: some View {
        HStack(spacing: 12) {
            StatusTile(symbol: "eye.slash", fill: AnyShapeStyle(Color(white: 0.6).gradient))
            VStack(alignment: .leading, spacing: 2) {
                Text(finding.title).auditText(allowsTruncation: true)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(Tokens.ink)
                    .lineLimit(1)
                    .help(finding.title)
                Text("Dismissed").auditText()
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
            StatusTile(symbol: "checkmark", fill: AnyShapeStyle(Color(white: 0.6).gradient))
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
                SymbolTile(symbol: HealthStyle.symbol(finding.kind),
                           fill: AnyShapeStyle(SafetyTint.gradient(.review, scheme)), size: 32)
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
            if !finding.evidence.isEmpty { evidence.padding(.top, 12).padding(.leading, 44) }
            HStack(spacing: 8) {
                if let title = HealthModel.actionTitle(finding.action) {
                    Button(action: perform) { Text(title).auditText() }
                        .controlSize(.small)
                        .accessibilityLabel("\(title): \(finding.title)")
                }
                Spacer()
                Button(action: dismiss) { Text("Dismiss").auditText() }
                    .buttonStyle(.borderless)
                    .controlSize(.small)
                    .accessibilityLabel("Dismiss: \(finding.title)")
            }
            .padding(.top, 12)
            .padding(.leading, 44)
        }
        .padding(EdgeInsets(top: 14, leading: 12, bottom: 14, trailing: 16))
        .accessibilityElement(children: .contain)
    }

    private var evidence: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(finding.evidence.enumerated()), id: \.offset) { _, e in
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
            .padding(.top, 6)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Tokens.hover, in: RoundedRectangle(cornerRadius: 11, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 11, style: .continuous).strokeBorder(Tokens.line, lineWidth: 0.5))
    }
}

/// Growth and Live activity before their screens (Tasks 13 and 14).
struct OverTimePending: View {
    let title: String

    var body: some View {
        VStack(spacing: 6) {
            Text(title).auditText()
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(Tokens.ink)
            Text("Not available yet.").auditText()
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink3)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(ReclaimStyle.page)
    }
}
