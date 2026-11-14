import Foundation
import SwiftUI
@preconcurrency import GrainFFI
import Testing
@testable import Grain

/// No blank screen while the snapshot loads (follow-ups, 2026-11-14): every
/// screen shows a calm loading state, the sidebar's values show
/// placeholders, and the load stays off the main thread.

private func disk() -> DiskInfo {
    DiskInfo(name: "Macintosh HD", capacity: 994_000_000_000, free: 103_000_000_000, purgeable: nil,
             used: 891_000_000_000, unattributed: 0, macos: 12_000_000_000, systemData: 30_000_000_000,
             everythingElse: 0, categoryBytes: Array(repeating: 0, count: 17), files: 2_275_343)
}

/// A gate the fake engine's `loadSnapshot` waits on, on the engine's queue.
private final class Gate: @unchecked Sendable {
    private let semaphore = DispatchSemaphore(value: 0)
    private let lock = NSLock()
    private var _onMain: Bool?

    var loadRanOnMain: Bool? { lock.withLock { _onMain } }

    func wait() {
        lock.withLock { _onMain = Thread.isMainThread }
        // A deadline, so a broken test never hangs the run.
        _ = semaphore.wait(timeout: .now() + 10)
    }

    func open() { semaphore.signal() }
}

@MainActor
private func waitUntil(_ timeout: Duration, _ condition: () -> Bool) async -> Bool {
    let clock = ContinuousClock()
    let deadline = clock.now + timeout
    while !condition() {
        if clock.now >= deadline { return false }
        try? await Task.sleep(for: .milliseconds(10))
    }
    return true
}

@Test func whileLaunchingEveryScreenShowsALoadingState() {
    // The map and history have placeholders of their own; the reclaim
    // screens show their own placeholder rows (Task 0).
    #expect(DetailContent.of(phase: .launching, screen: .map) == .loading(.map))
    #expect(DetailContent.of(phase: .launching, screen: .history) == .loading(.history))
    for screen: DetailScreen in [.suggestions, .junk, .systemData, .macOS] {
        #expect(DetailContent.of(phase: .launching, screen: screen) == .screen(screen))
    }
    for screen: DetailScreen in [.map, .history, .suggestions, .junk, .systemData, .macOS] {
        #expect(DetailContent.of(phase: .ready, screen: screen) == .screen(screen))
        #expect(DetailContent.of(phase: .scanning(firstScan: false), screen: screen) == .screen(screen))
        #expect(DetailContent.of(phase: .onboarding, screen: screen) == .onboarding)
    }
}

@Test @MainActor func theFadeIsShortAndRespectsReduceMotion() {
    #expect(Motion.Launch.duration > 0 && Motion.Launch.duration <= 0.3)
    #expect(Motion.Launch.animation(reduceMotion: true) == Motion.reduced)
    #expect(Motion.Launch.animation(reduceMotion: false) == .easeOut(duration: Motion.Launch.duration))
}

@Test @MainActor func whileTheSnapshotLoadsTheSidebarShowsPlaceholders() async {
    let gate = Gate()
    let fake = FakeEngine()
    fake.loadSnapshotHandler = {
        gate.wait()
        return LoadInfo(generation: 1, nodes: 3_000_000, ageSecs: 60, disk: disk())
    }
    let app = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: fake),
                       settings: .scratch())
    let sidebar = SidebarModel(app: app)
    let launch = Task { await app.launch() }
    guard await waitUntil(.seconds(5), { gate.loadRanOnMain != nil }) else {
        Issue.record("loadSnapshot never ran")
        gate.open()
        return
    }
    // Loading: off the main thread, nothing on screen claims a value yet.
    #expect(gate.loadRanOnMain == false)
    #expect(app.phase == .launching)
    #expect(app.isLoadingSnapshot)
    #expect(sidebar.isLoading)
    #expect(sidebar.diskSubtitle == SidebarModel.loadingText)
    for item: SidebarItem in [.suggestions, .junk, .macOS, .systemData] {
        #expect(sidebar.value(for: item) == nil)
        #expect(sidebar.valuePending(for: item), "\(item)")
    }
    #expect(!sidebar.valuePending(for: .history))
    #expect(!sidebar.valuePending(for: .disk))
    #expect(!sidebar.canRescan)
    #expect(sidebar.reclaim.suggestionsState == .loading)
    #expect(DetailContent.of(phase: app.phase, screen: sidebar.screen) == .loading(.map))

    gate.open()
    guard await waitUntil(.seconds(5), { app.phase == .ready }) else {
        Issue.record("the snapshot never loaded")
        return
    }
    await launch.value
    #expect(!app.isLoadingSnapshot)
    #expect(!sidebar.isLoading)
    #expect(sidebar.diskSubtitle != SidebarModel.loadingText)
    #expect(sidebar.value(for: .macOS) != nil)
    #expect(!sidebar.valuePending(for: .macOS))
    #expect(!sidebar.valuePending(for: .systemData))
    // Suggestions' value is still on its way (its page isn't read here):
    // its placeholder stays until the page arrives or fails.
    #expect(sidebar.valuePending(for: .suggestions) == (sidebar.reclaim.suggestionsState == .loading))
    #expect(DetailContent.of(phase: app.phase, screen: sidebar.screen) == .screen(.map))
}

@Test @MainActor func withNoSnapshotThePlaceholdersGiveWayToOnboarding() async {
    let fake = FakeEngine()
    fake.loadSnapshotHandler = { nil }
    let app = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: fake),
                       probe: FullDiskAccess(), settings: .scratch(), sleeper: ManualSleeper())
    let sidebar = SidebarModel(app: app)
    await app.launch()
    #expect(app.phase == .onboarding)
    #expect(!sidebar.isLoading)
    #expect(sidebar.diskSubtitle == "Not scanned yet")
    for item: SidebarItem in [.suggestions, .junk, .macOS, .systemData] {
        #expect(!sidebar.valuePending(for: item), "\(item)")
    }
}
