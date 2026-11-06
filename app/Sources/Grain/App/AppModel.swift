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
    /// The settings (so far the excluded folders; Task 39 adds the rest).
    let settings: SettingsStore
    /// The menu bar's commands, handled by the map screen.
    let commands = CommandRouter()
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
    /// Bumped whenever a new index is loaded (a snapshot or a finished
    /// scan): the map forgets its layouts and view ids.
    private(set) var indexVersion = 0
    /// Why the last scan or launch failed, shown inline.
    private(set) var scanError: String?
    /// The disk as known when the running scan started: the previous
    /// index's, or before the first scan the container's own numbers. The
    /// scan's percentage and the sidebar's live bar are measured against it.
    private(set) var scanEstimate: DiskInfo?
    /// The running scan's animation (the live map on the first scan, the
    /// scan inspector, the count-ups); kept after it finishes so the
    /// finish can play out, replaced by the next scan.
    private(set) var scanAnimation: ScanAnimationModel?
    /// Bumped by every new index and every change to it in place (a trash,
    /// a Put back): lists, galleries and the inspector fetch again.
    private(set) var contentVersion = 0
    /// The app's toasts (design §32).
    let toasts: ToastCenter
    /// Move to Trash and Put back; made with the engine.
    private(set) var trash: TrashService?
    /// What trashes freed since the index was loaded, not put back: added
    /// to the disk's free space until the next accounting (a scan).
    private(set) var locallyFreed: UInt64 = 0
    @ObservationIgnored private let mover: any FileMover

    @ObservationIgnored private var scanTask: ScanTask?
    @ObservationIgnored private var accessPoll: Task<Void, Never>?
    @ObservationIgnored private var smokeDone = false

    init(launchArgs: LaunchArgs = .current, engine: (any EngineAPI)? = nil,
         probe: any AccessProbe = FullDiskAccess(), accessPollInterval: Duration = .seconds(2),
         settings: SettingsStore = SettingsStore(), mover: any FileMover = SystemFileMover(),
         toasts: ToastCenter = ToastCenter()) {
        self.launchArgs = launchArgs
        self.engine = engine
        self.mover = mover
        self.toasts = toasts
        self.probe = probe
        self.settings = settings
        self.accessPollInterval = accessPollInterval
        dataDir = launchArgs.dataDir ?? URL.applicationSupportDirectory.appending(
            path: "Grain", directoryHint: .isDirectory)
        if let engine { makeTrashService(engine) }
    }

    /// Whether an index is loaded (so a scan can show it meanwhile).
    var hasIndex: Bool { lastScanned != nil }

    /// Show "Some folders couldn't be read" above the map.
    var showsPartialAccessBanner: Bool {
        skipped > 0 && phase == .ready
    }

    /// How far the running scan is, 0…0.99 (1 only once it has finished):
    /// bytes read over the space in use outside the macOS volumes. `nil`
    /// before the first progress or without an estimate.
    var scanFraction: Double? {
        guard case .scanning = phase, let progress, let estimate = scanEstimate else { return nil }
        let expected = estimate.used.saturatingSubtract(estimate.macos)
        guard expected > 0 else { return nil }
        return min(0.99, Double(progress.bytes) / Double(expected))
    }

    /// The context bar during a rescan: the map is the previous index.
    var scanContextLine: String? {
        guard case .scanning(firstScan: false) = phase else { return nil }
        return "Showing the last scan until this one finishes"
    }

    /// Show `text` as a toast: 2.6 s, or with `undo` an Undo button and
    /// 5 s (design §32).
    func showInfo(_ text: String, kind: ToastKind = .info, undo: (@MainActor () -> Void)? = nil) {
        toasts.show(Toast(text, kind: kind, undo: undo))
    }

    // MARK: - trash

    private func makeTrashService(_ engine: any EngineAPI) {
        trash = TrashService(engine: engine, mover: mover, toasts: toasts, settings: settings) { [weak self] change in
            await self?.trashChanged(change)
        }
    }

    /// Move `nodes` to the Trash (asked from `source`).
    func moveToTrash(_ nodes: [NodeRef], source: String) async {
        await trash?.trash(nodes, source: source)
    }

    /// The index changed in place: the disk's numbers again (what was
    /// trashed reads as free until the next scan), and everything that
    /// shows the index fetches again.
    private func trashChanged(_ change: TrashChange) async {
        switch change {
        case let .trashed(freed, _):
            locallyFreed = locallyFreed.saturatingAdd(freed)
        case let .putBack(freed, _):
            locallyFreed = locallyFreed.saturatingSubtract(freed)
        case .rescanNeeded:
            await scanTapped()
            return
        }
        if let engine, let fresh = try? await engine.disk() {
            disk = Self.adjusted(fresh, freed: locallyFreed)
        }
        contentVersion += 1
    }

    /// `disk` with `freed` bytes moved from Unattributed (where the engine
    /// counts what left the index) to free.
    nonisolated static func adjusted(_ disk: DiskInfo, freed: UInt64) -> DiskInfo {
        guard freed > 0 else { return disk }
        var d = disk
        let moved = min(freed, d.used)
        d.free = d.free.saturatingAdd(moved)
        d.used -= moved
        d.unattributed = d.unattributed.saturatingSubtract(moved)
        let last = d.categoryBytes.count - 1
        if last >= 0 { d.categoryBytes[last] = d.categoryBytes[last].saturatingSubtract(moved) }
        return d
    }

    /// Reveal in Finder: select `node` (named `name`) in a Finder window.
    /// Its path comes from the index (`Engine.nodePath`, read-only); when
    /// the ref is stale, the node is gone or nothing is at the path any
    /// more, a toast says so instead.
    func reveal(_ node: NodeRef, name: String,
                select: ([URL]) -> Void = { NSWorkspace.shared.activateFileViewerSelecting($0) }) async {
        guard let engine else { return }
        let url = try? await URL(filePath: engine.nodePath(node: node))
        guard let url, FileManager.default.fileExists(atPath: url.path(percentEncoded: false)) else {
            showInfo("Couldn't find \(name). It may have changed since the scan.")
            return
        }
        select([url])
        showInfo("Revealed \(name) in Finder", kind: .reveal)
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
                locallyFreed = 0
                indexVersion += 1
                contentVersion += 1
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
            makeTrashService(client)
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
        scanEstimate = disk
        scanAnimation?.stop()
        scanAnimation = nil
        if let disk { startScanAnimation(capacity: disk.capacity) }
        let bridge = ScanBridge(
            onProgress: { [weak self] p in self?.scanProgressed(p) },
            onFinished: { [weak self] s in self?.scanFinished(s) },
            onFailed: { [weak self] e in self?.scanFailed(e) })
        do {
            let task = try await engine.startScan(req: ScanRequest(root: nil, excluded: settings.excludedFolders),
                                                  listener: bridge)
            // The scan may already have ended while this call returned.
            guard case .scanning = phase else { return }
            scanTask = task
            if scanEstimate == nil {
                // Nothing loaded: the engine answers with the container's
                // numbers (in fixture mode, a quick walk of the fixture).
                let estimate = try? await engine.disk()
                if case .scanning = phase, scanEstimate == nil { scanEstimate = estimate }
                if case .scanning = phase, scanAnimation == nil {
                    startScanAnimation(capacity: scanEstimate?.capacity ?? 0)
                }
            }
        } catch let error as FfiError {
            scanFailed(error)
        } catch {
            report("couldn't start the scan", error)
            scanFailed(.Io(path: "", message: "\(error)"))
        }
    }

    /// The scan read more.
    func scanProgressed(_ p: ScanProgressInfo) {
        guard case .scanning = phase else { return }
        progress = p
        scanAnimation?.apply(p)
    }

    /// The scan's animation, against the loaded index's bytes when there is
    /// one (a rescan).
    private func startScanAnimation(capacity: UInt64) {
        let animation = ScanAnimationModel(expected: disk?.categoryBytes, capacity: capacity, engine: engine,
                                           reduceMotion: Motion.reduceMotion)
        animation.onInfo = { [weak self] text in self?.showInfo(text) }
        if let progress { animation.apply(progress) }
        animation.start()
        scanAnimation = animation
    }

    /// The scan finished and its index is loaded.
    func scanFinished(_ summary: ScanSummary) {
        scanAnimation?.finish(final: summary.disk.categoryBytes)
        scanTask = nil
        progress = nil
        scanEstimate = nil
        disk = summary.disk
        skipped = summary.skipped
        lastScanned = Date()
        locallyFreed = 0
        indexVersion += 1
        contentVersion += 1
        scanError = nil
        phase = .ready
    }

    /// The scan ended without an index: back to what was there before.
    func scanFailed(_ error: FfiError) {
        scanAnimation?.stop()
        scanAnimation = nil
        scanTask = nil
        progress = nil
        scanEstimate = nil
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

extension UInt64 {
    /// `self + other`, or `UInt64.max` above it.
    func saturatingAdd(_ other: UInt64) -> UInt64 {
        let (sum, over) = addingReportingOverflow(other)
        return over ? .max : sum
    }

    /// `self − other`, or 0 below zero.
    func saturatingSubtract(_ other: UInt64) -> UInt64 {
        self > other ? self - other : 0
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
