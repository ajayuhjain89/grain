import AppKit
import Foundation
import Observation
// The UniFFI records are plain values but carry no `Sendable` conformance.
@preconcurrency import GrainFFI

/// The live controller's time: the real clock, or one a test moves itself.
@MainActor
protocol LiveClock: AnyObject {
    var now: Date { get }
    /// Run `body` on the main actor after `seconds`, unless cancelled first.
    func after(_ seconds: TimeInterval, _ body: @escaping @MainActor () -> Void) -> any LiveTimer
}

/// A pending `LiveClock.after`.
@MainActor
protocol LiveTimer: AnyObject {
    func cancel()
}

/// `Date()` and `Task.sleep`.
@MainActor
final class SystemLiveClock: LiveClock {
    private final class SleepTimer: LiveTimer {
        var task: Task<Void, Never>?
        func cancel() { task?.cancel() }
    }

    var now: Date { Date() }

    func after(_ seconds: TimeInterval, _ body: @escaping @MainActor () -> Void) -> any LiveTimer {
        let timer = SleepTimer()
        timer.task = Task { @MainActor in
            do { try await Task.sleep(for: .seconds(seconds)) } catch { return }
            body()
        }
        return timer
    }
}

/// What the live controller runs on: the event source, the clock, the
/// frontmost-app sampler, the sleep/wake notifications and the root.
@MainActor
struct LiveConfig {
    var source: any EventSource
    var clock: any LiveClock
    var sampler: any FrontmostSampling
    /// Where `NSWorkspace.willSleepNotification` and `didWakeNotification`
    /// are posted.
    var center: NotificationCenter
    /// The folder the stream watches: the scanned volume's root.
    var root: String
    var calendar: Calendar
    /// Stretch the gap after an expensive apply (`costFactor`), measured in
    /// real time. Off in tests, whose fake clock and engine say nothing about
    /// what an apply costs.
    var adaptiveGap = false

    /// The real stream on the Data volume, `NSWorkspace`'s notifications.
    static func system() -> LiveConfig {
        LiveConfig(source: FSEventWatcher(), clock: SystemLiveClock(), sampler: FrontmostSampler(),
                   center: NSWorkspace.shared.notificationCenter, root: LiveController.volumeRoot,
                   calendar: .autoupdatingCurrent, adaptiveGap: true)
    }
}

/// Live updates (spec §5.1): one FSEvents stream on the scanned volume,
/// batched into at most one `applyChanges` per `batchGap`.
///
/// - **Catch-up:** the stream starts from `liveStartId()` (the snapshot's
///   or the scan's event id); the state is `.catchingUp` until the engine
///   sees the HistoryDone record and reports `.watching`.
/// - **Needs a rescan:** the engine says so (RootChanged, ids wrapped, a
///   change that reaches the whole disk); the controller only shows it and
///   never starts a scan itself.
/// - **Sleep/wake:** before sleep the snapshot is saved; on wake the stream
///   starts again from the last applied id (a gap is caught up like a
///   launch).
/// - **Every minute:** the activity's buckets are flushed, the frontmost
///   app and the apps with windows are sent, and the first tick of a new
///   day takes the daily sample.
/// - **Keep up to date off:** no stream, state `.paused`.
///
/// `AppModel` owns it and starts it once an index is loaded; never under a
/// fixture, the UI audit, a smoke or perf launch (`allowed`).
@MainActor
@Observable
final class LiveController {
    /// What the sidebar's status line shows.
    private(set) var state: LiveState = .paused
    /// The latest event id the engine applied.
    private(set) var lastAppliedId: UInt64 = 0

    /// Told every summary of an applied batch.
    @ObservationIgnored var onSummary: (@MainActor (ChangeSummary) -> Void)?

