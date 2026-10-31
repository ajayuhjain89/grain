import Dispatch
@preconcurrency import GrainFFI
import Synchronization

/// Hands a scan's events from the Rust scan thread to the main actor.
///
/// Every event hops with `DispatchQueue.main.async`, which is FIFO, so the
/// main actor sees them in the order Rust sent them: progress never arrives
/// after the end. After `onFinished` or `onFailed`, later events are
/// dropped. The closures should capture their model weakly: the bridge is
/// kept alive by Rust for the length of the scan.
final class ScanBridge: ScanListener, @unchecked Sendable {
    private let progress: @MainActor (ScanProgressInfo) -> Void
    private let finished: @MainActor (ScanSummary) -> Void
    private let failed: @MainActor (FfiError) -> Void
    /// Set by the first end event, on the scan's thread.
    private let ended = Mutex(false)

    init(onProgress: @escaping @MainActor (ScanProgressInfo) -> Void,
         onFinished: @escaping @MainActor (ScanSummary) -> Void,
         onFailed: @escaping @MainActor (FfiError) -> Void) {
        progress = onProgress
        finished = onFinished
        failed = onFailed
    }

    func onProgress(p: ScanProgressInfo) {
        guard !ended.withLock({ $0 }) else { return }
        let progress = progress
        DispatchQueue.main.async { MainActor.assumeIsolated { progress(p) } }
    }

    func onFinished(s: ScanSummary) {
        guard end() else { return }
        let finished = finished
        DispatchQueue.main.async { MainActor.assumeIsolated { finished(s) } }
    }

    func onFailed(e: FfiError) {
        guard end() else { return }
        let failed = failed
        DispatchQueue.main.async { MainActor.assumeIsolated { failed(e) } }
    }

    /// Mark the scan over; `false` when it already was.
    private func end() -> Bool {
        ended.withLock { ended in
            defer { ended = true }
            return !ended
        }
    }
}
