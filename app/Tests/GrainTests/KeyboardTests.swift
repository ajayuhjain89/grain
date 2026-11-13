import AppKit
import Foundation
import SwiftUI
import Testing
@preconcurrency import GrainFFI
@testable import Grain

private let canvas = CGSize(width: 1000 + MapGeometry.inset.left + MapGeometry.inset.right,
                            height: 700 + MapGeometry.inset.top + MapGeometry.inset.bottom)

/// Rust's order is by size; reading order is by top edge, then left edge.
private let root: [MapBlock] = [
    mapBlock(1003, view: 102, 0, 400, 880, 300, name: "Photos"),
    mapBlock(1, view: 1, 880, 0, 120, 700, name: "Free", kind: .free, category: 0),
    mapBlock(1002, view: 101, 500, 0, 380, 400, name: "Developer"),
    mapBlock(1001, view: 100, 0, 0, 500, 400, name: "Videos"),
]
private let developer: [MapBlock] = [mapBlock(600, 0, 0, 1000, 700, name: "Xcode")]

@MainActor
private func keyboardMap() async -> MapViewModel {
    let fake = FakeEngine()
    fake.rootViewHandler = { _ in 10 }
    fake.layoutHandler = { req in req.view == 10 ? root : req.view == 101 ? developer : [] }
    let vm = MapViewModel(engine: EngineClient(engine: fake), reduceMotion: false)
    await vm.setCanvasSize(canvas)
    return vm
}

@Test @MainActor func readingOrderFocusAndBounds() async {
    let vm = await keyboardMap()
    var followed: [UInt64] = []
    vm.onFocus = { followed.append($0.key) }
    // Free is left out; top row first, left to right.
    #expect(vm.readingOrder.map { vm.blocks[$0].key } == [1001, 1002, 1003])
    #expect(vm.focusedBlock == nil)
    // The first press focuses the first block, whichever arrow.
    await vm.handleKey(.left)
    #expect(vm.focusedBlock?.key == 1001)
    // ← and ↑ stop at the first block.
    await vm.handleKey(.up)
    #expect(vm.focusedBlock?.key == 1001)
    await vm.handleKey(.down)
    #expect(vm.focusedBlock?.key == 1002)
    await vm.handleKey(.right)
    #expect(vm.focusedBlock?.key == 1003)
    // → and ↓ stop at the last (never Free).
    await vm.handleKey(.right)
    await vm.handleKey(.down)
    #expect(vm.focusedBlock?.key == 1003)
    // ← goes back one in reading order.
    await vm.handleKey(.left)
    #expect(vm.focusedBlock?.key == 1002)
    await vm.handleKey(.right)
    // The inspector follows every move.
    #expect(followed == [1001, 1001, 1002, 1003, 1003, 1003, 1002, 1003])
    // The focus ring is drawn on that block only.
    let frame = vm.renderBlocks(at: MapAnimator.now() + 5)
    #expect(frame.filter(\.focused).map(\.key) == [1003])
}

