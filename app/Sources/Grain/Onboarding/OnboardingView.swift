import SwiftUI

/// The first launch (design §10, restyled 2026-11-20): a ring that shows
/// what a scan will draw, what Grain does in one line, the scan button,
/// and Full Disk Access in a card with its button. Grain watches for the
/// grant and starts the scan by itself (`AppModel`).
struct OnboardingView: View {
    static let title = "See what's filling your Mac"
    static let subtitle = "Grain maps every folder on Macintosh HD and suggests what you can safely clean. "
        + "Everything stays on this Mac."
    static let scanTitle = "Scan Macintosh HD"
    static let accessTitle = "Full Disk Access"
    static let note = "Grain needs Full Disk Access to see everything, including Mail, Messages and Safari data. "
        + "It never uploads anything."
    static let settingsTitle = "Open Settings"

    let model: AppModel
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        VStack(spacing: 0) {
            PreviewRing()
                .padding(.bottom, 28)
            Text(Self.title).auditText()
                .font(.system(size: 28, weight: .semibold))
                .tracking(-0.5)
                .foregroundStyle(Tokens.ink)
                .multilineTextAlignment(.center)
            Text(Self.subtitle).auditText()
                .font(.system(size: 13))
                .foregroundStyle(Tokens.ink2)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: 420)
                .padding(.top, 8)
            Button { Task { await model.scanTapped() } } label: {
                Text(Self.scanTitle).auditText()
                    .padding(.horizontal, 10)
            }
            .buttonStyle(.borderedProminent)
            .controlSize(.large)
            .keyboardShortcut(.defaultAction)
            .padding(.top, 24)
            if let error = model.scanError {
                Text(error).auditText()
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink3)
                    .multilineTextAlignment(.center)
                    .padding(.top, 12)
            }
            accessCard
                .padding(.top, 36)
        }
        .padding(40)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(ReclaimStyle.page)
    }

    /// Full Disk Access: a lock tile, why it's needed and the button.
    private var accessCard: some View {
        HStack(alignment: .center, spacing: 14) {
            SymbolTile(symbol: "lock.shield.fill", fill: AnyShapeStyle(Color(nsColor: .systemIndigo).gradient), size: 36)
            VStack(alignment: .leading, spacing: 3) {
                Text(Self.accessTitle).auditText()
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(Tokens.ink)
                Text(Self.note).auditText()
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink2)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 8)
            Button(Self.settingsTitle) { FullDiskAccess.openSettings() }
                .controlSize(.regular)
                .fixedSize()
        }
        .padding(16)
        .frame(maxWidth: 520)
        .well()
    }
}

/// The onboarding's illustration: the kind of ring a scan draws, in the
/// categories' colours around the disk's symbol (decorative).
private struct PreviewRing: View {
    @Environment(\.colorScheme) private var scheme

    private static let parts: [(GrainCategory, Double)] = [
        (.apps, 0.24), (.projects, 0.16), (.developer, 0.13), (.photos, 0.10), (.videos, 0.08),
        (.cachesTemp, 0.06), (.documents, 0.05),
    ]

    var body: some View {
        let theme: ThemeID = scheme == .dark ? .dark : .light
        let gap = 0.045
        ZStack {
            Circle().stroke(Tokens.line, lineWidth: 18)
            ForEach(Array(Self.parts.enumerated()), id: \.offset) { i, part in
                let start = Self.parts.prefix(i).reduce(0) { $0 + $1.1 }
                Circle()
                    .trim(from: start, to: start + part.1 - gap)
                    .stroke(Color(nsColor: Palette.fill(part.0, tone: 0, theme: theme).nsColor),
                            style: StrokeStyle(lineWidth: 18, lineCap: .round))
                    .rotationEffect(.degrees(-90))
            }
            Image(systemName: "internaldrive.fill")
                .font(.system(size: 40, weight: .regular))
                .foregroundStyle(Tokens.ink3)
        }
        .frame(width: 150, height: 150)
        .shadow(color: .black.opacity(scheme == .dark ? 0.3 : 0.1), radius: 10, y: 6)
        .accessibilityHidden(true)
    }
}
