import AppKit
import Foundation
import Observation
import ServiceManagement
@preconcurrency import GrainFFI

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
    /// Settings › Notifications: which kinds are on (spec §5.8).
    var notifyFastGrowth: Bool { didSet { overTimeSaved(notifyFastGrowth, Keys.notifyFastGrowth) } }
    var notifyLowSpace: Bool { didSet { overTimeSaved(notifyLowSpace, Keys.notifyLowSpace) } }
    var notifyHealth: Bool { didSet { overTimeSaved(notifyHealth, Keys.notifyHealth) } }
    var notifyWeekly: Bool { didSet { overTimeSaved(notifyWeekly, Keys.notifyWeekly) } }
    var notifyNewReclaimable: Bool { didSet { overTimeSaved(notifyNewReclaimable, Keys.notifyNewReclaimable) } }
    /// "Grows fast means" an amount (one of `alertBytesChoices`) in a window
    /// (one of `alertWindowChoices`).
    var alertBytes: UInt64 { didSet { overTimeSaved(NSNumber(value: alertBytes), Keys.alertBytes) } }
    var alertWindowSecs: Int64 { didSet { overTimeSaved(NSNumber(value: alertWindowSecs), Keys.alertWindowSecs) } }
    /// "Low space means free space below" this percentage (`lowSpaceChoices`).
    var lowSpacePercent: Int { didSet { overTimeSaved(lowSpacePercent, Keys.lowSpacePercent) } }
    /// Storage Health's jump sensitivity.
    var sensitivity: Sensitivity { didSet { overTimeSaved(sensitivity.key, Keys.sensitivity) } }
    /// "Build artifacts piling up": one of `buildBytesChoices`.
    var buildBytes: UInt64 { didSet { overTimeSaved(NSNumber(value: buildBytes), Keys.buildBytes) } }
    /// The one-time notification offer was answered (Turn on or Not now):
    /// the card on Storage Health and the popover's line stay away.
    var notificationCardShown: Bool { didSet { save(notificationCardShown, Keys.notificationCardShown) } }
    /// Called with the alert, Health and notification settings whenever one
    /// changes (`AppModel` sends them to the engine).
    @ObservationIgnored var onOverTimeSettings: ((OverTimeSettings) -> Void)?
    @ObservationIgnored private var resetting = false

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
        static let notifyFastGrowth = "notifyFastGrowth"
        static let notifyLowSpace = "notifyLowSpace"
        static let notifyHealth = "notifyHealth"
        static let notifyWeekly = "notifyWeekly"
        static let notifyNewReclaimable = "notifyNewReclaimable"
        static let alertBytes = "alertBytes"
        static let alertWindowSecs = "alertWindowSecs"
        static let lowSpacePercent = "lowSpacePercent"
        static let sensitivity = "sensitivity"
        static let buildBytes = "buildBytes"
        static let notificationCardShown = "notificationCardShown"
    }

    static let defaultConfirmAboveBytes: UInt64 = 10_000_000_000

    /// "Check duplicates for files over": 1 MB / 10 MB / 100 MB (decimal,
    /// whatever the size units); the engine takes only these.
    static let dupesMinChoices: [(bytes: UInt64, label: String)] = [
        (1_000_000, "1 MB"), (10_000_000, "10 MB"), (100_000_000, "100 MB"),
    ]
    static let defaultDupesMinBytes: UInt64 = 1_000_000

    /// "Grows fast means" (decimal GB, whatever the size units).
    static let alertBytesChoices: [(bytes: UInt64, label: String)] = [1, 2, 5, 10, 20].map {
        (UInt64($0) * 1_000_000_000, "\($0) GB")
    }
    static let alertWindowChoices: [(secs: Int64, label: String)] = [
        (300, "5 minutes"), (600, "10 minutes"), (1_800, "30 minutes"),
    ]
    static let lowSpaceChoices = [5, 10, 15, 20]
    static let buildBytesChoices: [(bytes: UInt64, label: String)] = [5, 10, 20, 50].map {
        (UInt64($0) * 1_000_000_000, "\($0) GB")
    }
    /// The defaults of Settings › Notifications (the engine's own).
    static let defaultAlertBytes: UInt64 = 5_000_000_000
    static let defaultAlertWindowSecs: Int64 = 600
    static let defaultLowSpacePercent = 10
    static let defaultBuildBytes: UInt64 = 10_000_000_000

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
        func flag(_ key: String, _ fallback: Bool) -> Bool { defaults.object(forKey: key) as? Bool ?? fallback }
        notifyFastGrowth = flag(Keys.notifyFastGrowth, true)
        notifyLowSpace = flag(Keys.notifyLowSpace, true)
        notifyHealth = flag(Keys.notifyHealth, true)
        notifyWeekly = flag(Keys.notifyWeekly, false)
        notifyNewReclaimable = flag(Keys.notifyNewReclaimable, false)
        alertBytes = Self.bytes(defaults.object(forKey: Keys.alertBytes))
            .flatMap { b in Self.alertBytesChoices.contains { $0.bytes == b } ? b : nil } ?? Self.defaultAlertBytes
        alertWindowSecs = Self.bytes(defaults.object(forKey: Keys.alertWindowSecs))
            .flatMap { Int64($0) }.flatMap { w in Self.alertWindowChoices.contains { $0.secs == w } ? w : nil }
            ?? Self.defaultAlertWindowSecs
        lowSpacePercent = (defaults.object(forKey: Keys.lowSpacePercent) as? Int)
            .flatMap { Self.lowSpaceChoices.contains($0) ? $0 : nil } ?? Self.defaultLowSpacePercent
        sensitivity = defaults.string(forKey: Keys.sensitivity).flatMap(Sensitivity.init(key:)) ?? .normal
        buildBytes = Self.bytes(defaults.object(forKey: Keys.buildBytes))
            .flatMap { b in Self.buildBytesChoices.contains { $0.bytes == b } ? b : nil } ?? Self.defaultBuildBytes
        notificationCardShown = flag(Keys.notificationCardShown, false)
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

    // MARK: - notifications and Storage Health

    /// Free space under this share of the disk is low.
    var lowSpaceRatio: Double { Double(lowSpacePercent) / 100 }

    /// What the engine gets: these settings with this Mac's time zone.
    func overTimeSettings(tzOffsetSecs: Int32 = Int32(TimeZone.autoupdatingCurrent.secondsFromGMT()))
        -> OverTimeSettings {
        OverTimeSettings(alertBytes: alertBytes, alertWindowSecs: alertWindowSecs, lowSpaceRatio: lowSpaceRatio,
                         sensitivity: sensitivity, buildBytes: buildBytes,
                         notify: NotifyKinds(fastGrowth: notifyFastGrowth, lowSpace: notifyLowSpace,
                                             health: notifyHealth, weekly: notifyWeekly,
                                             newReclaimable: notifyNewReclaimable),
                         tzOffsetSecs: tzOffsetSecs)
    }

    /// "Reset to defaults": every notification and Storage Health setting
    /// (not the one-time offer); the engine is told once.
    func resetNotificationDefaults() {
        resetting = true
        notifyFastGrowth = true
        notifyLowSpace = true
        notifyHealth = true
        notifyWeekly = false
        notifyNewReclaimable = false
        alertBytes = Self.defaultAlertBytes
        alertWindowSecs = Self.defaultAlertWindowSecs
        lowSpacePercent = Self.defaultLowSpacePercent
        sensitivity = .normal
        buildBytes = Self.defaultBuildBytes
        resetting = false
        onOverTimeSettings?(overTimeSettings())
    }

    private func overTimeSaved(_ value: Any, _ key: String) {
        save(value, key)
        if !resetting { onOverTimeSettings?(overTimeSettings()) }
    }

    // MARK: - launch at login

    /// Read launch at login from the system.
    func refreshLaunchAtLogin() {
        launchAtLogin = loginItem.isEnabled
    }

    /// What Settings says when macOS refuses to change the login item.
    nonisolated static func loginItemError(on: Bool) -> String {
        on ? "macOS didn't allow it. You can add Grain in System Settings › Login Items."
            : "macOS didn't allow it. You can remove Grain in System Settings › Login Items."
    }

    /// Turn launch at login on or off; a failure is shown, never thrown.
    func setLaunchAtLogin(_ on: Bool) {
        do {
            if on { try loginItem.register() } else { try loginItem.unregister() }
            launchAtLoginError = nil
        } catch {
            // The system's own wording ("The operation couldn't be completed.")
            // tells nobody anything; say what to do instead. The details go to
            // the log.
            FileHandle.standardError.write(Data("Grain: login item: \(error)\n".utf8))
            launchAtLoginError = Self.loginItemError(on: on)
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

extension Sensitivity {
    /// The name saved in UserDefaults.
    var key: String {
        switch self {
        case .low: "low"
        case .normal: "normal"
        case .high: "high"
        }
    }

    init?(key: String) {
        switch key {
        case "low": self = .low
        case "normal": self = .normal
        case "high": self = .high
        default: return nil
        }
    }

    var title: String {
        switch self {
        case .low: "Low"
        case .normal: "Normal"
        case .high: "High"
        }
    }
}
