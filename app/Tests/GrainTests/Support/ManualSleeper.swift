import Foundation
import Testing
@testable import Grain

/// A `Sleeper` the test wakes itself: every `sleep` waits until `wake()`
/// (or its task is cancelled). `untilSleeping()` waits for the code under
/// test to reach its next sleep — a real signal, so nothing depends on
/// wall-clock time or on how busy the main thread is.
///
/// Every wait the test makes is bounded (`ManualSleeper.bound`): when the
/// code under test never reaches the sleep or never ends, the test records
/// an issue and goes on instead of hanging the whole run.
final class ManualSleeper: Sleeper, @unchecked Sendable {
    /// The longest a test waits for the code under test: far more than any
    /// main-thread block seen in a busy parallel run (≈ 9 s), so it only
    /// fires when the awaited thing never happens.
    static let bound: Duration = .seconds(30)

    private struct Sleeping {
        let id: Int
        let duration: Duration
        let resume: CheckedContinuation<Void, any Error>
    }

    private let lock = NSLock()
    private var nextID = 0
    private var sleeping: [Sleeping] = []
    private var cancelled: Set<Int> = []
    private var watchers: [Int: CheckedContinuation<Duration?, Never>] = [:]
    /// `untilSleeping` waits whose bound ran out before they were registered.
    private var expired: Set<Int> = []
    private var _requested: [Duration] = []

    /// Every duration asked for, in order.
    var requested: [Duration] { lock.withLock { _requested } }

    /// How many sleeps are waiting to be woken.
    var pending: Int { lock.withLock { sleeping.count } }

    func sleep(for duration: Duration) async throws {
        let id = lock.withLock {
            nextID += 1
            return nextID
        }
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (c: CheckedContinuation<Void, any Error>) in
                let (watchers, wasCancelled) = lock.withLock {
                    () -> ([CheckedContinuation<Duration?, Never>], Bool) in
                    if cancelled.remove(id) != nil { return ([], true) }
                    _requested.append(duration)
                    sleeping.append(Sleeping(id: id, duration: duration, resume: c))
                    defer { self.watchers.removeAll() }
                    return (Array(self.watchers.values), false)
                }
                if wasCancelled {
                    c.resume(throwing: CancellationError())
                    return
                }
                for w in watchers { w.resume(returning: duration) }
            }
        } onCancel: {
            let entry = lock.withLock { () -> Sleeping? in
                if let at = sleeping.firstIndex(where: { $0.id == id }) { return sleeping.remove(at: at) }
                cancelled.insert(id)
                return nil
            }
            entry?.resume.resume(throwing: CancellationError())
        }
    }

    /// Wait until something is sleeping; the oldest sleep's duration, or
    /// `nil` (and an issue recorded) when nothing sleeps within `bound`.
    func untilSleeping(sourceLocation: SourceLocation = #_sourceLocation) async -> Duration? {
        let id = lock.withLock {
            nextID += 1
            return nextID
        }
        let timeout = Task { [weak self] in
            try? await Task.sleep(for: Self.bound)
            guard let self else { return }
            let w = self.lock.withLock { () -> CheckedContinuation<Duration?, Never>? in
                if let w = self.watchers.removeValue(forKey: id) { return w }
                self.expired.insert(id)
                return nil
            }
            w?.resume(returning: nil)
        }
        defer { timeout.cancel() }
        let got = await withCheckedContinuation { (c: CheckedContinuation<Duration?, Never>) in
            let now = lock.withLock { () -> Duration?? in
                if let first = sleeping.first { return .some(first.duration) }
                // The bound already ran out (before this registered): give up.
                if expired.remove(id) != nil { return .some(nil) }
                watchers[id] = c
                return .none
            }
            if let now { c.resume(returning: now) }
        }
        if got == nil {
            Issue.record("Nothing reached a sleep within \(Self.bound)", sourceLocation: sourceLocation)
        }
        return got
    }

    /// End the oldest sleep; false when nothing sleeps.
    @discardableResult
    func wake() -> Bool {
        let entry = lock.withLock { sleeping.isEmpty ? nil : sleeping.removeFirst() }
        entry?.resume.resume()
        return entry != nil
    }

    /// Wait for `task` to end; false (and an issue recorded) when it hasn't
    /// within `bound` — it keeps running, but the test goes on.
    @discardableResult
    static func ended(_ task: Task<Void, Never>, sourceLocation: SourceLocation = #_sourceLocation) async -> Bool {
        let once = Once()
        let ended = await withCheckedContinuation { (c: CheckedContinuation<Bool, Never>) in
            Task {
                await task.value
                once.run { c.resume(returning: true) }
            }
            Task {
                try? await Task.sleep(for: bound)
                once.run { c.resume(returning: false) }
            }
        }
        if !ended {
            Issue.record("The task didn't end within \(bound)", sourceLocation: sourceLocation)
        }
        return ended
    }
}

/// Runs its body the first time only.
private final class Once: @unchecked Sendable {
    private let lock = NSLock()
    private var done = false
    func run(_ body: () -> Void) {
        let first = lock.withLock { () -> Bool in
            defer { done = true }
            return !done
        }
        if first { body() }
    }
}
