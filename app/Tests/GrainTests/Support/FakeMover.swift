import Foundation
@testable import Grain

/// A stand-in for the file system's moves: a table of paths to (dev, inode)
/// and a Trash at `/Trash`. It logs every call ("trash", "identity",
/// "move") and never touches a real file.
final class FakeMover: FileMover, @unchecked Sendable {
    private let lock = NSLock()
    private var files: [String: (dev: Int64, inode: UInt64)] = [:]
    private var _calls: [String] = []
    /// What `trash` lands on: a different inode (a lost race).
    var swapInodeOnTrash: Set<String> = []
    /// `trash` fails as on a volume without a Trash.
    var noTrash = false
    /// `move` fails (a move straight back can't be done).
    var failMove = false
    /// Paths that are symlinks (to a folder): `isFolder` says no.
    var symlinks: Set<String> = []
    /// Told each call as it is logged (to interleave with the engine's).
    var onCall: (@Sendable (String) -> Void)?

    static let trashDir = "/Trash"

    var calls: [String] { lock.withLock { _calls } }

    /// Put a file (or folder) at `path`.
    func add(_ path: String, dev: Int64 = 1, inode: UInt64) {
        lock.withLock { files[path] = (dev, inode) }
    }

    func exists(_ path: String) -> Bool { lock.withLock { files[path] != nil } }

    private func log(_ call: String) {
        lock.withLock { _calls.append(call) }
        onCall?(call)
    }

    func trash(_ url: URL) throws -> URL {
        log("trash")
        if noTrash { throw CocoaError(.featureUnsupported) }
        let path = url.path(percentEncoded: false)
        return try lock.withLock {
            guard let id = files.removeValue(forKey: path) else { throw CocoaError(.fileNoSuchFile) }
            let to = "\(Self.trashDir)/\(url.lastPathComponent)"
            files[to] = swapInodeOnTrash.contains(path) ? (id.dev, id.inode + 1_000) : id
            return URL(filePath: to)
        }
    }

    func identity(_ url: URL) throws -> (dev: Int64, inode: UInt64) {
        log("identity")
        var path = url.path(percentEncoded: false)
        if path.count > 1, path.hasSuffix("/") { path.removeLast() }
        return try lock.withLock {
            if let id = files[path] { return id }
            // Folders above any file exist.
            if files.keys.contains(where: { $0.hasPrefix(path + "/") }) {
                return (1, 1)
            }
            throw CocoaError(.fileNoSuchFile)
        }
    }

    func move(_ from: URL, to: URL) throws {
        log("move")
        if failMove { throw CocoaError(.fileWriteNoPermission) }
        try lock.withLock {
            let src = from.path(percentEncoded: false), dst = to.path(percentEncoded: false)
            guard files[dst] == nil, let id = files.removeValue(forKey: src) else {
                throw CocoaError(.fileWriteFileExists)
            }
            files[dst] = id
        }
    }

    func isFolder(_ url: URL) -> Bool {
        log("isFolder")
        var path = url.path(percentEncoded: false)
        if path.count > 1, path.hasSuffix("/") { path.removeLast() }
        guard !lock.withLock({ symlinks.contains(path) }) else { return false }
        return (try? identityUnlogged(path)) != nil
    }

    private func identityUnlogged(_ path: String) throws -> (dev: Int64, inode: UInt64) {
        try lock.withLock {
            if let id = files[path] { return id }
            if files.keys.contains(where: { $0.hasPrefix(path + "/") }) { return (1, 1) }
            throw CocoaError(.fileNoSuchFile)
        }
    }
}
