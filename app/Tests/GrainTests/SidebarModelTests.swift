import AppKit
import Foundation
import SwiftUI
@preconcurrency import GrainFFI
import Testing
@testable import Grain

private func disk(categoryBytes: [UInt64] = Array(repeating: 0, count: 17), files: UInt64 = 2_275_343,
                  capacity: UInt64 = 994_000_000_000, free: UInt64 = 103_000_000_000, macos: UInt64 = 0) -> DiskInfo {
    DiskInfo(name: "Macintosh HD", capacity: capacity, free: free, purgeable: nil, used: capacity - free,
             unattributed: 0, macos: macos, systemData: 0, everythingElse: 0, categoryBytes: categoryBytes,
             files: files)
}

private func progress(bytes: UInt64, categoryBytes: [UInt64] = Array(repeating: 0, count: 17)) -> ScanProgressInfo {
    ScanProgressInfo(files: 10, bytes: bytes, current: "/Users", categoryBytes: categoryBytes,
                     topLevelDone: 0, topLevelTotal: 4, elapsedMs: 100)
}

private func summary(_ disk: DiskInfo) -> ScanSummary {
    ScanSummary(generation: 1, files: disk.files, skipped: 0, elapsedMs: 9_000, snapshotSaved: true, disk: disk)
}

/// The categories' bytes with `bytes` at each category's discriminant.
private func categories(_ bytes: [GrainCategory: UInt64]) -> [UInt64] {
    (1...17).map { bytes[GrainCategory(rawValue: UInt8($0))!] ?? 0 }
}

/// An app model whose scans go to a fake engine that reports `estimate`
/// as the disk before the first scan.
@MainActor
private func scanningModel(estimate: DiskInfo) async -> AppModel {
    let fake = FakeEngine()
    fake.startScanHandler = { _, _ in ScanTask(noPointer: .init()) }
    fake.diskHandler = { estimate }
    let model = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: fake),
                         probe: FullDiskAccess(), settings: .scratch())
    await model.scanTapped()
    return model
}

@Test @MainActor func subtitleScanningThenFree() async {
    // A Data volume of 1,000 bytes in use, none of it macOS's.
    let model = await scanningModel(estimate: disk(capacity: 2_000, free: 1_000))
    let sidebar = SidebarModel(app: model)
    #expect(sidebar.diskSubtitle == "Scanning…")
    model.scanProgressed(progress(bytes: 420))
    #expect(sidebar.diskSubtitle == "Scanning · 42%")
    model.scanFinished(summary(disk()))
    #expect(sidebar.diskSubtitle == "103 GB free of 994 GB")
}

@Test @MainActor func scanPercentLeavesOutMacOSAndNeverReads100Early() async {
    let model = await scanningModel(estimate: disk(capacity: 3_000, free: 1_000, macos: 1_000))
    let sidebar = SidebarModel(app: model)
    model.scanProgressed(progress(bytes: 500))
    #expect(sidebar.diskSubtitle == "Scanning · 50%")
    model.scanProgressed(progress(bytes: 1_200))
    #expect(sidebar.diskSubtitle == "Scanning · 99%")
}

@Test @MainActor func rescanHelpText() {
    let model = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: FakeEngine()),
                         probe: FullDiskAccess(), settings: .scratch())
    let start = Date()
    var now = start
    let sidebar = SidebarModel(app: model, now: { now })
    #expect(sidebar.rescanHelp == "Scan")
    model.scanFinished(summary(disk(files: 2_275_343)))
    #expect(sidebar.rescanHelp == "Rescan · 2.3M files, scanned just now")
    now = start + 2 * 86_400 + 5
    #expect(sidebar.rescanHelp == "Rescan · 2.3M files, scanned 2 days ago")
    #expect(SidebarModel.fileCount(999) == "999")
    #expect(SidebarModel.fileCount(48_400) == "48K")
    #expect(SidebarModel.fileCount(1_000_000) == "1.0M")
}

@Test @MainActor func barSegmentsAreSharesOfCapacity() async {
    let bytes = categories([.videos: 100_000_000_000, .photos: 248_500_000_000, .other: 9_940_000_000])
    let model = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: FakeEngine()),
                         probe: FullDiskAccess(), settings: .scratch())
    let sidebar = SidebarModel(app: model)
    #expect(sidebar.barSegments.isEmpty)
    model.scanFinished(summary(disk(categoryBytes: bytes)))
    let segments = sidebar.barSegments
    // Largest first, zero categories left out, each its share of capacity.
    #expect(segments.map(\.0) == [.photos, .videos, .other])
    let shares = segments.map(\.1)
    #expect(abs(shares[0] - 0.25) < 1e-9)
    #expect(abs(shares[1] - 100.0 / 994) < 1e-9)
    #expect(abs(shares[2] - 0.01) < 1e-9)

    // While scanning, the bar fills with the bytes read so far.
    let scanning = await scanningModel(estimate: disk(capacity: 1_000, free: 500))
    let live = SidebarModel(app: scanning)
    scanning.scanProgressed(progress(bytes: 300, categoryBytes: categories([.audio: 200, .documents: 100])))
    #expect(live.barSegments.map(\.0) == [.audio, .documents])
    #expect(live.barSegments.map(\.1) == [0.2, 0.1])
}

