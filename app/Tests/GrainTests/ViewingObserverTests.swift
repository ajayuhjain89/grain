import AppKit
import Foundation
import Testing
@testable import Grain

/// The window-open follow-up to on-screen finding F5: "viewing" means
/// someone can see the main window, from notifications the test posts.
@MainActor
private final class Rig {
    let workspace = NotificationCenter()
    let distributed = NotificationCenter()
    let local = NotificationCenter()
    let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 100, height: 100), styleMask: [.titled],
                          backing: .buffered, defer: true)
    /// What the window's occlusion state says.
    var visible = true
    var seen: [Bool] = []
    lazy var observer: ViewingObserver = {
        let o = ViewingObserver(workspace: workspace, distributed: distributed, local: local,
                                isVisible: { [unowned self] _ in self.visible })
        o.onChange = { [unowned self] in self.seen.append($0) }
        o.watch(window)
        return o
    }()

    init() { window.isReleasedWhenClosed = false }

    func occlusion(visible: Bool) {
        self.visible = visible
        local.post(name: NSWindow.didChangeOcclusionStateNotification, object: window)
    }
}

@Suite @MainActor struct ViewingObserverTests {
    @Test func aCoveredWindowIsNotViewed() {
        let r = Rig()
        #expect(r.observer.viewing)
        r.occlusion(visible: false)
        #expect(!r.observer.viewing)
        r.occlusion(visible: true)
        #expect(r.observer.viewing)
        #expect(r.seen == [false, true])
    }

    @Test func aLockedScreenIsNotViewedAndUnlockingAVisibleWindowIs() {
        let r = Rig()
        #expect(r.observer.viewing)
        r.distributed.post(name: ViewingObserver.screenLocked, object: nil)
        #expect(!r.observer.viewing)
        // Covered while locked: unlocking alone doesn't make it seen.
        r.occlusion(visible: false)
        r.distributed.post(name: ViewingObserver.screenUnlocked, object: nil)
        #expect(!r.observer.viewing)
        r.occlusion(visible: true)
        #expect(r.observer.viewing)
        #expect(r.seen == [false, true])
    }

    @Test func aSleepingDisplayOrAnotherSessionIsNotViewed() {
        let r = Rig()
        #expect(r.observer.viewing)
        r.workspace.post(name: NSWorkspace.screensDidSleepNotification, object: nil)
        #expect(!r.observer.viewing)
        r.workspace.post(name: NSWorkspace.screensDidWakeNotification, object: nil)
        #expect(r.observer.viewing)
        r.workspace.post(name: NSWorkspace.sessionDidResignActiveNotification, object: nil)
        #expect(!r.observer.viewing)
        r.workspace.post(name: NSWorkspace.sessionDidBecomeActiveNotification, object: nil)
        #expect(r.observer.viewing)
        #expect(r.seen == [false, true, false, true])
    }

    @Test func noWindowOpenIsNotViewedAndANewMainWindowIsFollowed() {
        let r = Rig()
        r.observer.setWindowOpen(false)
        #expect(!r.observer.viewing)
        r.observer.setWindowOpen(true)
        #expect(r.observer.viewing)
        // The old window's notifications no longer count once another is
        // the main window.
        let other = NSWindow(contentRect: .zero, styleMask: [.titled], backing: .buffered, defer: true)
        other.isReleasedWhenClosed = false
        r.observer.watch(other)
        r.visible = false
        r.local.post(name: NSWindow.didChangeOcclusionStateNotification, object: r.window)
        #expect(r.observer.viewing)
        r.local.post(name: NSWindow.didChangeOcclusionStateNotification, object: other)
        #expect(!r.observer.viewing)
    }
}
