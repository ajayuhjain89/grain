import AppKit
import Foundation
import SwiftUI
import Testing
import UserNotifications
@preconcurrency import GrainFFI
@testable import Grain

/// A notification center that records, and answers the permission prompt
/// as told.
private final class FakeCenter: NotificationCenterAPI, @unchecked Sendable {
    private let lock = NSLock()
    private var _status: UNAuthorizationStatus
    private var _requests = 0
    private var _added: [NotificationRequest] = []
    /// What the prompt answers.
    var grants = true

    init(status: UNAuthorizationStatus = .notDetermined) { _status = status }

    var requests: Int { lock.withLock { _requests } }
    var added: [NotificationRequest] { lock.withLock { _added } }
    func set(_ status: UNAuthorizationStatus) { lock.withLock { _status = status } }

    func authorizationStatus() async -> UNAuthorizationStatus { lock.withLock { _status } }

    func requestAuthorization() async -> Bool {
        lock.withLock {
            _requests += 1
            _status = grants ? .authorized : .denied
            return grants
        }
    }

    func add(_ r: NotificationRequest) async { lock.withLock { _added.append(r) } }
}

private func request(_ id: String = "n1", route: Route = .liveActivity) -> NotificationRequest {
    NotificationRequest(id: id, kind: .fastGrowth, title: "Something is growing fast",
                        body: "Docker's data grew 6 GB in the last 10 minutes.", route: route)
}

private let disk = DiskInfo(
    name: "Macintosh HD", capacity: 494_000_000_000, free: 72_000_000_000, purgeable: nil,
    used: 422_000_000_000, unattributed: 0, macos: 0, systemData: 0, everythingElse: 0,
    categoryBytes: Array(repeating: 0, count: 17), files: 1)

@MainActor
private struct Rig {
    let fake = FakeEngine()
    let center: FakeCenter
    let settings = SettingsStore.scratch()
    let app: AppModel

    init(status: UNAuthorizationStatus = .notDetermined) {
        center = FakeCenter(status: status)
        app = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: fake),
                       probe: FullDiskAccess(), settings: settings, notificationCenter: center)
        app.scanFinished(ScanSummary(generation: 1, files: 1, skipped: 0, elapsedMs: 1, snapshotSaved: true,
                                     disk: disk))
    }

    var service: NotificationService { app.notifications }
}

@MainActor private func waitUntil(_ timeout: Duration = .seconds(10), _ condition: () -> Bool) async -> Bool {
    let clock = ContinuousClock()
    let deadline = clock.now + timeout
    while !condition() {
        if clock.now > deadline { return false }
        try? await Task.sleep(for: .milliseconds(10))
    }
    return true
}

@Suite struct NotificationServiceTests {
    @Test @MainActor func neverAsksAtLaunch() async {
        let r = Rig()
        r.service.start()
        _ = await r.service.deliverPending()
        await r.service.refresh()
        r.service.stop()
        #expect(r.center.requests == 0, "starting and polling only read the status")
        #expect(r.service.offersCard, "the offer waits on Storage Health")
        #expect(r.fake.pendingAsked.isEmpty, "without permission the engine isn't asked")
    }

    @Test @MainActor func turnOnAsksOnceAndHidesTheCard() async {
        let r = Rig()
        #expect(r.service.offersCard)
        await r.service.turnOn()
        #expect(r.center.requests == 1)
        #expect(r.service.authorised)
        #expect(!r.service.offersCard)
        #expect(r.settings.notificationCardShown)
        // A Settings switch afterwards doesn't ask again.
        await r.service.switchedOn()
        #expect(r.center.requests == 1)
        // A refusal hides the card too, and a second Turn on doesn't ask.
        let denied = Rig()
        denied.center.grants = false
        await denied.service.turnOn()
        #expect(denied.center.requests == 1 && !denied.service.authorised && !denied.service.offersCard)
        await denied.service.turnOn()
        #expect(denied.center.requests == 1)
    }

