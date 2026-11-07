import Foundation
import os

/// What the app times (spec §5, design §21).
enum PerfInterval: String, CaseIterable, Sendable {
    /// Process start to the first map frame drawn from the index.
    case launch
    /// A pointer move over the map: hit-test, the model, the inspector.
    case hover
    /// A click on a block to the zoom's first target.
    case zoomStart
    /// One re-layout round trip: `Engine.layout` of a level the engine has
    /// already listed (a resize, a filter), or the scan's live layout.
    case relayout
    /// One `Engine.layout` of a level laid out for the first time since
    /// the index changed (it lists the level's entries first).
    case levelLoad
    /// One search, from the keystroke to its hits shown.
    case search
}

/// `-GrainPerfReport <path>`'s JSON.
struct PerfReport: Codable, Equatable, Sendable {
    var launch_ms: Double?
    var hover_p95_ms: Double?
    var zoom_start_p95_ms: Double?
    var relayout_p95_ms: Double?
    var level_load_p95_ms: Double?
    var search_p95_ms: Double?
    var ui_bytes: UInt64?
}

/// The app's timings: an `OSSignposter` interval each (Instruments shows
/// them under dev.grain.Grain › perf), and a `ContinuousClock` sample
/// buffer per interval for `-GrainPerfReport`. Thread-safe.
final class Signposts: @unchecked Sendable {
    static let shared = Signposts()

    /// A buffer of its own (tests; the app uses `shared`).
    init() {}

    let signposter = OSSignposter(subsystem: "dev.grain.Grain", category: "perf")
    private let lock = NSLock()
    private var samples: [PerfInterval: [Duration]] = [:]
    /// Samples kept per interval (the newest).
    static let capacity = 2_000
    private var launchDone = false
    /// Called on the main thread once the launch has ended.
    @MainActor var onLaunch: (@MainActor () -> Void)? {
        get { lock.withLock { launchHandler } }
        set { lock.withLock { launchHandler = newValue } }
    }
    private var launchHandler: (@MainActor () -> Void)?

    /// One open interval.
    struct Token: Sendable {
        let interval: PerfInterval
        let id: OSSignpostID
        let state: OSSignpostIntervalState
        let start: ContinuousClock.Instant
    }

    func begin(_ interval: PerfInterval) -> Token {
        let id = signposter.makeSignpostID()
        let state: OSSignpostIntervalState = switch interval {
        case .launch: signposter.beginInterval("launch", id: id)
        case .hover: signposter.beginInterval("hover", id: id)
        case .zoomStart: signposter.beginInterval("zoomStart", id: id)
        case .relayout: signposter.beginInterval("relayout", id: id)
        case .levelLoad: signposter.beginInterval("levelLoad", id: id)
        case .search: signposter.beginInterval("search", id: id)
        }
        return Token(interval: interval, id: id, state: state, start: .now)
    }

    @discardableResult
    func end(_ token: Token) -> Duration {
        let elapsed = ContinuousClock.now - token.start
        switch token.interval {
        case .launch: signposter.endInterval("launch", token.state)
        case .hover: signposter.endInterval("hover", token.state)
        case .zoomStart: signposter.endInterval("zoomStart", token.state)
        case .relayout: signposter.endInterval("relayout", token.state)
        case .levelLoad: signposter.endInterval("levelLoad", token.state)
        case .search: signposter.endInterval("search", token.state)
        }
        record(token.interval, elapsed)
        return elapsed
    }

    /// Time `body` as `interval`.
    func measure<T>(_ interval: PerfInterval, _ body: () throws -> T) rethrows -> T {
        let token = begin(interval)
        defer { end(token) }
        return try body()
    }

    func record(_ interval: PerfInterval, _ d: Duration) {
        lock.withLock {
            var s = samples[interval, default: []]
            if s.count >= Self.capacity { s.removeFirst(s.count - Self.capacity + 1) }
            s.append(d)
            samples[interval] = s
        }
    }

    func samples(_ interval: PerfInterval) -> [Duration] {
        lock.withLock { samples[interval] ?? [] }
    }

    func reset() {
        lock.withLock {
            samples = [:]
            launchDone = false
        }
    }

    /// The first map frame drawn from the index: the launch ends (once per
    /// process), measured from the process's start. Returns whether this
    /// call ended it.
    @discardableResult
    func mapFrameDrawn(now: Date = Date()) -> Bool {
        let first = lock.withLock { () -> Bool in
            defer { launchDone = true }
            return !launchDone
        }
        guard first, let start = ProcessStart.date else { return false }
        let ms = max(0, now.timeIntervalSince(start) * 1000)
        record(.launch, .milliseconds(ms))
        signposter.emitEvent("launch done")
        return true
    }

    /// The report: the launch, each interval's p95 (`nil` with no sample).
    func report(uiBytes: UInt64?) -> PerfReport {
        func ms(_ d: Duration) -> Double {
            let (s, atto) = d.components
            return Double(s) * 1000 + Double(atto) / 1e15
        }
        func p95(_ i: PerfInterval) -> Double? {
            let s = samples(i)
            return s.isEmpty ? nil : ms(Perf.p95(of: s))
        }
        return PerfReport(launch_ms: samples(.launch).first.map(ms), hover_p95_ms: p95(.hover),
                          zoom_start_p95_ms: p95(.zoomStart), relayout_p95_ms: p95(.relayout),
                          level_load_p95_ms: p95(.levelLoad), search_p95_ms: p95(.search), ui_bytes: uiBytes)
    }

    /// Write `report` as JSON to `url`.
    static func write(_ report: PerfReport, to url: URL) throws {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        try encoder.encode(report).write(to: url)
    }
}

/// When this process started (`sysctl KERN_PROC_PID`'s `p_starttime`).
enum ProcessStart {
    static let date: Date? = {
        var info = kinfo_proc()
        var size = MemoryLayout<kinfo_proc>.stride
        var mib: [Int32] = [CTL_KERN, KERN_PROC, KERN_PROC_PID, getpid()]
        guard sysctl(&mib, u_int(mib.count), &info, &size, nil, 0) == 0 else { return nil }
        let t = info.kp_proc.p_starttime
        return Date(timeIntervalSince1970: Double(t.tv_sec) + Double(t.tv_usec) / 1e6)
    }()
}
