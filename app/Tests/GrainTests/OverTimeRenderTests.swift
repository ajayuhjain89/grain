import AppKit
import Foundation
import SwiftUI
import Testing
@preconcurrency import GrainFFI
@testable import Grain

extension WindowRenderTests {
    /// Storage Health and the sidebar's Over time rows, drawn in windows in
    /// both themes (so with the window suite, alone).
    @Suite @MainActor struct OverTimeRenderTests {
        private static let disk = DiskInfo(
            name: "Macintosh HD", capacity: 494_000_000_000, free: 72_000_000_000, purgeable: nil,
            used: 422_000_000_000, unattributed: 0, macos: 0, systemData: 0, everythingElse: 0,
            categoryBytes: Array(repeating: 0, count: 17), files: 1)

        private func app() -> AppModel {
            let model = AppModel(launchArgs: LaunchArgs([:], release: false),
                                 engine: EngineClient(engine: FakeEngine()), probe: FullDiskAccess(),
                                 settings: .scratch())
            model.scanFinished(ScanSummary(generation: 1, files: 1, skipped: 0, elapsedMs: 1, snapshotSaved: true,
                                           disk: Self.disk))
            return model
        }

        /// The Storage Health window for `kind` in `theme`: the strings it
        /// laid out, and how much of it was drawn.
        private func render(_ kind: AuditHealth, _ theme: ThemeID, name: String,
                            size: CGSize = CGSize(width: 1280, height: 800)) async -> (Set<String>, NSBitmapImageRep) {
            let app = app()
            let health = kind.model(app)
            let sidebar = SidebarModel(app: app, health: health)
            sidebar.selection = .health
            sidebar.liveStateOverride = kind.live
            let view = AuditWindow(sidebar: sidebar) { HealthScreen(app: app, model: health, windowWidth: size.width) }
            let audit = UIAudit.shared
            let (wasEnabled, wasScreen) = (audit.isEnabled, audit.screen)
            audit.isEnabled = true
            audit.screen = name
            audit.clear(screen: name)
            let host = OffscreenHost(view, size: size)
            host.setAppearance(theme)
            await host.settle()
            await host.settle()
            let rep = host.snapshot()
            host.save(name)
            let strings = audit.shownStrings(screen: name)
            audit.clear(screen: name)
            audit.isEnabled = wasEnabled
            audit.screen = wasScreen
            host.close()
            return (strings, rep)
        }

        @Test func healthNormal() async {
            for theme in ThemeID.allCases {
                let (strings, rep) = await render(.normal, theme, name: "health-normal-\(theme)")
                #expect(strings.contains("Storage is behaving normally"), "\(theme)")
                #expect(strings.contains("Full in about 4 months"))
                #expect(strings.contains("What Grain checks"))
                #expect(strings.contains("Sudden jumps"))
                #expect(strings.contains("Build artifacts"))
                #expect(strings.contains("3.1 GB"), "the build-artifact check shows its figure")
                #expect(strings.contains("15% free") || strings.contains("15 % free") || strings.contains { $0.hasSuffix("% free") })
                #expect(strings.contains("Recently resolved"))
                #expect(strings.contains("Downloads jumped 12 GB"))
                // The inspector, the sidebar's rows and no amber count.
                #expect(strings.contains("Where the growth went"))
                #expect(strings.contains(HealthInspector.aboutTitle))
                #expect(strings.contains("Storage Health") && strings.contains("Growth") && strings.contains("Live activity"))
                #expect(!strings.contains("Look into these"))
                #expect(rep.drawnSamples(pointWidth: 1280) > 500)
            }
        }

        @Test func healthUnusual() async {
            for theme in ThemeID.allCases {
                let (strings, rep) = await render(.unusual, theme, name: "health-unusual-\(theme)")
                #expect(strings.contains("2 things look unusual"), "\(theme)")
                #expect(strings.contains("Look into these"))
                #expect(strings.contains("Docker grew much faster than usual"))
                #expect(strings.contains("Slack's cache keeps coming back"))
                #expect(strings.contains("Review in Suggestions"))
                #expect(strings.contains("Show in map"))
                #expect(strings.contains("Dismiss"))
                // A finding made without a baseline says so; the other doesn't.
                #expect(strings.contains("No baseline yet"))
                #expect(strings.contains("From recorded daily sizes, 12 weeks"))
                #expect(strings.contains("Dismissed"))
                #expect(strings.contains("Restore"))
                #expect(strings.contains("Free space falling faster than usual"))
                #expect(strings.contains("Recently resolved"))
                #expect(!strings.contains("What Grain checks"))
                // The sidebar's amber count.
                #expect(strings.contains("2"))
                #expect(rep.drawnSamples(pointWidth: 1280) > 500)
            }
        }

