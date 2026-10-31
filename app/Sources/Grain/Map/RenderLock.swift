import Foundation

/// The one place drawing is serialized: CoreGraphics on this macOS (the
/// 27 beta) mixes antialiasing coverage between contexts that rasterize at
/// the same time on different threads, so plain fills on one thread tint
/// the edges of strokes on another (docs/m2-unverified.md, Task 27).
/// `MapRenderer.draw` runs inside it, and so does every offscreen render in
/// the tests (`Offscreen.render`), so pixel checks never see another
/// thread's colours. The app draws on the main thread only, where it is
/// uncontended.
///
/// Recursive: an offscreen render of a view that holds the map canvas
/// takes it, then `MapRenderer.draw` takes it again on the same thread.
enum RenderLock {
    private static let lock = NSRecursiveLock()
    private static let depthKey = "dev.grain.RenderLock.depth"

    /// Run `body` with the lock held.
    static func run<T>(_ body: () throws -> T) rethrows -> T {
        lock.lock()
        let thread = Thread.current.threadDictionary
        thread[depthKey] = (thread[depthKey] as? Int ?? 0) + 1
        defer {
            let depth = (thread[depthKey] as? Int ?? 1) - 1
            thread[depthKey] = depth == 0 ? nil : depth
            lock.unlock()
        }
        return try body()
    }

    /// Whether the calling thread holds the lock (for tests).
    static var isHeldByCurrentThread: Bool {
        Thread.current.threadDictionary[depthKey] != nil
    }
}
