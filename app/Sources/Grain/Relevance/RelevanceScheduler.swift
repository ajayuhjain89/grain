import Foundation
// The UniFFI records are plain values but carry no `Sendable` conformance.
@preconcurrency import GrainFFI
import IOKit.ps
import notify

/// The Mac's power, for pausing pass 2 (spec §6.1, §8).
protocol PowerSource: Sendable {
    /// On battery with less than 20 % left.
    func onBatteryBelow20() -> Bool
    /// Yields whenever the power source or the charge changes.
    func changes() -> AsyncStream<Void>
}

/// The real power source: `IOPSCopyPowerSourcesInfo`, and the power
/// notifications (`kIOPSNotifyPowerSource`, `kIOPSNotifyPercentChange`).
struct SystemPowerSource: PowerSource {
    func onBatteryBelow20() -> Bool {
        guard let info = IOPSCopyPowerSourcesInfo()?.takeRetainedValue() else { return false }
        let type = IOPSGetProvidingPowerSourceType(info)?.takeUnretainedValue() as String?
        guard type == kIOPSBatteryPowerValue else { return false }
        guard let list = IOPSCopyPowerSourcesList(info)?.takeRetainedValue() as? [CFTypeRef] else { return false }
        for source in list {
            guard let d = IOPSGetPowerSourceDescription(info, source)?.takeUnretainedValue() as? [String: Any],
                  let now = d[kIOPSCurrentCapacityKey] as? Int, let max = d[kIOPSMaxCapacityKey] as? Int, max > 0
            else { continue }
            if now * 100 < max * 20 { return true }
        }
        return false
    }

    func changes() -> AsyncStream<Void> {
        AsyncStream { continuation in
            var tokens: [Int32] = []
            // `kIOPSNotifyPowerSource` and `kIOPSNotifyPercentChange`
            // (C macros Swift doesn't import).
            for name in ["com.apple.system.powersources.source", "com.apple.system.powersources.percent"] {
                var token: Int32 = 0
                let status = notify_register_dispatch(name, &token, DispatchQueue.global(qos: .utility)) { _ in
                    continuation.yield()
                }
                if status == NOTIFY_STATUS_OK { tokens.append(token) }
            }
            nonisolated(unsafe) let registered = tokens
            continuation.onTermination = { _ in registered.forEach { notify_cancel($0) } }
        }
    }
}

/// Reads inside one candidate (pass 2). `ContentReader` in the app.
protocol ContentReading: Sendable {
    func read(_ req: ContentRequest) async -> ContentRec
}

extension ContentReader: ContentReading {}

/// Runs smart suggestions' two passes in the background (spec §6.1):
///
/// 1. **Pass 1** once per index generation (a snapshot loaded or a scan
///    finished, `AppModel.indexVersion`), never on every content change
///    (ruling F42): the Spotlight collector, or its last-opened fallback
///    when Spotlight is off. Suggestions reloads when the pass ended.
/// 2. **Pass 2**: `needsContent(limit: 50)`, reload Suggestions (the call
///    applied the previous batch) when the page changed (`suggestionsStamp`
///    moved) and at most every `reloadGap`, read each file and
///    `putContent`, until nothing is left; the last change is always shown
///    (final review M8). A key already read this generation that comes back
///    is not read again, so the loop always ends.
///
/// The duplicate check (stage 3c) asks for its copies through the same
/// `needsContent` as it confirms groups, which can be after pass 2 went
/// idle: while `dupesStatus().checking`, the idle scheduler asks
/// `dupesStatus()` every `dupesPoll` and runs pass 2 again whenever its
/// stamp moves, until the check ends (one last look then) or `dupesDeadline`.
///
/// Pass 2 pauses on battery below 20 % and while a scan runs; pass 1 waits
/// for the scan too (its index is about to be replaced). Both resume when
/// the power or the scan changes. The work runs on utility queues (the
/// collector's, the reader's and the engine's relevance queue); this class
/// only sequences it on the main actor, which never waits on it.
///
/// The app starts it beside `ReclaimModel` (`GrainApp`), never under a
/// fixture, the UI audit, a smoke or perf launch (`allowed`), and tests
/// inject fakes, so no test runs the real collector over the real home.
@MainActor
@Observable
final class RelevanceScheduler {
    /// The last pass 1 found Spotlight off (its note in Suggestions, F44).
    private(set) var spotlightOff = false
    /// The last pass 1 used the last-opened fallback.
    private(set) var fallback = false
    /// Pass 2 is waiting for the power or the scan.
    private(set) var paused = false
    /// Pass 2 has read everything it was asked for this generation.
    private(set) var idle = false

