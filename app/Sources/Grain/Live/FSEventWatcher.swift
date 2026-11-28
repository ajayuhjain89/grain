import CoreServices
import Dispatch
import Foundation
// The UniFFI records are plain values but carry no `Sendable` conformance.
@preconcurrency import GrainFFI

/// Where the live controller's file-system changes come from: the real
/// `FSEventWatcher`, or a fake in tests.
protocol EventSource: AnyObject {
    /// Start watching `root` from event id `since` (0: from now). `handler`
    /// gets each batch of records and its latest event id, off the main
    /// thread. False when the stream couldn't start.
    func start(root: String, since: UInt64, handler: @escaping @Sendable ([FsChangeRecord], UInt64) -> Void) -> Bool
    /// Stop watching. A batch already being delivered may still arrive
    /// (`LiveController` drops batches of a stopped stream).
    func stop()
}

/// One `FSEventStream` on the scanned volume's root (spec §5.1): folder-level
/// events, `kFSEventStreamCreateFlagWatchRoot`, latency 1 s, on a
/// utility-QoS queue. The records go to Rust as they are (`apply_changes`
/// reads the flags: MustScanSubDirs, HistoryDone, RootChanged, …).
final class FSEventWatcher: EventSource {
    /// The FSEvents callback's context: the handler, shared with the C
    /// callback through an unretained pointer that the stream holds.
    private final class Box: @unchecked Sendable {
        let handler: @Sendable ([FsChangeRecord], UInt64) -> Void
        init(_ handler: @escaping @Sendable ([FsChangeRecord], UInt64) -> Void) { self.handler = handler }
    }

    static let latency: CFTimeInterval = 1.0

    private let queue = DispatchQueue(label: "dev.grain.live.fsevents", qos: .utility)
    private var stream: FSEventStreamRef?
    private var box: Unmanaged<Box>?

    deinit { stop() }

    func start(root: String, since: UInt64,
               handler: @escaping @Sendable ([FsChangeRecord], UInt64) -> Void) -> Bool {
        stop()
        let box = Unmanaged.passRetained(Box(handler))
        var context = FSEventStreamContext(version: 0, info: box.toOpaque(), retain: nil, release: nil,
                                           copyDescription: nil)
        let callback: FSEventStreamCallback = { _, info, count, paths, flags, ids in
            guard let info else { return }
            let box = Unmanaged<Box>.fromOpaque(info).takeUnretainedValue()
            // `kFSEventStreamCreateFlagUseCFTypes`: a CFArray of CFStrings.
            let list = Unmanaged<CFArray>.fromOpaque(paths).takeUnretainedValue() as NSArray
            var records: [FsChangeRecord] = []
            records.reserveCapacity(count)
            var last: UInt64 = 0
            for i in 0..<count {
                guard let path = list[i] as? String else { continue }
                let id = ids[i]
                records.append(FsChangeRecord(path: path, flags: flags[i], id: id))
                last = max(last, id)
            }
            if !records.isEmpty { box.handler(records, last) }
        }
        let flags = FSEventStreamCreateFlags(kFSEventStreamCreateFlagWatchRoot | kFSEventStreamCreateFlagUseCFTypes)
        let sinceWhen = since == 0 ? FSEventStreamEventId(kFSEventStreamEventIdSinceNow) : since
        guard let made = FSEventStreamCreate(kCFAllocatorDefault, callback, &context, [root] as CFArray,
                                             sinceWhen, Self.latency, flags) else {
            box.release()
            return false
        }
        FSEventStreamSetDispatchQueue(made, queue)
        guard FSEventStreamStart(made) else {
            FSEventStreamInvalidate(made)
            FSEventStreamRelease(made)
            box.release()
            return false
        }
        stream = made
        self.box = box
        return true
    }

    func stop() {
        guard let stream else { return }
        FSEventStreamStop(stream)
        FSEventStreamInvalidate(stream)
        FSEventStreamRelease(stream)
        self.stream = nil
        // A callback already running on `queue` still holds the box: release
        // it after that one.
        if let box {
            queue.async { box.release() }
            self.box = nil
        }
    }
}
