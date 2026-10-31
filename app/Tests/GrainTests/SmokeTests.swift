import Foundation
import Testing
@testable import Grain
import GrainFFI

@Test func engineLinksAndHasNoSnapshotInAnEmptyDir() throws {
    let dir = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
    let engine = try Engine(config: EngineConfig(dataDir: dir.path, fixtureRoot: nil))
    #expect(try engine.loadSnapshot() == nil)
}

@Test func launchArgsReadEveryKeyInDebugAndOnlyTwoInRelease() {
    let domain: [String: Any] = [
        "GrainDataDir": "/tmp/grain-data", "GrainSmoke": "YES", "GrainFixture": "/tmp/fixture",
        "GrainUIAudit": "/tmp/audit", "GrainPerfReport": "/tmp/perf.json", "GrainTheme": "dark",
        "GrainReduceMotion": "YES",
    ]
    let debug = LaunchArgs(domain, release: false)
    #expect(debug.dataDir?.path == "/tmp/grain-data")
    #expect(debug.smoke)
    #expect(debug.fixture?.path == "/tmp/fixture")
    #expect(debug.uiAudit?.path == "/tmp/audit")
    #expect(debug.perfReport?.path == "/tmp/perf.json")
    #expect(debug.theme == .dark)
    #expect(debug.reduceMotion)

    let release = LaunchArgs(domain, release: true)
    #expect(release == LaunchArgs([:], release: true).with(dataDir: debug.dataDir, smoke: true))
}

@Test func p95IsTheNearestRankOfTheSortedRuns() {
    var run = 0
    // Runs 1…20 sleep 1…20 ms in reverse order; the 19th smallest is 19 ms.
    let p95 = Perf.p95(runs: 20) {
        run += 1
        Thread.sleep(forTimeInterval: Double(21 - run) / 1000)
    }
    #expect(p95 >= .milliseconds(19))
    #expect(p95 < .milliseconds(20) + .milliseconds(15))
}

extension LaunchArgs {
    fileprivate func with(dataDir: URL?, smoke: Bool) -> LaunchArgs {
        var copy = self
        copy.dataDir = dataDir
        copy.smoke = smoke
        return copy
    }
}