@Test @MainActor func sidebarHasFreeUpSpaceAndYourMacSections() {
    #expect(SidebarModel.sections.map(\.title) == ["Storage", "Free up space", "Your Mac", "Over time"])
    #expect(SidebarModel.sections.map(\.items) == [[.disk], [.suggestions, .duplicates, .junk], [.macOS, .systemData],
                                                         [.health, .growth, .liveActivity, .history]])
    #expect(SidebarModel.sections.flatMap(\.items).dropFirst().map(\.title)
        == ["Suggestions", "Duplicates", "Junk files", "macOS", "System Data", "Storage Health", "Growth", "Live activity",
               "Cleanup history"])
    // Every item is in exactly one section, and has its own place name.
    #expect(SidebarModel.sections.flatMap(\.items) == SidebarItem.allCases)
    #expect(Set(SidebarItem.allCases.map(\.place)).count == SidebarItem.allCases.count)
}

/// Smart suggestions are part of Suggestions (user, 2026-11-14): no "Files
/// to review" item, and "Probably important to you" lives inside it.
@Test @MainActor func sidebarHasNoNewItem() {
    // Duplicates (stage 3c) and Over time's three (milestone 4) are the rows added since.
    #expect(SidebarItem.allCases.count == 10)
    let titles = SidebarItem.allCases.map(\.title)
    #expect(!titles.contains("Files to review"))
    #expect(!titles.contains("Probably important to you"))
    #expect(SidebarModel.sections.first { $0.title == "Free up space" }?.items == [.suggestions, .duplicates, .junk])
}

@Test @MainActor func suggestionsRowShowsReclaimable() async {
    let fake = FakeEngine()
    let model = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: fake),
                         probe: FullDiskAccess(), settings: .scratch())
    let sidebar = SidebarModel(app: model)
    // Nothing read yet: no trailing value.
    #expect(sidebar.value(for: .suggestions) == nil)
    #expect(sidebar.value(for: .disk) == nil)
    model.scanFinished(summary(disk(macos: 12_000_000_000)))
    await sidebar.reclaim.reload()
    #expect(sidebar.value(for: .suggestions) == "58 GB")
    #expect(sidebar.value(for: .junk) == "55 GB")
    #expect(sidebar.value(for: .macOS) == "12 GB")
    #expect(sidebar.value(for: .systemData) == "22 GB")
    #expect(sidebar.value(for: .history) == nil)
}

@Test @MainActor func selectingEachItemRoutesToItsScreen() {
    let model = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: FakeEngine()),
                         probe: FullDiskAccess(), settings: .scratch())
    let sidebar = SidebarModel(app: model)
    let expected: [SidebarItem: DetailScreen] = [.disk: .map, .suggestions: .suggestions, .duplicates: .duplicates,
                                                 .junk: .junk, .macOS: .macOS, .systemData: .systemData,
                                                 .history: .history, .health: .health, .growth: .growth,
                                                 .liveActivity: .liveActivity]
    for item in SidebarItem.allCases {
        sidebar.selection = item
        #expect(sidebar.screen == expected[item])
        #expect(SidebarItem(place: item.place) == item)
    }
    // Each screen's rendering is covered by the UI audit and
    // ReclaimRenderTests.
}

@Test @MainActor func selectionStartsOnTheDisk() {
    let model = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: FakeEngine()),
                         probe: FullDiskAccess(), settings: .scratch())
    let sidebar = SidebarModel(app: model)
    #expect(sidebar.selection == .disk)
    sidebar.selection = .history
    #expect(sidebar.selection == .history)
}

@Test @MainActor func sidebarRendersInBothThemes() throws {
    let bytes = categories([.videos: 160_000_000_000, .developer: 190_000_000_000, .photos: 110_000_000_000,
                            .systemInternals: 80_000_000_000, .projects: 60_000_000_000, .other: 9_000_000_000])
    let model = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: FakeEngine()),
                         probe: FullDiskAccess(), settings: .scratch())
    model.scanFinished(summary(disk(categoryBytes: bytes)))
    let sidebar = SidebarModel(app: model)
    for (name, appearance) in [("light", NSAppearance.Name.aqua), ("dark", .darkAqua)] {
        let rep = try Offscreen.render(SidebarView(model: sidebar).frame(height: 700).background(Tokens.glass),
                                       size: CGSize(width: 228, height: 700), appearance: appearance,
                                       savingAs: "sidebar-\(name)")
        #expect(rep.pixelsWide >= 228)
    }
}

@Test @MainActor func selectingASectionWhileTheSnapshotLoadsShowsItsLoadingState() {
    let model = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: FakeEngine()),
                         probe: FullDiskAccess(), settings: .scratch())
    let sidebar = SidebarModel(app: model)
    #expect(sidebar.isLoading)
    #expect(DetailContent.of(phase: model.phase, screen: sidebar.screen) == .loading(.map))
    // Each section, picked during the load, shows at once: its own loading
    // state (placeholder rows, "Measuring…"), or history's placeholder.
    let expected: [SidebarItem: DetailContent] = [
        .suggestions: .screen(.suggestions), .duplicates: .screen(.duplicates), .junk: .screen(.junk),
        .macOS: .screen(.macOS),
        .systemData: .screen(.systemData), .history: .loading(.history), .disk: .loading(.map),
        .health: .screen(.health), .growth: .screen(.growth), .liveActivity: .screen(.liveActivity),
    ]
    for (item, content) in expected {
        sidebar.selection = item
        #expect(DetailContent.of(phase: model.phase, screen: sidebar.screen) == content, "\(item)")
    }
    sidebar.selection = .suggestions
    #expect(sidebar.valuePending(for: .suggestions), "its value is on its way")
    #expect(sidebar.reclaim.suggestionsState == .loading)
}
