import AppKit
import Foundation
import SwiftUI
import Testing
@preconcurrency import GrainFFI
@testable import Grain

extension WindowRenderTests {
    /// Settings › Cleanup (Task 20). It draws the tab in a window and reads
    /// the audit's text probes, so it runs with the window suite, alone.
    @Suite @MainActor struct CleanupSettingsTests {
        private func page(_ model: CleanupSettingsModel, name: String) async -> Set<String> {
            let view = CleanupSettings(model: model).frame(width: 520, height: 700).background(Tokens.sheet)
            return await shownStrings(view, size: CGSize(width: 520, height: 700), name: name).0
        }

        /// The app's index as loaded, so content and rule changes reload.
        private func started(_ r: ReclaimRig) async -> Bool {
            r.reclaim.start()
            r.app.scanFinished(ScanSummary(
                generation: 1, files: 1000, skipped: 0, elapsedMs: 10, snapshotSaved: false,
                disk: DiskInfo(name: "Macintosh HD", capacity: 994 * FakeReclaim.gb, free: 103 * FakeReclaim.gb,
                               purgeable: nil, used: 891 * FakeReclaim.gb, unattributed: 0, macos: 0, systemData: 0,
                               everythingElse: 0, categoryBytes: Array(repeating: 0, count: 17), files: 1000)))
            return await reclaimWait { r.reclaim.page != nil }
        }

        @Test func turningARuleOffCallsTheEngineAndReloads() async {
            let r = ReclaimRig()
            guard await started(r) else {
                Issue.record("suggestions never loaded")
                return
            }
            #expect(r.reclaim.rows.contains { $0.id == FakeReclaim.matlab })
            let model = CleanupSettingsModel(app: r.app)
            await model.load()
            #expect(model.packs.map(\.pack) == ["xcode", "caches", "docker", "apps", "simulators"])
            let unused = model.page!.rules.first { $0.id == "apps.unused" }!
            #expect(unused.on && unused.itemCount == 1)
            let strings = await page(model, name: "cleanup-rules")
            #expect(strings.contains("Apps you don't use"))
            #expect(strings.contains("1 item"))
            #expect(strings.contains("Docker"))

            await model.setEnabled(unused, on: false)
            #expect(r.fake.ruleSwitches.map(\.id) == ["apps.unused"])
            #expect(r.fake.ruleSwitches.map(\.on) == [false])
            // The tab reads the rules again; Suggestions follows.
            #expect(model.page!.rules.first { $0.id == "apps.unused" }?.on == false)
            #expect(await reclaimWait { !r.reclaim.rows.contains { $0.id == FakeReclaim.matlab } },
                    "Suggestions reloads without the rule")
            let off = await page(model, name: "cleanup-rule-off")
            #expect(off.contains("Off"))
            await model.setEnabled(model.page!.rules.first { $0.id == "apps.unused" }!, on: true)
            #expect(await reclaimWait { r.reclaim.rows.contains { $0.id == FakeReclaim.matlab } })
        }

