import AppKit
import Observation
import SwiftUI

/// What the window lifecycle changes about the app: its activation policy
/// (`.accessory` hides the Dock icon). Tests pass a fake that only records.
@MainActor
protocol ActivationPolicyControl: AnyObject {
    func set(_ policy: NSApplication.ActivationPolicy)
    /// Bring the app to the front (Open Grain, Settings… from the menu bar).
    func activate()
}

/// `NSApp.setActivationPolicy` and `NSApp.activate()`.
@MainActor
final class AppActivationPolicy: ActivationPolicyControl {
    func set(_ policy: NSApplication.ActivationPolicy) {
        guard NSApp.activationPolicy() != policy else { return }
        NSApp.setActivationPolicy(policy)
    }

    func activate() { NSApp.activate() }
}

/// Whether this launch is a launch at login (spec §5.7: Grain then starts
/// in the menu bar, without a window): the `--login` argument, or the
/// open-application Apple event macOS sends a login item.
enum LoginLaunch {
    static let argument = "--login"

    static func isLogin(arguments: [String], event: NSAppleEventDescriptor?) -> Bool {
        arguments.contains(argument) || isLoginItemEvent(event)
    }

    /// `kAEOpenApplication` with `keyAEPropData` = `keyAELaunchedAsLogInItem`.
    static func isLoginItemEvent(_ event: NSAppleEventDescriptor?) -> Bool {
        guard let event, event.eventClass == AEEventClass(kCoreEventClass),
              event.eventID == AEEventID(kAEOpenApplication) else { return false }
        return event.paramDescriptor(forKeyword: AEKeyword(keyAEPropData))?.enumCodeValue
            == OSType(keyAELaunchedAsLogInItem)
    }
}

/// The app's lifecycle (spec §5.7), Grain's `NSApplicationDelegate`:
///
/// - It owns the app model, the sidebar's models and the menu bar's, so
///   they live (and the disk stays watched) while no window is open.
/// - **Show in menu bar on:** closing the last window keeps Grain running;
///   the Dock icon hides (`.accessory`) until a window opens again, and on
///   entering that mode the engine compacts its index if it is idle.
/// - **Show in menu bar off:** closing the last window quits, as before.
/// - **Launch at login:** the first window doesn't show.
/// - **Quit:** the snapshot is saved, the Quit sample taken and the history
///   flushed before the app exits, for at most `quitBudget`.
@MainActor
final class Lifecycle: NSObject, NSApplicationDelegate {
    let app: AppModel
    let sidebar: SidebarModel
    let menu: MenuBarModel
    /// Whether someone can see the main window: the app model (live
    /// cadence, the engine's `setViewing`) follows it.
    let viewing: ViewingObserver
    private let policy: any ActivationPolicyControl
    /// The Dock icon is hidden: no window is open and Grain stays in the
    /// menu bar.
    private(set) var accessory = false
    /// A launch at login with Show in menu bar on: the main window closes as
    /// soon as it appears (once).
    private(set) var hidesFirstWindow: Bool
    /// The main window, once it has appeared.
    private(set) weak var mainWindow: NSWindow?

    private var booting: Task<Void, Never>?
    private var quitting = false
    private var quitReplied = false
    private var observers: [any NSObjectProtocol] = []
    /// Applies Settings › Appearance › Theme to the app, whether or not a
    /// window is open (made at launch: it sets `NSApp.appearance`).
    private var appearance: AppearanceStore?

    /// The longest a quit waits for the save, the sample and the flush.
    static let quitBudget: Duration = .milliseconds(1_500)

    /// The app's own (made by `NSApplicationDelegateAdaptor`).
    override convenience init() {
        self.init(app: AppModel(), policy: AppActivationPolicy(),
                  login: LoginLaunch.isLogin(arguments: CommandLine.arguments, event: nil))
    }

    init(app: AppModel, policy: any ActivationPolicyControl, login: Bool = false,
         viewing: ViewingObserver? = nil) {
        self.app = app
        self.policy = policy
        let viewing = viewing ?? ViewingObserver()
        self.viewing = viewing
        viewing.onChange = { [weak app] seen in
            Task { await app?.setSeen(seen) }
        }
        let sidebar = MainWindow.initialSidebar(app)
        self.sidebar = sidebar
        menu = MenuBarModel(app: app, sidebar: sidebar)
        hidesFirstWindow = login && app.settings.showInMenuBar
        super.init()
        menu.bringForward = { [weak self] in self?.bringForward() }
        menu.revealMain = { [weak self] in self?.revealMain() }
        // A notification's click opens the main window on its screen.
        app.notifications.onRoute = { [weak self] route in self?.menu.open(route: route) }
    }

    // MARK: - NSApplicationDelegate