@Test func keysReachTheMapOnlyWhileItHasFocus() {
    let arrows: [(KeyRoute.Key, MapKey)] = [(.arrow(.left), .left), (.arrow(.right), .right),
                                             (.arrow(.up), .up), (.arrow(.down), .down)]
    // The window's monitor takes Space and Esc, never the arrows or Return
    // (the sidebar's list and the list view keep theirs).
    #expect(KeyRoute.window(.space, modified: false, editingText: false) == .quickLook)
    #expect(KeyRoute.window(.escape, modified: false, editingText: false) == .escape)
    for (key, _) in arrows { #expect(KeyRoute.window(key, modified: false, editingText: false) == .pass) }
    #expect(KeyRoute.window(.returnKey, modified: false, editingText: false) == .pass)
    // Typing in the ⌘K field keeps its spaces (and its own Esc).
    #expect(KeyRoute.window(.space, modified: false, editingText: true) == .pass)
    #expect(KeyRoute.window(.escape, modified: false, editingText: true) == .pass)
    #expect(KeyRoute.window(.space, modified: true, editingText: false) == .pass)
    // The map's own handler: only while it has focus and shows.
    for (key, move) in arrows {
        #expect(KeyRoute.map(key, mapFocused: true, onMap: true, hasFocusedBlock: false) == .map(move))
        #expect(KeyRoute.map(key, mapFocused: false, onMap: true, hasFocusedBlock: true) == .pass)
        #expect(KeyRoute.map(key, mapFocused: true, onMap: false, hasFocusedBlock: true) == .pass)
        #expect(KeyRoute.map(key, modified: true, mapFocused: true, onMap: true, hasFocusedBlock: true) == .pass)
    }
    // Return zooms only into a focused block.
    #expect(KeyRoute.map(.returnKey, mapFocused: true, onMap: true, hasFocusedBlock: true) == .map(.open))
    #expect(KeyRoute.map(.returnKey, mapFocused: true, onMap: true, hasFocusedBlock: false) == .pass)
    #expect(KeyRoute.map(.returnKey, mapFocused: false, onMap: true, hasFocusedBlock: true) == .pass)
    // Space and Esc are the window's, not the map's.
    #expect(KeyRoute.map(.space, mapFocused: true, onMap: true, hasFocusedBlock: true) == .pass)
    #expect(KeyRoute.map(.escape, mapFocused: true, onMap: true, hasFocusedBlock: true) == .pass)
}

@Test @MainActor func returnZoomsAndEscapeGoesBack() async {
    let vm = await keyboardMap()
    // Return with nothing focused does nothing.
    await vm.handleKey(.open)
    #expect(vm.path.isEmpty)
    await vm.handleKey(.right)
    await vm.handleKey(.right)
    #expect(vm.focusedBlock?.key == 1002)
    await vm.handleKey(.open)
    #expect(vm.path.map(\.view) == [101])
    #expect(vm.blocks.map(\.key) == [600])
    // A new level starts without a focus.
    #expect(vm.focusedBlock == nil)
    await vm.handleKey(.back)
    #expect(vm.path.isEmpty)
    #expect(vm.blocks.map(\.key) == root.map(\.key))
    // At the root, back does nothing.
    await vm.handleKey(.back)
    #expect(vm.path.isEmpty)
}

@Test @MainActor func everyShortcutInTheTableIsBoundOnce() {
    let table = AppCommands.bindings
    // Every action has exactly one row.
    #expect(table.count == AppAction.allCases.count)
    #expect(Set(table.map(\.action)) == Set(AppAction.allCases))
    // No key equivalent is bound twice.
    let keys = table.map { "\($0.key.character)|\($0.modifiers.rawValue)" }
    #expect(Set(keys).count == keys.count)
    // The design's table (§30).
    func key(_ a: AppAction) -> String? { AppCommands.binding(a)?.keyText }
    #expect(key(.search) == "⌘K")
    #expect(key(.searchLevel) == "⌘F")
    #expect(key(.mapOrGrid) == "⌘1")
    #expect(key(.list) == "⌘2")
    #expect(key(.settings) == "⌘,")
    #expect(key(.inspector) == "⌥⌘I")
    #expect(key(.clearFilters) == "⌥⌘F")
    #expect(key(.rescan) == "⌘R")
    #expect(key(.quickLook) == "Space")
    #expect(key(.trash) == "⌘⌫")
    #expect(key(.back) == "⌘[")
    #expect(key(.escape) == "Esc")
    // Bare keys go through the window's key routing, never the menu (a
    // menu's Space would eat spaces typed into the search field).
    #expect(table.filter(\.routedByWindow).map(\.action) == [.quickLook, .escape])
    let bare = table.filter { $0.modifiers.isEmpty }
    #expect(bare.allSatisfy { $0.routedByWindow })
}

/// The map window is key, nothing is typed into, no palette or sheet.
private let onMap = TrashKey.Context(mainWindowIsKey: true, editingText: false, searchOpen: false,
                                     confirming: false)

@Test @MainActor func commandsReachTheHandlerOnlyWhenAvailable() {
    let router = CommandRouter()
    var got: [AppAction] = []
    router.perform(.search)
    #expect(got.isEmpty && !router.isAvailable(.search))
    router.attach({ got.append($0) }, trashContext: { onMap })
    router.perform(.search)
    router.perform(.trash)
    router.perform(.settings)
    // Every command is wired now (Move to Trash, Task 37; Settings, Task 39).
    #expect(got == [.search, .trash, .settings])
    #expect(router.isAvailable(.trash) && router.isAvailable(.settings))
    router.detach()
    router.perform(.rescan)
    #expect(got == [.search, .trash, .settings])
}

@Test @MainActor func commandDeleteTrashesOnlyFromTheMapWindowOutsideTextFields() {
    let router = CommandRouter()
    var trashed = 0
    var context = onMap
    router.attach({ if $0 == .trash { trashed += 1 } }, trashContext: { context })
    defer { router.detach() }
    // The map (or the list, the gallery) has focus in the main window.
    router.perform(.trash)
    #expect(trashed == 1)
    // Typing in the ⌘K field, or any field editor in the main window.
    context.editingText = true
    router.perform(.trash)
    #expect(trashed == 1)
    // Settings (or the Quick Look panel) is the key window.
    context = onMap
    context.mainWindowIsKey = false
    router.perform(.trash)
    // A text field in Settings: still not the map's window.
    context.editingText = true
    router.perform(.trash)
    #expect(trashed == 1)
    // The palette or the confirmation is up: refused, and the menu item is
    // disabled so ⌘⌫ goes on to the ⌘K field as text editing.
    context = onMap
    context.searchOpen = true
    router.perform(.trash)
    context = onMap
    context.confirming = true
    router.perform(.trash)
    #expect(trashed == 1)
    router.trashBlocked = true
    context = onMap
    #expect(!router.isAvailable(.trash) && router.isAvailable(.search))
    router.perform(.trash)
    #expect(trashed == 1)
    router.trashBlocked = false
    router.perform(.trash)
    #expect(trashed == 2)
    // Without a way to ask where the key was pressed, nothing is trashed.
    router.attach { if $0 == .trash { trashed += 1 } }
    router.perform(.trash)
    #expect(trashed == 2)
}

@Test func trashKeyNeedsTheMainWindowAndNoTextOrOverlay() {
    #expect(TrashKey.allowed(onMap))
    for change in [\TrashKey.Context.editingText, \.searchOpen, \.confirming] {
        var c = onMap
        c[keyPath: change] = true
        #expect(!TrashKey.allowed(c))
    }
    var other = onMap
    other.mainWindowIsKey = false
    #expect(!TrashKey.allowed(other))
}

@Test func commandDeleteTargetsTheSelectionOrTheFocusedItemNeverTheHover() {
    // At a level of files the gallery's selection wins, whatever shows.
    for style in ContentStyle.allCases {
        #expect(TrashKey.targets(levelIsFiles: true, selection: [1, 2], style: style, mapFocused: true,
                                 focusedBlock: 3, listRow: 4) == [1, 2])
    }
    // The map: its keyboard-focused block, only while the map has focus.
    #expect(TrashKey.targets(levelIsFiles: false, selection: [Int](), style: .map, mapFocused: true,
                             focusedBlock: 3, listRow: 4) == [3])
    #expect(TrashKey.targets(levelIsFiles: false, selection: [Int](), style: .map, mapFocused: false,
                             focusedBlock: 3, listRow: 4).isEmpty)
    // A selection at a level of folders isn't one (it can't be made there).
    #expect(TrashKey.targets(levelIsFiles: false, selection: [1], style: .map, mapFocused: true,
                             focusedBlock: nil, listRow: nil).isEmpty)
    // The list: its selected row.
    #expect(TrashKey.targets(levelIsFiles: false, selection: [Int](), style: .list, mapFocused: false,
                             focusedBlock: 3, listRow: 4) == [4])
    #expect(TrashKey.targets(levelIsFiles: true, selection: [Int](), style: .list, mapFocused: false,
                             focusedBlock: nil, listRow: nil).isEmpty)
    // The gallery without a selection: nothing (a hovered card never is).
    #expect(TrashKey.targets(levelIsFiles: true, selection: [Int](), style: .grid, mapFocused: true,
                             focusedBlock: 3, listRow: 4).isEmpty)
    // Nothing focused anywhere: nothing.
    #expect(TrashKey.targets(levelIsFiles: false, selection: [Int](), style: .map, mapFocused: true,
                             focusedBlock: nil, listRow: nil).isEmpty)
}