    @Test @MainActor func notNowHidesTheCardForGood() async {
        let r = Rig()
        r.service.notNow()
        #expect(!r.service.offersCard)
        #expect(r.center.requests == 0)
        // A new launch with the same settings: still gone.
        let again = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: FakeEngine()),
                             probe: FullDiskAccess(), settings: SettingsStore(defaults: r.settings.defaults),
                             notificationCenter: r.center)
        again.scanFinished(ScanSummary(generation: 1, files: 1, skipped: 0, elapsedMs: 1, snapshotSaved: true,
                                       disk: disk))
        #expect(!again.notifications.offersCard)
        // Turning a kind on in Settings still asks.
        await r.service.switchedOn()
        #expect(r.center.requests == 1)
    }

    @Test @MainActor func theCardWaitsForTheFirstCatchUp() {
        let center = FakeCenter()
        let app = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: FakeEngine()),
                           probe: FullDiskAccess(), settings: .scratch(), notificationCenter: center)
        #expect(!app.notifications.offersCard, "no index yet")
    }

    @Test @MainActor func needsPermissionShowsUntilAuthorised() async {
        let r = Rig()
        await r.service.refresh()
        #expect(r.service.needsPermission(kindOn: r.settings.notifyFastGrowth))
        #expect(r.service.needsPermission(kindOn: r.settings.notifyLowSpace))
        #expect(r.service.needsPermission(kindOn: r.settings.notifyHealth))
        #expect(!r.service.needsPermission(kindOn: r.settings.notifyWeekly), "off kinds say nothing")
        #expect(!r.service.needsPermission(kindOn: r.settings.notifyNewReclaimable))
        await r.service.turnOn()
        #expect(!r.service.needsPermission(kindOn: r.settings.notifyFastGrowth))
        // The tab says so, in both themes.
        let strings = await shownStrings(NotificationsSettings(settings: r.settings, service: Rig().service)
            .frame(width: 520, height: 700).background(Tokens.sheet), size: CGSize(width: 520, height: 700),
                                         name: "notifications-needs-permission").0
        #expect(strings.contains("Needs permission"))
    }

    @Test @MainActor func deliversOnlyWhenAuthorised() async {
        let r = Rig()
        r.fake.pendingHandler = { _, _ in [request("a"), request("b", route: .growth)] }
        #expect(await r.service.deliverPending() == 0)
        #expect(r.center.added.isEmpty)
        #expect(r.fake.pendingAsked.isEmpty)
        await r.service.turnOn()
        #expect(await r.service.deliverPending() == 2)
        #expect(r.center.added.map(\.id) == ["a", "b"])
        #expect(r.fake.pendingAsked.count == 1 && r.fake.pendingAsked[0].scanning == false)
        // Permission taken away in System Settings: nothing more.
        r.center.set(.denied)
        #expect(await r.service.deliverPending() == 0)
        #expect(r.center.added.count == 2)
    }

    @Test @MainActor func clickRoutesToTheScreen() async {
        let r = Rig()
        var routes: [Route] = []
        r.service.onRoute = { routes.append($0) }
        for route in [Route.liveActivity, .health, .suggestions, .growth] { r.service.clicked(route) }
        #expect(routes == [.liveActivity, .health, .suggestions, .growth])
        #expect([Route.liveActivity, .health, .suggestions, .growth].map { SidebarItem(route: $0) }
                == [.liveActivity, .health, .suggestions, .growth])
        // The route survives the notification's user info.
        for route in [Route.liveActivity, .health, .suggestions, .growth] {
            #expect(Route(key: route.key) == route)
        }
        #expect(Route(key: "nope") == nil)
        // The lifecycle opens the main window on that screen.
        let lifecycle = Lifecycle(app: r.app, policy: NoPolicy())
        var opened = 0
        lifecycle.menu.openMain = { opened += 1 }
        r.service.clicked(.health)
        #expect(lifecycle.sidebar.selection == .health && opened == 1)
        r.service.clicked(.growth)
        #expect(lifecycle.sidebar.selection == .growth && opened == 2)
    }

    @Test @MainActor func theMenuBarOffersTheSameCard() async {
        let r = Rig()
        let lifecycle = Lifecycle(app: r.app, policy: NoPolicy())
        let notice = lifecycle.menu.activeNotice
        #expect(notice?.text == "Get a heads-up when space runs low or something grows fast")
        #expect(notice?.action == "Turn on")
        notice?.perform()
        #expect(await waitUntil { r.center.requests == 1 })
        #expect(await waitUntil { lifecycle.menu.activeNotice == nil })
    }

    @Test @MainActor func settingsChangePushesOverTimeSettings() async {
        let r = Rig()
        r.settings.alertBytes = 10_000_000_000
        #expect(await waitUntil { r.fake.live.overTimeSettings.count == 1 })
        r.settings.lowSpacePercent = 15
        r.settings.sensitivity = .high
        r.settings.notifyWeekly = true
        #expect(await waitUntil { r.fake.live.overTimeSettings.count == 4 })
        let last = r.fake.live.overTimeSettings.last!
        #expect(last.alertBytes == 10_000_000_000)
        #expect(last.alertWindowSecs == 600)
        #expect(last.lowSpaceRatio == 0.15)
        #expect(last.sensitivity == .high)
        #expect(last.notify.weekly && last.notify.fastGrowth)
        #expect(last.tzOffsetSecs == Int32(TimeZone.current.secondsFromGMT()))
        // The menu bar's amber follows the level.
        let lifecycle = Lifecycle(app: r.app, policy: NoPolicy())
        #expect(lifecycle.menu.lowSpaceRatio == 0.15)
    }

    @Test @MainActor func resetRestoresDefaults() async {
        let r = Rig()
        let s = r.settings
        s.notifyFastGrowth = false
        s.notifyWeekly = true
        s.notifyNewReclaimable = true
        s.alertBytes = 20_000_000_000
        s.alertWindowSecs = 1_800
        s.lowSpacePercent = 5
        s.sensitivity = .low
        s.buildBytes = 50_000_000_000
        s.notificationCardShown = true
        #expect(await waitUntil { r.fake.live.overTimeSettings.count == 8 })
        s.resetNotificationDefaults()
        #expect(s.overTimeSettings(tzOffsetSecs: 0) == OverTimeSettings.defaults(tzOffsetSecs: 0))
        #expect(s.notificationCardShown, "the one-time offer stays answered")
        // One push for the whole reset.
        #expect(await waitUntil { r.fake.live.overTimeSettings.count == 9 })
        #expect(r.fake.live.overTimeSettings.last == OverTimeSettings.defaults(
            tzOffsetSecs: Int32(TimeZone.current.secondsFromGMT())))
        // And they were saved: a new store reads the defaults.
        #expect(SettingsStore(defaults: s.defaults).overTimeSettings(tzOffsetSecs: 0)
                == OverTimeSettings.defaults(tzOffsetSecs: 0))
    }

    @Test @MainActor func settingsSurviveARelaunch() {
        let r = Rig()
        r.settings.alertBytes = 2_000_000_000
        r.settings.alertWindowSecs = 300
        r.settings.lowSpacePercent = 20
        r.settings.sensitivity = .low
        r.settings.buildBytes = 5_000_000_000
        r.settings.notifyHealth = false
        let again = SettingsStore(defaults: r.settings.defaults)
        #expect(again.overTimeSettings(tzOffsetSecs: 0) == r.settings.overTimeSettings(tzOffsetSecs: 0))
        #expect(again.alertBytes == 2_000_000_000 && !again.notifyHealth && again.sensitivity == .low)
        // A value that isn't a choice falls back to the default.
        r.settings.defaults.set(NSNumber(value: 7), forKey: SettingsStore.Keys.lowSpacePercent)
        #expect(SettingsStore(defaults: r.settings.defaults).lowSpacePercent == 10)
    }

    @Test @MainActor func thePollDeliversEverySixtySeconds() async {
        let r = Rig(status: .authorized)
        r.fake.pendingHandler = { _, _ in [request()] }
        let sleeper = ManualSleeper()
        let service = NotificationService(center: r.center, settings: r.settings, engine: { r.app.engine },
                                          sleeper: sleeper)
        service.start()
        #expect(await waitUntil { r.center.added.count == 1 })
        _ = await sleeper.untilSleeping()
        sleeper.wake()
        #expect(await waitUntil { r.center.added.count == 2 })
        service.stop()
    }
}