        @Test func healthNoHistory() async {
            for theme in ThemeID.allCases {
                let (strings, rep) = await render(.noHistory, theme, name: "health-nohistory-\(theme)")
                #expect(strings.contains("Forecast after 2 weeks of recording"), "\(theme)")
                #expect(strings.contains("Grain started recording on 25 Nov"), "the forecast card says when it began")
                #expect(strings.contains("Grain will chart your disk as it records it."))
                #expect(strings.contains("Storage is behaving normally"))
                #expect(!strings.contains("Dismissed"))
                #expect(!strings.contains("Recently resolved"))
                #expect(rep.drawnSamples(pointWidth: 1280) > 500)
            }
        }

        @Test func needsARescanShowsItsPromptInTheSidebar() async {
            for theme in ThemeID.allCases {
                let (strings, _) = await render(.needsRescan, theme, name: "health-needs-rescan-\(theme)")
                #expect(strings.contains("Needs a rescan"), "\(theme)")
                #expect(strings.contains(SidebarModel.rescanPromptText))
                #expect(strings.contains("Scan again"))
            }
        }

        @Test func theSidebarFitsTheSmallestWindow() async {
            // 620 pt: the forecast card gives way before the footer does.
            let (strings, _) = await render(.unusual, .light, name: "health-small-window",
                                            size: CGSize(width: 1000, height: 620))
            #expect(strings.contains("Cleanup history"))
            #expect(strings.contains("Live activity"))
        }

        /// The Growth window for `kind` in `theme`.
        private func renderGrowth(_ kind: AuditGrowth, _ theme: ThemeID, name: String,
                                  size: CGSize = CGSize(width: 1280, height: 800)) async -> (Set<String>, NSBitmapImageRep) {
            let app = app()
            let growth = kind.model(app)
            let sidebar = SidebarModel(app: app, growth: growth)
            sidebar.selection = .growth
            let view = AuditWindow(sidebar: sidebar) {
                GrowthScreen(app: app, model: growth, health: sidebar.health, windowWidth: size.width)
            }
            let audit = UIAudit.shared
            let (wasEnabled, wasScreen) = (audit.isEnabled, audit.screen)
            audit.isEnabled = true
            audit.screen = name
            audit.clear(screen: name)
            let host = OffscreenHost(view, size: size)
            host.setAppearance(theme)
            await host.settle()
            await host.settle()
            let rep = host.snapshot()
            host.save(name)
            let strings = audit.shownStrings(screen: name)
            audit.clear(screen: name)
            audit.isEnabled = wasEnabled
            audit.screen = wasScreen
            host.close()
            return (strings, rep)
        }

        @Test func growth() async {
            for theme in ThemeID.allCases {
                let (strings, rep) = await renderGrowth(.month, theme, name: "growth-\(theme)")
                #expect(strings.contains("Since Wednesday: +6.4 GB, mostly Docker (+5.8 GB)"), "\(theme)")
                #expect(strings.contains("Used on Macintosh HD"))
                #expect(strings.contains("+26 GB in 30 days"))
                #expect(strings.contains("Freed with Grain"))
                #expect(strings.contains("Used space") && strings.contains("One point a day"))
                for title in ["Week", "Month", "3 months", "Year"] { #expect(strings.contains(title), "\(title)") }
                #expect(strings.contains("Capacity, 494 GB"))
                #expect(strings.contains("What grew"))
                #expect(strings.contains("By app") && strings.contains("By folder") && strings.contains("By category"))
                #expect(strings.contains("Docker") && strings.contains("31 GB to 50 GB"))
                #expect(strings.contains("+19 GB") && strings.contains("\u{2212}1.4 GB"))
                // The inspector.
                #expect(strings.contains("Growth by category") && strings.contains("Biggest grower"))
                #expect(strings.contains("Recording since"))
                #expect(rep.drawnSamples(pointWidth: 1280) > 500)
            }
        }

        @Test func growthByCategory() async {
            let (strings, _) = await renderGrowth(.byCategory, .light, name: "growth-category-light")
            #expect(strings.contains("Developer") && strings.contains("Videos"))
            #expect(!strings.contains("Since Wednesday: +6.4 GB, mostly Docker (+5.8 GB)"))
        }

        @Test func growthNoHistory() async {
            for theme in ThemeID.allCases {
                let (strings, rep) = await renderGrowth(.noHistory, theme, name: "growth-nohistory-\(theme)")
                #expect(strings.contains("Grain started recording on 25 Nov"), "\(theme)")
                #expect(strings.contains("Grain will chart your disk as it records it."))
                #expect(strings.contains("Since the last scan"))
                #expect(strings.contains("49 GB to 50 GB"), "the snapshot comparison")
                #expect(strings.contains("Forecast"))
                #expect(!strings.contains("What grew") && !strings.contains("One point a day"))
                #expect(rep.drawnSamples(pointWidth: 1280) > 500)
            }
        }
    }
}
