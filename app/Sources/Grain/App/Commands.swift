import AppKit
import Observation
import SwiftUI

/// What a keyboard shortcut or a menu bar command does (design §5, §30).
enum AppAction: String, CaseIterable, Sendable {
    case search
    case searchLevel
    case mapOrGrid
    case list
    case settings
    case inspector
    case clearFilters
    case rescan
    case quickLook
    case trash
    case back
    case escape
}

/// One row of the shortcut table.
struct KeyBinding: Sendable {
    let action: AppAction
    let title: String
    let key: KeyEquivalent
    let modifiers: EventModifiers
    /// Bare keys (Space, Esc) aren't menu key equivalents: one would take
    /// the key from the ⌘K field. The window's key routing
    /// (`QuickLookHost`) handles them outside text fields; the menu shows
    /// the command without the key.
    var routedByWindow = false

    /// The key as a menu shows it ("⌥⌘I", "Space").
    var keyText: String {
        var out = ""
        if modifiers.contains(.control) { out += "⌃" }
        if modifiers.contains(.option) { out += "⌥" }
        if modifiers.contains(.shift) { out += "⇧" }
        if modifiers.contains(.command) { out += "⌘" }
        switch key {
        case .space: out += "Space"
        case .escape: out += "Esc"
        case .delete: out += "⌫"
        default: out += String(key.character).uppercased()
        }
        return out
    }
}

/// The shortcuts (design §30) and the menu bar's "Go" menu, built from one
/// table so tests can check it.
struct AppCommands: Commands {
    let router: CommandRouter

    static let bindings: [KeyBinding] = [
        KeyBinding(action: .search, title: "Search", key: "k", modifiers: .command),
        KeyBinding(action: .searchLevel, title: "Search This Level", key: "f", modifiers: .command),
        KeyBinding(action: .mapOrGrid, title: "Map or Grid", key: "1", modifiers: .command),
        KeyBinding(action: .list, title: "List", key: "2", modifiers: .command),
        KeyBinding(action: .settings, title: "Settings…", key: ",", modifiers: .command),
        KeyBinding(action: .inspector, title: "Inspector", key: "i", modifiers: [.option, .command]),
        KeyBinding(action: .clearFilters, title: "Clear Filters", key: "f", modifiers: [.option, .command]),
        KeyBinding(action: .rescan, title: "Rescan", key: "r", modifiers: .command),
        KeyBinding(action: .quickLook, title: "Quick Look", key: .space, modifiers: [], routedByWindow: true),
        KeyBinding(action: .trash, title: "Move to Trash", key: .delete, modifiers: .command),
        KeyBinding(action: .back, title: "Back", key: "[", modifiers: .command),
        KeyBinding(action: .escape, title: "Close, Unlock or Back", key: .escape, modifiers: [],
                   routedByWindow: true),
    ]

    static func binding(_ action: AppAction) -> KeyBinding? {
        bindings.first { $0.action == action }
    }

    var body: some Commands {
        CommandMenu("Go") {
            ForEach(Self.bindings, id: \.action) { b in
                if b.action == .settings {
                    // Opens the Settings window wherever the app is.
                    SettingsCommand(binding: b)
                } else if b.routedByWindow {
                    Button("\(b.title)  (\(b.keyText))") { router.perform(b.action) }
                        .disabled(!router.isAvailable(b.action))
                } else {
                    Button(b.title) { router.perform(b.action) }
                        .keyboardShortcut(b.key, modifiers: b.modifiers)
                        .disabled(!router.isAvailable(b.action))
                }
            }
        }
    }
}

/// "Settings…" (⌘,): the Settings scene, through `openSettings`.
private struct SettingsCommand: View {
    let binding: KeyBinding
    @Environment(\.openSettings) private var openSettings

    var body: some View {
        Button(binding.title) { openSettings() }
            .keyboardShortcut(binding.key, modifiers: binding.modifiers)
    }
}

/// Carries the menu bar's commands to the map screen, which handles them
/// (it holds the state they act on) while it shows.
@MainActor
@Observable
final class CommandRouter {
    /// The map screen's handler; `nil` while it isn't showing.
    @ObservationIgnored var handler: ((AppAction) -> Void)?
    /// Where ⌘⌫ would trash from, asked at the moment of the command
    /// (`TrashKey.allowed`); `nil` refuses every trash.
    @ObservationIgnored var trashContext: (() -> TrashKey.Context)?
    /// Whether the map screen is showing (the menu's items enable).
    private(set) var active = false
    /// The search palette or the confirmation is up: Move to Trash is
    /// disabled in the menu, so ⌘⌫ reaches the ⌘K field as text editing.
    var trashBlocked = false
    /// The actions the attached screen answers (`nil`: all of them, the
    /// map screen).
    private(set) var actions: Set<AppAction>?
    @ObservationIgnored private var monitor: Any?
    /// Who attached last: a screen that goes away detaches only itself, so
    /// the next screen's handler stays when the two overlap.
    @ObservationIgnored private var owner: UUID?

    @discardableResult
    func attach(_ handler: @escaping (AppAction) -> Void, trashContext: (() -> TrashKey.Context)? = nil,
                actions: Set<AppAction>? = nil) -> UUID {
        self.handler = handler
        self.trashContext = trashContext
        self.actions = actions
        active = true
        installMonitor()
        let id = UUID()
        owner = id
        return id
    }

    /// Detach `id`'s handler (`nil`: whoever attached).
    func detach(_ id: UUID? = nil) {
        if let id, id != owner { return }
        owner = nil
        handler = nil
        trashContext = nil
        actions = nil
        active = false
        if let monitor { NSEvent.removeMonitor(monitor) }
        monitor = nil
    }

    func isAvailable(_ action: AppAction) -> Bool {
        guard actions?.contains(action) ?? true else { return false }
        return action == .trash ? active && !trashBlocked : active
    }

    /// Whether a trash from the keyboard or the menu may run now.
    func trashAllowed() -> Bool {
        guard isAvailable(.trash), let trashContext else { return false }
        return TrashKey.allowed(trashContext())
    }

    func perform(_ action: AppAction) {
        guard isAvailable(action) else { return }
        if action == .trash, !trashAllowed() { return }
        handler?(action)
    }

    /// ⌘⌫ where it must not trash (a text field, another window) goes
    /// straight to its window, past the menu's key equivalent, so a text
    /// field deletes to the start of the line as everywhere on macOS.
    private func installMonitor() {
        guard monitor == nil else { return }
        monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard TrashKey.isCommandDelete(event) else { return event }
            nonisolated(unsafe) let event = event
            let refused = MainActor.assumeIsolated { () -> Bool in
                guard let self, self.active, !self.trashAllowed(), let window = event.window else { return false }
                if !window.performKeyEquivalent(with: event) { window.sendEvent(event) }
                return true
            }
            return refused ? nil : event
        }
    }
}
