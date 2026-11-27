import SwiftUI

/// The one-time offer on Storage Health (mockup "Storage Health, 2
/// unusual", spec §5.8): a bell tile, the sentence, Not now and Turn on.
struct NotificationCard: View {
    var turnOn: () -> Void = {}
    var notNow: () -> Void = {}

    nonisolated static let title = NotificationService.offerText
    nonisolated static let turnOnTitle = "Turn on"
    nonisolated static let notNowTitle = "Not now"

    var body: some View {
        HStack(spacing: 14) {
            Image(systemName: "bell.fill")
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(.white)
                .frame(width: 32, height: 32)
                .background(Tokens.accent, in: RoundedRectangle(cornerRadius: 9, style: .continuous))
                .accessibilityHidden(true)
            Text(Self.title).auditText()
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(Tokens.ink)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 12)
            Button { notNow() } label: { Text(Self.notNowTitle).auditText() }
                .buttonStyle(.borderless)
                .foregroundStyle(Tokens.ink3)
                .controlSize(.small)
            Button { turnOn() } label: { Text(Self.turnOnTitle).auditText() }
                .controlSize(.small)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 14)
        .well()
        .accessibilityElement(children: .contain)
    }
}

/// The card's place on Storage Health: there while the offer is pending.
struct NotificationCardSlot: View {
    let service: NotificationService

    var body: some View {
        if service.offersCard {
            NotificationCard(turnOn: { Task { await service.turnOn() } }, notNow: { service.notNow() })
                .padding(.bottom, 26)
        }
    }
}
