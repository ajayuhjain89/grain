import AppKit
import Foundation
import SwiftUI
import Testing
@preconcurrency import GrainFFI
@testable import Grain

private func freshDefaults() -> UserDefaults {
    ScratchDefaults()
}

/// A login item that can be told to fail.
private final class FakeLoginItem: LoginItemService {
    struct Refused: LocalizedError {
        var errorDescription: String? { "The operation couldn't be completed." }
    }

    var enabled = false
    var fails = false

    var isEnabled: Bool { enabled }

    func register() throws {
        if fails { throw Refused() }
        enabled = true
    }

    func unregister() throws {
        if fails { throw Refused() }
        enabled = false
    }
}

private struct Granted: AccessProbe {
    func hasFullDiskAccess() -> Bool { true }
}

/// Scan requests seen by the engine's thread.
private final class Requests: @unchecked Sendable {
    private let lock = NSLock()
    private var items: [ScanRequest] = []
    var all: [ScanRequest] { lock.withLock { items } }
    func append(_ r: ScanRequest) { lock.withLock { items.append(r) } }
}

@Test @MainActor func defaults() {
    let d = freshDefaults()
    let s = SettingsStore(defaults: d, loginItem: FakeLoginItem(), systemReduceMotion: { false })
    #expect(s.theme == .system)
    #expect(s.animations == .followSystem)
    #expect(s.showFree)
    #expect(s.includePurgeable)
    #expect(s.units == .decimal && !s.binary)
    #expect(s.openAt == .diskMap)
    #expect(!s.launchAtLogin)
    #expect(s.excludedFolders.isEmpty)
    let on = FakeLoginItem()
    on.enabled = true
    let withLogin = SettingsStore(defaults: d, loginItem: on)
    withLogin.refreshLaunchAtLogin()
    #expect(withLogin.launchAtLogin)
    #expect(s.confirmAboveBytes == 10_000_000_000)
    // Every change is kept for the next launch.
    s.theme = .dark
    s.animations = .reduced
    s.showFree = false
    s.includePurgeable = false
    s.units = .binary
    s.openAt = .lastPlace
    s.confirmAboveBytes = 5
    s.exclude("/Users/me/VMs")
    let again = SettingsStore(defaults: d, loginItem: FakeLoginItem(), systemReduceMotion: { false })
    #expect(again.theme == .dark)
    #expect(again.animations == .reduced)
    #expect(!again.showFree && !again.includePurgeable)
    #expect(again.units == .binary && again.binary)
    #expect(again.openAt == .lastPlace)
    #expect(again.confirmAboveBytes == 5)
    #expect(again.excludedFolders == ["/Users/me/VMs"])
}

/// Hand check bug 6: a launch argument (`-confirmAboveBytes 1000000`)
/// reaches UserDefaults' argument domain as a string; it counts like the
/// number `defaults write … -int` stores. Junk falls back to the default.
@Test @MainActor func confirmThresholdAcceptsALaunchArgumentString() {
    let d = ScratchDefaults()
    d.set("1000000", forKey: "confirmAboveBytes")
    #expect(SettingsStore(defaults: d, loginItem: FakeLoginItem()).confirmAboveBytes == 1_000_000)
    d.set(" 42 ", forKey: "confirmAboveBytes")
    #expect(SettingsStore(defaults: d, loginItem: FakeLoginItem()).confirmAboveBytes == 42)
    d.set(NSNumber(value: 7), forKey: "confirmAboveBytes")
    #expect(SettingsStore(defaults: d, loginItem: FakeLoginItem()).confirmAboveBytes == 7)
    for junk in ["lots", "-5", ""] {
        d.set(junk, forKey: "confirmAboveBytes")
        #expect(SettingsStore(defaults: d, loginItem: FakeLoginItem()).confirmAboveBytes == 10_000_000_000)
    }
}

