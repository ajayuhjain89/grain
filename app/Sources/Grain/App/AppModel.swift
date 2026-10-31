import AppKit
import Foundation
import Observation
@preconcurrency import GrainFFI

/// Where the app is between launch and a usable map.
enum AppPhase: Equatable, Sendable {
    /// Loading the snapshot.
    case launching
    /// No snapshot: the first-launch screen (design §10).
    case onboarding
    /// A scan is running; `firstScan` when there is no earlier index to
    /// show meanwhile.
    case scanning(firstScan: Bool)
    /// An index is loaded.
    case ready
}

/// The app's state shared by its windows.
@MainActor
@Observable
final class AppModel {
    let launchArgs: LaunchArgs
    /// Grain's folder: snapshots and the action log.
    let dataDir: URL
    let probe: any AccessProbe
    /// How often onboarding asks the probe whether access was granted.
    let accessPollInterval: Duration

    private(set) var phase: AppPhase = .launching
    /// The engine; made by `launch()` unless one was passed in.
    private(set) var engine: (any EngineAPI)?
    /// The disk as the loaded index sees it; `nil` before the first index.
    private(set) var disk: DiskInfo?
    /// The running scan's latest progress.
    private(set) var progress: ScanProgressInfo?
    /// Folders the last scan couldn't read.
    private(set) var skipped: UInt32 = 0
    /// When the loaded index was scanned.
    private(set) var lastScanned: Date?
    /// Why the last scan or launch failed, shown inline.
    private(set) var scanError: String?

    @ObservationIgnored private var scanTask: ScanTask?
    @ObservationIgnored private var accessPoll: Task<Void, Never>?
    @ObservationIgnored private var smokeDone = false

    init(launchArgs: LaunchArgs = .current, engine: (any EngineAPI)? = nil,
         probe: any AccessProbe = FullDiskAccess(), accessPollInterval: Duration = .seconds(2)) {
        self.launchArgs = launchArgs
        self.engine = engine
        self.probe = probe
        self.accessPollInterval = accessPollInterval
        dataDir = launchArgs.dataDir ?? URL.applicationSupportDirectory.appending(
            path: "Grain", directoryHint: .isDirectory)
    }

    /// Whether an index is loaded (so a scan can show it meanwhile).
    var hasIndex: Bool { lastScanned != nil }

    /// Show "Some folders couldn't be read" above the map.
    var showsPartialAccessBanner: Bool {
        skipped > 0 && phase == .ready
    }

    /// "Last scanned 2 days ago", once the index is more than an hour old.
    func snapshotAgeLine(now: Date) -> String? {
        guard phase == .ready, let lastScanned else { return nil }
        let age = now.timeIntervalSince(lastScanned)
        guard age > 3_600 else { return nil }
        return "Last scanned \(ScanAge.ago(seconds: age))"
    }

    // MARK: - launch

    /// Load the snapshot: with one, the map is ready at once; without one,
    /// onboarding. In fixture mode the fixture is built if missing and
    /// scanned at once.
    func launch() async {
        guard phase == .launching else { return }
        guard let engine = await makeEngine() else {
            phase = .onboarding
            startAccessPolling()
            return
        }
        do {
            if let info = try await engine.loadSnapshot() {
                disk = info.disk
                lastScanned = Date(timeIntervalSinceNow: -Double(info.ageSecs))
                phase = .ready
            } else {
                phase = .onboarding
            }
        } catch {
            report("couldn't load the snapshot", error)
            phase = .onboarding
        }
        if launchArgs.fixture != nil {
            await scanTapped()
        } else if phase == .onboarding {
            startAccessPolling()
        }
    }

    /// The engine passed in, or a new one over the data dir (and, in fixture
    /// mode, the fixture, built first if missing).
    private func makeEngine() async -> (any EngineAPI)? {
        if let engine { return engine }
        let fixture = launchArgs.fixture
        do {
            #if DEBUG
            if let fixture {
                try await Task.detached(priority: .userInitiated) {
                    try FixtureBuilder.buildIfMissing(at: fixture)
                }.value
            }
            #endif
            let config = EngineConfig(dataDir: launchArgs.dataDir?.path, fixtureRoot: fixture?.path)
            let client = try EngineClient(config: config)
            engine = client
            return client
        } catch {
            report("couldn't start the engine", error)
            scanError = "Grain couldn't start: \(error)"
            return nil
        }
    }