    /// The least time between two `applyChanges` calls.
    nonisolated static let batchGap: TimeInterval = 1.5
    /// The least time between two while no window is open (menu bar only):
    /// nobody sees the 1.5 s refresh, and every apply recounts the disk
    /// (on-screen finding F5). A catch-up still applies at `batchGap`.
    static let idleBatchGap: TimeInterval = 60
    /// Each apply recounts the whole disk, so the next one waits this many
    /// times as long as the last one took: live updates stay under about a
    /// tenth of one core however busy the disk is (a build writing
    /// thousands of files kept Grain at 100 to 300% CPU).
    nonisolated static let costFactor: TimeInterval = 9
    /// The longest an apply's cost can stretch the gap.
    nonisolated static let maxCostGap: TimeInterval = 30
    /// The minute tick.
    static let tickEvery: TimeInterval = 60
    /// What a whole-disk scan reads (`grain_core::scan::default_root`).
    static let volumeRoot = "/System/Volumes/Data"

    @ObservationIgnored private let engine: any EngineAPI
    @ObservationIgnored private let config: LiveConfig
    @ObservationIgnored private let keepUpToDate: @MainActor () -> Bool
    /// The settings to push at start (Settings › Notifications' own).
    @ObservationIgnored private let overTimeSettings: @MainActor () -> OverTimeSettings

    /// `start()` was called (an index is loaded).
    @ObservationIgnored private var active = false
    /// The stream runs (or is being started).
    @ObservationIgnored private var streaming = false
    /// Bumped by every stream start and stop: a batch of an older stream is
    /// dropped.
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var pending: [FsChangeRecord] = []
    @ObservationIgnored private var pendingLastId: UInt64 = 0
    @ObservationIgnored private var applying = false
    @ObservationIgnored private var lastApply: Date?
    /// How long the last apply took (real time; 0 unless `adaptiveGap`).
    @ObservationIgnored private(set) var lastApplyCost: TimeInterval = 0
    /// No window is open (`setIdle`): batches wait `idleBatchGap`.
    @ObservationIgnored private(set) var idle = false
    @ObservationIgnored private var batchTimer: (any LiveTimer)?
    @ObservationIgnored private var tickTimer: (any LiveTimer)?
    /// The day of the last tick (local midnight).
    @ObservationIgnored private var day: Date?
    @ObservationIgnored private var launchSampled = false
    /// The time zone offset last sent to the engine.
    @ObservationIgnored private var sentOffset: Int32?
    @ObservationIgnored private var observers: [any NSObjectProtocol] = []

    init(engine: any EngineAPI, config: LiveConfig, keepUpToDate: @escaping @MainActor () -> Bool,
         overTimeSettings: @escaping @MainActor () -> OverTimeSettings = {
             .defaults(tzOffsetSecs: Int32(TimeZone.autoupdatingCurrent.secondsFromGMT()))
         }) {
        self.engine = engine
        self.config = config
        self.keepUpToDate = keepUpToDate
        self.overTimeSettings = overTimeSettings
    }

    isolated deinit {
        observers.forEach { config.center.removeObserver($0) }
        tickTimer?.cancel()
        batchTimer?.cancel()
        if streaming { config.source.stop() }
    }

    /// Whether the app may watch the disk at all: never over a fixture, in
    /// the UI audit, a smoke launch or a perf report.
    nonisolated static func allowed(_ args: LaunchArgs) -> Bool {
        args.fixture == nil && args.uiAudit == nil && !args.smoke && args.perfReport == nil && !args.demo
    }

    /// Start: the default over-time settings with this Mac's time zone, the
    /// minute tick, sleep/wake, and the stream when Keep up to date is on.
    func start() async {
        guard !active else { return }
        active = true
        observeSleep()
        day = config.calendar.startOfDay(for: config.clock.now)
        scheduleTick()
        await pushOverTimeSettings()
        await resume()
    }

    /// Stop everything (the stream, the tick).
    func stop() {
        stopStream()
        tickTimer?.cancel()
        tickTimer = nil
        active = false
    }

    /// Settings › Scanning › Keep up to date changed.
    func settingChanged() async {
        guard active else { return }
        await resume()
    }

    /// A new index was installed (a scan finished): the engine cleared any
    /// NeedsRescan, so read its state again.
    func indexChanged() async {
        guard active else { return }
        if streaming, let fresh = try? await engine.liveState() {
            if fresh == .catchingUp {
                // A fresh scan is exact as of its own event id: nothing is
                // left to catch up on, even if the HistoryDone record never
                // came through (final review 3).
                await report(.watching)
            } else {
                setState(fresh)
            }
        }
        await resume()
    }

