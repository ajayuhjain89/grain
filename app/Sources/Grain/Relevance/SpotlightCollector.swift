import CoreServices
import Darwin
import Foundation
// The UniFFI records are plain values but carry no `Sendable` conformance.
@preconcurrency import GrainFFI

/// Spotlight's metadata store, asked once for a whole scope (spec §6.1:
/// one bulk query, never one call per file). Each result is a dictionary of
/// the attributes asked for that Spotlight has; a missing one is left out.
protocol MetadataQuery: Sendable {
    func run(scope: [String], attributes: [String]) async throws -> [[String: Any]]
}

/// Why the real query couldn't run.
enum SpotlightError: Error, Equatable {
    case couldntCreate
    case couldntRun
}

/// The real query: `MDQueryCreate` with the attributes as its value list,
/// run synchronously on a private serial queue at utility QoS, so the
/// gathering never runs on, or waits on, the main thread. The values are
/// copied out before the query is released.
struct SystemMetadataQuery: MetadataQuery {
    /// Every file and folder (folders are dropped by the collector).
    /// `kMDItemFSName == "*"` matches nothing on macOS 15.
    static let everything = "kMDItemContentTypeTree == \"public.item\""
    private static let queue = DispatchQueue(label: "dev.grain.spotlight", qos: .utility)

    func run(scope: [String], attributes: [String]) async throws -> [[String: Any]] {
        try await withCheckedThrowingContinuation { (c: CheckedContinuation<[[String: Any]], Error>) in
            Self.queue.async {
                do {
                    let results = try Self.runNow(scope: scope, attributes: attributes)
                    nonisolated(unsafe) let sent = results
                    c.resume(returning: sent)
                } catch {
                    c.resume(throwing: error)
                }
            }
        }
    }

    private static func runNow(scope: [String], attributes: [String]) throws -> [[String: Any]] {
        guard !scope.isEmpty else { return [] }
        guard let query = MDQueryCreate(kCFAllocatorDefault, everything as CFString, attributes as CFArray, nil) else {
            throw SpotlightError.couldntCreate
        }
        MDQuerySetSearchScope(query, scope as CFArray, 0)
        guard MDQueryExecute(query, CFOptionFlags(kMDQuerySynchronous.rawValue)) else {
            throw SpotlightError.couldntRun
        }
        MDQueryDisableUpdates(query)
        let count = MDQueryGetResultCount(query)
        let names = attributes.map { ($0, $0 as CFString) }
        var results: [[String: Any]] = []
        results.reserveCapacity(count)
        for i in 0..<count {
            var row: [String: Any] = [:]
            for (name, cf) in names {
                // Owned by the query; retained by the dictionary.
                guard let raw = MDQueryGetAttributeValueOfResultAtIndex(query, cf, i) else { continue }
                row[name] = Unmanaged<AnyObject>.fromOpaque(raw).takeUnretainedValue()
            }
            results.append(row)
        }
        MDQueryStop(query)
        return results
    }
}

/// What a pass 1 did.
struct CollectResult: Sendable, Equatable {
    /// Records sent to the engine (after stale and out-of-scope results
    /// were dropped).
    var files: Int
    /// The query failed or found nothing: Spotlight is off, or home isn't
    /// indexed. Suggestions says so (spec §8); the usage then comes from
    /// the last-opened fallback (`fallback`).
    var spotlightOff: Bool
    /// `endUsagePass` ran: the engine's feature store is this pass, and
    /// Suggestions is up to date (reload it). False for a pass that failed,
    /// was cancelled or sent nothing: the store is left as it was.
    var ended: Bool
    /// Spotlight was off, so the usage came from each file's own
    /// last-opened date and creation time (`UsageFallback`; user decision
    /// 2026-11-14). Smart suggestions are then at most Medium.
    var fallback: Bool = false
}

/// Pass 1 (spec §6.1): one Spotlight bulk query over the engine's
/// relevance scope, each result checked against the disk (`lstat`) and
/// turned into a `FileUsageRec`, sent in batches of 2,000 through
/// `putUsage`, then `endUsagePass`. When the query fails or finds nothing
/// (Spotlight indexing is off), the same batches come from each in-scope
/// file's own last-opened date instead (`UsageFallback`, user decision
/// 2026-11-14). Nothing runs on the main thread: the query, the walk, the
/// `lstat`s and the attribute reads run on utility queues, the engine calls
/// on the engine's utility relevance queue.
struct SpotlightCollector: Sendable {
    static let batchSize = 2_000

