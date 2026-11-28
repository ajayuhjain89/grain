import AppKit
import Foundation
import SwiftUI
import Testing
@preconcurrency import GrainFFI
@testable import Grain

extension WindowRenderTests {
    /// Settings › Categories and the duplicates minimum size (stage 3c,
    /// Task 13). Some tests draw the tab in a window and read the audit's
    /// text probes, so the suite runs with the window suite, alone.
    @Suite @MainActor struct CategoriesSettingsTests {
        private static let gb: UInt64 = 1_000_000_000

        /// An app over a fake engine (no snapshot, no scan).
        private func rig(settings: SettingsStore = .scratch()) -> (FakeEngine, AppModel) {
            let fake = FakeEngine()
            let app = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: fake),
                               probe: FullDiskAccess(), settings: settings, mover: FakeMover())
            return (fake, app)
        }

        private func page(_ model: CategoriesSettingsModel, name: String) async -> Set<String> {
            let view = CategoriesSettings(model: model).frame(width: 520, height: 1400).background(Tokens.sheet)
            return await shownStrings(view, size: CGSize(width: 520, height: 1400), name: name).0
        }

        private func otherReport() -> OtherReportRec {
            OtherReportRec(
                otherBytes: 18 * Self.gb, usedBytes: 857 * Self.gb,
                folders: [OtherFolder(node: NodeRef(generation: 1, id: 7), path: "/Users/me/Work/Renders",
                                      bytes: 9 * Self.gb)],
                extensions: [OtherExt(ext: "blend", bytes: 4 * Self.gb)])
        }

        @Test func categoriesIsTheSixthTab() {
            #expect(SettingsTab.allCases == [.general, .scanning, .appearance, .cleanup, .notifications, .categories])
            #expect(SettingsTab.allCases.firstIndex(of: .categories) == 5)
            #expect(SettingsTab.categories.title == "Categories")
            #expect(SettingsTab.categories.symbol == "square.grid.2x2")
        }

        @Test func previewUpdatesAfterTyping() async {
            let (fake, app) = rig()
            fake.previewRuleHandler = { _ in
                RulePreviewRec(bytes: 9_500_000_000, files: 3_210, from: [
                    CategoryBytes(category: GrainCategory.other.rawValue, bytes: 8_900_000_000),
                    CategoryBytes(category: GrainCategory.documents.rawValue, bytes: 500_000_000),
                    CategoryBytes(category: GrainCategory.videos.rawValue, bytes: 100_000_000),
                ])
            }
            let model = CategoriesSettingsModel(app: app)
            await model.load()
            #expect(model.debounce == .milliseconds(70))
            model.add()
            guard var draft = model.draft else {
                Issue.record("Add opens no form")
                return
            }
            #expect(draft.kind == .folderIs && draft.value.isEmpty && draft.id.isEmpty)
            draft.target = GrainCategory.videos.rawValue
            // Typing: each keystroke asks again; only the last one reaches
            // the engine, 150 ms after it.
            for value in ["~/W", "~/Wo", "~/Work"] {
                draft.value = value
                model.draft = draft
                model.previewDraft(draft)
            }
            #expect(await reclaimWait { model.preview != nil }, "the preview arrives")
            #expect(fake.previews.map(\.value) == ["~/Work"])
            #expect(fake.previews.first?.target == GrainCategory.videos.rawValue)
            let line = "Moves 9.5 GB · \(3_210.formatted()) files — 8.9 GB from Other, 500 MB from Documents"
            #expect(model.previewLine == line, "the target's own bytes are left out of the sources")
            let shown = await page(model, name: "categories-preview")
            #expect(shown.contains(line))
            #expect(shown.contains("Your rules"))
            // Emptying the field clears the preview without asking.
            draft.value = "  "
            model.previewDraft(draft)
            #expect(model.preview == nil)
            try? await Task.sleep(for: .milliseconds(300))
            #expect(fake.previews.count == 1)
        }

        @Test func putInCreatesARuleAndSaves() async {
            let (fake, app) = rig()
            let report = otherReport()
            fake.otherReportHandler = { report }
            fake.previewRuleHandler = { _ in RulePreviewRec(bytes: 0, files: 0, from: []) }
            let model = CategoriesSettingsModel(app: app)
            await model.load()
            #expect(model.report == report)
            let shown = await page(model, name: "categories-other")
            #expect(shown.contains("What's still in Other"))
            #expect(shown.contains("Other: 2.1 % · 18 GB"))
            #expect(shown.contains("/Users/me/Work/Renders"))
            #expect(shown.contains(".blend"))
            #expect(shown.contains("Put in…"))
            #expect(shown.contains("Built-in categories"))
            #expect(shown.contains("Unattributed"))

            let reports = fake.calls.filter { $0.method == "otherReport" }.count
            let version = app.contentVersion
            await model.putIn(folder: report.folders[0], category: .videos)
            #expect(fake.savedRules.last == [CategoryRuleRec(
                id: "", kind: .folderIs, value: "/Users/me/Work/Renders", target: GrainCategory.videos.rawValue,
                subgroup: nil, moves: 0)])
            #expect(model.rules.map(\.id) == ["rule-1"])
            #expect(app.contentVersion > version, "the map, sidebar and lists read the engine again")
            #expect(fake.calls.filter { $0.method == "otherReport" }.count > reports, "Other is read again")

            await model.putIn(ext: report.extensions[0], category: .documents)
            let saved = fake.savedRules.last ?? []
            #expect(saved.count == 2)
            #expect(saved.first?.id == "rule-1", "the rules already there are kept, in order")
            #expect(saved.last == CategoryRuleRec(id: "", kind: .extensionIs, value: "blend",
                                                 target: GrainCategory.documents.rawValue, subgroup: nil,
                                                 moves: 0))
            let rules = await page(model, name: "categories-rules")
            #expect(rules.contains("Folder is"))
            #expect(rules.contains("Extension is"))
            #expect(rules.contains("Videos"))
        }

        @Test func unmovableTargetsAreNotOffered() async {
            let (fake, app) = rig()
            // The fake lists 1–16, macOS and System internals among them:
            // the tab still never offers a category that can't take files.
            let model = CategoriesSettingsModel(app: app)
            await model.load()
            let unmovable: [GrainCategory] = [.macOS, .systemInternals, .otherAccounts, .unattributed]
            #expect(!model.targets.isEmpty)
            for c in unmovable {
                #expect(!model.targets.contains(c), "\(c.label) is offered as a target")
                #expect(!model.putInChoices.contains(c), "\(c.label) is offered in Put in…")
            }
            #expect(model.targets.contains(.other), "a rule may show files in Other")
            #expect(!model.putInChoices.contains(.other), "Put in… moves files out of Other")
            #expect(model.targets.contains(.videos) && model.putInChoices.contains(.documents))
            // Only what the engine allows.
            fake.categoryTargets = Data([GrainCategory.videos.rawValue, GrainCategory.documents.rawValue])
            await model.load()
            #expect(model.targets == [.videos, .documents])
            // A refused save changes nothing.
            fake.setCategoryRulesHandler = { _ in throw FfiError.Invalid(message: "target") }
            await model.putIn(ext: OtherExt(ext: "bin", bytes: 1), category: .videos)
            #expect(model.rules.isEmpty)
            #expect(model.error != nil)
        }

        @Test func minSizeRowSetsTheEngine() async {
            let settings = SettingsStore.scratch()
            #expect(settings.dupesMinBytes == 1_000_000, "1 MB by default")
            #expect(SettingsStore.dupesMinChoices.map(\.bytes) == [1_000_000, 10_000_000, 100_000_000])
            #expect(SettingsStore.dupesMinChoices.map(\.label) == ["1 MB", "10 MB", "100 MB"])
            let (fake, app) = rig(settings: settings)
            fake.loadSnapshotHandler = {
                LoadInfo(generation: 1, nodes: 10, ageSecs: 0, disk: DiskInfo(
                    name: "Macintosh HD", capacity: 994 * Self.gb, free: 103 * Self.gb, purgeable: nil,
                    used: 891 * Self.gb, unattributed: 0, macos: 0, systemData: 0, everythingElse: 0,
                    categoryBytes: Array(repeating: 0, count: 17), files: 10))
            }
            await app.launch()
            #expect(await reclaimWait { fake.minSizes == [1_000_000] }, "pushed at launch")
            settings.dupesMinBytes = 10_000_000
            #expect(await reclaimWait { fake.minSizes == [1_000_000, 10_000_000] }, "pushed on change")
            let again = SettingsStore(defaults: settings.defaults)
            #expect(again.dupesMinBytes == 10_000_000, "kept for the next launch")
            // A stored value that isn't a choice falls back to 1 MB.
            settings.defaults.set(NSNumber(value: 5), forKey: SettingsStore.Keys.dupesMinBytes)
            #expect(SettingsStore(defaults: settings.defaults).dupesMinBytes == 1_000_000)

            let view = ScanningSettings(settings: settings, toasts: ToastCenter())
                .frame(width: 520, height: 480, alignment: .top).background(Tokens.sheet)
            let shown = await shownStrings(view, size: CGSize(width: 520, height: 480), name: "scanning-dupes-min").0
            #expect(shown.contains("Check duplicates for files over"))
        }

        @Test func brokenRulesNoticeShows() async {
            let (fake, app) = rig()
            let notice = "category-rules.json couldn't be read, so Grain set it aside as category-rules.json.broken."
            fake.categoryNotice = notice
            let model = CategoriesSettingsModel(app: app)
            await model.load()
            #expect(model.notice == notice)
            let shown = await page(model, name: "categories-notice")
            #expect(shown.contains(notice))
            fake.categoryNotice = nil
            await model.load()
            #expect(model.notice == nil)
            let clean = await page(model, name: "categories-no-notice")
            #expect(!clean.contains(notice))
        }
    }
}
