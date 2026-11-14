import Darwin
import Foundation
@preconcurrency import GrainFFI
import Testing
@testable import Grain

/// A Spotlight stand-in: answers the scripted results, or throws.
private struct FakeQuery: MetadataQuery {
    var results: [[String: any Sendable]] = []
    var error: (any Error & Sendable)?
    let asked = Locked<[(scope: [String], attributes: [String])]>([])

    func run(scope: [String], attributes: [String]) async throws -> [[String: Any]] {
        asked.mutate { $0.append((scope, attributes)) }
        if let error { throw error }
        return results
    }
}

private struct Off: Error {}

/// A temp "home" with Documents/ and Downloads/, and an engine whose scope
/// is that home's visible folders.
private struct Home {
    let url: URL
    var path: String { url.path }
    let fake = FakeEngine()

    init(excluded: [String] = []) throws {
        url = TestDirs.temp()
        let fm = FileManager.default
        for dir in ["Documents", "Downloads", "Desktop"] {
            try fm.createDirectory(at: url.appending(path: dir), withIntermediateDirectories: true)
        }
        let home = url.path
        fake.relevanceScopeHandler = { _, _ in
            RelevanceScope(home: home, paths: ["Documents", "Downloads", "Desktop"].map { "\(home)/\($0)" },
                           excluded: excluded.map { "\(home)/\($0)" })
        }
    }

    /// Write `rel` (a few bytes) and return its full path.
    @discardableResult
    func file(_ rel: String, bytes: Int = 4) throws -> String {
        let u = url.appending(path: rel)
        try FileManager.default.createDirectory(at: u.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(repeating: 7, count: bytes).write(to: u)
        return u.path
    }

    func collector(_ query: FakeQuery, screenshots: String? = nil) -> SpotlightCollector {
        SpotlightCollector(engine: EngineClient(engine: fake), query: query, home: path,
                           screenshotLocation: { screenshots }, safariDownloads: { nil })
    }

    func remove() { TestDirs.remove(url) }
}

private func date(_ unix: Int64) -> Date { Date(timeIntervalSince1970: TimeInterval(unix)) }

@Test func mapsAttributesIntoUsage() async throws {
    let home = try Home()
    defer { home.remove() }
    let path = try home.file("Documents/ChatGPT Image Nov 1, 2026.png", bytes: 10)
    var st = stat()
    #expect(lstat(path, &st) == 0)
    let query = FakeQuery(results: [[
        "kMDItemPath": path,
        "kMDItemFSName": "ChatGPT Image Nov 1, 2026.png",
        "kMDItemLastUsedDate": date(1_790_000_000),
        "kMDItemUseCount": NSNumber(value: 3),
        "kMDItemUsedDates": [date(1_780_000_000), date(1_790_000_000)],
        "kMDItemDateAdded": date(1_770_000_000),
        "kMDItemWhereFroms": ["https://chatgpt.com/x.png", "https://chatgpt.com/"],
        "kMDItemContentType": "public.png",
        "kMDItemIsScreenCapture": NSNumber(value: false),
        "kMDItemUserTags": ["Red"],
        "kMDItemAcquisitionMake": "Apple",
        "kMDItemFSSize": NSNumber(value: 10),
    ]])
    let result = await home.collector(query).collect()
    #expect(result == CollectResult(files: 1, spotlightOff: false, ended: true))

    let attrs = try #require(query.asked.value.first?.attributes)
    for a in ["kMDItemPath", "kMDItemFSName", "kMDItemLastUsedDate", "kMDItemUseCount", "kMDItemUsedDates",
              "kMDItemDateAdded", "kMDItemWhereFroms", "kMDItemContentType", "kMDItemIsScreenCapture",
              "kMDItemUserTags", "kMDItemAcquisitionMake", "kMDItemAcquisitionModel"] {
        #expect(attrs.contains(a), "\(a)")
    }
    #expect(query.asked.value.first?.scope == ["Documents", "Downloads", "Desktop"].map { "\(home.path)/\($0)" })

    let rec = try #require(home.fake.usageBatches.first?.first)
    #expect(rec.key == FileKeyRec(dev: UInt64(st.st_dev), inode: UInt64(st.st_ino),
                                  mtime: Int64(st.st_mtimespec.tv_sec), size: 10))
    #expect(rec.path == path)
    #expect(rec.name == "ChatGPT Image Nov 1, 2026.png")
    #expect(rec.usage == UsageRec(lastUsed: 1_790_000_000, useCount: 3, usedDates: [1_780_000_000, 1_790_000_000],
                                  dateAdded: 1_770_000_000, whereFrom: "https://chatgpt.com/x.png"))
    #expect(rec.meta == MetaRec(contentType: "public.png", isScreenCapture: false, tags: ["Red"], cameraMake: "Apple",
                                aiSource: true, dataless: false, icloud: false))
    #expect(home.fake.usagePassesEnded == 1)
    // The folders went with the scope: no screenshot setting means Desktop.
    #expect(home.fake.scopes.first?.screenshotDir == "\(home.path)/Desktop")
    #expect(home.fake.scopes.first?.downloadDirs == ["\(home.path)/Downloads"])
}

