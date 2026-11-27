#if DEBUG
import SwiftUI
@preconcurrency import GrainFFI

/// The menu bar popover states the UI audit draws (mockup "Menu bar"),
/// over fixed Health, growth and suggestions.
enum AuditMenuBar: String, CaseIterable, Sendable {
    /// Storage behaving normally, watching.
    case normal
    /// Two unusual findings and the one-time notification line.
    case unusual

    /// The popover's audited size: its width, and room for every line.
    static let size = CGSize(width: MenuBarContent.width, height: 560)

    private static let gb: UInt64 = 1_000_000_000

    /// A week of growth: +19 GB, mostly Docker (+15 GB).
    static let week = Growth(
        points: [GrowthPoint(day: 1, used: 400 * gb, free: 94 * gb, freedByGrain: 0),
                 GrowthPoint(day: 7, used: 419 * gb, free: 75 * gb, freedByGrain: 0)],
        change: 19_000_000_000,
        rows: [GrowthRow(key: "com.docker.docker", name: "Docker", node: nil, start: 6 * gb, end: 21 * gb,
                         delta: 15_000_000_000)],
        recordingSince: "2 Sep", availableRanges: [.week, .month], byCategoryRing: [])

    /// The model, seeded.
    @MainActor func model(_ app: AppModel) -> MenuBarModel {
        let health = (self == .normal ? AuditHealth.normal : .unusual).model(app)
        let sidebar = SidebarModel(app: app, health: health)
        if self == .normal { sidebar.liveStateOverride = .watching }
        sidebar.reclaim.auditSeed(page: AuditReclaim.page(empty: false), safe: nil, detail: nil)
        let menu = MenuBarModel(app: app, sidebar: sidebar)
        menu.seed(week: Self.week)
        if self == .unusual {
            menu.notice = MenuBarNotice(text: "Get a heads-up when space runs low or something grows fast",
                                        action: "Turn on") {}
        }
        return menu
    }

    /// The popover as the menu bar shows it, on the popover's material.
    @MainActor static func view(_ menu: MenuBarModel) -> some View {
        MenuBarContent(model: menu, refreshes: false)
            .frame(width: size.width, height: size.height, alignment: .top)
            .background(Tokens.pop)
    }
}
#endif