    /// The attributes asked for: spec §6.1's, the camera make and model
    /// (ruling F6), and the size and content date Spotlight saw, to drop a
    /// result about another version of the file (Review Focus 4).
    static let attributes = [
        "kMDItemPath", "kMDItemFSName", "kMDItemLastUsedDate", "kMDItemUseCount", "kMDItemUsedDates",
        "kMDItemDateAdded", "kMDItemWhereFroms", "kMDItemContentType", "kMDItemIsScreenCapture",
        "kMDItemUserTags", "kMDItemAcquisitionMake", "kMDItemAcquisitionModel", "kMDItemFSSize",
        "kMDItemFSContentChangeDate",
    ]

    let engine: any EngineAPI
    let query: any MetadataQuery
    let fallback: any UsageFallback
    let home: String
    private let screenshotLocation: @Sendable () -> String?
    private let safariDownloads: @Sendable () -> String?
    private static let mapping = DispatchQueue(label: "dev.grain.spotlight.map", qos: .utility)

    /// `screenshotLocation` and `safariDownloads` read the system settings
    /// by default (`com.apple.screencapture location`, Safari's
    /// `DownloadsPath`); tests pass their own.
    init(engine: any EngineAPI, query: any MetadataQuery = SystemMetadataQuery(),
         fallback: any UsageFallback = DiskUsageFallback(), home: String = NSHomeDirectory(),
         screenshotLocation: @escaping @Sendable () -> String? = {
             UserDefaults(suiteName: "com.apple.screencapture")?.string(forKey: "location")
         },
         safariDownloads: @escaping @Sendable () -> String? = {
             UserDefaults(suiteName: "com.apple.Safari")?.string(forKey: "DownloadsPath")
         }) {
        self.engine = engine
        self.query = query
        self.fallback = fallback
        self.home = home
        self.screenshotLocation = screenshotLocation
        self.safariDownloads = safariDownloads
    }

    /// Run pass 1 once. Never ends a pass that didn't run: `endUsagePass`
    /// with no records would empty the feature store.
    func collect() async -> CollectResult {
        let failed = CollectResult(files: 0, spotlightOff: false, ended: false)
        let screenshots = UserFolders.screenshotDir(home: home, location: screenshotLocation())
        let downloads = UserFolders.downloadDirs(home: home, safari: safariDownloads())
        let scope: RelevanceScope
        do {
            scope = try await engine.relevanceScope(screenshotDir: screenshots, downloadDirs: downloads)
        } catch {
            report("couldn't read the relevance scope", error)
            return failed
        }
        let filter = ScopeFilter(scope: scope, icloud: UserFolders.ICloud.read(home: home))
        let results: [[String: Any]]
        do {
            results = try await query.run(scope: scope.paths, attributes: Self.attributes)
        } catch {
            report("the Spotlight query failed", error)
            return await fallbackPass(filter)
        }
        // Home always holds files Spotlight indexes: none at all means it
        // is off (or home isn't indexed), never "nothing was used".
        guard !results.isEmpty else { return await fallbackPass(filter) }
        nonisolated(unsafe) let rows = results
        return await send(count: rows.count) { range in
            await Self.onMapping { rows[range].compactMap { Self.record(from: $0, filter: filter) } }
        }
    }

    /// Spotlight is off: read each in-scope file's own last-opened date and
    /// creation time instead, through the same batches and end of pass.
    private func fallbackPass(_ filter: ScopeFilter) async -> CollectResult {
        guard !Task.isCancelled else { return CollectResult(files: 0, spotlightOff: true, ended: false, fallback: true) }
        let source = fallback
        let paths = await Self.onMapping { source.files(in: filter) }
        var result = await send(count: paths.count) { range in
            await Self.onMapping { paths[range].compactMap { source.record(path: $0, filter: filter) } }
        }
        result.spotlightOff = true
        result.fallback = true
        return result
    }

