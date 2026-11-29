import AppKit
import Foundation
import Testing
@preconcurrency import GrainFFI
@testable import Grain

/// An activation policy that only records (the test runner's own stays).
@MainActor
private final class FakePolicy: ActivationPolicyControl {
    var set: [NSApplication.ActivationPolicy] = []
    var activations = 0
    func set(_ policy: NSApplication.ActivationPolicy) { set.append(policy) }
    func activate() { activations += 1 }
}

private struct Rig {
    let fake: FakeEngine
    let app: AppModel
    let policy: FakePolicy
    let lifecycle: Lifecycle
}

@MainActor
private func rig(showInMenuBar: Bool = true, scanned: Bool = true, login: Bool = false) -> Rig {
    let fake = FakeEngine()
    let settings = SettingsStore.scratch()
    settings.showInMenuBar = showInMenuBar
    let app = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: fake),
                       probe: FullDiskAccess(), settings: settings)
    if scanned {
        app.scanFinished(ScanSummary(
            generation: 1, files: 1, skipped: 0, elapsedMs: 1, snapshotSaved: true,
            disk: DiskInfo(name: "Macintosh HD", capacity: 100, free: 50, purgeable: nil, used: 50, unattributed: 0,
                           macos: 0, systemData: 0, everythingElse: 0, categoryBytes: Array(repeating: 0, count: 17),
                           files: 1)))
    }
    let policy = FakePolicy()
    return Rig(fake: fake, app: app, policy: policy, lifecycle: Lifecycle(
        app: app, policy: policy, login: login,
        viewing: ViewingObserver(workspace: NotificationCenter(), distributed: NotificationCenter(),
                                 local: NotificationCenter())))
}

private func count(_ fake: FakeEngine, _ method: String) -> Int {
    fake.calls.filter { $0.method == method }.count
}

@Suite struct LifecycleTests {
    @Test @MainActor func closingTheLastWindowKeepsRunningWhenMenuBarIsOn() async {
        let r = rig()
        #expect(!r.lifecycle.applicationShouldTerminateAfterLastWindowClosed(NSApplication.shared))
        await r.lifecycle.windowsChanged(open: 0)
        // Still running, the Dock icon hidden.
        #expect(r.lifecycle.accessory)
        #expect(r.policy.set == [.accessory])
        // A window opens again: the Dock icon is back.
        await r.lifecycle.windowsChanged(open: 1)
        #expect(!r.lifecycle.accessory)
        #expect(r.policy.set == [.accessory, .regular])
        // The menu bar's Open Grain brings the app forward.
        await r.lifecycle.windowsChanged(open: 0)
        var opened = 0
        r.lifecycle.menu.openMain = { opened += 1 }
        r.lifecycle.menu.openGrain()
        #expect(opened == 1 && r.policy.activations == 1)
        #expect(r.policy.set.last == .regular && !r.lifecycle.accessory)
    }

    @Test @MainActor func closingQuitsWhenMenuBarIsOff() async {
        let r = rig(showInMenuBar: false)
        #expect(r.lifecycle.applicationShouldTerminateAfterLastWindowClosed(NSApplication.shared))
        await r.lifecycle.windowsChanged(open: 0)
        // No accessory mode: the app quits instead.
        #expect(!r.lifecycle.accessory)
        #expect(r.policy.set.isEmpty)
        #expect(count(r.fake, "compactIfIdle") == 0)
        // Turned on later: closing keeps it running.
        r.app.settings.showInMenuBar = true
        #expect(!r.lifecycle.applicationShouldTerminateAfterLastWindowClosed(NSApplication.shared))
    }

    @Test @MainActor func accessoryModeCompactsOnce() async {
        let r = rig()
        await r.lifecycle.windowsChanged(open: 0)
        #expect(count(r.fake, "compactIfIdle") == 1)
        // Another close notice with no window: still once.
        await r.lifecycle.windowsChanged(open: 0)
        #expect(count(r.fake, "compactIfIdle") == 1)
        // A window opens and closes again: once more.
        await r.lifecycle.windowsChanged(open: 1)
        #expect(count(r.fake, "compactIfIdle") == 1)
        await r.lifecycle.windowsChanged(open: 0)
        #expect(count(r.fake, "compactIfIdle") == 2)

        // Before an index is loaded there is nothing to compact.
        let early = rig(scanned: false)
        await early.lifecycle.windowsChanged(open: 0)
        #expect(early.lifecycle.accessory)
        #expect(count(early.fake, "compactIfIdle") == 0)
    }

    @Test @MainActor func quitSavesSamplesAndFlushes() async {
        let r = rig()
        await r.lifecycle.quit()
        let live = r.fake.calls.map(\.method).filter { ["saveNow", "recordSample", "flushHistory"].contains($0) }
        #expect(live == ["recordSample", "flushHistory", "saveNow"], "the quick steps first; the save last, the one a short quit cuts")
        #expect(r.fake.live.samples == [.quit])
        #expect(r.fake.live.saves == 1 && r.fake.live.flushes == 1)
        // Nothing loaded: nothing to save.
        let empty = rig(scanned: false)
        await empty.lifecycle.quit()
        #expect(count(empty.fake, "saveNow") == 0)
    }

    @Test @MainActor func loginLaunchStartsWithoutAWindow() async {
        #expect(rig(login: true).lifecycle.hidesFirstWindow)
        #expect(!rig(login: false).lifecycle.hidesFirstWindow)
        // With Show in menu bar off, a login launch shows its window (else
        // Grain would run with nothing on screen).
        #expect(!rig(showInMenuBar: false, login: true).lifecycle.hidesFirstWindow)

        // The first window to appear closes; later ones stay.
        let r = rig(login: true)
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 200, height: 100), styleMask: [.titled],
                              backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        r.lifecycle.attach(window)
        #expect(!r.lifecycle.hidesFirstWindow)
        #expect(r.lifecycle.mainWindow === window)
    }

    @Test func loginItemEventIsALoginLaunch() {
        #expect(LoginLaunch.isLogin(arguments: ["Grain", "--login"], event: nil))
        #expect(!LoginLaunch.isLogin(arguments: ["Grain"], event: nil))
        let open = NSAppleEventDescriptor(eventClass: AEEventClass(kCoreEventClass),
                                          eventID: AEEventID(kAEOpenApplication), targetDescriptor: nil,
                                          returnID: AEReturnID(kAutoGenerateReturnID),
                                          transactionID: AETransactionID(kAnyTransactionID))
        #expect(!LoginLaunch.isLoginItemEvent(open), "a plain open")
        open.setParam(NSAppleEventDescriptor(enumCode: OSType(keyAELaunchedAsLogInItem)),
                      forKeyword: AEKeyword(keyAEPropData))
        #expect(LoginLaunch.isLoginItemEvent(open))
        #expect(LoginLaunch.isLogin(arguments: ["Grain"], event: open))
    }
}
