import Foundation

/// The wait between repeated work: the scan animation's tick, onboarding's
/// Full Disk Access poll. The app sleeps for real (`TaskSleeper`); tests pass
/// one they wake themselves, so what they check doesn't depend on how busy
/// the main thread is.
protocol Sleeper: Sendable {
    /// Wait `duration`; throws `CancellationError` when the task is cancelled.
    func sleep(for duration: Duration) async throws
}

/// `Task.sleep`.
struct TaskSleeper: Sleeper {
    func sleep(for duration: Duration) async throws {
        try await Task.sleep(for: duration)
    }
}