    /// The stream as the setting wants it: started (catching up from the
    /// engine's id) when on, stopped and Paused when off.
    private func resume() async {
        if keepUpToDate() {
            await startStream(since: nil)
        } else {
            stopStream()
            // Always told: Live activity says "Live updates are off" from
            // the engine's state.
            await report(.paused)
        }
    }

    // MARK: - stream

    private func startStream(since given: UInt64?) async {
        guard active, !streaming else { return }
        streaming = true
        generation += 1
        let g = generation
        let since: UInt64 = if let given { given } else { (try? await engine.liveStartId()) ?? 0 }
        // Stopped (or restarted) while the id was read.
        guard g == generation, streaming else { return }
        lastAppliedId = max(lastAppliedId, since)
        // Id 0: nothing to catch up on (a folder or fixture scan).
        await report(since == 0 ? .watching : .catchingUp)
        guard g == generation, streaming else { return }
        let started = config.source.start(root: config.root, since: since) { [weak self] records, last in
            // FIFO onto the main thread, so batches keep their order. The
            // records are plain values, handed over and never touched here.
            nonisolated(unsafe) let records = records
            DispatchQueue.main.async {
                MainActor.assumeIsolated { self?.received(records, last, generation: g) }
            }
        }
        if !started {
            FileHandle.standardError.write(Data("Grain: couldn't watch \(config.root) for changes\n".utf8))
            streaming = false
            await report(.paused)
        }
    }

    private func stopStream() {
        if streaming { config.source.stop() }
        streaming = false
        generation += 1
        pending = []
        pendingLastId = 0
        batchTimer?.cancel()
        batchTimer = nil
    }

    private func received(_ records: [FsChangeRecord], _ last: UInt64, generation g: Int) {
        guard g == generation, streaming else { return }
        pending.append(contentsOf: records)
        pendingLastId = max(pendingLastId, last)
        scheduleApply()
    }

    /// A window opened (false) or the last one closed (true). Opening one
    /// applies what waits at once (within `batchGap` of the last apply).
    func setIdle(_ idle: Bool) {
        guard self.idle != idle else { return }
        self.idle = idle
        guard !idle, let timer = batchTimer else { return }
        timer.cancel()
        batchTimer = nil
        scheduleApply()
    }

    /// The least time between two applies now: `idleBatchGap` with no
    /// window open, except while catching up.
    var gap: TimeInterval {
        if state == .catchingUp { return Self.batchGap }
        if idle { return Self.idleBatchGap }
        return Self.gap(afterCost: lastApplyCost)
    }

    /// `batchGap`, or longer after an expensive apply (`costFactor`).
    nonisolated static func gap(afterCost cost: TimeInterval) -> TimeInterval {
        max(batchGap, min(cost * costFactor, maxCostGap))
    }

    /// Apply now when the last apply was `gap` ago (or never), else once it
    /// will be; one apply at a time.
    private func scheduleApply() {
        guard !applying, batchTimer == nil, !pending.isEmpty else { return }
        let wait = lastApply.map { gap - config.clock.now.timeIntervalSince($0) } ?? 0
        if wait <= 0 {
            applyNow()
        } else {
            batchTimer = config.clock.after(wait) { [weak self] in
                self?.batchTimer = nil
                self?.applyNow()
            }
        }
    }

    private func applyNow() {
        guard !applying, !pending.isEmpty else { return }
        // Plain values, no longer touched here once handed over.
        nonisolated(unsafe) let events = pending
        let last = pendingLastId
        pending = []
        pendingLastId = 0
        applying = true
        lastApply = config.clock.now
        let g = generation
        Task {
            let started = ContinuousClock.now
            do {
                let summary = try await engine.applyChanges(events: events, lastEventId: last)
                applied(summary, current: g == generation)
            } catch {
                FileHandle.standardError.write(Data("Grain: couldn't apply changes: \(error)\n".utf8))
            }
            if config.adaptiveGap {
                let took = ContinuousClock.now - started
                lastApplyCost = Double(took.components.seconds) + Double(took.components.attoseconds) / 1e18
            }
            applying = false
            scheduleApply()
        }
    }