    // MARK: - scanning

    /// Start a scan of the disk (or the fixture). Returns once it has
    /// started; progress and the end arrive through the bridge.
    func scanTapped() async {
        if case .scanning = phase { return }
        guard let engine else { return }
        stopAccessPolling()
        phase = .scanning(firstScan: !hasIndex)
        progress = nil
        scanError = nil
        let bridge = ScanBridge(
            onProgress: { [weak self] p in self?.progress = p },
            onFinished: { [weak self] s in self?.scanFinished(s) },
            onFailed: { [weak self] e in self?.scanFailed(e) })
        do {
            let task = try await engine.startScan(req: ScanRequest(root: nil, excluded: []), listener: bridge)
            // The scan may already have ended while this call returned.
            if case .scanning = phase { scanTask = task }
        } catch let error as FfiError {
            scanFailed(error)
        } catch {
            report("couldn't start the scan", error)
            scanFailed(.Io(path: "", message: "\(error)"))
        }
    }

    /// The scan finished and its index is loaded.
    func scanFinished(_ summary: ScanSummary) {
        scanTask = nil
        progress = nil
        disk = summary.disk
        skipped = summary.skipped
        lastScanned = Date()
        scanError = nil
        phase = .ready
    }

    /// The scan ended without an index: back to what was there before.
    func scanFailed(_ error: FfiError) {
        scanTask = nil
        progress = nil
        if case .Cancelled = error {
            scanError = nil
        } else {
            report("the scan failed", error)
            scanError = "The scan didn't finish."
        }
        if hasIndex {
            phase = .ready
        } else {
            phase = .onboarding
            startAccessPolling()
        }
    }

    // MARK: - Full Disk Access

    /// While onboarding, ask the probe every `accessPollInterval`; when
    /// access turns from missing to granted, start the scan (design §10).
    private func startAccessPolling() {
        accessPoll?.cancel()
        let probe = probe
        let interval = accessPollInterval
        // Asked now, not when the task first runs: a grant in between still
        // counts as a change.
        var had = probe.hasFullDiskAccess()
        accessPoll = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: interval)
                guard !Task.isCancelled, let self, self.phase == .onboarding else { return }
                let has = probe.hasFullDiskAccess()
                if has, !had {
                    await self.scanTapped()
                    return
                }
                had = has
            }
        }
    }

    private func stopAccessPolling() {
        accessPoll?.cancel()
        accessPoll = nil
    }

    private func report(_ what: String, _ error: any Error) {
        FileHandle.standardError.write(Data("Grain: \(what): \(error)\n".utf8))
    }

    // MARK: - smoke test

    /// The first window appeared: under `-GrainSmoke YES`, write the smoke
    /// marker and quit.
    func windowAppeared() {
        guard launchArgs.smoke, !smokeDone else { return }
        smokeDone = true
        do {
            try FileManager.default.createDirectory(at: dataDir, withIntermediateDirectories: true)
            try Data("smoke-ok\n".utf8).write(to: dataDir.appending(path: "smoke-ok"))
        } catch {
            FileHandle.standardError.write(Data("Grain: couldn't write the smoke marker: \(error)\n".utf8))
        }
        NSApplication.shared.terminate(nil)
    }
}

/// How long ago something happened, in whole units: "just now",
/// "5 minutes ago", "1 hour ago", "2 days ago".
enum ScanAge {
    static func ago(seconds: TimeInterval) -> String {
        let s = Int(max(0, seconds))
        func count(_ n: Int, _ unit: String) -> String { "\(n) \(unit)\(n == 1 ? "" : "s") ago" }
        switch s {
        case ..<60: return "just now"
        case ..<3_600: return count(s / 60, "minute")
        case ..<86_400: return count(s / 3_600, "hour")
        default: return count(s / 86_400, "day")
        }
    }
}
