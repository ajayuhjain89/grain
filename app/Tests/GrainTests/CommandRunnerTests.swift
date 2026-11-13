import Foundation
import Testing
@preconcurrency import GrainFFI
@testable import Grain

private let gb = FakeReclaim.gb

/// A launcher that runs nothing: it records what it was asked, prints
/// `lines` and exits with `exit`.
private final class FakeLauncher: ProcessLauncher, @unchecked Sendable {
    private let lock = NSLock()
    private var _calls: [(tool: String, args: [String], timeout: Duration)] = []
    let exit: Int32
    let lines: [String]

    init(exit: Int32 = 0, lines: [String] = []) {
        self.exit = exit
        self.lines = lines
    }

    var calls: [(tool: String, args: [String], timeout: Duration)] { lock.withLock { _calls } }

    func run(_ tool: String, _ args: [String], timeout: Duration,
             output: @escaping @Sendable (String) -> Void) async -> Int32 {
        lock.withLock { _calls.append((tool, args, timeout)) }
        for line in lines { output(line) }
        return exit
    }
}

/// Answers in turn, the last one again once they run out.
private final class Answers: @unchecked Sendable {
    private let lock = NSLock()
    private var values: [UInt64]

    init(_ values: [UInt64]) {
        self.values = values
    }

    func next() -> UInt64 {
        lock.withLock { values.count > 1 ? values.removeFirst() : values[0] }
    }
}

private func plan(_ ruleId: String = "docker.unused_images", tool: String = "/usr/local/bin/docker",
                  args: [String] = ["image", "rm", "--force", "a1b2", "c3d4"]) -> CommandPlan {
    CommandPlan(ruleId: ruleId, toolPath: tool, args: args, items: [], estimated: 3 * gb, undoable: false,
                allOrNothing: false)
}

/// A temp folder for fake tools, removed afterwards.
private func tempDir() throws -> URL {
    let dir = FileManager.default.temporaryDirectory.appending(path: "grain-cmd-\(UUID().uuidString)",
                                                               directoryHint: .isDirectory)
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    return dir
}

private func script(_ dir: URL, _ name: String, _ body: String) throws -> URL {
    let url = dir.appending(path: name)
    try ("#!/bin/sh\n" + body + "\n").write(to: url, atomically: true, encoding: .utf8)
    try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: url.path)
    return url
}

/// Collects a launch's lines from any thread.
private final class Lines: @unchecked Sendable {
    private let lock = NSLock()
    private var _all: [String] = []
    var all: [String] { lock.withLock { _all } }
    func add(_ line: String) { lock.withLock { _all.append(line) } }
}

@Suite @MainActor struct CommandRunnerTests {
    // MARK: - the runner

    @Test func aRunRecordsMeasuredBytes() async {
        let fake = FakeEngine()
        let sizes = Answers([10 * gb, 7 * gb])
        fake.measureCommandHandler = { _ in sizes.next() }
        let launcher = FakeLauncher(exit: 0, lines: ["Deleted: sha256:a1b2", "Deleted: sha256:c3d4"])
        var changed: [String?] = []
        let runner = CommandRunner(engine: EngineClient(engine: fake), launcher: launcher) { changed.append($0) }
        let result = await runner.run(plan())
        #expect(result.exit == 0)
        #expect(result.freed == 3 * gb)
        #expect(result.measured)
        #expect(result.output == "Deleted: sha256:a1b2\nDeleted: sha256:c3d4")
        #expect(fake.recordedCommands.count == 1, "recorded once")
        let rec = fake.recordedCommands.first
        #expect(rec?.bytesBefore == 10 * gb && rec?.bytesAfter == 7 * gb)
        #expect(rec?.args == ["image", "rm", "--force", "a1b2", "c3d4"], "the plan's args, unchanged")
        #expect(rec?.exit == 0)
        // The tool itself, its arguments as an array, the 10-minute limit.
        #expect(launcher.calls.map(\.tool) == ["/usr/local/bin/docker"])
        #expect(launcher.calls.first?.args == ["image", "rm", "--force", "a1b2", "c3d4"])
        #expect(launcher.calls.first?.timeout == .seconds(600))
        #expect(changed.count == 1, "the app hears the run finished")
        #expect(!runner.running)
        let order = fake.calls.map(\.method).filter { $0.contains("Command") }
        #expect(order == ["measureCommand", "measureCommand", "recordCommand"])
    }

