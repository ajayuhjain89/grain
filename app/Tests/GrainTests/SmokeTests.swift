import Foundation
import Testing
@testable import Grain
import GrainFFI

@Test func engineLinksAndHasNoSnapshotInAnEmptyDir() throws {
    let dir = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
    let engine = try Engine(config: EngineConfig(dataDir: dir.path, fixtureRoot: nil))
    #expect(try engine.loadSnapshot() == nil)
}

@Test func launchArgsReadEveryKeyInDebugAndOnlyThreeInRelease() {
    let domain: [String: Any] = [
        "GrainDataDir": "/tmp/grain-data", "GrainSmoke": "YES", "GrainFixture": "/tmp/fixture",
        "GrainUIAudit": "/tmp/audit", "GrainPerfReport": "/tmp/perf.json", "GrainTheme": "dark",
        "GrainReduceMotion": "YES", "GrainDemo": "YES",
    ]
    let debug = LaunchArgs(domain, release: false)
    #expect(debug.dataDir?.path == "/tmp/grain-data")
    #expect(debug.smoke)
    #expect(debug.fixture?.path == "/tmp/fixture")
    #expect(debug.uiAudit?.path == "/tmp/audit")
    #expect(debug.perfReport?.path == "/tmp/perf.json")
    #expect(debug.theme == .dark)
    #expect(debug.reduceMotion)
    #expect(debug.demo)

    let release = LaunchArgs(domain, release: true)
    var expected = LaunchArgs([:], release: true).with(dataDir: debug.dataDir, smoke: true)
    // The perf report (timings only) works in Release too: the acceptance
    // reads the shipped bundle's launch time (Task 42).
    expected.perfReport = debug.perfReport
    #expect(release == expected)
    #expect(!release.demo)
}

@Test func demoWithoutADataDirUsesAFreshTemporaryFolder() {
    let demo = LaunchArgs(["GrainDemo": "YES"], release: false)
    #expect(demo.demo)
    #expect(demo.dataDir?.path.hasPrefix(FileManager.default.temporaryDirectory.path) == true)
    // Release ignores the key: the real data folder, no demo.
    let release = LaunchArgs(["GrainDemo": "YES"], release: true)
    #expect(!release.demo && release.dataDir == nil)
    #expect(!LiveController.allowed(demo) && !RelevanceScheduler.allowed(demo))
}

@Test func p95IsTheNearestRankOfTheSortedRuns() {
    // Fixed samples, not timings: 1…20 ms in reverse order; the nearest rank
    // of the 95th percentile of 20 is the 19th smallest.
    let reversed = (1...20).reversed().map { Duration.milliseconds($0) }
    #expect(Perf.p95(of: reversed) == .milliseconds(19))
    #expect(Perf.p95(of: [.milliseconds(7)]) == .milliseconds(7))
    // 100 samples: the 95th; 50 samples: rank ⌈47.5⌉ = 48.
    #expect(Perf.p95(of: (1...100).map { Duration.microseconds($0) }.shuffled()) == .microseconds(95))
    #expect(Perf.p95(of: (1...50).map { Duration.seconds($0) }) == .seconds(48))
    // The timing entry point runs the body `runs` times.
    var calls = 0
    _ = Perf.p95(runs: 20) { calls += 1 }
    #expect(calls == 20)
    // The retrying form runs every attempt and keeps the best.
    calls = 0
    _ = Perf.p95(runs: 10, attempts: 3, pause: .zero) { calls += 1 }
    #expect(calls == 30)
    // …stopping at the first attempt under the budget.
    calls = 0
    _ = Perf.p95(runs: 10, attempts: 3, pause: .zero, budget: .seconds(60)) { calls += 1 }
    #expect(calls == 10)
}

extension LaunchArgs {
    fileprivate func with(dataDir: URL?, smoke: Bool) -> LaunchArgs {
        var copy = self
        copy.dataDir = dataDir
        copy.smoke = smoke
        return copy
    }
}
