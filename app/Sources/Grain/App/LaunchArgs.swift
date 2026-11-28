import Foundation

/// The launch arguments Grain reads from UserDefaults' argument domain
/// (`-GrainDataDir /tmp/x`). A Release build ignores every key except
/// `GrainDataDir`, `GrainSmoke` and `GrainPerfReport`.
struct LaunchArgs: Sendable, Equatable {
    enum Theme: String, Sendable {
        case light, dark
    }

    /// Overrides Application Support/Grain.
    var dataDir: URL?
    /// After the first window appears, write `smoke-ok` into the data dir
    /// and quit.
    var smoke = false
    /// DEBUG: build the fixture there if missing and scan it instead of the
    /// disk.
    var fixture: URL?
    /// DEBUG: the made-up demo disk (`-GrainDemo YES`): a 494 GB Mac built
    /// in memory, with every screen seeded to agree with it, for product
    /// screenshots. Never scans, watches or touches the real disk; without
    /// `GrainDataDir` its data goes to a fresh temporary folder.
    var demo = false
    /// DEBUG: run the live audit sweep and write its report there.
    var uiAudit: URL?
    /// Write in-app timings and memory there as JSON (at the launch's end
    /// and on quit). Release too.
    var perfReport: URL?
    /// Start in that theme.
    var theme: Theme?
    /// Force Reduce Motion.
    var reduceMotion = false

    /// The arguments this process was launched with.
    static let current = LaunchArgs(
        UserDefaults.standard.volatileDomain(forName: UserDefaults.argumentDomain))

    /// The arguments in `domain`, as UserDefaults parses them from the
    /// command line (every value a string).
    init(_ domain: [String: Any], release: Bool = LaunchArgs.isRelease) {
        func path(_ key: String) -> URL? {
            guard let value = domain[key] as? String, !value.isEmpty else { return nil }
            return URL(filePath: value, directoryHint: .isDirectory)
        }
        func yes(_ key: String) -> Bool {
            switch domain[key] {
            case let value as String: ["YES", "yes", "1", "true"].contains(value)
            case let value as Bool: value
            default: false
            }
        }
        dataDir = path("GrainDataDir")
        smoke = yes("GrainSmoke")
        perfReport = (domain["GrainPerfReport"] as? String).flatMap { $0.isEmpty ? nil : URL(filePath: $0) }
        guard !release else { return }
        fixture = path("GrainFixture")
        uiAudit = (domain["GrainUIAudit"] as? String).flatMap { $0.isEmpty ? nil : URL(filePath: $0) }
        theme = (domain["GrainTheme"] as? String).flatMap(Theme.init(rawValue:))
        reduceMotion = yes("GrainReduceMotion")
        demo = yes("GrainDemo")
        if demo, dataDir == nil {
            dataDir = FileManager.default.temporaryDirectory.appending(
                path: "GrainDemo-\(ProcessInfo.processInfo.processIdentifier)", directoryHint: .isDirectory)
        }
    }

    #if DEBUG
    static let isRelease = false
    #else
    static let isRelease = true
    #endif
}
