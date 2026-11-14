import Darwin
import Foundation
// The UniFFI records are plain values but carry no `Sendable` conformance.
@preconcurrency import GrainFFI
import UniformTypeIdentifiers

/// Pass 1 when Spotlight indexing is off (user decision, 2026-11-14): what
/// each in-scope file carries itself, read without the Spotlight index.
/// Production uses `DiskUsageFallback`; tests inject their own.
protocol UsageFallback: Sendable {
    /// Every regular file under the filter's roots that it allows: not in a
    /// hidden folder, a package, a project or a notes vault.
    func files(in filter: ScopeFilter) -> [String]
    /// One file as a record marked `fallback`, or `nil` when it isn't a
    /// regular file there now.
    func record(path: String, filter: ScopeFilter) -> FileUsageRec?
}

/// The real fallback: a physical `fts` walk of the scope, then for each file
/// one `lstat` and a few extended attributes. No Spotlight call: with
/// indexing off, `MDItemCopyAttribute(kMDItemLastUsedDate)` falls back to
/// the creation date for a file that was never opened (measured on this
/// Mac), so it would make every file look opened once.
///
/// - Last opened: `com.apple.lastuseddate#PS`, a `timespec` Launch Services
///   writes on the file when it is opened (and a browser when it downloads
///   it). It is what Spotlight imports as `kMDItemLastUsedDate`. Missing:
///   `nil`, never "unused".
/// - Date added: the later of the creation (birth) time and the date it was
///   added to its folder (`addedToDirectoryDate`): a file moved in from
///   elsewhere then counts from its arrival, never from an older birth.
/// - No use count and no per-day history: the engine caps such evidence at
///   Medium (spec §6.2).
/// - The download source, the screenshot flag and Finder tags from their
///   `com.apple.metadata:` attributes; the content type from the extension.
struct DiskUsageFallback: UsageFallback {
    static let lastUsedAttribute = "com.apple.lastuseddate#PS"
    static let whereFromsAttribute = "com.apple.metadata:kMDItemWhereFroms"
    static let screenCaptureAttribute = "com.apple.metadata:kMDItemIsScreenCapture"
    static let tagsAttribute = "com.apple.metadata:_kMDItemUserTags"
    /// Larger metadata attributes are not plausible and are not read.
    private static let attributeCap = 64 * 1024

    func files(in filter: ScopeFilter) -> [String] {
        let excluded = Set(filter.excluded)
        // A root that is itself a project or vault is not walked at all.
        let roots = filter.roots.filter { root in !filter.excluded.contains { UserFolders.isUnder(root, $0) } }
        guard !roots.isEmpty else { return [] }
        var argv: [UnsafeMutablePointer<CChar>?] = roots.map { strdup($0) }
        argv.append(nil)
        defer { argv.forEach { free($0) } }
        guard let fts = fts_open(&argv, FTS_PHYSICAL | FTS_NOCHDIR, nil) else { return [] }
        defer { fts_close(fts) }
        var out: [String] = []
        while let entry = fts_read(fts) {
            let e = entry.pointee
            let path = String(cString: e.fts_path)
            switch Int32(e.fts_info) {
            case FTS_D:
                guard e.fts_level > 0 else { continue }
                let name = (path as NSString).lastPathComponent
                if name.hasPrefix(".") || excluded.contains(path) || Self.isPackage(path, name: name) {
                    fts_set(fts, entry, FTS_SKIP)
                }
            case FTS_F:
                if filter.allows(path) { out.append(path) }
            default:
                continue
            }
        }
        return out
    }

    func record(path: String, filter: ScopeFilter) -> FileUsageRec? {
        guard filter.allows(path) else { return nil }
        var st = stat()
        guard lstat(path, &st) == 0, (st.st_mode & S_IFMT) == S_IFREG else { return nil }
        let name = (path as NSString).lastPathComponent
        let birth = Int64(st.st_birthtimespec.tv_sec)
        let added = [birth > 0 ? birth : nil, Self.addedToFolder(path)].compactMap { $0 }.max()
        let usage = UsageRec(
            lastUsed: Self.lastOpened(path), useCount: nil, usedDates: [], dateAdded: added,
            whereFrom: (Self.plist(path, Self.whereFromsAttribute) as? [Any])?.first as? String, fallback: true)
        let ext = (name as NSString).pathExtension
        let meta = MetaRec(
            contentType: ext.isEmpty ? "" : UTType(filenameExtension: ext)?.identifier ?? "",
            isScreenCapture: (Self.plist(path, Self.screenCaptureAttribute) as? NSNumber)?.boolValue ?? false,
            tags: Self.tags(path),
            cameraMake: nil,
            aiSource: SpotlightCollector.isAIName(name),
            dataless: SpotlightCollector.isDataless(flags: st.st_flags),
            icloud: filter.icloud.contains(path))
        return FileUsageRec(
            key: FileKeyRec(dev: UInt64(UInt32(bitPattern: st.st_dev)), inode: UInt64(st.st_ino),
                            mtime: Int64(st.st_mtimespec.tv_sec), size: UInt64(max(st.st_size, 0))),
            path: path, name: name, usage: usage, meta: meta)
    }

    /// The file's own last-opened date, whole Unix seconds, or `nil`.
    static func lastOpened(_ path: String) -> Int64? {
        guard let bytes = attribute(path, lastUsedAttribute), bytes.count >= 8 else { return nil }
        let secs = bytes.withUnsafeBytes { Int64(littleEndian: $0.loadUnaligned(as: Int64.self)) }
        return secs > 0 ? secs : nil
    }

    /// Finder tag names (`_kMDItemUserTags` holds "Name\n<colour>").
    static func tags(_ path: String) -> [String] {
        guard let list = plist(path, tagsAttribute) as? [Any] else { return [] }
        return list.compactMap { ($0 as? String)?.split(separator: "\n", maxSplits: 1).first.map(String.init) }
            .filter { !$0.isEmpty }
    }

    private static func addedToFolder(_ path: String) -> Int64? {
        let values = try? URL(fileURLWithPath: path).resourceValues(forKeys: [.addedToDirectoryDateKey])
        guard let t = values?.addedToDirectoryDate?.timeIntervalSince1970, t.isFinite, t > 0 else { return nil }
        return Int64(t.rounded(.down))
    }

    private static func isPackage(_ path: String, name: String) -> Bool {
        guard !(name as NSString).pathExtension.isEmpty else { return false }
        if name.lowercased().hasSuffix(".photoslibrary") { return true }
        let values = try? URL(fileURLWithPath: path, isDirectory: true).resourceValues(forKeys: [.isPackageKey])
        return values?.isPackage ?? false
    }

    private static func plist(_ path: String, _ name: String) -> Any? {
        guard let bytes = attribute(path, name) else { return nil }
        return try? PropertyListSerialization.propertyList(from: Data(bytes), format: nil)
    }

    /// The attribute's bytes (never following a symlink), or `nil`.
    static func attribute(_ path: String, _ name: String) -> [UInt8]? {
        let size = getxattr(path, name, nil, 0, 0, XATTR_NOFOLLOW)
        guard size > 0, size <= attributeCap else { return nil }
        var buf = [UInt8](repeating: 0, count: size)
        let n = getxattr(path, name, &buf, size, 0, XATTR_NOFOLLOW)
        guard n > 0 else { return nil }
        return Array(buf.prefix(n))
    }
}
