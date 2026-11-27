import AppKit
import Foundation
import Observation
import ServiceManagement

/// Settings › Appearance › Animations.
enum AnimationPreference: String, Sendable, CaseIterable {
    /// Follow the system's Reduce Motion.
    case followSystem, full, reduced
}

/// Settings › General › Size units.
enum SizeUnits: String, Sendable, CaseIterable {
    /// GB, like Finder.
    case decimal
    /// GiB.
    case binary
}

/// Settings › General › Open at.
enum OpenAt: String, Sendable, CaseIterable {
    case diskMap, lastPlace
}

/// The app as a login item (`SMAppService.mainApp`); tests pass a fake.
protocol LoginItemService {
    var isEnabled: Bool { get }
    func register() throws
    func unregister() throws
}

/// `SMAppService.mainApp`.
struct MainAppLoginItem: LoginItemService {
    var isEnabled: Bool { SMAppService.mainApp.status == .enabled }
    func register() throws { try SMAppService.mainApp.register() }
    func unregister() throws { try SMAppService.mainApp.unregister() }
}

/// Grain's settings, backed by UserDefaults (design §19; M2's General,
/// Scanning and Appearance, plus the confirmation threshold that has no UI
/// until Settings › Cleanup).
@MainActor
@Observable
final class SettingsStore {
    @ObservationIgnored let defaults: UserDefaults
    @ObservationIgnored let loginItem: any LoginItemService
    /// Whether the system's Reduce Motion is on (tests pass their own).
    @ObservationIgnored let systemReduceMotion: () -> Bool

    var theme: ThemePreference { didSet { save(theme.rawValue, Keys.theme) } }
    var animations: AnimationPreference { didSet { save(animations.rawValue, Keys.animations) } }
    var showFree: Bool { didSet { save(showFree, Keys.showFree) } }
    var includePurgeable: Bool { didSet { save(includePurgeable, Keys.includePurgeable) } }
    var units: SizeUnits { didSet { save(units.rawValue, Keys.units) } }
    var openAt: OpenAt { didSet { save(openAt.rawValue, Keys.openAt) } }
    /// Where the app was last (a `SidebarItem`'s name), for Open at › Last place.
    var lastPlace: String { didSet { save(lastPlace, Keys.lastPlace) } }
    /// Folders every scan skips (`ScanRequest.excluded`), as real paths.
    private(set) var excludedFolders: [String]
    /// A trash of at least this many bytes asks first.
    var confirmAboveBytes: UInt64 {
        didSet { save(NSNumber(value: confirmAboveBytes), Keys.confirmAboveBytes) }
    }
    /// Settings › Scanning › "Check duplicates for files over": one of
    /// `dupesMinChoices`' bytes. Pushed to the engine at launch and on
    /// every change (`onDupesMinBytes`).
    var dupesMinBytes: UInt64 {
        didSet {
            save(NSNumber(value: dupesMinBytes), Keys.dupesMinBytes)
            if dupesMinBytes != oldValue { onDupesMinBytes?(dupesMinBytes) }
        }
    }
    /// Settings › Scanning › "Keep up to date in the background" (on by
    /// default): off, no FSEvents stream runs (`LiveController`).
    var keepUpToDate: Bool {
        didSet {
            save(keepUpToDate, Keys.keepUpToDate)
            if keepUpToDate != oldValue { onKeepUpToDate?(keepUpToDate) }
        }
    }
    /// Settings › General › "Show in menu bar" (on by default): the menu
    /// bar extra, and closing the last window keeps Grain running there.
    /// Off, closing the window quits.
    var showInMenuBar: Bool { didSet { save(showInMenuBar, Keys.showInMenuBar) } }
    /// When the window last closed or the app last quit (Growth's "Since you
    /// last opened Grain"); `nil` on a first launch. Set by `AppModel`.
    var lastOpenedAt: Date? {
        didSet {
            if let lastOpenedAt {
                save(NSNumber(value: lastOpenedAt.timeIntervalSince1970), Keys.lastOpenedAt)
            } else {
                defaults.removeObject(forKey: Keys.lastOpenedAt)
            }
        }
    }
    /// Called with the new Keep up to date (`AppModel` tells the live
    /// controller).
    @ObservationIgnored var onKeepUpToDate: ((Bool) -> Void)?
    /// Called with the new minimum size (`AppModel` sends it to the engine).
    @ObservationIgnored var onDupesMinBytes: ((UInt64) -> Void)?
    /// The Settings window's tab (not saved): "turn off in Settings ›
    /// Cleanup" opens it at Cleanup.
    var tab: SettingsTab = .general
    /// Settings › General › "Launch at login" (off by default), as the
    /// system has it (read by `refreshLaunchAtLogin`, when Settings opens:
    /// asking the system is an XPC round trip, not for every launch).
    private(set) var launchAtLogin = false
    /// Why the last launch-at-login change failed, shown under the switch.
    private(set) var launchAtLoginError: String?