    func applicationWillFinishLaunching(_ notification: Notification) {
        // A login launch by argument: no Dock icon from the start.
        if hidesFirstWindow { enterAccessory() }
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        if !hidesFirstWindow, app.settings.showInMenuBar,
           LoginLaunch.isLoginItemEvent(NSAppleEventManager.shared().currentAppleEvent) {
            hidesFirstWindow = true
            enterAccessory()
            if let mainWindow { hideFirstWindow(mainWindow) }
        }
        appearance = AppearanceStore(theme: app.settings.theme)
        followAppearance()
        observeWindows()
        Task { await boot() }
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        !app.settings.showInMenuBar
    }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard !quitting, LiveController.allowed(app.launchArgs), app.hasIndex else { return .terminateNow }
        quitting = true
        // Gone at once: the sample, flush and save finish out of sight.
        for window in sender.windows where window.isVisible { window.orderOut(nil) }
        // Whichever comes first: the work done, or `quitBudget`. (A task group
        // waited for the work anyway, so a big save held the quit for 8 s,
        // and macOS ignored Quit in the menu bar meanwhile.) A save cut short
        // leaves the previous snapshot: it is written to a temp file and
        // renamed, and the next launch catches up from it.
        Task {
            await self.quit()
            self.replyToQuit(sender)
        }
        Task {
            try? await Task.sleep(for: Self.quitBudget)
            self.replyToQuit(sender)
        }
        return .terminateLater
    }

    /// Lets the pending quit go ahead, once.
    func replyToQuit(_ sender: NSApplication) {
        guard !quitReplied else { return }
        quitReplied = true
        sender.reply(toApplicationShouldTerminate: true)
    }

    // MARK: - launch

    /// Load the snapshot and start the models (once, whichever of the app's
    /// launch or the first window asks first).
    func boot() async {
        if booting == nil {
            let app = app
            let sidebar = sidebar
            booting = Task { await MainWindow.boot(app, sidebar) }
        }
        await booting?.value
        #if DEBUG
        if app.launchArgs.demo, let disk = app.disk { DemoDisk.seed(menu: menu, disk: disk) }
        #endif
    }

    /// The main window appeared in `window`.
    func attach(_ window: NSWindow) {
        guard mainWindow !== window else { return }
        mainWindow = window
        viewing.watch(window)
        if hidesFirstWindow { hideFirstWindow(window) }
    }

    private func hideFirstWindow(_ window: NSWindow) {
        hidesFirstWindow = false
        DispatchQueue.main.async { window.close() }
    }

    // MARK: - windows

    /// The app's windows changed: `open` of them are open (the main window,
    /// Settings; never the menu bar's popover). None open with Show in menu
    /// bar on: the Dock icon hides and the engine compacts once; one open:
    /// it shows again.
    func windowsChanged(open: Int) async {
        viewing.setWindowOpen(open > 0)
        await app.windowsOpen(open > 0)
        if open > 0 {
            guard accessory else { return }
            accessory = false
            policy.set(.regular)
            return
        }
        guard app.settings.showInMenuBar, !accessory else { return }
        enterAccessory()
        await app.compactIfIdle()
    }

    private func enterAccessory() {
        accessory = true
        policy.set(.accessory)
    }

    /// Open Grain, Settings…, Clean and Review in the menu bar: the Dock
    /// icon back and the app in front.
    private func bringForward() {
        if accessory {
            accessory = false
            policy.set(.regular)
        }
        policy.activate()
    }

    /// After Open Grain: the main window in front and key on the next turn
    /// (once `openWindow` has shown it), even if macOS refused to activate
    /// Grain (an Accessibility press activates nothing, unlike a click).
    private func revealMain() {
        DispatchQueue.main.async {
            MainActor.assumeIsolated { [weak self] in
                let window = self?.mainWindow.flatMap { $0.isVisible ? $0 : nil }
                    ?? NSApp.windows.first(where: Self.counts)
                guard let window else { return }
                window.makeKeyAndOrderFront(nil)
                if !NSApp.isActive { window.orderFrontRegardless() }
            }
        }
    }

    /// Whether `window` counts as one of the app's windows: a titled,
    /// normal-level window that is shown or minimized (not a panel, the
    /// popover or a sheet).
    static func counts(_ window: NSWindow) -> Bool {
        (window.isVisible || window.isMiniaturized) && window.styleMask.contains(.titled)
            && !(window is NSPanel) && window.level == .normal && window.sheetParent == nil
    }

    private func observeWindows() {
        let center = NotificationCenter.default
        for name in [NSWindow.didBecomeKeyNotification, NSWindow.didBecomeMainNotification,
                     NSWindow.willCloseNotification] {
            observers.append(center.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                // After the close has happened (the closing window is still
                // visible while it is told).
                DispatchQueue.main.async {
                    MainActor.assumeIsolated {
                        guard let self else { return }
                        let open = NSApp.windows.filter(Self.counts).count
                        Task { await self.windowsChanged(open: open) }
                    }
                }
            })
        }
    }

    // MARK: - appearance

    /// The theme and animations follow Settings with or without a window.
    private func followAppearance() {
        let (theme, animations) = withObservationTracking {
            (app.settings.theme, app.settings.animations)
        } onChange: { [weak self] in
            Task { @MainActor in self?.followAppearance() }
        }
        if appearance?.theme != theme { appearance?.theme = theme }
        Motion.preference = animations
    }

    // MARK: - quit

    /// Before the app exits: save the snapshot, take the Quit sample and
    /// flush the history (task 10 left them here).
    func quit() async {
        await app.prepareToQuit()
    }
}

/// Reports the window its view is in (the main window to `Lifecycle`).
struct HostWindowReader: NSViewRepresentable {
    let onWindow: (NSWindow) -> Void

    func makeNSView(context: Context) -> ReaderView {
        let view = ReaderView()
        view.onWindow = onWindow
        return view
    }

    func updateNSView(_ view: ReaderView, context: Context) {
        view.onWindow = onWindow
    }

    final class ReaderView: NSView {
        var onWindow: ((NSWindow) -> Void)?

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            if let window { onWindow?(window) }
        }
    }
}