    @Test func aFailedRunRecordsZero() async {
        let fake = FakeEngine()
        let sizes = Answers([10 * gb, 9 * gb])
        fake.measureCommandHandler = { _ in sizes.next() }
        let runner = CommandRunner(engine: EngineClient(engine: fake),
                                   launcher: FakeLauncher(exit: 1, lines: ["Error: conflict"]))
        let result = await runner.run(plan())
        #expect(result.exit == 1)
        #expect(result.freed == 0)
        #expect(fake.recordedCommands.count == 1)
        #expect(fake.recordedCommands.first?.exit == 1)
        #expect(CommandSheetModel.resultTitle(result, tool: "docker") == "docker failed (exit 1)")
        #expect(result.output == "Error: conflict")
    }

    @Test func aMeasurementThatFailsNeverLooksLikeFreed() async {
        let fake = FakeEngine()
        let sizes = Answers([10 * gb])
        var first = true
        fake.measureCommandHandler = { _ in
            defer { first = false }
            if !first { throw FfiError.Io(path: "docker", message: "daemon not running") }
            return sizes.next()
        }
        let runner = CommandRunner(engine: EngineClient(engine: fake), launcher: FakeLauncher(exit: 0))
        let result = await runner.run(plan())
        #expect(result.freed == 0)
        #expect(!result.measured)
        #expect(fake.recordedCommands.first.map { $0.bytesBefore == $0.bytesAfter } == true)
        #expect(CommandSheetModel.resultTitle(result, tool: "docker") == "docker finished")
    }

    // MARK: - the sheet

