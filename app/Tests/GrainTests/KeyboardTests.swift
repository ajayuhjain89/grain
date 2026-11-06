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

@Test @MainActor func commandsReachTheHandlerOnlyWhenAvailable() {
    let router = CommandRouter()
    var got: [AppAction] = []
    router.perform(.search)
    #expect(got.isEmpty && !router.isAvailable(.search))
    router.attach { got.append($0) }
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
