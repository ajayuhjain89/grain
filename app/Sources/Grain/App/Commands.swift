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
    /// Whether the map screen is showing (the menu's items enable).
    private(set) var active = false

    func attach(_ handler: @escaping (AppAction) -> Void) {
        self.handler = handler
        active = true
    }

    func detach() {
        handler = nil
        active = false
    }

    func isAvailable(_ action: AppAction) -> Bool {
        active
    }

    func perform(_ action: AppAction) {
        guard isAvailable(action) else { return }
        handler?(action)
    }
}