    @Test func theSheetShowsTheExactCommand() async {
        #expect(CommandText.line(tool: "/usr/local/bin/docker", args: ["image", "rm", "a1b2", "c3d4"])
            == "docker image rm a1b2 c3d4")
        #expect(CommandText.line(tool: "/usr/bin/xcrun", args: ["simctl", "delete", "unavailable"])
            == "xcrun simctl delete unavailable")
        // An argument with a space shows quoted, as one.
        #expect(CommandText.line(tool: "/usr/local/bin/docker", args: ["image", "rm", "my image"])
            == "docker image rm 'my image'")
        // The sheet plans exactly the ticked items.
        let r = ReclaimRig()
        let sheet = CommandSheetModel(request: CommandRequest(ruleId: "docker.unused_images", title: "Docker images",
                                                              tool: "docker", items: ["postgres:15", "grain-dev"],
                                                              allOrNothing: false, stays: "Containers and volumes"),
                                      app: r.app, launcher: FakeLauncher())
        await sheet.plan()
        guard case let .ready(p) = sheet.phase else {
            Issue.record("not planned: \(sheet.phase)")
            return
        }
        #expect(CommandText.line(tool: p.toolPath, args: p.args) == "docker image rm --force postgres:15 grain-dev")
        #expect(CommandSheetModel.affects(p) == "Affects 2 items")
        #expect(sheet.title == "Run this command?")
        #expect(sheet.canClose)
    }

    @Test func dockerResultAddsTheSpaceNote() {
        let r = ReclaimRig()
        func sheet(_ rule: String) -> CommandSheetModel {
            CommandSheetModel(request: CommandRequest(ruleId: rule, title: "t", tool: "docker", items: [],
                                                      allOrNothing: true, stays: nil),
                              app: r.app, launcher: FakeLauncher())
        }
        let ok = CommandResult(exit: 0, freed: 3 * gb, output: "")
        let failed = CommandResult(exit: 1, freed: 0, output: "")
        #expect(sheet("docker.build_cache").resultNote(ok) == [CommandSheetModel.dockerNote])
        #expect(CommandSheetModel.dockerNote == "Docker may take a while to hand this space back to macOS.")
        #expect(sheet("docker.build_cache").resultNote(failed).isEmpty)
        #expect(sheet("simulators.unavailable").resultNote(ok).isEmpty)
        #expect(CommandSheetModel.resultTitle(ok, tool: "docker") == "Freed 3.0 GB")
    }

    @Test func runningFromTheDetailRecordsAndReloads() async {
        let r = ReclaimRig()
        r.model.launcher = FakeLauncher(exit: 0)
        await r.reclaim.open(FakeReclaim.dockerImages)
        await r.model.act()
        guard let sheet = r.model.commandSheet else {
            Issue.record("no sheet")
            return
        }
        await sheet.plan()
        let version = r.app.contentVersion
        let run = Task { await sheet.run() }
        await run.value
        guard case let .done(_, result) = sheet.phase else {
            Issue.record("not done: \(sheet.phase)")
            return
        }
        #expect(result.exit == 0)
        #expect(r.fake.recordedCommands.count == 1)
        #expect(r.app.contentVersion == version + 1, "everything that shows the index fetches again")
        // Done closes it.
        #expect(r.model.closeCommand())
        #expect(r.model.commandRequest == nil && r.model.commandSheet == nil)
    }

    @Test func theSheetDoesntCloseWhileItRuns() async {
        let r = ReclaimRig()
        let gate = Gate()
        r.model.launcher = GatedLauncher(gate: gate)
        r.model.commandRequest = CommandRequest(ruleId: "docker.build_cache", title: "Docker build cache",
                                                tool: "docker", items: [], allOrNothing: true, stays: nil)
        guard let sheet = r.model.commandSheet else {
            Issue.record("no sheet")
            return
        }
        await sheet.plan()
        let run = Task { await sheet.run() }
        guard await reclaimWait({ !sheet.canClose }) else {
            Issue.record("never ran")
            gate.open()
            return
        }
        #expect(!r.model.perform(.escape) || r.model.commandSheet != nil)
        #expect(r.model.commandSheet != nil, "Esc doesn't close a running command")
        gate.open()
        await run.value
        #expect(sheet.canClose)
        #expect(r.model.perform(.escape))
        #expect(r.model.commandSheet == nil)
    }

    // MARK: - Stop (user decision D7)

    @Test func stopEndsTheRunMeasuresAndRecordsItAsStopped() async {
        let fake = FakeEngine()
        let sizes = Answers([10 * gb, 8 * gb])
        fake.measureCommandHandler = { _ in sizes.next() }
        let runner = CommandRunner(engine: EngineClient(engine: fake), launcher: StoppableLauncher())
        let run = Task { await runner.run(plan()) }
        guard await reclaimWait({ runner.running && fake.calls.contains { $0.method == "measureCommand" } }) else {
            Issue.record("never ran")
            return
        }
        try? await Task.sleep(for: .milliseconds(50))
        runner.stop()
        #expect(runner.stopping)
        let result = await run.value
        #expect(result.stopped)
        #expect(!result.succeeded)
        #expect(result.exit == 143)
        #expect(result.freed == 2 * gb, "what it freed before it stopped")
        let rec = fake.recordedCommands.first
        #expect(rec?.stopped == true)
        #expect(rec?.bytesBefore == 10 * gb && rec?.bytesAfter == 8 * gb)
        #expect(CommandSheetModel.resultTitle(result, tool: "docker") == "Stopped · freed 2.0 GB")
        #expect(!runner.running && !runner.stopping)
    }

    @Test func theSheetsStopStopsTheTool() async {
        let r = ReclaimRig()
        r.model.launcher = StoppableLauncher()
        r.model.commandRequest = CommandRequest(ruleId: "docker.build_cache", title: "Docker build cache",
                                                tool: "docker", items: [], allOrNothing: true, stays: nil)
        guard let sheet = r.model.commandSheet else {
            Issue.record("no sheet")
            return
        }
        await sheet.plan()
        let run = Task { await sheet.run() }
        guard await reclaimWait({ !sheet.canClose && sheet.runner?.running == true }) else {
            Issue.record("never ran")
            return
        }
        sheet.stop()
        await run.value
        guard case let .done(_, result) = sheet.phase else {
            Issue.record("the sheet didn't finish: \(sheet.phase)")
            return
        }
        #expect(result.stopped)
        #expect(sheet.resultNote(result).first == "You stopped docker. What it removed before it stopped is gone.")
        #expect(r.fake.recordedCommands.first?.stopped == true)
        #expect(sheet.canClose)
    }

    @Test func aRealToolGetsSigtermOnStop() async throws {
        let dir = try tempDir()
        defer { try? FileManager.default.removeItem(at: dir) }
        let marker = dir.appending(path: "term").path
        // Perl handles the signal at once (a shell waits for its child).
        let tool = try script(dir, "fake-docker", "exec /usr/bin/perl -e '$SIG{TERM}=sub{open(my $f,\">\",$ARGV[0]);"
            + "close $f;exit 3}; $|=1; print \"ready\\n\"; select(undef,undef,undef,0.05) while 1' \(marker)")
        let (exit, took) = await Task.detached { () -> (Int32, Duration) in
            let lines = Lines()
            let task = Task { await SystemProcessLauncher().run(tool.path, [], timeout: .seconds(30)) { lines.add($0) } }
            await waitForReady(lines)
            let stopped = ContinuousClock.now
            task.cancel()
            let exit = await task.value
            return (exit, ContinuousClock.now - stopped)
        }.value
        #expect(exit == 3, "it handled SIGTERM and exited on its own")
        #expect(FileManager.default.fileExists(atPath: marker), "it had SIGTERM first")
        #expect(took < .seconds(4), "took \(took)")
    }

    @Test func aToolThatIgnoresSigtermIsKilledAfterFiveSeconds() async throws {
        let dir = try tempDir()
        defer { try? FileManager.default.removeItem(at: dir) }
        let tool = try script(dir, "fake-docker",
                              "exec /usr/bin/perl -e '$SIG{TERM}=\"IGNORE\"; $|=1; print \"ready\\n\"; "
                                  + "select(undef,undef,undef,0.05) while 1'")
        let (exit, took) = await Task.detached { () -> (Int32, Duration) in
            let lines = Lines()
            let task = Task { await SystemProcessLauncher().run(tool.path, [], timeout: .seconds(60)) { lines.add($0) } }
            await waitForReady(lines)
            let stopped = ContinuousClock.now
            task.cancel()
            let exit = await task.value
            return (exit, ContinuousClock.now - stopped)
        }.value
        #expect(exit == SIGKILL, "killed: \(exit)")
        #expect(took >= .seconds(5) && took < .seconds(15), "took \(took)")
    }

    // MARK: - the real launcher

    @Test func aRealScriptRunsWithoutAShell() async throws {
        let dir = try tempDir()
        defer { try? FileManager.default.removeItem(at: dir) }
        let tool = try script(dir, "fake-docker", "for a in \"$@\"; do echo \"[$a]\"; done")
        let lines = Lines()
        let marker = dir.appending(path: "pwned").path
        let exit = await SystemProcessLauncher().run(tool.path, ["image", "rm", "my image", "$(touch \(marker))"],
                                                     timeout: .seconds(10)) { lines.add($0) }
        #expect(exit == 0)
        #expect(lines.all == ["[image]", "[rm]", "[my image]", "[$(touch \(marker))]"],
                "an argument with a space arrives as one; nothing is expanded")
        #expect(!FileManager.default.fileExists(atPath: marker))
    }

    @Test func aRealScriptsExitAndOutputAreReported() async throws {
        let dir = try tempDir()
        defer { try? FileManager.default.removeItem(at: dir) }
        let tool = try script(dir, "fake-docker", "echo out; echo err >&2; printf 'no newline'; exit 3")
        let lines = Lines()
        let exit = await SystemProcessLauncher().run(tool.path, [], timeout: .seconds(10)) { lines.add($0) }
        #expect(exit == 3)
        #expect(Set(lines.all) == ["out", "err", "no newline"])
        let missing = await SystemProcessLauncher().run(dir.appending(path: "nope").path, [],
                                                        timeout: .seconds(10)) { lines.add($0) }
        #expect(missing == SystemProcessLauncher.couldNotStart)
    }

    @Test func aHungProcessIsTerminated() async {
        // Timed off the main actor: in the parallel run other tests keep
        // it busy, and the hop back would count.
        let (exit, took) = await Task.detached {
            let start = ContinuousClock.now
            let exit = await SystemProcessLauncher().run("/bin/sleep", ["30"], timeout: .seconds(1)) { _ in }
            return (exit, ContinuousClock.now - start)
        }.value
        #expect(exit == -1)
        #expect(took < .seconds(3), "took \(took)")
    }
}

