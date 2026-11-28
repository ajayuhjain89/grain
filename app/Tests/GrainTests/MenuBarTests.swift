import AppKit
import Foundation
import SwiftUI
import Testing
@preconcurrency import GrainFFI
@testable import Grain

private let gb = FakeReclaim.gb

/// A login item that remembers what it was told.
private final class FakeLoginItemService: LoginItemService {
    var enabled = false
    var calls: [String] = []
    var isEnabled: Bool { enabled }
    func register() throws {
        calls.append("register")
        enabled = true
    }

    func unregister() throws {
        calls.append("unregister")
        enabled = false
    }
}

private func disk(free: UInt64, capacity: UInt64 = 494 * gb) -> DiskInfo {
    DiskInfo(name: "Macintosh HD", capacity: capacity, free: free, purgeable: nil, used: capacity - free,
             unattributed: 0, macos: 0, systemData: 0, everythingElse: 0,
             categoryBytes: Array(repeating: 0, count: 17), files: 1)
}

@MainActor
private func scanned(_ app: AppModel, free: UInt64) {
    app.scanFinished(ScanSummary(generation: 1, files: 1, skipped: 0, elapsedMs: 1, snapshotSaved: true,
                                 disk: disk(free: free)))
}

/// A week of growth: +19 GB, mostly Docker.
let menuBarWeek = Growth(
    points: [GrowthPoint(day: 1, used: 400 * gb, free: 94 * gb, freedByGrain: 0),
             GrowthPoint(day: 7, used: 419 * gb, free: 75 * gb, freedByGrain: 0)],
    change: 19_000_000_000,
    rows: [GrowthRow(key: "com.docker.docker", name: "Docker", node: nil, start: 6 * gb, end: 21 * gb,
                     delta: 15_000_000_000),
           GrowthRow(key: "com.apple.Photos", name: "Photos", node: nil, start: 10 * gb, end: 14 * gb,
                     delta: 4_000_000_000)],
    recordingSince: "2 Sep", availableRanges: [.week, .month], byCategoryRing: [])

@Suite struct MenuBarTests {
    @Test func aWeekThatShrankSaysSo() {
        // On-screen finding F4: "Grew this week −29 MB".
        let shrank = Growth(points: [], change: -29_000_000,
                            rows: [GrowthRow(key: "a", name: "Downloads", node: nil, start: 50_000_000,
                                             end: 60_000_000, delta: 10_000_000),
                                   GrowthRow(key: "b", name: "Xcode", node: nil, start: 90_000_000,
                                             end: 50_000_000, delta: -40_000_000)],
                            recordingSince: nil, availableRanges: [.week], byCategoryRing: [])
        #expect(MenuBarModel.title(shrank) == "Shrank this week")
        #expect(MenuBarModel.grewLine(shrank) == "29 MB, mostly Xcode (−40 MB)")
        var plain = shrank
        plain.rows = []
        #expect(MenuBarModel.grewLine(plain) == "29 MB")
        #expect(MenuBarModel.title(menuBarWeek) == "Grew this week")
        #expect(MenuBarModel.title(nil) == "Grew this week")
    }