@Test func missingSignalsStayMissing() async throws {
    let home = try Home()
    defer { home.remove() }
    let path = try home.file("Documents/notes.txt")
    let query = FakeQuery(results: [["kMDItemPath": path]])
    _ = await home.collector(query).collect()
    let rec = try #require(home.fake.usageBatches.first?.first)
    // Nothing Spotlight didn't say is made up: no date is "never used".
    #expect(rec.usage == UsageRec(lastUsed: nil, useCount: nil, usedDates: [], dateAdded: nil, whereFrom: nil))
    #expect(rec.name == "notes.txt")
    #expect(rec.meta.contentType == "")
    #expect(rec.meta.cameraMake == nil)
    #expect(rec.meta.aiSource == false)
}

@Test func staleAndOutOfScopeResultsAreDropped() async throws {
    let home = try Home(excluded: ["Documents/site"])
    defer { home.remove() }
    let kept = try home.file("Documents/a.pdf", bytes: 8)
    let changed = try home.file("Documents/b.pdf", bytes: 8)
    let inProject = try home.file("Documents/site/index.html")
    let hidden = try home.file("Documents/.cache/x.bin")
    let query = FakeQuery(results: [
        ["kMDItemPath": kept, "kMDItemFSSize": NSNumber(value: 8)],
        // Spotlight saw another version of it: its size differs.
        ["kMDItemPath": changed, "kMDItemFSSize": NSNumber(value: 999)],
        // Moved or deleted since it was indexed.
        ["kMDItemPath": "\(home.path)/Documents/gone.pdf"],
        // A folder, a project and a hidden folder.
        ["kMDItemPath": "\(home.path)/Documents"],
        ["kMDItemPath": inProject],
        ["kMDItemPath": hidden],
        // Outside the scope, and no path at all.
        ["kMDItemPath": "/etc/hosts"],
        ["kMDItemFSName": "nameless"],
    ])
    let result = await home.collector(query).collect()
    #expect(home.fake.usageBatches.flatMap { $0 }.map(\.path) == [kept])
    #expect(result == CollectResult(files: 1, spotlightOff: false, ended: true))
}

@Test func batchesOf2000() async throws {
    let home = try Home()
    defer { home.remove() }
    var results: [[String: any Sendable]] = []
    for i in 0..<4_500 {
        results.append(["kMDItemPath": try home.file("Downloads/f\(i).dat", bytes: 1)])
    }
    let result = await home.collector(FakeQuery(results: results)).collect()
    #expect(home.fake.usageBatches.map(\.count) == [2_000, 2_000, 500])
    #expect(result.files == 4_500)
    #expect(home.fake.usagePassesEnded == 1)
    // Every batch went before the pass was ended.
    let order = home.fake.calls.map(\.method).filter { $0 == "putUsage" || $0 == "endUsagePass" }
    #expect(order == ["putUsage", "putUsage", "putUsage", "endUsagePass"])
}

@Test func noResultsWithIndexingOffReportsSpotlightOff() async throws {
    for query in [FakeQuery(error: Off()), FakeQuery(results: [])] {
        let home = try Home()
        defer { home.remove() }
        let result = await home.collector(query).collect()
        #expect(result == CollectResult(files: 0, spotlightOff: true, ended: false))
        // The pass is never ended: with no records that would empty the
        // feature store.
        #expect(home.fake.usageBatches.isEmpty)
        #expect(home.fake.usagePassesEnded == 0)
    }
}

@Test func aFailedBatchNeverEndsThePass() async throws {
    let home = try Home()
    defer { home.remove() }
    let path = try home.file("Documents/a.pdf")
    home.fake.putUsageHandler = { _ in throw FfiError.NotFound(path: "index") }
    let result = await home.collector(FakeQuery(results: [["kMDItemPath": path]])).collect()
    #expect(result.ended == false)
    #expect(result.spotlightOff == false)
    #expect(home.fake.usagePassesEnded == 0)
}

@Test func noIndexYetQueriesNothing() async throws {
    let home = try Home()
    defer { home.remove() }
    home.fake.relevanceScopeHandler = { _, _ in throw FfiError.NotFound(path: "index") }
    let query = FakeQuery(results: [["kMDItemPath": try home.file("Documents/a.pdf")]])
    let result = await home.collector(query).collect()
    #expect(result == CollectResult(files: 0, spotlightOff: false, ended: false))
    #expect(query.asked.value.isEmpty)
    #expect(home.fake.usagePassesEnded == 0)
}

