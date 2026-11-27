import Foundation
import Observation
import UserNotifications
@preconcurrency import GrainFFI

/// What the app needs of the system's notification center. The app's own is
/// `SystemNotificationCenter`; tests pass a fake, and `swift test` never
/// touches the real one (it needs a real app bundle).
protocol NotificationCenterAPI: Sendable {
    /// What the user has decided; never asks.
    func authorizationStatus() async -> UNAuthorizationStatus
    /// Ask macOS for permission (the system's own prompt, once); whether it
    /// was granted.
    func requestAuthorization() async -> Bool
    /// Deliver `r` now.
    func add(_ r: NotificationRequest) async
}

/// `UNUserNotificationCenter`.
struct SystemNotificationCenter: NotificationCenterAPI {
    /// Whether this process is a real app bundle (the center crashes
    /// otherwise) that may notify at all: not a fixture, audit, smoke or
    /// perf launch.
    static func isAvailable(_ args: LaunchArgs, bundle: Bundle = .main) -> Bool {
        bundle.bundleURL.pathExtension == "app" && bundle.bundleIdentifier != nil && LiveController.allowed(args)
    }

    func authorizationStatus() async -> UNAuthorizationStatus {
        await UNUserNotificationCenter.current().notificationSettings().authorizationStatus
    }

    func requestAuthorization() async -> Bool {
        (try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound])) ?? false
    }

    func add(_ r: NotificationRequest) async {
        let content = UNMutableNotificationContent()
        content.title = r.title
        content.body = r.body
        content.userInfo = [NotificationService.routeKey: r.route.key]
        try? await UNUserNotificationCenter.current().add(
            UNNotificationRequest(identifier: r.id, content: content, trigger: nil))
    }

    /// Receive the clicks (`didReceive`) and show notifications while Grain
    /// is in front; `onRoute` is told the screen a click leads to.
    @MainActor
    func install(onRoute: @escaping @MainActor (Route) -> Void) {
        ClickHandler.shared.onRoute = onRoute
        UNUserNotificationCenter.current().delegate = ClickHandler.shared
    }

    private final class ClickHandler: NSObject, UNUserNotificationCenterDelegate, @unchecked Sendable {
        static let shared = ClickHandler()
        @MainActor var onRoute: (@MainActor (Route) -> Void)?

        func userNotificationCenter(_ center: UNUserNotificationCenter,
                                    didReceive response: UNNotificationResponse) async {
            let key = response.notification.request.content.userInfo[NotificationService.routeKey] as? String
            guard let route = key.flatMap(Route.init(key:)) else { return }
            await MainActor.run { onRoute?(route) }
        }

        func userNotificationCenter(_ center: UNUserNotificationCenter,
                                    willPresent notification: UNNotification) async
            -> UNNotificationPresentationOptions {
            [.banner]
        }
    }
}

/// The centre of a process that can't notify (tests, fixtures, the UI audit):
/// permission is refused and nothing is delivered.
struct UnavailableNotificationCenter: NotificationCenterAPI {
    func authorizationStatus() async -> UNAuthorizationStatus { .denied }
    func requestAuthorization() async -> Bool { false }
    func add(_ r: NotificationRequest) async {}
}

extension Route {
    /// The name carried in a notification's user info.
    var key: String {
        switch self {
        case .liveActivity: "liveActivity"
        case .health: "health"
        case .suggestions: "suggestions"
        case .growth: "growth"
        }
    }

    init?(key: String) {
        switch key {
        case "liveActivity": self = .liveActivity
        case "health": self = .health
        case "suggestions": self = .suggestions
        case "growth": self = .growth
        default: return nil
        }
    }
}

extension SidebarItem {
    /// The screen a notification's route opens.
    init(route: Route) {
        switch route {
        case .liveActivity: self = .liveActivity
        case .health: self = .health
        case .suggestions: self = .suggestions
        case .growth: self = .growth
        }
    }
}