    /// Map `count` inputs 8,000 at a time (`map` gets each range), send the
    /// records through `putUsage` in batches of 2,000, then end the pass.
    /// Never ends a pass that failed, was cancelled or sent nothing: with no
    /// records `endUsagePass` would empty the feature store.
    private func send(count: Int, map: (Range<Int>) async -> [FileUsageRec]) async -> CollectResult {
        var sent = 0
        var start = 0
        while start < count {
            guard !Task.isCancelled else { return CollectResult(files: sent, spotlightOff: false, ended: false) }
            let end = min(start + Self.batchSize * 4, count)
            let records = await map(start..<end)
            for batchStart in stride(from: 0, to: records.count, by: Self.batchSize) {
                let batch = Array(records[batchStart..<min(batchStart + Self.batchSize, records.count)])
                do {
                    try await engine.putUsage(batch: batch)
                } catch {
                    report("couldn't send usage", error)
                    return CollectResult(files: sent, spotlightOff: false, ended: false)
                }
                sent += batch.count
            }
            start = end
        }
        guard !Task.isCancelled else { return CollectResult(files: sent, spotlightOff: false, ended: false) }
        // No record survived (every result stale or out of scope): ending
        // the pass would empty the store, so leave it as it was.
        guard sent > 0 else { return CollectResult(files: 0, spotlightOff: false, ended: false) }
        do {
            try await engine.endUsagePass()
        } catch {
            report("couldn't end the usage pass", error)
            return CollectResult(files: sent, spotlightOff: false, ended: false)
        }
        return CollectResult(files: sent, spotlightOff: false, ended: true)
    }

    /// Run `body` on the utility mapping queue (`lstat`, `getxattr` and the
    /// walk are blocking I/O, kept off the cooperative pool).
    private static func onMapping<T>(_ body: @escaping @Sendable () -> T) async -> T {
        await withCheckedContinuation { (c: CheckedContinuation<T, Never>) in
            mapping.async {
                let value = body()
                nonisolated(unsafe) let sent = value
                c.resume(returning: sent)
            }
        }
    }

    /// One Spotlight result as a record, or `nil` when it has no path, is
    /// outside the scope, isn't a regular file on disk now, or Spotlight saw
    /// another version of it.
    static func record(from row: [String: Any], filter: ScopeFilter) -> FileUsageRec? {
        guard let path = row["kMDItemPath"] as? String, filter.allows(path) else { return nil }
        var st = stat()
        guard lstat(path, &st) == 0, (st.st_mode & S_IFMT) == S_IFREG else { return nil }
        let size = UInt64(max(st.st_size, 0))
        let mtime = Int64(st.st_mtimespec.tv_sec)
        // Stale: Spotlight's own size or content date disagrees with the
        // file there now (moved, replaced or edited since it was indexed).
        if let seen = (row["kMDItemFSSize"] as? NSNumber)?.uint64Value, seen != size { return nil }
        if let seen = unix(row["kMDItemFSContentChangeDate"]), abs(seen - mtime) > 2 { return nil }
        let name = (row["kMDItemFSName"] as? String) ?? (path as NSString).lastPathComponent
        let usage = UsageRec(
            lastUsed: unix(row["kMDItemLastUsedDate"]),
            useCount: (row["kMDItemUseCount"] as? NSNumber).map { UInt32(clamping: $0.int64Value) },
            usedDates: (row["kMDItemUsedDates"] as? [Any] ?? []).compactMap { unix($0) },
            dateAdded: unix(row["kMDItemDateAdded"]),
            whereFrom: (row["kMDItemWhereFroms"] as? [Any])?.first as? String, fallback: false)
        let make = nonEmpty(row["kMDItemAcquisitionMake"]) ?? nonEmpty(row["kMDItemAcquisitionModel"])
        let meta = MetaRec(
            contentType: (row["kMDItemContentType"] as? String) ?? "",
            isScreenCapture: (row["kMDItemIsScreenCapture"] as? NSNumber)?.boolValue ?? false,
            tags: (row["kMDItemUserTags"] as? [Any] ?? []).compactMap { $0 as? String },
            cameraMake: make,
            aiSource: isAIName(name),
            dataless: isDataless(flags: st.st_flags),
            icloud: filter.icloud.contains(path))
        return FileUsageRec(
            key: FileKeyRec(dev: UInt64(UInt32(bitPattern: st.st_dev)), inode: UInt64(st.st_ino), mtime: mtime,
                            size: size),
            path: path, name: name, usage: usage, meta: meta)
    }

    /// An iCloud placeholder that isn't downloaded.
    static func isDataless(flags: UInt32) -> Bool {
        flags & UInt32(SF_DATALESS) != 0
    }

    /// The default names AI image tools give (spec §6.1; the same patterns
    /// as the engine's `kind::ai_name`).
    static func isAIName(_ name: String) -> Bool {
        name.hasPrefix("ChatGPT Image ") || name.hasPrefix("DALL·E ") || name.hasPrefix("DALL-E ")
            || name.hasPrefix("Gemini_Generated_Image_")
    }

