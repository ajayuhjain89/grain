import Foundation
import Observation
@preconcurrency import GrainFFI

/// Runs a tool with arguments, never through a shell, and reports what it
/// prints line by line.
protocol ProcessLauncher: Sendable {
    /// Run `tool` (an absolute path) with `args`. Every line it prints (its
    /// output and errors together) goes to `output`, from any thread. The
    /// exit status, or −1 when it ran past `timeout` and was stopped.
    func run(_ tool: String, _ args: [String], timeout: Duration,
             output: @escaping @Sendable (String) -> Void) async -> Int32
}

/// `Process` with `executableURL` = the plan's tool path and the arguments
/// as an array: no shell sees them, so a space or a quote in an image name
/// is just part of one argument. Past the timeout it sends SIGTERM, then
/// SIGKILL two seconds later, and returns −1.
struct SystemProcessLauncher: ProcessLauncher {
    /// What `run` returns when the tool couldn't be started at all (the
    /// shells' "command not found").
    static let couldNotStart: Int32 = 127
    /// What `run` returns when the tool ran past its timeout.
    static let timedOut: Int32 = -1

    func run(_ tool: String, _ args: [String], timeout: Duration,
             output: @escaping @Sendable (String) -> Void) async -> Int32 {
        let process = Process()
        process.executableURL = URL(filePath: tool)
        process.arguments = args
        process.standardInput = FileHandle.nullDevice
        let pipe = Pipe()
        process.standardOutput = pipe
        process.standardError = pipe
        let state = LaunchState(output: output)
        pipe.fileHandleForReading.readabilityHandler = { handle in
            state.read(handle.availableData)
        }
        let exited = AsyncStream<Int32>.makeStream()
        process.terminationHandler = { p in
            exited.continuation.yield(p.terminationStatus)
            exited.continuation.finish()
        }
        do {
            try process.run()
        } catch {
            pipe.fileHandleForReading.readabilityHandler = nil
            output("Couldn't start \(tool): \(error.localizedDescription)")
            return Self.couldNotStart
        }
        let pid = process.processIdentifier
        // On a dispatch queue, not the cooperative pool: a busy pool must
        // not delay the stop.
        let term = DispatchWorkItem {
            state.timedOut = true
            kill(pid, SIGTERM)
        }
        let killItem = DispatchWorkItem { kill(pid, SIGKILL) }
        let queue = DispatchQueue.global(qos: .userInitiated)
        queue.asyncAfter(deadline: .now() + Self.seconds(timeout), execute: term)
        queue.asyncAfter(deadline: .now() + Self.seconds(timeout) + 2, execute: killItem)
        var status: Int32 = Self.couldNotStart
        for await s in exited.stream { status = s }
        term.cancel()
        killItem.cancel()
        // What it printed last: wait for the end of its output, briefly (a
        // child it left behind may hold the pipe open).
        let deadline = ContinuousClock.now + .seconds(1)
        while !state.atEnd, ContinuousClock.now < deadline {
            try? await Task.sleep(for: .milliseconds(10))
        }
        pipe.fileHandleForReading.readabilityHandler = nil
        state.flush()
        return state.timedOut ? Self.timedOut : status
    }
}

extension SystemProcessLauncher {
    static func seconds(_ d: Duration) -> Double {
        Double(d.components.seconds) + Double(d.components.attoseconds) / 1e18
    }
}

/// A launch's output, split into lines as it arrives, and whether it timed
/// out. The pipe's handler and the watchdog run on other threads.
private final class LaunchState: @unchecked Sendable {
    private let lock = NSLock()
    private let output: @Sendable (String) -> Void
    private var pending = Data()
    private var _atEnd = false
    private var _timedOut = false

    init(output: @escaping @Sendable (String) -> Void) {
        self.output = output
    }

    var atEnd: Bool { lock.withLock { _atEnd } }
    var timedOut: Bool {
        get { lock.withLock { _timedOut } }
        set { lock.withLock { _timedOut = newValue } }
    }

    func read(_ data: Data) {
        let lines: [String] = lock.withLock {
            guard !data.isEmpty else {
                _atEnd = true
                return []
            }
            pending.append(data)
            var out: [String] = []
            while let nl = pending.firstIndex(of: UInt8(ascii: "\n")) {
                out.append(String(decoding: pending[pending.startIndex..<nl], as: UTF8.self))
                pending.removeSubrange(pending.startIndex...nl)
            }
            return out
        }
        for line in lines { output(line) }
    }

    /// The last line, if it had no newline.
    func flush() {
        let rest: String? = lock.withLock {
            defer { pending.removeAll() }
            return pending.isEmpty ? nil : String(decoding: pending, as: UTF8.self)
        }
        if let rest { output(rest) }
    }
}

/// What a command run did: its exit status, the bytes it freed (measured by
/// the rule's lister before and after, 0 when it failed) and what it
/// printed (its last 200 lines).
struct CommandResult: Equatable, Sendable {
    var exit: Int32
    var freed: UInt64
    var output: String
    /// Both measurements were taken. When the lister failed, `freed` is 0
    /// and the sheet says it couldn't be measured.
    var measured = true