@Test @MainActor func reduceMotionFollowsSystemUnlessOverridden() {
    nonisolated(unsafe) var system = false
    let s = SettingsStore(defaults: freshDefaults(), loginItem: FakeLoginItem(), systemReduceMotion: { system })
    #expect(!s.reduceMotion)
    system = true
    #expect(s.reduceMotion, "Follow system follows Reduce Motion")
    s.animations = .full
    #expect(!s.reduceMotion)
    s.animations = .reduced
    system = false
    #expect(s.reduceMotion)
}

@Test @MainActor func excludedFoldersFlowIntoScanRequest() async {
    let fake = FakeEngine()
    let requests = Requests()
    fake.startScanHandler = { @Sendable req, _ in
        requests.append(req)
        return ScanTask(noPointer: .init())
    }
    let settings = SettingsStore(defaults: freshDefaults(), loginItem: FakeLoginItem())
    let toasts = ToastCenter()
    let model = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: fake),
                         probe: Granted(), settings: settings, toasts: toasts)
    // Settings › Scanning: Add folder, then − with its Undo.
    SettingsActions.exclude("/Users/me/VMs", settings: settings, toasts: toasts)
    #expect(toasts.current?.text == "Excluded /Users/me/VMs from scans")
    #expect(toasts.current?.host == .settings)
    SettingsActions.exclude("/Users/me/Old", settings: settings, toasts: toasts)
    SettingsActions.include("/Users/me/Old", settings: settings, toasts: toasts)
    #expect(toasts.current?.text == "/Users/me/Old will be scanned again")
    toasts.undo()
    #expect(settings.excludedFolders == ["/Users/me/VMs", "/Users/me/Old"])
    await model.launch()
    await model.scanTapped()
    #expect(requests.all.last?.excluded == ["/Users/me/VMs", "/Users/me/Old"])
}

@Test @MainActor func launchAtLoginFailureIsReportedNotThrown() {
    let item = FakeLoginItem()
    let s = SettingsStore(defaults: freshDefaults(), loginItem: item)
    s.setLaunchAtLogin(true)
    #expect(s.launchAtLogin && s.launchAtLoginError == nil)
    item.fails = true
    s.setLaunchAtLogin(false)
    #expect(s.launchAtLogin, "the switch shows what the system has")
    #expect(s.launchAtLoginError == "Couldn't turn off launch at login: The operation couldn't be completed.")
    item.enabled = false
    s.setLaunchAtLogin(true)
    #expect(!s.launchAtLogin)
    #expect(s.launchAtLoginError == "Couldn't turn on launch at login: The operation couldn't be completed.")
    item.fails = false
    s.setLaunchAtLogin(true)
    #expect(s.launchAtLoginError == nil)
}

extension WindowRenderTests {
    /// Each tab's content, light and dark, for a look by eye.
    @Test @MainActor func rendersTheSettingsTabs() async throws {
        let item = FakeLoginItem()
        item.fails = true
        let s = SettingsStore(defaults: freshDefaults(), loginItem: item)
        s.setLaunchAtLogin(true)
        s.exclude("/Users/me/Virtual Machines.localized")
        s.exclude("/Users/me/Library/Containers/com.docker.docker")
        let toasts = ToastCenter()
        let tabs: [(String, AnyView)] = [
            ("general", AnyView(GeneralSettings(settings: s))),
            ("scanning", AnyView(ScanningSettings(settings: s, toasts: toasts))),
            ("appearance", AnyView(AppearanceSettings(settings: s))),
        ]
        for (name, tab) in tabs {
            for (appearance, theme) in [(NSAppearance.Name.aqua, "light"), (.darkAqua, "dark")] {
                let view = tab.frame(width: 520, height: 380, alignment: .top).background(Tokens.sheet)
                let rep = try await Offscreen.renderInWindow(view, size: CGSize(width: 520, height: 380),
                                                             appearance: appearance,
                                                             savingAs: "settings-\(name)-\(theme)")
                #expect(rep.drawnSamples(pointWidth: 520, step: 4) > 300, "settings-\(name)-\(theme)")
            }
        }
    }
}