    /// To stderr: the path, never file contents.
    private func report(_ what: String, _ error: any Error) {
        FileHandle.standardError.write(Data("Grain: \(what): \(error)\n".utf8))
    }

    private static func unix(_ value: Any?) -> Int64? {
        guard let date = value as? Date else { return nil }
        let t = date.timeIntervalSince1970
        guard t.isFinite else { return nil }
        return Int64(t.rounded(.down))
    }

    private static func nonEmpty(_ value: Any?) -> String? {
        guard let s = (value as? String)?.trimmingCharacters(in: .whitespaces), !s.isEmpty else { return nil }
        return s
    }
}

/// Which Spotlight results pass 1 keeps: under a scope folder, not under an
/// excluded root (projects, notes vaults), not in a hidden folder. The
/// engine checks every record against the index as well.
struct ScopeFilter: Sendable {
    let roots: [String]
    let excluded: [String]
    let home: String
    let icloud: UserFolders.ICloud

    init(scope: RelevanceScope, icloud: UserFolders.ICloud) {
        roots = scope.paths.map(UserFolders.trimmed)
        excluded = scope.excluded.map(UserFolders.trimmed)
        home = UserFolders.trimmed(scope.home)
        self.icloud = icloud
    }

    func allows(_ path: String) -> Bool {
        guard roots.contains(where: { UserFolders.isUnder(path, $0) }),
              !excluded.contains(where: { UserFolders.isUnder(path, $0) }) else { return false }
        let below = path.hasPrefix(home + "/") ? path.dropFirst(home.count + 1) : Substring(path)
        return !below.split(separator: "/").contains { $0.hasPrefix(".") }
    }
}

/// The folders macOS and the browsers put files in by themselves.
enum UserFolders {
    /// Where screenshots go: `com.apple.screencapture location` when it is
    /// a folder that exists, else the Desktop (macOS falls back the same).
    static func screenshotDir(home: String, location: String?) -> String {
        let desktop = "\(trimmed(home))/Desktop"
        guard let location, !location.isEmpty else { return desktop }
        let dir = expanded(location, home: home)
        return isDirectory(dir) ? dir : desktop
    }

    /// `~/Downloads`, and Safari's download folder when it is set and
    /// different.
    static func downloadDirs(home: String, safari: String?) -> [String] {
        var dirs = ["\(trimmed(home))/Downloads"]
        if let safari, !safari.isEmpty {
            let dir = expanded(safari, home: home)
            if !dirs.contains(dir) { dirs.append(dir) }
        }
        return dirs
    }

    /// iCloud-synced folders: iCloud Drive itself, and Desktop and
    /// Documents when "Desktop & Documents Folders" is on.
    struct ICloud: Sendable, Equatable {
        let home: String
        let desktopAndDocuments: Bool

        init(home: String, desktopAndDocuments: Bool) {
            self.home = UserFolders.trimmed(home)
            self.desktopAndDocuments = desktopAndDocuments
        }

        /// Desktop & Documents sync is on when iCloud Drive holds a Desktop
        /// folder.
        static func read(home: String) -> ICloud {
            let probe = "\(UserFolders.trimmed(home))/Library/Mobile Documents/com~apple~CloudDocs/Desktop"
            return ICloud(home: home, desktopAndDocuments: UserFolders.isDirectory(probe))
        }

        func contains(_ path: String) -> Bool {
            if UserFolders.isUnder(path, "\(home)/Library/Mobile Documents") { return true }
            guard desktopAndDocuments else { return false }
            return UserFolders.isUnder(path, "\(home)/Desktop") || UserFolders.isUnder(path, "\(home)/Documents")
        }
    }

    /// `path` is `root` or inside it (by whole components).
    static func isUnder(_ path: String, _ root: String) -> Bool {
        path == root || path.hasPrefix(root.hasSuffix("/") ? root : root + "/")
    }

    /// Without a trailing slash (except `/` itself).
    static func trimmed(_ path: String) -> String {
        var p = path
        while p.count > 1 && p.hasSuffix("/") { p.removeLast() }
        return p
    }

    private static func expanded(_ path: String, home: String) -> String {
        if path == "~" { return trimmed(home) }
        if path.hasPrefix("~/") { return trimmed("\(trimmed(home))/\(path.dropFirst(2))") }
        return trimmed(path)
    }

    fileprivate static func isDirectory(_ path: String) -> Bool {
        var dir: ObjCBool = false
        return FileManager.default.fileExists(atPath: path, isDirectory: &dir) && dir.boolValue
    }
}
