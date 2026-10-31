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
        samples.sort()
        let rank = Int((Double(runs) * 0.95).rounded(.up))
        return samples[min(max(rank, 1), runs) - 1]
    }
}