/// Opens once; waiters wait with a deadline.
private final class Gate: @unchecked Sendable {
    private let lock = NSLock()
    private var isOpen = false
    func open() { lock.withLock { isOpen = true } }
    var opened: Bool { lock.withLock { isOpen } }
}

/// Runs until the gate opens (at most 20 s), then exits 0.
private struct GatedLauncher: ProcessLauncher {
    let gate: Gate
    func run(_ tool: String, _ args: [String], timeout: Duration,
             output: @escaping @Sendable (String) -> Void) async -> Int32 {
        let deadline = ContinuousClock.now + .seconds(20)
        while !gate.opened, ContinuousClock.now < deadline {
            try? await Task.sleep(for: .milliseconds(5))
        }
        return 0
    }
}

/// Runs until its task is cancelled (Stop, at most 20 s), then exits 143
/// as a tool that had SIGTERM.
private struct StoppableLauncher: ProcessLauncher {
    func run(_ tool: String, _ args: [String], timeout: Duration,
             output: @escaping @Sendable (String) -> Void) async -> Int32 {
        output("Deleting…")
        let deadline = ContinuousClock.now + .seconds(20)
        while !Task.isCancelled, ContinuousClock.now < deadline {
            try? await Task.sleep(for: .milliseconds(5))
        }
        return Task.isCancelled ? 143 : 0
    }
}

/// Waits (at most 20 s) until a fake tool prints "ready".
private func waitForReady(_ lines: Lines) async {
    let deadline = ContinuousClock.now + .seconds(20)
    while !lines.all.contains("ready"), ContinuousClock.now < deadline {
        try? await Task.sleep(for: .milliseconds(10))
    }
}