    /// "Still reading N images": from the page, which the engine counts
    /// (ruling F32); the scheduler keeps no counter of its own.
    var pendingImages: Int { Int(reclaim.page?.pendingImages ?? 0) }

    @ObservationIgnored let app: AppModel
    @ObservationIgnored let reclaim: ReclaimModel
    @ObservationIgnored private let power: any PowerSource
    @ObservationIgnored private let collect: @Sendable (any EngineAPI) async -> CollectResult
    @ObservationIgnored private let makeReader: @Sendable (any EngineAPI) -> any ContentReading
    @ObservationIgnored private let batch: UInt32
    @ObservationIgnored private var watching = false
    @ObservationIgnored private var work: Task<Void, Never>?
    @ObservationIgnored private var powerTask: Task<Void, Never>?
    /// The `indexVersion` pass 1 last ran for.
    @ObservationIgnored private var generation: Int?
    /// Keys read (and put) this generation.
    @ObservationIgnored private var read: Set<FileKeyRec> = []
    @ObservationIgnored private var reader: (any ContentReading)?
    /// A change arrived while the loop ran: run it once more after.
    @ObservationIgnored private var again = false
    /// Content was put since Suggestions last reloaded.
    @ObservationIgnored private var unshown = false
    /// The page stamp Suggestions last reloaded at, and when.
    @ObservationIgnored private var shownStamp: UInt64?
    @ObservationIgnored private var lastReload: ContinuousClock.Instant?
    /// The least time between two pass-2 reloads: rows re-sort and fade on
    /// each, so a long pass doesn't redraw the list every batch.
    @ObservationIgnored private let reloadGap: Duration
    /// On battery below 20 %, as last read (at every kick: the power
    /// changes kick), so the loop never asks IOKit per file.
    @ObservationIgnored private var lowBattery = false
    /// Follows the duplicate check while pass 2 is idle.
    @ObservationIgnored private var dupesWatch: Task<Void, Never>?
    @ObservationIgnored private let dupesPoll: Duration
    @ObservationIgnored private let dupesDeadline: Duration

    static let batchSize: UInt32 = 50

    init(app: AppModel, reclaim: ReclaimModel, power: any PowerSource = SystemPowerSource(),
         collect: @escaping @Sendable (any EngineAPI) async -> CollectResult = { engine in
             await SpotlightCollector(engine: engine).collect()
         },
         reader: @escaping @Sendable (any EngineAPI) -> any ContentReading = { ContentReader(engine: $0) },
         batch: UInt32 = RelevanceScheduler.batchSize, reloadGap: Duration = .seconds(10),
         dupesPoll: Duration = .seconds(1), dupesDeadline: Duration = .seconds(1_800)) {
        self.reloadGap = reloadGap
        self.dupesPoll = dupesPoll
        self.dupesDeadline = dupesDeadline
        self.app = app
        self.reclaim = reclaim
        self.power = power
        self.collect = collect
        makeReader = reader
        self.batch = batch
    }

    isolated deinit {
        work?.cancel()
        powerTask?.cancel()
        dupesWatch?.cancel()
    }

    /// Whether the app may run the passes at all: never over a fixture, in
    /// the UI audit, a smoke launch or a perf report (they would read the
    /// real home, or perturb what is measured).
    nonisolated static func allowed(_ args: LaunchArgs) -> Bool {
        args.fixture == nil && args.uiAudit == nil && !args.smoke && args.perfReport == nil && !args.demo
    }

    /// Follow every index generation from now on, and the power and scan
    /// state; run at once when an index is loaded.
    func start() {
        guard !watching else { return }
        watching = true
        watchApp()
        let changes = power.changes()
        powerTask = Task { [weak self] in
            for await _ in changes {
                guard let self else { return }
                self.kick()
            }
        }
        kick()
    }

    private func watchApp() {
        withObservationTracking {
            _ = app.indexVersion
            _ = app.phase
        } onChange: { [weak self] in
            Task { @MainActor in
                guard let self else { return }
                self.watchApp()
                self.kick()
            }
        }
    }