@MainActor
private final class NoPolicy: ActivationPolicyControl {
    func set(_ policy: NSApplication.ActivationPolicy) {}
    func activate() {}
}

extension WindowRenderTests {
    /// The notification card and Settings › Notifications, drawn in windows
    /// in both themes (so with the window suite, alone).
    @Suite @MainActor struct NotificationRenderTests {
        private func render<V: View>(_ view: V, size: CGSize, theme: ThemeID, name: String) async
            -> (Set<String>, NSBitmapImageRep) {
            let audit = UIAudit.shared
            let (wasEnabled, wasScreen) = (audit.isEnabled, audit.screen)
            audit.isEnabled = true
            audit.screen = name
            audit.clear(screen: name)
            let host = OffscreenHost(view, size: size)
            host.setAppearance(theme)
            await host.settle()
            await host.settle()
            let rep = host.snapshot()
            host.save(name)
            let strings = audit.shownStrings(screen: name)
            audit.clear(screen: name)
            audit.isEnabled = wasEnabled
            audit.screen = wasScreen
            host.close()
            return (strings, rep)
        }

        @Test func theCard() async {
            for theme in ThemeID.allCases {
                let view = NotificationCard().padding(44).frame(width: 860, height: 140, alignment: .top)
                    .background(ReclaimStyle.page)
                let (strings, rep) = await render(view, size: CGSize(width: 860, height: 140), theme: theme,
                                                  name: "notification-card-\(theme)")
                #expect(strings.contains("Get a heads-up when space runs low or something grows fast"), "\(theme)")
                #expect(strings.contains("Turn on") && strings.contains("Not now"))
                #expect(rep.drawnSamples(pointWidth: 860, step: 2) > 40, "a quiet line, not a card")
            }
        }