    var succeeded: Bool { exit == 0 }
}

/// What a command sheet shows of a command (spec §5.5).
enum CommandText {
    /// The exact command: the tool's name, then the arguments, joined with
    /// spaces, each in single quotes when it has a space (or is empty).
    static func line(tool: String, args: [String]) -> String {
        ([URL(filePath: tool).lastPathComponent] + args).map(quoted).joined(separator: " ")
    }

    static func quoted(_ arg: String) -> String {
        guard arg.isEmpty || arg.contains(where: { $0 == " " || $0 == "\t" }) else { return arg }
        return "'" + arg.replacingOccurrences(of: "'", with: "'\\''") + "'"
    }

    /// The folder a rule's tool keeps its data in, when it has one on this
    /// Mac: the index reads it again after a run, so the map updates.
    static func dataFolder(ruleId: String, home: URL = FileManager.default.homeDirectoryForCurrentUser) -> String? {
        let path: String
        if ruleId.hasPrefix("docker.") {
            path = home.appending(path: "Library/Containers/com.docker.docker/Data").path(percentEncoded: false)
        } else if ruleId.hasPrefix("simulators.") {
            path = home.appending(path: "Library/Developer/CoreSimulator/Devices").path(percentEncoded: false)
        } else {
            return nil
        }
        return FileManager.default.fileExists(atPath: path) ? path : nil
    }
}

/// Runs a planned command (spec §5.5): `measure_command` → the tool →
/// `measure_command` → `record_command`, then tells the app what changed.
/// Its last 200 lines show live while it runs.
@MainActor
@Observable
final class CommandRunner {
    /// A command run's limit (common context: 10 minutes).
    static let timeout: Duration = .seconds(600)
    /// Lines of output kept and shown.
    static let keptLines = 200

    /// The last `keptLines` lines the tool printed, as they arrive.
    private(set) var lines: [String] = []
    private(set) var running = false

    #if DEBUG
    /// The UI audit's running sheet: output so far, nothing launched.
    func auditSeed(lines: [String]) {
        self.lines = lines
    }
    #endif

    @ObservationIgnored private let engine: any EngineAPI
    @ObservationIgnored private let launcher: any ProcessLauncher
    @ObservationIgnored private let timeout: Duration
    @ObservationIgnored private let changed: @MainActor (_ folder: String?) async -> Void

    /// `changed` hears that a run finished, with the tool's data folder to
    /// read again (when there is one): the app refreshes the index and
    /// everything recomputes.
    init(engine: any EngineAPI, launcher: any ProcessLauncher = SystemProcessLauncher(),
         timeout: Duration = CommandRunner.timeout,
         changed: @escaping @MainActor (_ folder: String?) async -> Void = { _ in }) {
        self.engine = engine
        self.launcher = launcher
        self.timeout = timeout
        self.changed = changed
    }

    func run(_ plan: CommandPlan) async -> CommandResult {
        running = true
        lines = []
        defer { running = false }
        let before = await measure(plan.ruleId)
        let buffer = LineBuffer(limit: Self.keptLines)
        let exit = await launcher.run(plan.toolPath, plan.args, timeout: timeout) { [weak self] line in
            buffer.append(line)
            Task { @MainActor in self?.show(line) }
        }
        let after = await measure(plan.ruleId)
        let measured = before != nil && after != nil
        // A measurement that failed must not look like "freed everything".
        let b = before ?? after ?? 0
        let a = measured ? after ?? b : b
        let freed = exit == 0 ? b.saturatingSubtract(a) : 0
        do {
            _ = try await engine.recordCommand(rec: CommandRunRec(ruleId: plan.ruleId, args: plan.args, exit: exit,
                                                                  bytesBefore: b, bytesAfter: a, stopped: false))
        } catch {
            report("couldn't record the run of \(plan.ruleId)", error)
        }
        let output = buffer.lines
        lines = output
        await changed(CommandText.dataFolder(ruleId: plan.ruleId))
        return CommandResult(exit: exit, freed: freed, output: output.joined(separator: "\n"), measured: measured)
    }

    private func measure(_ ruleId: String) async -> UInt64? {
        do {
            return try await engine.measureCommand(ruleId: ruleId)
        } catch {
            report("couldn't measure \(ruleId)", error)
            return nil
        }
    }

    private func show(_ line: String) {
        guard running else { return }
        lines.append(line)
        if lines.count > Self.keptLines { lines.removeFirst(lines.count - Self.keptLines) }
    }

    private func report(_ what: String, _ error: any Error) {
        FileHandle.standardError.write(Data("Grain: \(what): \(error)\n".utf8))
    }
}

/// The last `limit` lines, appended from any thread.
private final class LineBuffer: @unchecked Sendable {
    private let lock = NSLock()
    private let limit: Int
    private var _lines: [String] = []

    init(limit: Int) {
        self.limit = limit
    }

    var lines: [String] { lock.withLock { _lines } }

    func append(_ line: String) {
        lock.withLock {
            _lines.append(line)
            if _lines.count > limit { _lines.removeFirst(_lines.count - limit) }
        }
    }
}