@Test @MainActor func commandDeleteIsRecognisedOnlyWithCommandAlone() throws {
    func key(_ code: UInt16, _ flags: NSEvent.ModifierFlags) throws -> NSEvent {
        try #require(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0,
                                      windowNumber: 0, context: nil, characters: "\u{7f}",
                                      charactersIgnoringModifiers: "\u{7f}", isARepeat: false, keyCode: code))
    }
    #expect(TrashKey.isCommandDelete(try key(51, .command)))
    #expect(!TrashKey.isCommandDelete(try key(51, [])))
    #expect(!TrashKey.isCommandDelete(try key(51, [.command, .shift])))
    #expect(!TrashKey.isCommandDelete(try key(51, [.command, .option])))
    #expect(!TrashKey.isCommandDelete(try key(40, .command)))
}

// MARK: - real key events (hand check, bug 1)

@MainActor
private func waitUntil(_ timeout: Duration, _ condition: () -> Bool) async -> Bool {
    let deadline = ContinuousClock.now + timeout
    while !condition() {
        if ContinuousClock.now >= deadline { return false }
        try? await Task.sleep(for: .milliseconds(20))
    }
    return true
}

/// A borderless window that can be key, like the app's main window.
private final class KeyableWindow: NSWindow {
    override var canBecomeKey: Bool { true }
}