@Test func screenshotDirFallsBackToDesktop() throws {
    let home = try Home()
    defer { home.remove() }
    let desktop = "\(home.path)/Desktop"
    #expect(UserFolders.screenshotDir(home: home.path, location: nil) == desktop)
    #expect(UserFolders.screenshotDir(home: home.path, location: "") == desktop)
    // A folder that isn't there: macOS saves to the Desktop.
    #expect(UserFolders.screenshotDir(home: home.path, location: "\(home.path)/Shots") == desktop)
    // A real one, with a tilde or a trailing slash.
    try FileManager.default.createDirectory(at: home.url.appending(path: "Shots"), withIntermediateDirectories: true)
    #expect(UserFolders.screenshotDir(home: home.path, location: "\(home.path)/Shots/") == "\(home.path)/Shots")
    #expect(UserFolders.screenshotDir(home: home.path, location: "~/Documents/")
        == "\(home.path)/Documents")
}

@Test func downloadDirsAddSafarisFolder() throws {
    let home = try Home()
    defer { home.remove() }
    let downloads = "\(home.path)/Downloads"
    #expect(UserFolders.downloadDirs(home: home.path, safari: nil) == [downloads])
    #expect(UserFolders.downloadDirs(home: home.path, safari: "\(downloads)/") == [downloads])
    #expect(UserFolders.downloadDirs(home: home.path, safari: "\(home.path)/Desktop")
        == [downloads, "\(home.path)/Desktop"])
}

@Test func iCloudAndPlaceholders() throws {
    let home = try Home()
    defer { home.remove() }
    let p = home.path
    var folders = UserFolders.ICloud(home: p, desktopAndDocuments: false)
    #expect(!folders.contains("\(p)/Documents/a.pdf"))
    #expect(folders.contains("\(p)/Library/Mobile Documents/com~apple~CloudDocs/a.pdf"))
    folders = UserFolders.ICloud(home: p, desktopAndDocuments: true)
    #expect(folders.contains("\(p)/Documents/a.pdf"))
    #expect(folders.contains("\(p)/Desktop/b.png"))
    #expect(!folders.contains("\(p)/Downloads/c.dmg"))
    #expect(!folders.contains("\(p)/DocumentsOld/c.pdf"))
    // Desktop & Documents sync is on when iCloud Drive has a Desktop folder.
    #expect(UserFolders.ICloud.read(home: p).desktopAndDocuments == false)
    try FileManager.default.createDirectory(
        at: home.url.appending(path: "Library/Mobile Documents/com~apple~CloudDocs/Desktop"),
        withIntermediateDirectories: true)
    #expect(UserFolders.ICloud.read(home: p).desktopAndDocuments == true)
    #expect(SpotlightCollector.isDataless(flags: UInt32(SF_DATALESS)))
    #expect(!SpotlightCollector.isDataless(flags: 0))
}

/// The real Spotlight query over this Mac's home (metadata only, nothing
/// written): it finishes in 30 s. `GRAIN_REAL_DISK=1` only.
@Test(.enabled(if: ProcessInfo.processInfo.environment["GRAIN_REAL_DISK"] == "1"))
func realSpotlightQueryFinishesIn30Seconds() async throws {
    let home = NSHomeDirectory()
    let fm = FileManager.default
    let scope = try fm.contentsOfDirectory(atPath: home)
        .filter { !$0.hasPrefix(".") && $0 != "Library" }
        .map { "\(home)/\($0)" }
        .filter { var dir: ObjCBool = false; return fm.fileExists(atPath: $0, isDirectory: &dir) && dir.boolValue }
    // The engine is a recording fake: the records go nowhere.
    let fake = FakeEngine()
    fake.relevanceScopeHandler = { _, _ in RelevanceScope(home: home, paths: scope, excluded: []) }
    let collector = SpotlightCollector(engine: EngineClient(engine: fake), query: SystemMetadataQuery(), home: home)
    let start = ContinuousClock.now
    let raw = try await SystemMetadataQuery().run(scope: scope, attributes: SpotlightCollector.attributes)
    let queried = ContinuousClock.now - start
    let collectStart = ContinuousClock.now
    let result = await collector.collect()
    let collected = ContinuousClock.now - collectStart
    print("spotlight: \(scope.count) folders, \(raw.count) results in \(queried); collect sent \(result.files) "
          + "records in \(collected) (spotlightOff \(result.spotlightOff))")
    #expect(queried < .seconds(30))
    #expect(collected < .seconds(30))
}
