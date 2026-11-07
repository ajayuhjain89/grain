import Foundation
@testable import Grain

/// A UserDefaults for one test that keeps its values in memory: never the
/// developer's real settings (`UserDefaults.standard`), and nothing is
/// written to ~/Library/Preferences (a suite there leaves its plist behind
/// even after `removePersistentDomain`). Two stores over the same object
/// share its values, as two launches over one domain would.
final class ScratchDefaults: UserDefaults, @unchecked Sendable {
    private let lock = NSLock()
    private var values: [String: Any] = [:]

    convenience init() {
        // A suite that is never written: every read and write is below.
        self.init(suiteName: "grain-test-scratch")!
    }

    override func object(forKey key: String) -> Any? { lock.withLock { values[key] } }

    override func set(_ value: Any?, forKey key: String) {
        lock.withLock { values[key] = value }
    }

    override func removeObject(forKey key: String) { lock.withLock { _ = values.removeValue(forKey: key) } }

    override func string(forKey key: String) -> String? { object(forKey: key) as? String }
    override func data(forKey key: String) -> Data? { object(forKey: key) as? Data }
    override func array(forKey key: String) -> [Any]? { object(forKey: key) as? [Any] }
    override func stringArray(forKey key: String) -> [String]? { object(forKey: key) as? [String] }
    override func dictionary(forKey key: String) -> [String: Any]? { object(forKey: key) as? [String: Any] }
    override func bool(forKey key: String) -> Bool { (object(forKey: key) as? NSNumber)?.boolValue ?? false }
    override func integer(forKey key: String) -> Int { (object(forKey: key) as? NSNumber)?.intValue ?? 0 }
    override func double(forKey key: String) -> Double { (object(forKey: key) as? NSNumber)?.doubleValue ?? 0 }
    override func set(_ value: Bool, forKey key: String) { set(NSNumber(value: value), forKey: key) }
    override func set(_ value: Int, forKey key: String) { set(NSNumber(value: value), forKey: key) }
    override func set(_ value: Double, forKey key: String) { set(NSNumber(value: value), forKey: key) }
    override func dictionaryRepresentation() -> [String: Any] { lock.withLock { values } }
}

extension SettingsStore {
    /// Settings over a `ScratchDefaults`.
    @MainActor
    static func scratch() -> SettingsStore {
        SettingsStore(defaults: ScratchDefaults())
    }
}
