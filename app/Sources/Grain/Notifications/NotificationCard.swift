import SwiftUI

/// The one-time offer on Storage Health (mockup "Storage Health, 2
/// unusual", spec §5.8): a bell tile, the sentence, Not now and Turn on.
struct NotificationCard: View {
    var turnOn: () -> Void = {}
    var notNow: () -> Void = {}

    nonisolated static let title = NotificationService.offerText
    nonisolated static let turnOnTitle = "Turn on"
    nonisolated static let notNowTitle = "Not now"

    // One quiet line (2026-11-29): a small bell in `ink3`, the offer, and
    // two text buttons. It was a card with a blue tile that outweighed the page.
    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "bell")
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink3)
                .accessibilityHidden(true)
            Text(Self.title).auditText()
                .font(.system(size: 12.5))
                .foregroundStyle(Tokens.ink2)
                .fixedSize(horizontal: false, vertical: true)
            Button { turnOn() } label: { Text(Self.turnOnTitle).auditText() }
                .buttonStyle(.link)
                .font(.system(size: 12.5, weight: .medium))
            Text("·").foregroundStyle(Tokens.ink3).accessibilityHidden(true)
            Button { notNow() } label: { Text(Self.notNowTitle).auditText() }
                .buttonStyle(.plain)
                .font(.system(size: 12.5))
                .foregroundStyle(Tokens.ink3)
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 2)
        .accessibilityElement(children: .contain)
    }
}

/// The card's place on Storage Health: there while the offer is pending.
struct NotificationCardSlot: View {
    let service: NotificationService

    var body: some View {
        if service.offersCard {
            NotificationCard(turnOn: { Task { await service.turnOn() } }, notNow: { service.notNow() })
                .padding(.bottom, 18)
        }
    }
}
