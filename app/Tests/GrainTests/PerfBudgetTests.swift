import Testing

/// The tests that hold a timing budget the plan states (render 2,000 blocks
/// in 6 ms, a hover in 1 ms). They live in their own suite, which
/// `make test-swift` skips in the parallel run and then runs alone and
/// optimized (`make perf`): beside the other suites, their real scans take
/// every core and a p95 measures those, not the code; and a debug build's
/// timings move with the load on the machine. `.serialized`: the budgets
/// never time each other either.
/// The tests are in extensions next to the code they time (MapRendererTests,
/// MapViewModelTests).
@Suite(.serialized) struct PerfBudgetTests {}
