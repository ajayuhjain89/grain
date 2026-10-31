import Foundation

/// Timing helpers for the tests' performance assertions.
enum Perf {
    /// The 95th percentile (nearest rank) of `runs` timings of `body`,
    /// measured with `ContinuousClock`.
    static func p95(runs: Int, _ body: () throws -> Void) rethrows -> Duration {
        precondition(runs > 0, "p95 needs at least one run")
        let clock = ContinuousClock()
        var samples: [Duration] = []
        samples.reserveCapacity(runs)
        for _ in 0..<runs {
            samples.append(try clock.measure(body))
        }
        return p95(of: samples)
    }

    /// The best of up to `attempts` p95 measurements, `pause` apart,
    /// stopping at the first under `budget`: a budget fails only when every
    /// attempt misses it. The budget tests run alone and optimized
    /// (`PerfBudgetTests`, `make perf`), so no other test competes; the few
    /// attempts ride out a moment's hiccup of the machine (Spotlight, a
    /// backup).
    static func p95(runs: Int, attempts: Int, pause: Duration = .milliseconds(300), budget: Duration? = nil,
                    _ body: () throws -> Void) rethrows -> Duration {
        precondition(attempts > 0, "p95 needs at least one attempt")
        var best = try p95(runs: runs, body)
        for _ in 1..<attempts {
            if let budget, best < budget { break }
            let (s, atto) = pause.components
            Thread.sleep(forTimeInterval: Double(s) + Double(atto) / 1e18)
            best = min(best, try p95(runs: runs, body))
        }
        return best
    }

    /// The 95th percentile of `samples` by nearest rank: the
    /// ⌈0.95 n⌉-th smallest.
    static func p95(of samples: [Duration]) -> Duration {
        precondition(!samples.isEmpty, "p95 needs at least one sample")
        let sorted = samples.sorted()
        let rank = Int((Double(sorted.count) * 0.95).rounded(.up))
        return sorted[min(max(rank, 1), sorted.count) - 1]
    }
}