        @Test func theTab() async {
            for theme in ThemeID.allCases {
                let r = Rig()
                let view = NotificationsSettings(settings: r.settings, service: r.service)
                    .frame(width: 520, height: 760).background(Tokens.sheet)
                let (strings, rep) = await render(view, size: CGSize(width: 520, height: 760), theme: theme,
                                                  name: "settings-notifications-\(theme)")
                for text in ["Let me know when", "Something grows fast", "Free space runs low",
                             "Storage Health finds something unusual", "Weekly summary",
                             "A scan finds more than 20 GB to free up", "Needs permission", "Limits",
                             "Grows fast means", "Low space means free space below", "Storage Health",
                             "Jump sensitivity", "Build artifacts piling up", "Reset to defaults"] {
                    #expect(strings.contains(text), "\(theme): \(text)")
                }
                #expect(rep.drawnSamples(pointWidth: 520, step: 4) > 300)
            }
        }

        @Test func theTabWithPermission() async {
            let r = Rig(status: .authorized)
            await r.service.refresh()
            let view = NotificationsSettings(settings: r.settings, service: r.service)
                .frame(width: 520, height: 760).background(Tokens.sheet)
            let (strings, _) = await render(view, size: CGSize(width: 520, height: 760), theme: .light,
                                            name: "settings-notifications-allowed")
            #expect(!strings.contains("Needs permission"))
        }

        @Test func healthShowsTheCardOnce() async {
            let r = Rig()
            let health = HealthModel(app: r.app)
            let view = HealthScreen(app: r.app, model: health, windowWidth: 1280)
                .frame(width: 1280, height: 800)
            let (strings, _) = await render(view, size: CGSize(width: 1280, height: 800), theme: .light,
                                            name: "health-notification-card")
            #expect(strings.contains("Get a heads-up when space runs low or something grows fast"))
            r.service.notNow()
            let (after, _) = await render(view, size: CGSize(width: 1280, height: 800), theme: .light,
                                          name: "health-notification-card-gone")
            #expect(!after.contains("Get a heads-up when space runs low or something grows fast"))
        }
    }
}