extension WindowRenderTests {
    /// A key press sent to the test's own window (in-process, never a
    /// system-wide event).
    @MainActor private func press(_ window: NSWindow, keyCode: UInt16, character: Int,
                                  flags: NSEvent.ModifierFlags = [.numericPad, .function]) {
        let s = String(UnicodeScalar(UInt16(character))!)
        for type in [NSEvent.EventType.keyDown, .keyUp] {
            window.sendEvent(NSEvent.keyEvent(with: type, location: .zero, modifierFlags: flags,
                                              timestamp: ProcessInfo.processInfo.systemUptime,
                                              windowNumber: window.windowNumber, context: nil, characters: s,
                                              charactersIgnoringModifiers: s, isARepeat: false, keyCode: keyCode)!)
        }
    }

    /// The map in a key-capable offscreen window, with its focus.
    @MainActor private func focusableMap(_ vm: MapViewModel) -> (NSWindow, MapKeyFocus, NSTextField) {
        let focus = MapKeyFocus()
        let host = NSHostingView(rootView: MapView(map: vm, capacity: 2_000_000_000, focus: focus))
        host.frame = CGRect(origin: .zero, size: canvas)
        let window = KeyableWindow(contentRect: host.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        // Something else that takes the keyboard (the ⌘K field, the list).
        let other = NSTextField(frame: CGRect(x: 0, y: 0, width: 10, height: 10))
        host.addSubview(other)
        window.setFrameOrigin(CGPoint(x: -20_000, y: -20_000))
        window.orderBack(nil)
        window.makeKey()
        host.layoutSubtreeIfNeeded()
        window.displayIfNeeded()
        return (window, focus, other)
    }

    /// Hand check bug 1: the map's focus is AppKit's first responder (the
    /// SwiftUI focus never took in the real window). Once the map has it
    /// (what a click on the map does), real AppKit arrow and Return events
    /// reach it: ↓ focuses the first block, → the next, Return zooms.
    @Test @MainActor func realArrowAndReturnEventsReachTheFocusedMap() async throws {
        let vm = await keyboardMap()
        let (window, focus, _) = focusableMap(vm)
        defer { window.orderOut(nil) }
        // (`isKeyWindow` stays false in an inactive test process; the
        // window still routes the events sent to it.)
        focus.focus()
        #expect(await waitUntil(.seconds(5)) { focus.isFocused })
        #expect(window.firstResponder is MapKeyResponder.KeyView)
        press(window, keyCode: 125, character: NSDownArrowFunctionKey)
        #expect(await waitUntil(.seconds(5)) { vm.focusedBlock?.key == 1001 })
        press(window, keyCode: 124, character: NSRightArrowFunctionKey)
        #expect(await waitUntil(.seconds(5)) { vm.focusedBlock?.key == 1002 })
        press(window, keyCode: 36, character: 13, flags: [])
        #expect(await waitUntil(.seconds(5)) { vm.path.map(\.view) == [101] })
    }

    /// Whatever else becomes first responder (a text field, the list) takes
    /// the map's focus, and its arrows no longer move the map's; `release()`
    /// gives the focus up, and `focus()` takes it back.
    @Test @MainActor func anotherResponderTakesTheMapsKeys() async throws {
        let vm = await keyboardMap()
        let (window, focus, other) = focusableMap(vm)
        defer { window.orderOut(nil) }
        focus.focus()
        #expect(await waitUntil(.seconds(5)) { focus.isFocused })
        window.makeFirstResponder(other)
        #expect(!focus.isFocused)
        press(window, keyCode: 125, character: NSDownArrowFunctionKey)
        try? await Task.sleep(for: .milliseconds(100))
        #expect(vm.focusedBlock == nil)
        focus.focus()
        #expect(focus.isFocused)
        focus.release()
        #expect(!focus.isFocused)
        #expect(!(window.firstResponder is MapKeyResponder.KeyView))
    }
}

// MARK: - Suggestions' detail view (Task 16)

/// An Esc key press, as the window's monitor sees it.
@MainActor
private func escapeEvent() throws -> NSEvent {
    try #require(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0,
                                  windowNumber: 0, context: nil, characters: "\u{1b}",
                                  charactersIgnoringModifiers: "\u{1b}", isARepeat: false,
                                  keyCode: QuickLookController.KeyCode.escape))
}

