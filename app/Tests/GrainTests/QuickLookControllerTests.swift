import AppKit
import Foundation
import Testing
@preconcurrency import GrainFFI
@testable import Grain

private func ref(_ id: UInt32) -> NodeRef { NodeRef(generation: 1, id: id) }

private func key(_ code: UInt16) -> NSEvent {
    NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0, windowNumber: 0,
                     context: nil, characters: "", charactersIgnoringModifiers: "", isARepeat: false,
                     keyCode: code)!
}

@Test @MainActor func spaceTargetsHoveredThenSelectedThenFirst() {
    let order = [ref(1), ref(2), ref(3), ref(4)]
    // The hovered file wins over the selection.
    #expect(QuickLookController.target(hovered: ref(3), selected: [ref(2)], order: order) == 2)
    // Without a hover: the first selected one in display order.
    #expect(QuickLookController.target(hovered: nil, selected: [ref(4), ref(2)], order: order) == 1)
    // A hover on something that isn't one of the level's files is ignored.
    #expect(QuickLookController.target(hovered: ref(9), selected: [ref(4)], order: order) == 3)
    // Otherwise the first file.
    #expect(QuickLookController.target(hovered: nil, selected: [], order: order) == 0)
    #expect(QuickLookController.target(hovered: ref(1), selected: [], order: []) == nil)
}

@Test @MainActor func arrowKeysWrapAround() {
    let ql = QuickLookController()
    let urls = (0..<3).map { URL(filePath: "/tmp/grain-ql-\($0).mov") }
    // Browsing without the panel: the items as `toggle` would set them.
    ql.load(items: urls, current: 2)
    #expect(ql.previewPanel(nil, handle: key(QuickLookController.KeyCode.right)))
    #expect(ql.currentIndex == 0)
    #expect(ql.previewPanel(nil, handle: key(QuickLookController.KeyCode.left)))
    #expect(ql.currentIndex == 2)
    #expect(ql.previewPanel(nil, handle: key(QuickLookController.KeyCode.left)))
    #expect(ql.currentIndex == 1)
    // Other keys are the panel's.
    #expect(!ql.previewPanel(nil, handle: key(QuickLookController.KeyCode.down)))
    #expect(ql.currentIndex == 1)
    #expect(ql.numberOfPreviewItems(in: nil) == 3)
    #expect((ql.previewPanel(nil, previewItemAt: 1) as? NSURL) == urls[1] as NSURL)
}

@Test @MainActor func itemsAreCappedTo500AroundCurrent() {
    #expect(QuickLookController.windowSize == 500)
    // Small levels: every file.
    #expect(QuickLookController.window(count: 12, around: 7) == 0..<12)
    #expect(QuickLookController.window(count: 500, around: 499) == 0..<500)
    // A large level: 500 centred on the current file…
    #expect(QuickLookController.window(count: 2_000, around: 1_000) == 750..<1_250)
    // …moved in at either end.
    #expect(QuickLookController.window(count: 2_000, around: 3) == 0..<500)
    #expect(QuickLookController.window(count: 2_000, around: 1_990) == 1_500..<2_000)
    #expect(QuickLookController.window(count: 0, around: 0).isEmpty)
}
