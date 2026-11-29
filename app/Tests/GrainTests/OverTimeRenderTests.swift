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
                #expect(strings.contains("What Grain checked"))
                #expect(strings.contains("Sudden jumps"))
                #expect(strings.contains("Build artifacts"))
                #expect(strings.contains("+3.1 GB"), "the build-artifact check shows its figure")
                #expect(strings.contains("15% free"))
                // The engine's checks, word for word.
                // The checks are the inspector's rows; their detail is each row's tooltip.
                #expect(strings.contains("Caches that keep coming back"))
                #expect(strings.contains("Free space falling") && strings.contains("\u{2212}4.2 GB a week"))
                #expect(strings.contains("Nothing unusual"))
                // The hero's chips: free space and the usual weekly growth.
                #expect(strings.contains("free") && strings.contains("72 GB"))
                #expect(strings.contains("usual growth") && strings.contains("4.2 GB a week"))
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
                // A cache is measured against its cleanup, so it doesn't claim
                // a missing baseline.
                #expect(!strings.contains("No baseline yet"))
                #expect(strings.contains("From recorded daily sizes, 12 weeks"))
                #expect(strings.contains("Dismissed"))
                #expect(strings.contains("Dismissed on Wednesday"))
                #expect(strings.contains("Restore"))
                // The evidence charts: weekly bars against the usual week, and
                // a daily line with the cleanup.
                #expect(strings.contains("Weekly growth, last 12 weeks"))
                #expect(strings.contains("Usual week, about 1 GB"))
                #expect(strings.contains("September") && strings.contains("This week"))
                #expect(strings.contains("Size, last 21 days"))
                #expect(strings.contains("Cleaned"))
                #expect(strings.contains("5 Nov") && strings.contains("Today"))
                #expect(strings.contains("usual growth") && strings.contains("4.2 GB a week"))
                #expect(strings.contains("Free space falling faster than usual"))
                #expect(strings.contains("Recently resolved"))
                #expect(strings.contains("What Grain checks"), "in the inspector, beside the findings")
                // The sidebar's amber count.
                #expect(strings.contains("2"))
                #expect(rep.drawnSamples(pointWidth: 1280) > 500)
            }
        }

        @Test func healthNoHistory() async {
            for theme in ThemeID.allCases {
                let (strings, rep) = await render(.noHistory, theme, name: "health-nohistory-\(theme)")
                #expect(strings.contains("Forecast after 2 weeks of recording"), "\(theme)")
                // When recording began is beside the page's ring; the sidebar's
                // line keeps it as its tooltip.
                #expect(strings.contains("25 Nov") && strings.contains("recording since"))
                #expect(!strings.contains("Grain will chart your disk as it records it."), "no filler sentence")
                #expect(strings.contains("Storage is behaving normally"))
                #expect(strings.contains("What Grain checked"))
                #expect(!strings.contains("Growing"), "no weekly growth before 2 weeks")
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
                #expect(strings.contains("+26 GB") && strings.contains("grew in 30 days"))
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
                #expect(strings.contains("Recording"))
                #expect(strings.contains("Daily samples") && strings.contains("86"))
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
                #expect(strings.contains("Daily samples") && strings.contains("1"))
                #expect(!strings.contains("What grew") && !strings.contains("One point a day"))
                #expect(rep.drawnSamples(pointWidth: 1280) > 500)
            }
        }

        /// The Live activity window for `kind` in `theme`.
        private func renderActivity(_ kind: AuditActivity, _ theme: ThemeID, name: String,
                                    size: CGSize = CGSize(width: 1280, height: 800)) async -> (Set<String>, NSBitmapImageRep) {
            let app = app()
            let activity = kind.model(app)
            let sidebar = SidebarModel(app: app, activity: activity)
            sidebar.selection = .liveActivity
            let view = AuditWindow(sidebar: sidebar) {
                ActivityScreen(app: app, model: activity, windowWidth: size.width, refreshes: false)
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

        @Test func activity() async {
            for theme in ThemeID.allCases {
                let (strings, rep) = await renderActivity(.busy, theme, name: "activity-\(theme)")
                #expect(strings.contains("Grew in the last 10 minutes"), "\(theme)")
                #expect(strings.contains("today") && strings.contains("+9.4 GB"))
                #expect(strings.contains("watching") && strings.contains("Macintosh HD"))
                #expect(strings.contains("By app") && strings.contains("By folder"))
                #expect(strings.contains("Growing now") && strings.contains("Updates every 1.5 seconds"))
                #expect(strings.contains("Docker") && strings.contains("growing fast") && strings.contains("Background"))
                #expect(strings.contains("4.8 MB/s") && strings.contains("~/Library/Containers/com.docker.docker"))
                #expect(strings.contains("Timeline") && strings.contains("Growth per minute"))
                #expect(strings.contains("Hour") && strings.contains("Day") && strings.contains("Week"))
                #expect(strings.contains("Everything else"))
                #expect(strings.contains("Recent alerts") && strings.contains("Last 30 days"))
                #expect(strings.contains("Docker's data grew 6.2 GB in the last 10 minutes."))
                // The inspector.
                #expect(strings.contains("Today by app") && strings.contains("Total today"))
                #expect(strings.contains("Alerts today") && strings.contains("How attribution works"))
                #expect(rep.drawnSamples(pointWidth: 1280) > 500)
            }
        }

        @Test func activityByFolder() async {
            let (strings, _) = await renderActivity(.byFolder, .light, name: "activity-folder-light")
            #expect(strings.contains("Growth per 10 minutes"))
            #expect(strings.contains("\u{2212}350 MB"), "a shrink")
        }

        @Test func activityQuiet() async {
            for theme in ThemeID.allCases {
                let (strings, rep) = await renderActivity(.quiet, theme, name: "activity-quiet-\(theme)")
                #expect(strings.contains("Nothing is growing right now."), "\(theme)")
                #expect(strings.contains("+9.4 GB today, mostly Docker"))
                #expect(strings.contains("0 KB"))
                #expect(!strings.contains("Updates every 1.5 seconds"))
                #expect(strings.contains("Timeline") && strings.contains("Recent alerts"))
                #expect(rep.drawnSamples(pointWidth: 1280) > 500)
            }
        }

        @Test func activityOff() async {
            let (strings, _) = await renderActivity(.off, .dark, name: "activity-off-dark")
            #expect(strings.contains("Live updates are off"))
            #expect(!strings.contains("Nothing is growing right now."))
        }
    }
}
