import SwiftUI

/// The forecast card above the sidebar's footer (mockup `.fc`; spec §5.6):
/// "Full in about 4 months" over a quiet line, linking to Storage Health.
struct ForecastCard: View {
    let model: SidebarModel
    /// Without its second line, in a short window.
    var compact = false
    @State private var hovered = false

    var body: some View {
        if let card = model.forecastCard, card.detail != nil {
            // No forecast yet: one quiet line, not a card on every page that
            // repeats Storage Health (2026-11-29).
            Button { model.openForecast() } label: {
                Text(card.title).auditText()
                    .font(.system(size: 11))
                    .foregroundStyle(hovered ? Tokens.ink2 : Tokens.ink3)
                    .multilineTextAlignment(.leading)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, 12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .onHover { hovered = $0 }
            .help(card.detail.map { "\($0). Opens Storage Health" } ?? "Opens Storage Health")
            .accessibilityLabel("Forecast: \(card.title)")
            .accessibilityHint("Opens Storage Health")
        } else if let card = model.forecastCard {
            Button { model.openForecast() } label: {
                VStack(alignment: .leading, spacing: 1) {
                    Text(card.title).auditText()
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(Tokens.ink)
                        .multilineTextAlignment(.leading)
                        .fixedSize(horizontal: false, vertical: true)
                    if let detail = card.detail, !compact {
                        Text(detail).auditText()
                            .font(.system(size: 11))
                            .foregroundStyle(Tokens.ink3)
                            .multilineTextAlignment(.leading)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .padding(.horizontal, 12)
                .padding(.vertical, compact ? 8 : 11)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(hovered ? Tokens.active : Tokens.hover, in: RoundedRectangle(cornerRadius: 12))
                .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(Tokens.line, lineWidth: 0.5))
                .contentShape(RoundedRectangle(cornerRadius: 12))
            }
            .buttonStyle(.plain)
            .onHover { hovered = $0 }
            .help("Opens Storage Health")
            .accessibilityLabel("Forecast: \(card.title)")
            .accessibilityHint("Opens Storage Health")
        }
    }
}

/// The live status line under the disk card (mockup `.lv`): a dot and
/// "Watching", "Catching up…", "Paused" or "Needs a rescan". The last
/// carries its sentence and "Scan again", through the same confirmation as
/// Suggestions' (spec §5.1).
struct LiveStatusLine: View {
    let model: SidebarModel
    @State private var asking = false

    private var scanning: Bool { if case .scanning = model.app.phase { true } else { false } }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 7) {
                Circle().fill(dot).frame(width: 7, height: 7).accessibilityHidden(true)
                Text(model.liveLine).auditText()
                    .font(.system(size: 11))
                    .foregroundStyle(Tokens.ink3)
                    .lineLimit(1)
            }
            .accessibilityElement(children: .combine)
            .accessibilityLabel("Live updates: \(model.liveLine)")
            if let text = model.rescanPrompt {
                Text(text).auditText()
                    .font(.system(size: 11))
                    .foregroundStyle(Tokens.ink3)
                    .fixedSize(horizontal: false, vertical: true)
                Button { asking = true } label: { Text(ScanStatus.again).auditText() }
                    .controlSize(.small)
                    .disabled(scanning)
                    .confirmationDialog(ScanStatus.askTitle, isPresented: $asking) {
                        Button("Scan") { Task { await model.app.scanTapped() } }
                        Button("Cancel", role: .cancel) {}
                    } message: {
                        Text(ScanStatus.askText).auditText()
                    }
                    .help("Scans the whole disk again (a few minutes)")
            }
        }
        .padding(.horizontal, 16)
        .padding(.top, 6)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @Environment(\.colorScheme) private var scheme

    private var dot: Color {
        switch model.liveState {
        case .watching: SafetyTint.color(.safe, scheme)
        case .catchingUp: Tokens.accent
        case .paused: Tokens.line2
        case .needsRescan: HealthStyle.amber(scheme)
        }
    }
}