    @Test @MainActor func amberDotWhenLowOrUnusual() async {
        // The rule: free under the low-space ratio, or anything unusual.
        #expect(!MenuBarModel.amber(free: 72 * gb, capacity: 494 * gb, unusual: 0, lowSpaceRatio: 0.10))
        #expect(MenuBarModel.amber(free: 40 * gb, capacity: 494 * gb, unusual: 0, lowSpaceRatio: 0.10))
        #expect(MenuBarModel.amber(free: 72 * gb, capacity: 494 * gb, unusual: 2, lowSpaceRatio: 0.10))
        #expect(!MenuBarModel.amber(free: nil, capacity: 0, unusual: 0, lowSpaceRatio: 0.10))

        // Through the models: the disk's free space, then Storage Health.
        let app = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: FakeEngine()),
                           probe: FullDiskAccess(), settings: .scratch())
        let sidebar = SidebarModel(app: app, health: AuditHealth.normal.model(app))
        let menu = MenuBarModel(app: app, sidebar: sidebar)
        scanned(app, free: 72 * gb)
        #expect(!menu.amber)
        #expect(abs(menu.fill - 422.0 / 494.0) < 0.001)
        scanned(app, free: 30 * gb)
        #expect(menu.amber, "low on space")
        scanned(app, free: 72 * gb)
        sidebar.health.seed(AuditHealth.unusual.info)
        #expect(menu.amber, "Storage Health finds something unusual")

        // The icon: a template without the dot, its own colours with it.
        #expect(MenuBarIcon.image(fill: 0.85, amber: false).isTemplate)
        #expect(!MenuBarIcon.image(fill: 0.85, amber: true).isTemplate)
        #expect(MenuBarIcon.image(fill: 0.85, amber: true).size == NSSize(width: 18, height: 18))
    }

    @Test @MainActor func safeCleanOpensTheConfirmation() async {
        let r = ReclaimRig()
        let sidebar = SidebarModel(app: r.app, reclaim: r.reclaim)
        let menu = MenuBarModel(app: r.app, sidebar: sidebar)
        var opened = 0
        var forward = 0
        menu.openMain = { opened += 1 }
        menu.bringForward = { forward += 1 }
        await r.reclaim.reload()
        let rows = menu.suggestions
        #expect(rows.map(\.title).count == 3)
        #expect(rows.map(\.reclaimable) == rows.map(\.reclaimable).sorted(by: >), "largest first")
        guard let safe = rows.first(where: { $0.safety == .safe }) else {
            Issue.record("no safe suggestion in the top 3")
            return
        }
        #expect(MenuBarModel.actionTitle(safe) == "Clean")
        sidebar.selection = .disk
        menu.act(on: safe)
        // The main window opens on Suggestions; nothing is trashed here.
        #expect(opened == 1 && forward == 1)
        #expect(sidebar.selection == .suggestions)
        #expect(r.reclaim.openRequest?.row.id == safe.id && r.reclaim.openRequest?.act == true)
        #expect(!r.mover.calls.contains("trash"))
        #expect(r.app.trash?.confirmation == nil)

        // Suggestions shows: the existing confirmation asks.
        let run = Task { await r.model.openRequested() }
        guard await reclaimWait({ r.app.trash?.confirmation != nil }) else {
            Issue.record("no confirmation")
            run.cancel()
            return
        }
        #expect(r.reclaim.detail?.detail.row.id == safe.id)
        #expect(r.reclaim.openRequest == nil, "taken once")
        #expect(!r.mover.calls.contains("trash"), "nothing moves before the confirmation is answered")
        r.app.trash?.answer(false)
        await run.value
        #expect(!r.mover.calls.contains("trash"))
    }

    @Test @MainActor func reviewOpensTheDetail() async {
        let r = ReclaimRig()
        let sidebar = SidebarModel(app: r.app, reclaim: r.reclaim)
        let menu = MenuBarModel(app: r.app, sidebar: sidebar)
        var opened = 0
        menu.openMain = { opened += 1 }
        await r.reclaim.reload()
        guard let review = menu.suggestions.first(where: { $0.safety != .safe }) else {
            Issue.record("no review suggestion in the top 3")
            return
        }
        #expect(MenuBarModel.actionTitle(review) == "Review")
        menu.act(on: review)
        #expect(opened == 1 && sidebar.selection == .suggestions)
        await r.model.openRequested()
        #expect(r.reclaim.detail?.detail.row.id == review.id)
        #expect(r.app.trash?.confirmation == nil, "Review never asks to trash")
    }

    @Test @MainActor func popoverLinesFollowTheModels() async {
        let fake = FakeEngine()
        fake.growthHandler = { range, by in
            #expect(range == .week && by == .app)
            return menuBarWeek
        }
        let app = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: fake),
                           probe: FullDiskAccess(), settings: .scratch())
        let sidebar = SidebarModel(app: app, health: AuditHealth.unusual.model(app))
        let menu = MenuBarModel(app: app, sidebar: sidebar)
        scanned(app, free: 72 * gb)
        #expect(menu.freeTitle == "72 GB free")
        #expect(menu.diskDetail == "of 494 GB on Macintosh HD")
        #expect(menu.grewLine == nil)
        await menu.refresh()
        #expect(menu.grewLine == "+19 GB, mostly Docker (+15 GB)")
        #expect(menu.healthTitle == "2 things look unusual")
        #expect(MenuBarModel.grewTitle == "Grew this week")
        let empty = Growth(points: [], change: 0, rows: [], recordingSince: nil, availableRanges: [.week],
                           byCategoryRing: [])
        #expect(MenuBarModel.grewLine(empty) == "Grain will chart your disk as it records it.")

        var opened = 0
        menu.openMain = { opened += 1 }
        menu.openGrowth()
        #expect(sidebar.selection == .growth)
        menu.openHealth()
        #expect(sidebar.selection == .health && opened == 2)
    }

    @Test @MainActor func launchAtLoginRegistersAndUnregisters() {
        let item = FakeLoginItemService()
        let settings = SettingsStore(defaults: ScratchDefaults(), loginItem: item, systemReduceMotion: { false })
        #expect(!settings.launchAtLogin, "off by default")
        #expect(settings.showInMenuBar, "Show in menu bar is on by default")
        settings.setLaunchAtLogin(true)
        #expect(settings.launchAtLogin && item.calls == ["register"])
        settings.setLaunchAtLogin(false)
        #expect(!settings.launchAtLogin && item.calls == ["register", "unregister"])
        #expect(settings.launchAtLoginError == nil)

        // Show in menu bar is kept.
        let defaults = ScratchDefaults()
        SettingsStore(defaults: defaults, loginItem: item).showInMenuBar = false
        #expect(!SettingsStore(defaults: defaults, loginItem: item).showInMenuBar)
    }
}