/// Notifications (spec §5.8). Rust decides what to notify
/// (`pending_notifications`); this delivers it.
///
/// - **Never asks at a surprising moment:** `start()` only reads the
///   status. macOS is asked from the card's Turn on (`turnOn`) or a
///   Settings switch turned on (`switchedOn`), never otherwise.
/// - **Delivers only when authorised:** without permission the engine isn't
///   asked, so nothing is marked as sent; alerts still land in Live
///   activity's list.
/// - **A click** opens the main window on the route's screen (`onRoute`).
@MainActor
@Observable
final class NotificationService {
    /// What macOS says; `.notDetermined` until the user answers.
    private(set) var status: UNAuthorizationStatus = .notDetermined
    /// Opens Grain on a notification's screen (`Lifecycle`).
    @ObservationIgnored var onRoute: (Route) -> Void = { _ in }
    /// How often the engine is asked for pending notifications.
    static let period: Duration = .seconds(60)
    /// The user info key of a notification's route.
    nonisolated static let routeKey = "route"
    /// The offer's words (spec §5.8; the popover's line says the same).
    nonisolated static let offerText = "Get a heads-up when space runs low or something grows fast"
    nonisolated static let needsPermission = "Needs permission"

    @ObservationIgnored let center: any NotificationCenterAPI
    @ObservationIgnored private let settings: SettingsStore
    @ObservationIgnored private let engine: @MainActor () -> (any EngineAPI)?
    @ObservationIgnored private let scanning: @MainActor () -> Bool
    /// The first catch-up is over (an index is loaded, not catching up).
    @ObservationIgnored private let caughtUp: @MainActor () -> Bool
    @ObservationIgnored private let now: () -> Date
    @ObservationIgnored private let sleeper: any Sleeper
    @ObservationIgnored private var poll: Task<Void, Never>?

    init(center: any NotificationCenterAPI, settings: SettingsStore,
         engine: @escaping @MainActor () -> (any EngineAPI)?, scanning: @escaping @MainActor () -> Bool = { false },
         caughtUp: @escaping @MainActor () -> Bool = { true }, now: @escaping () -> Date = Date.init,
         sleeper: any Sleeper = TaskSleeper()) {
        self.center = center
        self.settings = settings
        self.engine = engine
        self.scanning = scanning
        self.caughtUp = caughtUp
        self.now = now
        self.sleeper = sleeper
    }

    /// Notifications may be delivered.
    var authorised: Bool {
        switch status {
        case .authorized, .provisional, .ephemeral: true
        default: false
        }
    }

    // MARK: - permission

    /// Read what the user decided. Never asks.
    func refresh() async {
        let fresh = await center.authorizationStatus()
        if fresh != status { status = fresh }
    }

    /// The one-time offer is showing: not answered yet, macOS hasn't been
    /// asked, and the first catch-up is over.
    var offersCard: Bool {
        !settings.notificationCardShown && status == .notDetermined && caughtUp()
    }

    /// The card's Turn on: ask macOS (once), and the card is gone either way.
    func turnOn() async {
        settings.notificationCardShown = true
        await requestIfNeeded()
    }

    /// The card's Not now: it doesn't come back.
    func notNow() {
        settings.notificationCardShown = true
    }

    /// A Settings switch was turned on: ask macOS if it hasn't been asked.
    func switchedOn() async {
        await requestIfNeeded()
    }

    private func requestIfNeeded() async {
        await refresh()
        guard status == .notDetermined else { return }
        _ = await center.requestAuthorization()
        await refresh()
    }

    /// A kind that is on but can't be delivered yet: Settings shows
    /// "Needs permission" beside it.
    func needsPermission(kindOn: Bool) -> Bool {
        kindOn && !authorised
    }

    // MARK: - delivery

    /// Read the status, install the click handler and ask the engine every
    /// 60 s. Never asks for permission.
    func start() {
        guard poll == nil else { return }
        installClickHandler()
        let sleeper = sleeper
        poll = Task { [weak self] in
            await self?.refresh()
            while !Task.isCancelled {
                await self?.deliverPending()
                do { try await sleeper.sleep(for: Self.period) } catch { return }
            }
        }
    }

    func stop() {
        poll?.cancel()
        poll = nil
    }

    /// Ask the engine what to notify and deliver it, when authorised
    /// (otherwise the engine isn't asked: nothing is marked as sent).
    /// Returns how many were delivered.
    @discardableResult
    func deliverPending() async -> Int {
        await refresh()
        guard authorised, let engine = engine() else { return 0 }
        let stamp = Int64(now().timeIntervalSince1970)
        guard let requests = try? await engine.pendingNotifications(now: stamp, scanning: scanning()) else { return 0 }
        for r in requests { await center.add(r) }
        return requests.count
    }

    // MARK: - clicks

    /// A notification was clicked: open Grain on its screen.
    func clicked(_ route: Route) {
        onRoute(route)
    }

    private func installClickHandler() {
        (center as? SystemNotificationCenter)?.install { [weak self] route in self?.clicked(route) }
    }
}