    private func applied(_ summary: ChangeSummary, current: Bool) {
        lastAppliedId = max(lastAppliedId, summary.appliedEventId)
        if current { setState(summary.state) }
        onSummary?(summary)
    }

    // MARK: - state

    /// Tell the engine `wanted`, then show what it has (a NeedsRescan
    /// stays until a scan).
    private func report(_ wanted: LiveState) async {
        setState(wanted)
        try? await engine.setLiveState(state: wanted)
        if let fresh = try? await engine.liveState() { setState(fresh) }
    }

    private func setState(_ new: LiveState) {
        if state != new { state = new }
        // The launch sample, once, after the catch-up (so it counts what
        // changed while Grain was closed); the engine skips it when today
        // already has a sample.
        if !launchSampled, new != .catchingUp {
            launchSampled = true
            Task { try? await engine.recordSample(reason: .launch) }
        }
    }

    // MARK: - sleep and wake

    private func observeSleep() {
        guard observers.isEmpty else { return }
        let center = config.center
        observers.append(center.addObserver(forName: NSWorkspace.willSleepNotification, object: nil,
                                            queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.willSleep() }
        })
        observers.append(center.addObserver(forName: NSWorkspace.didWakeNotification, object: nil,
                                            queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.didWake() }
        })
    }

    private func willSleep() {
        guard active else { return }
        Task {
            do { try await engine.saveNow() } catch {
                FileHandle.standardError.write(Data("Grain: couldn't save before sleep: \(error)\n".utf8))
            }
        }
    }

    private func didWake() {
        guard active, streaming else { return }
        stopStream()
        let since = lastAppliedId
        Task { await startStream(since: since == 0 ? nil : since) }
    }

    // MARK: - minute tick

    private func scheduleTick() {
        tickTimer = config.clock.after(Self.tickEvery) { [weak self] in self?.tick() }
    }

    private func tick() {
        guard active else { return }
        scheduleTick()
        let today = config.calendar.startOfDay(for: config.clock.now)
        let newDay = day.map { today > $0 } ?? false
        day = today
        let sample = streaming ? config.sampler.sample() : nil
        // The time zone again when its offset moved (daylight saving,
        // travel), before the day's sample (final review 8).
        let settings = overTimeSettings()
        let moved = settings.tzOffsetSecs != sentOffset
        if moved { sentOffset = settings.tzOffsetSecs }
        Task {
            if moved { try? await engine.setOverTimeSettings(s: settings) }
            if newDay { try? await engine.recordSample(reason: .daily) }
            try? await engine.flushHistory()
            if let sample {
                try? await engine.setFrontmost(frontmost: sample.frontmost, withWindows: sample.withWindows)
            }
        }
    }

    // MARK: - settings

    /// The alert, Health and notification settings as Settings has them
    /// (`AppModel` sends them again on every change), with this Mac's time
    /// zone.
    private func pushOverTimeSettings() async {
        let settings = overTimeSettings()
        sentOffset = settings.tzOffsetSecs
        try? await engine.setOverTimeSettings(s: settings)
    }
}

extension OverTimeSettings {
    /// The engine's defaults (`OverTimeSettings::default` in Rust): 5 GB in
    /// 10 minutes, low space at 10 %, Normal sensitivity, 10 GB of build
    /// artifacts, fast growth, low space and Health notifications on.
    static func defaults(tzOffsetSecs: Int32) -> OverTimeSettings {
        OverTimeSettings(alertBytes: 5_000_000_000, alertWindowSecs: 600, lowSpaceRatio: 0.10, sensitivity: .normal,
                         buildBytes: 10_000_000_000,
                         notify: NotifyKinds(fastGrowth: true, lowSpace: true, health: true, weekly: false,
                                             newReclaimable: false),
                         tzOffsetSecs: tzOffsetSecs)
    }
}
