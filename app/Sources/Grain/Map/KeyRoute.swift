import AppKit
import SwiftUI

/// Which handler a bare key press reaches (design §5 keyboard). Two places
/// take keys: the window's key monitor (`QuickLookHost`), which sees every
/// key first, and the map view's own `onKeyPress`, which SwiftUI calls only
/// while the map has keyboard focus. The window takes only Space and Esc,
/// and never while a text field is being edited (the ⌘K field keeps its
/// spaces); the arrows and Return reach the map only while it has focus
/// and shows, so the sidebar's list and the list view keep theirs.
enum KeyRoute: Equatable {
    /// Quick Look on the current file.
    case quickLook
    /// Close the top layer, unlock the inspector, or go back.
    case escape
    /// The map's own key: move the focus, or zoom.
    case map(MapKey)
    /// Not ours: the key goes on to whoever has focus.
    case pass

    /// A key press, as both places see it.
    enum Key: Equatable {
        case space, escape, returnKey
        case arrow(MapKey)
        case other
    }

    /// The window's key monitor.
    static func window(_ key: Key, modified: Bool, editingText: Bool) -> KeyRoute {
        guard !modified, !editingText else { return .pass }
        switch key {
        case .space: return .quickLook
        case .escape: return .escape
        case .arrow, .returnKey, .other: return .pass
        }
    }

    /// The map view's key handler: `mapFocused` is SwiftUI's focus on it,
    /// `onMap` whether the map style shows, `hasFocusedBlock` whether a
    /// block has the keyboard focus (Return zooms into it).
    static func map(_ key: Key, modified: Bool = false, mapFocused: Bool, onMap: Bool,
                    hasFocusedBlock: Bool) -> KeyRoute {
        guard !modified, mapFocused, onMap else { return .pass }
        switch key {
        case let .arrow(k): return .map(k)
        case .returnKey: return hasFocusedBlock ? .map(.open) : .pass
        case .space, .escape, .other: return .pass
        }
    }

    /// An AppKit key event's key (the window's monitor).
    static func key(_ event: NSEvent) -> Key {
        typealias K = QuickLookController.KeyCode
        switch event.keyCode {
        case K.space: return .space
        case K.escape: return .escape
        case K.returnKey, K.keypadEnter: return .returnKey
        case K.left: return .arrow(.left)
        case K.right: return .arrow(.right)
        case K.up: return .arrow(.up)
        case K.down: return .arrow(.down)
        default: return .other
        }
    }

    /// A SwiftUI key press's key (the map view).
    static func key(_ press: KeyPress) -> Key {
        switch press.key {
        case .leftArrow: return .arrow(.left)
        case .rightArrow: return .arrow(.right)
        case .upArrow: return .arrow(.up)
        case .downArrow: return .arrow(.down)
        case .return: return .returnKey
        case .space: return .space
        case .escape: return .escape
        default: return .other
        }
    }
}

/// ⌘⌫, Move to Trash (design §30, "selection or focused item"). It is a
/// menu key equivalent, and AppKit offers those to the menu before a text
/// field sees the key, where ⌘⌫ deletes to the start of the line. So it
/// trashes only while the main window is key with no sheet, nothing is
/// typed into (the ⌘K field, Settings, any field editor), and neither the
/// search palette nor the confirmation is up; never from another window
/// (Settings, the Quick Look panel).
enum TrashKey {
    /// Where the key was pressed.
    struct Context: Equatable {
        /// The key window is the main (map) window, with no sheet on it.
        var mainWindowIsKey: Bool
        /// A text field or text view is first responder in the key window.
        var editingText: Bool
        /// The ⌘K / ⌘F palette is open.
        var searchOpen: Bool
        /// The big-trash confirmation is showing.
        var confirming: Bool
    }

    /// Whether ⌘⌫ (or the menu's Move to Trash) may trash from `context`.
    static func allowed(_ context: Context) -> Bool {
        context.mainWindowIsKey && !context.editingText && !context.searchOpen && !context.confirming
    }

    /// What ⌘⌫ trashes: at a level of files the gallery's selection, else
    /// the keyboard-focused item: the map's focused block while the map has
    /// focus, or the list's selected row. Never whatever is under the
    /// pointer. Empty when nothing is selected or focused.
    static func targets<Item>(levelIsFiles: Bool, selection: [Item], style: ContentStyle,
                              mapFocused: Bool, focusedBlock: Item?, listRow: Item?) -> [Item] {
        if levelIsFiles, !selection.isEmpty { return selection }
        switch style {
        case .map: return mapFocused ? focusedBlock.map { [$0] } ?? [] : []
        case .list: return listRow.map { [$0] } ?? []
        case .grid: return []
        }
    }

    /// Whether `event` is ⌘⌫ (Delete with ⌘ and no other modifier).
    static func isCommandDelete(_ event: NSEvent) -> Bool {
        event.type == .keyDown && event.keyCode == QuickLookController.KeyCode.delete
            && event.modifierFlags.intersection([.command, .option, .control, .shift]) == .command
    }
}