    private var scanning: Bool {
        if case .scanning = app.phase { return true }
        return false
    }

    /// Run the loop unless it is running already (it sees every change
    /// between its steps).
    private func kick() {
        lowBattery = power.onBatteryBelow20()
        guard app.hasIndex, app.engine != nil else { return }
        guard work == nil else {
            again = true
            return
        }
        work = Task(priority: .utility) { [weak self] in
            guard let self else { return }
            repeat {
                self.again = false
                await self.run()
            } while self.again && !Task.isCancelled
            self.work = nil
        }
    }

    private func run() async {
        while !Task.isCancelled {
            guard let engine = app.engine, app.hasIndex else { return }
            if scanning {
                paused = true
                return
            }
            if generation != app.indexVersion {
                let g = app.indexVersion
                paused = false
                idle = false
                read = []
                let result = await collect(engine)
                // A failed pass isn't retried until the next generation.
                generation = g
                spotlightOff = result.spotlightOff
                fallback = result.fallback
                if result.ended { await showPage(engine) }
                continue
            }
            if lowBattery {
                paused = true
                return
            }
            paused = false
            // Read before the ask, so a group confirmed after it moves the
            // stamp past this one.
            let dupes = try? await engine.dupesStatus()
            guard let reqs = try? await engine.needsContent(limit: batch) else { return }
            let fresh = reqs.filter { !read.contains($0.key) }
            // `needsContent` applied the last batch: show it if the page
            // changed, not more often than `reloadGap`, and always at the
            // end.
            if unshown {
                let stamp = try? await engine.suggestionsStamp()
                if stamp != nil, stamp == shownStamp {
                    unshown = false
                } else if fresh.isEmpty || lastReload.map({ ContinuousClock.now - $0 >= reloadGap }) ?? true {
                    unshown = false
                    await showPage(engine, stamp: stamp)
                }
            }
            if fresh.isEmpty {
                idle = true
                if let dupes, dupes.checking { watchDupes(engine, from: dupes.stamp) }
                return
            }
            idle = false
            let reader = currentReader(engine)
            for req in fresh {
                if Task.isCancelled || scanning || generation != app.indexVersion || lowBattery { break }
                let content = await reader.read(req)
                read.insert(req.key)
                unshown = true
                do {
                    try await engine.putContent(key: req.key, content: content)
                } catch {
                    FileHandle.standardError.write(Data("Grain: couldn't hand over what was read: \(error)\n".utf8))
                }
            }
        }
    }

    /// While the duplicate check runs: ask its status every `dupesPoll`, and
    /// run pass 2 again (`kick`) whenever the stamp moves past `stamp`. Ends
    /// with the check (after a last look) or at `dupesDeadline`; one at a
    /// time. The waits are suspensions, never the main thread's.
    private func watchDupes(_ engine: any EngineAPI, from stamp: UInt64) {
        guard dupesWatch == nil else { return }
        let poll = dupesPoll
        let deadline = ContinuousClock.now + dupesDeadline
        dupesWatch = Task { [weak self] in
            var last = stamp
            while ContinuousClock.now < deadline {
                try? await Task.sleep(for: poll)
                guard !Task.isCancelled, let status = try? await engine.dupesStatus() else { break }
                if status.stamp != last {
                    last = status.stamp
                    self?.kick()
                }
                if !status.checking { break }
            }
            self?.dupesWatch = nil
        }
    }

    /// Reload Suggestions and remember the page stamp it shows.
    private func showPage(_ engine: any EngineAPI, stamp: UInt64?? = nil) async {
        let shown: UInt64? = if let stamp { stamp } else { try? await engine.suggestionsStamp() }
        shownStamp = shown
        lastReload = ContinuousClock.now
        await reclaim.reload()
    }

    #if DEBUG
    /// Pass 1's outcome without running it (the UI audit, render tests).
    func auditSeed(spotlightOff: Bool, fallback: Bool) {
        self.spotlightOff = spotlightOff
        self.fallback = fallback
    }
    #endif

    private func currentReader(_ engine: any EngineAPI) -> any ContentReading {
        if let reader { return reader }
        let made = makeReader(engine)
        reader = made
        return made
    }
}
