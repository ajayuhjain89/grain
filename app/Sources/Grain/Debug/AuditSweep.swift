#if DEBUG
import AppKit
import SwiftUI

/// The DEBUG in-app audit pass (`-GrainFixture <dir> -GrainUIAudit
/// <report.json>`, Task 40): once the fixture is scanned, every state of
/// `AuditState.all` in a real window, light, dark, then light again with
/// the app's own theme switch, then the report as JSON, `audit-done {views}
/// views, {n} issues` on stdout, and quit. It sees what offscreen drawing
/// can miss: the window's material, the real appearance switch.
@MainActor
enum AuditSweep {
    static func run(app: AppModel, report: URL) async {
        let audit = UIAudit.shared
        audit.isEnabled = true
        audit.reset()
        var failure: String?
        do {
            let onboarding = FileManager.default.temporaryDirectory
                .appending(path: "grain-audit-\(UUID().uuidString)", directoryHint: .isDirectory)
            let scene = try await AuditScene.make(app: app, onboardingData: onboarding)
            // The main window stays out of the way: its frames would count
            // as the state's.
            for window in NSApp.windows { window.orderOut(nil) }
            // GRAIN_AUDIT_ONLY=map-type audits only the states whose name
            // holds it (while fixing one).
            let only = ProcessInfo.processInfo.environment["GRAIN_AUDIT_ONLY"]
            for state in AuditState.all where only.map(state.name.contains) ?? true {
                try await sweep(state, scene: scene)
            }
        } catch {
            failure = "\(error)"
        }
        NSApp.appearance = nil
        var out = audit.report
        if let failure {
            out.issues.append(AuditIssue(kind: .emptyInspector, screen: "sweep", detail: "the sweep failed: \(failure)"))
        }
        do {
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
            try encoder.encode(out).write(to: report)
        } catch {
            FileHandle.standardError.write(Data("Grain: couldn't write the audit report: \(error)\n".utf8))
        }
        print("audit-done \(out.views) views, \(out.issues.count) issues")
        fflush(stdout)
        NSApplication.shared.terminate(nil)
    }

    private static func sweep(_ state: AuditState, scene: AuditScene) async throws {
        let audit = UIAudit.shared
        audit.screen = state.name
        audit.clear(screen: state.name)
        try await scene.setUp(state)
        let host = NSHostingView(rootView: scene.view(for: state))
        let window = NSWindow(contentRect: CGRect(origin: CGPoint(x: 40, y: 40), size: state.size),
                              styleMask: [.titled, .fullSizeContentView], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.titlebarAppearsTransparent = true
        window.contentView = host
        window.orderFrontRegardless()
        defer {
            // The state's views go first: a hosting view outlives its
            // window while its tasks finish, and its map would go on
            // drawing (in its last theme) into the next states' frames.
            host.rootView = AnyView(EmptyView())
            window.orderOut(nil)
            window.contentView = nil
            window.close()
            scene.tearDown(state)
        }
        func settle(_ ms: Int = 150) async {
            host.layoutSubtreeIfNeeded()
            try? await Task.sleep(for: .milliseconds(ms))
            window.displayIfNeeded()
        }
        try await scene.prepare(state) { await settle() }
        for theme in [ThemeID.light, .dark, .light] {
            // Already in that theme (the last state ended in it): nothing
            // switches, nothing need redraw; the last frame must match.
            let switched = ThemeID(NSApp.effectiveAppearance) != theme
            audit.clearFrames()
            NSApp.appearance = theme.appearance
            await settle(250)
            if state.drawsMap, !switched, let frame = MapCanvas.lastFrame {
                audit.recordTheme(expected: theme, drawn: frame.theme, screen: state.name)
            }
            if state.drawsMap, switched {
                // The switch reaches the canvas within a frame or two; the
                // map must then be in the new theme (within 2 s) and never
                // draw the old one again.
                for _ in 0..<20 where audit.frames.last != theme { await settle(100) }
                await settle(300)
                let frames = audit.frames
                if let first = frames.firstIndex(of: theme) {
                    for stale in frames[first...] where stale != theme {
                        audit.recordTheme(expected: theme, drawn: stale, screen: state.name)
                    }
                } else {
                    audit.recordTheme(expected: theme, drawn: frames.last ?? (theme == .light ? .dark : .light),
                                      screen: state.name)
                }
            }
            if case let .duplicates(kind) = state.surface, kind != .empty {
                audit.recordInWindow("the Duplicates footer (Move N copies to Trash)",
                                     frame: AuditHooks.shared.dupesFooter, size: state.size, screen: state.name)
            }
            if case .inspector = state.surface, let inspector = scene.shownInspector {
                audit.recordInspector(empty: inspector.isEmpty, screen: state.name)
            }
            _ = audit.drain(screen: state.name)
        }
    }
}
#endif