extension WindowRenderTests {
    /// The menu bar popover drawn in both themes (with the window suite).
    @Suite @MainActor struct MenuBarTestsPopover {
        @Test func popoverRendersLightAndDark() async {
            for theme in ThemeID.allCases {
                for kind in AuditMenuBar.allCases {
                    let app = AppModel(launchArgs: LaunchArgs([:], release: false),
                                       engine: EngineClient(engine: FakeEngine()), probe: FullDiskAccess(),
                                       settings: .scratch())
                    scanned(app, free: 72 * gb)
                    let menu = kind.model(app)
                    let name = "menubar-\(kind.rawValue)-\(theme)"
                    let audit = UIAudit.shared
                    let (wasEnabled, wasScreen) = (audit.isEnabled, audit.screen)
                    audit.isEnabled = true
                    audit.screen = name
                    audit.clear(screen: name)
                    let host = OffscreenHost(AuditMenuBar.view(menu), size: AuditMenuBar.size)
                    host.setAppearance(theme)
                    await host.settle()
                    await host.settle()
                    let rep = host.snapshot()
                    host.save(name)
                    let strings = audit.shownStrings(screen: name)
                    let issues = audit.drain(screen: name)
                    audit.clear(screen: name)
                    audit.isEnabled = wasEnabled
                    audit.screen = wasScreen
                    host.close()
                    #expect(issues.isEmpty, "\(name): \(issues.map { "\($0.kind): \($0.detail)" })")
                    #expect(strings.contains("72 GB free"), "\(name)")
                    #expect(strings.contains("of 494 GB on Macintosh HD"))
                    #expect(strings.contains("Grew this week"))
                    #expect(strings.contains("+19 GB, mostly Docker (+15 GB)"))
                    #expect(strings.contains("Suggestions"))
                    #expect(strings.contains("Open Grain") && strings.contains("Quit Grain"))
                    #expect(strings.contains("Settings…"))
                    #expect(strings.contains("Clean") && strings.contains("Review"))
                    switch kind {
                    case .normal:
                        #expect(strings.contains("Storage is behaving normally"))
                        #expect(strings.contains("Watching"))
                    case .unusual:
                        #expect(strings.contains("2 things look unusual"))
                        #expect(strings.contains("Full in about 4 months"))
                        #expect(strings.contains("Get a heads-up when space runs low or something grows fast"))
                        #expect(strings.contains("Turn on"))
                    }
                    #expect(rep.drawnSamples(pointWidth: 320) > 100, "\(name): drawn")
                }
            }
        }
    }
}
