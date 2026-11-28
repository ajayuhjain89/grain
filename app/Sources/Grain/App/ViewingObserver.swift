import AppKit
import Foundation

/// Whether someone can actually see Grain's main window: it is open, shown
/// and not covered (`NSWindow.occlusionState` has `.visible`: not
/// minimized, hidden, on another Space or under other windows), the screen
/// isn't locked, the display isn't asleep and this login session is the
/// one on screen. A window that is open but that nobody can see costs what
/// a closed one does: live batches once a minute, nothing warmed or rebuilt
/// (the window-open follow-up to on-screen finding F5, where a locked Mac
/// with the window open spent 60 % of a core on it).
///
/// The notifications come from centers passed in, so tests post their own.
@MainActor
final class ViewingObserver {
    /// The screen-lock notifications loginwindow posts (distributed).
    static let screenLocked = Notification.Name("com.apple.screenIsLocked")
    static let screenUnlocked = Notification.Name("com.apple.screenIsUnlocked")

    /// Called with the new value whenever `viewing` changes.
    var onChange: ((Bool) -> Void)?

    /// A window is open (the main window or Settings, as `Lifecycle`
    /// counts them).
    private(set) var windowOpen = true
    /// The main window is shown and not covered; true until one is watched.
    private(set) var windowVisible = true
    private(set) var screenIsLocked = false
    private(set) var displayAsleep = false
    /// Fast user switching moved to another session.
    private(set) var sessionInactive = false

    var viewing: Bool {
        windowOpen && windowVisible && !screenIsLocked && !displayAsleep && !sessionInactive
    }

    private let local: NotificationCenter
    private let isVisible: (NSWindow) -> Bool
    private weak var window: NSWindow?
    private var windowObserver: (any NSObjectProtocol)?
    private var observers: [(NotificationCenter, any NSObjectProtocol)] = []

    /// `isVisible` reads a window's occlusion (tests pass their own).
    init(workspace: NotificationCenter = NSWorkspace.shared.notificationCenter,
         distributed: NotificationCenter = DistributedNotificationCenter.default(),
         local: NotificationCenter = .default,
         isVisible: @escaping (NSWindow) -> Bool = { $0.occlusionState.contains(.visible) }) {
        self.local = local
        self.isVisible = isVisible
        observe(distributed, Self.screenLocked) { $0.screenIsLocked = true }
        observe(distributed, Self.screenUnlocked) { $0.screenIsLocked = false }
        observe(workspace, NSWorkspace.screensDidSleepNotification) { $0.displayAsleep = true }
        observe(workspace, NSWorkspace.screensDidWakeNotification) { $0.displayAsleep = false }
        observe(workspace, NSWorkspace.sessionDidResignActiveNotification) { $0.sessionInactive = true }
        observe(workspace, NSWorkspace.sessionDidBecomeActiveNotification) { $0.sessionInactive = false }
    }

    isolated deinit {
        for (center, token) in observers { center.removeObserver(token) }
        if let windowObserver { local.removeObserver(windowObserver) }
    }

    /// Follow `window`'s occlusion (the main window; a new one replaces the
    /// last).
    func watch(_ window: NSWindow) {
        guard window !== self.window else { return }
        if let windowObserver { local.removeObserver(windowObserver) }
        self.window = window
        windowObserver = local.addObserver(forName: NSWindow.didChangeOcclusionStateNotification,
                                           object: window, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self, let window = self.window else { return }
                self.update { $0.windowVisible = self.isVisible(window) }
            }
        }
        update { $0.windowVisible = isVisible(window) }
    }

    /// Whether any window is open changed.
    func setWindowOpen(_ open: Bool) {
        update { $0.windowOpen = open }
    }

    private func observe(_ center: NotificationCenter, _ name: Notification.Name,
                         _ change: @escaping @MainActor (ViewingObserver) -> Void) {
        let token = center.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self else { return }
                self.update(change)
            }
        }
        observers.append((center, token))
    }

    private func update(_ change: (ViewingObserver) -> Void) {
        let was = viewing
        change(self)
        if viewing != was { onChange?(viewing) }
    }
}
