import Foundation
import Observation

/// Grain's settings, backed by UserDefaults. Task 36 brings only what the
/// right-click menu's "Exclude from scans" needs; Task 39 adds the rest of
/// the table (theme, animations, units…) and the Settings window.
@MainActor
@Observable
final class SettingsStore {
    @ObservationIgnored let defaults: UserDefaults

    /// Folders every scan skips (`ScanRequest.excluded`), as real paths.
    private(set) var excludedFolders: [String]

    /// A trash of at least this many bytes asks first (no UI until
    /// Settings › Cleanup, milestone 3).
    var confirmAboveBytes: UInt64 {
        didSet { defaults.set(NSNumber(value: confirmAboveBytes), forKey: Self.confirmAboveBytesKey) }
    }

    /// Sizes in GiB (Task 39 adds the setting).
    var binary: Bool { false }

    static let excludedFoldersKey = "excludedFolders"
    static let confirmAboveBytesKey = "confirmAboveBytes"
    static let defaultConfirmAboveBytes: UInt64 = 10_000_000_000

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        excludedFolders = defaults.stringArray(forKey: Self.excludedFoldersKey) ?? []
        confirmAboveBytes = (defaults.object(forKey: Self.confirmAboveBytesKey) as? NSNumber)?.uint64Value
            ?? Self.defaultConfirmAboveBytes
    }

    /// Exclude `path` from scans; false when it already was.
    @discardableResult
    func exclude(_ path: String) -> Bool {
        guard !excludedFolders.contains(path) else { return false }
        excludedFolders.append(path)
        defaults.set(excludedFolders, forKey: Self.excludedFoldersKey)
        return true
    }

    /// Scan `path` again.
    func include(_ path: String) {
        guard excludedFolders.contains(path) else { return }
        excludedFolders.removeAll { $0 == path }
        defaults.set(excludedFolders, forKey: Self.excludedFoldersKey)
    }
}
