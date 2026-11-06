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