    enum Keys {
        static let theme = "theme"
        static let animations = "animations"
        static let showFree = "showFree"
        static let includePurgeable = "includePurgeable"
        static let units = "units"
        static let openAt = "openAt"
        static let lastPlace = "lastPlace"
        static let excludedFolders = "excludedFolders"
        static let confirmAboveBytes = "confirmAboveBytes"
        static let dupesMinBytes = "dupesMinBytes"
        static let keepUpToDate = "keepUpToDate"
        static let lastOpenedAt = "lastOpenedAt"
        static let showInMenuBar = "showInMenuBar"
    }

    static let defaultConfirmAboveBytes: UInt64 = 10_000_000_000

    /// "Check duplicates for files over": 1 MB / 10 MB / 100 MB (decimal,
    /// whatever the size units); the engine takes only these.
    static let dupesMinChoices: [(bytes: UInt64, label: String)] = [
        (1_000_000, "1 MB"), (10_000_000, "10 MB"), (100_000_000, "100 MB"),
    ]
    static let defaultDupesMinBytes: UInt64 = 1_000_000

    init(defaults: UserDefaults = .standard, loginItem: any LoginItemService = MainAppLoginItem(),
         systemReduceMotion: @escaping () -> Bool = { NSWorkspace.shared.accessibilityDisplayShouldReduceMotion }) {
        self.defaults = defaults
        self.loginItem = loginItem
        self.systemReduceMotion = systemReduceMotion
        func read<T: RawRepresentable>(_ key: String, _ fallback: T) -> T where T.RawValue == String {
            defaults.string(forKey: key).flatMap(T.init(rawValue:)) ?? fallback
        }
        theme = read(Keys.theme, ThemePreference.system)
        animations = read(Keys.animations, AnimationPreference.followSystem)
        showFree = defaults.object(forKey: Keys.showFree) as? Bool ?? true
        includePurgeable = defaults.object(forKey: Keys.includePurgeable) as? Bool ?? true
        units = read(Keys.units, SizeUnits.decimal)
        openAt = read(Keys.openAt, OpenAt.diskMap)
        lastPlace = defaults.string(forKey: Keys.lastPlace) ?? ""
        excludedFolders = defaults.stringArray(forKey: Keys.excludedFolders) ?? []
        confirmAboveBytes = Self.bytes(defaults.object(forKey: Keys.confirmAboveBytes))
            ?? Self.defaultConfirmAboveBytes
        dupesMinBytes = Self.bytes(defaults.object(forKey: Keys.dupesMinBytes))
            .flatMap { b in Self.dupesMinChoices.contains { $0.bytes == b } ? b : nil }
            ?? Self.defaultDupesMinBytes
        keepUpToDate = defaults.object(forKey: Keys.keepUpToDate) as? Bool ?? true
        showInMenuBar = defaults.object(forKey: Keys.showInMenuBar) as? Bool ?? true
        lastOpenedAt = (defaults.object(forKey: Keys.lastOpenedAt) as? NSNumber)
            .map { Date(timeIntervalSince1970: $0.doubleValue) }
    }

    /// A byte count from UserDefaults: the number `defaults write … -int`
    /// stores, or the string a launch argument (`-confirmAboveBytes 1000000`)
    /// puts in the argument domain. `nil` for anything else.
    static func bytes(_ value: Any?) -> UInt64? {
        if let s = value as? String { return UInt64(s.trimmingCharacters(in: .whitespaces)) }
        guard let n = value as? NSNumber, n.int64Value >= 0 else { return nil }
        return n.uint64Value
    }

    /// Sizes in GiB.
    var binary: Bool { units == .binary }

    /// Reduce motion: Animations › Reduced, or Follow system while the
    /// system's Reduce Motion is on.
    var reduceMotion: Bool {
        switch animations {
        case .reduced: true
        case .full: false
        case .followSystem: systemReduceMotion()
        }
    }

    // MARK: - launch at login

    /// Read launch at login from the system.
    func refreshLaunchAtLogin() {
        launchAtLogin = loginItem.isEnabled
    }

    /// Turn launch at login on or off; a failure is shown, never thrown.
    func setLaunchAtLogin(_ on: Bool) {
        do {
            if on { try loginItem.register() } else { try loginItem.unregister() }
            launchAtLoginError = nil
        } catch {
            launchAtLoginError = "Couldn't turn \(on ? "on" : "off") launch at login: \(error.localizedDescription)"
        }
        launchAtLogin = loginItem.isEnabled
    }

    // MARK: - excluded folders

    /// Exclude `path` from scans; false when it already was.
    @discardableResult
    func exclude(_ path: String) -> Bool {
        guard !excludedFolders.contains(path) else { return false }
        excludedFolders.append(path)
        save(excludedFolders, Keys.excludedFolders)
        return true
    }

    /// Scan `path` again; false when it wasn't excluded.
    @discardableResult
    func include(_ path: String) -> Bool {
        guard excludedFolders.contains(path) else { return false }
        excludedFolders.removeAll { $0 == path }
        save(excludedFolders, Keys.excludedFolders)
        return true
    }

    private func save(_ value: Any, _ key: String) {
        defaults.set(value, forKey: key)
    }
}