@Test @MainActor func escClosesDetail() async throws {
    let r = ReclaimRig()
    await r.reclaim.open(FakeReclaim.derivedData)
    #expect(r.reclaim.detail != nil)
    // Esc through the window's key routing closes the detail…
    #expect(r.model.handleKey(try escapeEvent()))
    #expect(r.reclaim.detail == nil)
    // …and on the list it isn't used (it goes on to whoever has focus).
    #expect(!r.model.handleKey(try escapeEvent()))
}

@Test @MainActor func escClosesTheConfirmationBeforeTheDetail() async throws {
    let r = ReclaimRig()
    await r.reclaim.open(FakeReclaim.derivedData)
    let run = Task { await r.model.trashTicked() }
    guard await reclaimWait({ r.app.trash?.confirmation != nil }) else {
        Issue.record("no confirmation")
        return
    }
    #expect(r.model.handleKey(try escapeEvent()))
    await run.value
    #expect(r.app.trash?.confirmation == nil)
    #expect(r.reclaim.detail != nil, "the first Esc only cancels the sheet")
    #expect(r.mover.calls.isEmpty)
}

@Test @MainActor func escClosesTheCommandSheetBeforeTheDetail() async throws {
    let r = ReclaimRig()
    await r.reclaim.open(FakeReclaim.dockerImages)
    await r.model.act()
    #expect(r.model.commandSheet != nil)
    #expect(r.model.handleKey(try escapeEvent()))
    #expect(r.model.commandSheet == nil && r.model.commandRequest == nil)
    #expect(r.reclaim.detail != nil, "the first Esc only closes the sheet")
    #expect(r.fake.recordedCommands.isEmpty, "nothing ran")
}

@Test @MainActor func cmdBracketClosesDetail() async {
    let r = ReclaimRig()
    let router = r.app.commands
    // As the Suggestions screen attaches: ⌘[, Esc and ⌘⌫ (the detail's
    // Move to Trash) only.
    let owner = router.attach({ r.model.perform($0) }, actions: SuggestionsModel.actions)
    defer { router.detach(owner) }
    #expect(router.isAvailable(.back))
    #expect(!router.isAvailable(.search) && router.isAvailable(.trash))
    // Without a window to trash from (no trash context), ⌘⌫ does nothing.
    #expect(!router.trashAllowed())
    await r.reclaim.open(FakeReclaim.derivedData)
    #expect(r.reclaim.detail != nil)
    router.perform(.back)
    #expect(r.reclaim.detail == nil)
    // A screen that went away detaches only itself.
    let other = router.attach({ _ in })
    router.detach(owner)
    #expect(router.active)
    router.detach(other)
    #expect(!router.active)
}