        @Test func keptItemsListAndUnkeep() async {
            let r = ReclaimRig()
            guard await started(r) else {
                Issue.record("suggestions never loaded")
                return
            }
            await r.reclaim.keep(FakeReclaim.matlabKey)
            #expect(await reclaimWait { !r.reclaim.rows.contains { $0.id == FakeReclaim.matlab } })
            let model = CleanupSettingsModel(app: r.app)
            await model.load()
            #expect(model.page?.kept.map(\.key) == [FakeReclaim.matlabKey])
            let strings = await page(model, name: "cleanup-kept")
            #expect(strings.contains("Kept items"))
            #expect(strings.contains("MATLAB_R2024a.app"))
            #expect(strings.contains("/Applications/MATLAB_R2024a.app"))
            #expect(strings.contains("Un-keep"))
            await model.unkeep(model.page!.kept[0])
            #expect(model.page?.kept.isEmpty == true)
            #expect(await reclaimWait { r.reclaim.rows.contains { $0.id == FakeReclaim.matlab } },
                    "the item is suggested again")
            let none = await page(model, name: "cleanup-kept-none")
            #expect(!none.contains("Un-keep"))
        }

        @Test func notNowItemsListAndShowAgain() async {
            let r = ReclaimRig()
            guard await started(r) else {
                Issue.record("suggestions never loaded")
                return
            }
            await r.reclaim.notNow(FakeReclaim.matlabKey)
            #expect(await reclaimWait { !r.reclaim.rows.contains { $0.id == FakeReclaim.matlab } })
            let model = CleanupSettingsModel(app: r.app)
            await model.load()
            #expect(model.page?.notNow.map(\.key) == [FakeReclaim.matlabKey])
            #expect(model.page?.kept.isEmpty == true, "Not now isn't Keep")
            let item = model.page!.notNow[0]
            let strings = await page(model, name: "cleanup-not-now")
            #expect(strings.contains(CleanupSettings.notNowHeading))
            #expect(strings.contains("MATLAB_R2024a.app"))
            #expect(strings.contains(CleanupSettingsModel.backLine(item)))
            #expect(strings.contains("Show again"))
            await model.showAgain(item)
            #expect(model.page?.notNow.isEmpty == true)
            #expect(await reclaimWait { r.reclaim.rows.contains { $0.id == FakeReclaim.matlab } },
                    "the item is suggested again")
            let none = await page(model, name: "cleanup-not-now-none")
            #expect(!none.contains("Show again"))
        }

        @Test func notSensitiveFilesListAndProtectAgain() async {
            let r = ReclaimRig()
            guard await started(r) else {
                Issue.record("suggestions never loaded")
                return
            }
            let key = ItemKeyRec(path: "/Users/me/Downloads/passport.pdf", inode: 9)
            #expect(await r.reclaim.markNotSensitive(key))
            let model = CleanupSettingsModel(app: r.app)
            model.rebuildDeadline = .seconds(5)
            await model.load()
            #expect(model.page?.notSensitive.map(\.key) == [key])
            let strings = await page(model, name: "cleanup-not-sensitive")
            #expect(strings.contains(CleanupSettings.notSensitiveHeading))
            #expect(strings.contains("passport.pdf"))
            #expect(strings.contains(CleanupSettings.protectAgain))
            #expect(!strings.contains(CleanupSettingsModel.notSensitiveStale), "the mark still applies")
            // "Protect again" unmarks it; Suggestions is read again once the
            // engine's rebuild is in (the stamp moves).
            r.fake.unmarkNotSensitiveHandler = { [fake = r.fake] _ in fake.bumpStamp() }
            let rules = r.app.rulesVersion
            await model.protectAgain(model.page!.notSensitive[0])
            #expect(r.fake.unmarked == [key])
            #expect(model.page?.notSensitive.isEmpty == true)
            #expect(await reclaimWait { r.app.rulesVersion >= rules + 2 }, "now, and after the rebuild")
            let none = await page(model, name: "cleanup-not-sensitive-none")
            #expect(!none.contains(CleanupSettings.protectAgain))
            // Reset what Grain learned says it leaves the marks alone.
            #expect(CleanupSettings.resetAsk.contains("not sensitive"))
            // A failed unmark changes nothing.
            #expect(await r.reclaim.markNotSensitive(key))
            await model.load()
            r.fake.unmarkNotSensitiveHandler = { _ in throw FfiError.NotFound(path: "gone") }
            await model.protectAgain(model.page!.notSensitive[0])
            #expect(model.page?.notSensitive.count == 1)
        }

        @Test func backLineSaysTheDay() {
            let item = NotNowItem(key: FakeReclaim.matlabKey, name: "MATLAB_R2024a.app", until: 1_796_000_000)
            var utc = Calendar(identifier: .gregorian)
            utc.timeZone = TimeZone(identifier: "UTC")!
            #expect(CleanupSettingsModel.backLine(item, calendar: utc, locale: Locale(identifier: "en_GB"))
                == "Suggested again from 30 November")
        }

        @Test func aSkippedRuleShowsItsReason() async {
            let r = ReclaimRig()
            r.fake.reclaim.setProblem("docker.unused_images", "Docker isn't running")
            r.fake.reclaim.setLoadErrors(["mine.toml:3: unknown key `globs`"])
            r.fake.overridesNoticeText = "overrides.json couldn't be read; Grain set it aside as overrides.json.bad"
            let model = CleanupSettingsModel(app: r.app)
            await model.load()
            let docker = model.page!.rules.first { $0.id == "docker.unused_images" }!
            #expect(docker.problem == "Docker isn't running")
            let strings = await page(model, name: "cleanup-problems")
            #expect(strings.contains("Docker isn't running"))
            #expect(strings.contains("xcrun found no simulators"))
            #expect(strings.contains("mine.toml:3: unknown key `globs`"))
            #expect(strings.contains("Rule files Grain skipped"))
            #expect(strings.contains("Open rules folder"))
            #expect(model.notice == "overrides.json couldn't be read; Grain set it aside as overrides.json.bad")
            // The rules folder is made on demand under the support folder.
            let dir = FileManager.default.temporaryDirectory.appending(path: "grain-rules-\(UUID().uuidString)")
            defer { try? FileManager.default.removeItem(at: dir) }
            let app = AppModel(launchArgs: LaunchArgs(["GrainDataDir": dir.path], release: false),
                               engine: EngineClient(engine: FakeEngine()), probe: FullDiskAccess(),
                               settings: .scratch(), mover: FakeMover())
            var opened: URL?
            CleanupSettingsModel(app: app).openRulesFolder { opened = $0 }
            #expect(opened?.lastPathComponent == "rules")
            #expect(opened.map { FileManager.default.fileExists(atPath: $0.path) } == true)
        }

        @Test func learningToggleAndResetCallTheEngine() async {
            let r = ReclaimRig()
            let model = CleanupSettingsModel(app: r.app)
            await model.load()
            #expect(model.learning == true, "read from the engine")
            let strings = await page(model, name: "cleanup-learning")
            #expect(strings.contains(CleanupSettings.learnTitle))
            #expect(strings.contains(CleanupSettings.resetTitle))
            let rules = r.app.rulesVersion
            await model.setLearning(false)
            #expect(r.fake.learning == false)
            #expect(model.learning == false)
            #expect(r.app.rulesVersion > rules, "Suggestions follows")
            await model.setLearning(true)
            #expect(r.fake.learning == true)
            // Reset asks first: without the confirmation nothing happens.
            await model.resetLearning()
            #expect(r.fake.learningResets == 0)
            model.askReset()
            let asking = await page(model, name: "cleanup-learning-reset")
            #expect(asking.contains(CleanupSettings.resetAsk))
            model.cancelReset()
            await model.resetLearning()
            #expect(r.fake.learningResets == 0, "Cancel resets nothing")
            model.askReset()
            await model.resetLearning()
            #expect(r.fake.learningResets == 1)
            #expect(!model.confirmingReset)
        }

        @Test func theRuleLinkOpensSettingsAtCleanup() {
            let settings = SettingsStore.scratch()
            #expect(settings.tab == .general)
            settings.tab = .cleanup
            #expect(settings.tab == .cleanup)
        }
    }
}
