import AppKit
import Observation

/// Settings › Appearance › Theme.
enum ThemePreference: String, Sendable, CaseIterable {
    /// Follow macOS.
    case system, light, dark
}

/// The app's theme: applies the preference to `NSApp.appearance` and
/// publishes the theme the key window actually draws in.
@Observable
@MainActor
final class AppearanceStore {
    /// The user's choice; setting it applies it at once.
    var theme: ThemePreference {
        didSet { apply() }
    }
    /// The theme the key window (else the app) draws in now.
    private(set) var effective: ThemeID

    @ObservationIgnored private var observers: [Any] = []

    init(theme: ThemePreference = .system) {
        self.theme = theme
        effective = .light
        apply()
        // KVO and the notification may arrive on any thread; hop to main.
        // Both stop with the store: the KVO token invalidates itself when
        // released, and the notification token removes itself (below).
        observers = [
            NSApplication.shared.observe(\.effectiveAppearance) { [weak self] _, _ in
                DispatchQueue.main.async { MainActor.assumeIsolated { self?.refresh() } }
            },
            NotificationToken(name: NSWindow.didBecomeKeyNotification) { [weak self] in
                DispatchQueue.main.async { MainActor.assumeIsolated { self?.refresh() } }
            },
        ]
    }

    /// The `NSApp.appearance` for a preference: `nil` follows macOS.
    static func appearance(for theme: ThemePreference) -> NSAppearance? {
        switch theme {
        case .system: nil
        case .light: NSAppearance(named: .aqua)
        case .dark: NSAppearance(named: .darkAqua)
        }
    }

    private func apply() {
        NSApplication.shared.appearance = Self.appearance(for: theme)
        refresh()
    }

    /// Re-read the effective theme; assigns only on a change, so observers
    /// aren't woken for nothing.
    private func refresh() {
        let app = NSApplication.shared
        let now = ThemeID(app.keyWindow?.effectiveAppearance ?? app.effectiveAppearance)
        if now != effective { effective = now }
    }
}

/// A NotificationCenter block observer that is removed when released.
private final class NotificationToken {
    private let token: NSObjectProtocol

    init(name: Notification.Name, _ body: @escaping @Sendable () -> Void) {
        token = NotificationCenter.default.addObserver(forName: name, object: nil, queue: nil) { _ in body() }
    }

    deinit {
        NotificationCenter.default.removeObserver(token)
    }
}
