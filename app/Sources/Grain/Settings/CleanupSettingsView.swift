import AppKit
import Observation
import SwiftUI
@preconcurrency import GrainFFI

/// Settings › Cleanup (spec §5, design §19): the rules by pack, each with
/// a switch, what it finds and why it finds nothing; the kept items with
/// Un-keep; the files marked "Not sensitive", with "Protect again"; the
/// items put off with Not now, with Show again; the user
/// rules folder; and the overrides notice.
@MainActor
@Observable
final class CleanupSettingsModel {
    /// The rules, the user rule files that were skipped, and kept items.
    private(set) var page: RulesPage?
    /// Why the overrides file was set aside, if it was.
    private(set) var notice: String?
    /// Why the rules couldn't be read, shown inline.
    private(set) var error: String?
    /// A switch or an Un-keep is on its way to the engine.
    private(set) var busy = false
    /// "Learn from my choices" (spec §6.4); `nil` until read.
    private(set) var learning: Bool?
    /// "Reset what Grain learned" is asking for a confirmation.
    private(set) var confirmingReset = false

    @ObservationIgnored let app: AppModel
    @ObservationIgnored private var loads = 0
    /// Off: the tab shows what was seeded (the UI audit).
    @ObservationIgnored var loadsOnAppear = true

    init(app: AppModel) {
        self.app = app
    }

    /// Where the user's rules live (`<support>/rules`).
    var rulesFolder: URL { app.dataDir.appending(path: "rules", directoryHint: .isDirectory) }

    /// The packs in the engine's order, each with its rules.
    var packs: [(pack: String, rules: [RuleInfo])] { Self.packs(page?.rules ?? []) }

    static func packs(_ rules: [RuleInfo]) -> [(pack: String, rules: [RuleInfo])] {
        var order: [String] = []
        var by: [String: [RuleInfo]] = [:]
        for rule in rules {
            if by[rule.pack] == nil { order.append(rule.pack) }
            by[rule.pack, default: []].append(rule)
        }
        return order.map { ($0, by[$0] ?? []) }
    }

    /// A pack's name for its heading: "docker" → "Docker".
    static func packTitle(_ pack: String) -> String {
        guard let first = pack.first else { return pack }
        return first.uppercased() + pack.dropFirst().replacingOccurrences(of: "_", with: " ")
    }

    /// "3 items", "1 item", "Off"; a rule with a problem shows the problem.
    static func countLine(_ rule: RuleInfo) -> String {
        guard rule.on else { return "Off" }
        return rule.itemCount == 1 ? "1 item" : "\(rule.itemCount) items"
    }

    /// Rules, kept items and the overrides notice again.
    func load() async {
        guard let engine = app.engine else { return }
        loads += 1
        let mine = loads
        do {
            let fresh = try await engine.rules()
            guard mine == loads else { return }
            page = fresh
            error = nil
        } catch {
            guard mine == loads else { return }
            self.error = "Cleanup rules couldn't be read."
            report("couldn't read rules", error)
        }
        let n = try? await engine.overridesNotice()
        guard mine == loads else { return }
        notice = n ?? nil
        let on = try? await engine.learningEnabled()
        guard mine == loads else { return }
        if let on { learning = on }
    }

    // MARK: - learning (stage 3b)

    /// "Learn from my choices" on or off; Suggestions follows.
    func setLearning(_ on: Bool) async {
        guard let engine = app.engine else { return }
        busy = true
        defer { busy = false }
        do {
            try await engine.setLearning(on: on)
        } catch {
            report("couldn't turn learning \(on ? "on" : "off")", error)
            app.toasts.show(Toast("Couldn't change \u{201C}Learn from my choices\u{201D}. Nothing was changed.",
                                  kind: .info, host: .settings))
            learning = (try? await engine.learningEnabled()) ?? learning
            return
        }
        learning = on
        app.rulesChanged()
    }

    /// "Reset what Grain learned…": ask first.
    func askReset() { confirmingReset = true }

    func cancelReset() { confirmingReset = false }

    /// The confirmed reset: every learned weight back to where it started.
    /// Kept items and Not now stay. Suggestions follows.
    func resetLearning() async {
        guard let engine = app.engine, confirmingReset else { return }
        confirmingReset = false
        busy = true
        defer { busy = false }
        do {
            try await engine.resetLearning()
        } catch {
            report("couldn't reset learning", error)
            app.toasts.show(Toast("Couldn't reset what Grain learned. Nothing was changed.", kind: .info,
                                  host: .settings))
            return
        }
        app.toasts.show(Toast("Grain forgot what it learned from your choices", kind: .check, host: .settings))
        app.rulesChanged()
    }

    /// Turn `rule` on or off, then read the rules again; Suggestions and
    /// Junk files follow (`AppModel.rulesChanged`).
    func setEnabled(_ rule: RuleInfo, on: Bool) async {
        guard let engine = app.engine else { return }
        busy = true
        defer { busy = false }
        do {
            try await engine.setRuleEnabled(id: rule.id, on: on)
        } catch {
            report("couldn't turn \(rule.id) \(on ? "on" : "off")", error)
            app.toasts.show(Toast("Couldn't change \(rule.title). Nothing was changed.", kind: .info, host: .settings))
            await load()
            return
        }
        await load()
        app.rulesChanged()
    }

    /// Un-keep: Grain may suggest `item` again.
    func unkeep(_ item: KeptItem) async {
        guard let engine = app.engine else { return }
        busy = true
        defer { busy = false }
        do {
            try await engine.clearOverride(key: item.key)
        } catch {
            report("couldn't un-keep \(item.key.path)", error)
            app.toasts.show(Toast("Couldn't un-keep \(item.name). Nothing was changed.", kind: .info, host: .settings))
            return
        }
        await load()
        app.rulesChanged()
    }

    /// "Protect again": a file marked "Not sensitive" is kept out again
    /// (final review I5). The engine rebuilds Suggestions in the
    /// background; Suggestions is read again now and once that rebuild is
    /// in (`suggestionsStamp` moved, or after `rebuildDeadline`).
    func protectAgain(_ item: NotSensitiveItem) async {
        guard let engine = app.engine else { return }
        busy = true
        defer { busy = false }
        let before = try? await engine.suggestionsStamp()
        do {
            try await engine.unmarkNotSensitive(key: item.key)
        } catch {
            report("couldn't protect \(item.key.path) again", error)
            app.toasts.show(Toast("Couldn't protect \(item.name) again. Nothing was changed.", kind: .info,
                                  host: .settings))
            return
        }
        await load()
        app.rulesChanged()
        followRebuild(since: before)
    }

    /// How often the engine's page stamp is read while a rebuild is
    /// pending, and how long before Suggestions is read anyway.
    @ObservationIgnored var stampPoll: Duration = .milliseconds(50)
    @ObservationIgnored var rebuildDeadline: Duration = .seconds(10)
    @ObservationIgnored private var rebuildTask: Task<Void, Never>?

    /// Suggestions follows once the engine installs the rebuilt page: a
    /// suspension with a deadline, never a wait on the main thread.
    private func followRebuild(since stamp: UInt64?) {
        rebuildTask?.cancel()
        guard let engine = app.engine else { return }
        let poll = stampPoll
        let deadline = ContinuousClock.now + rebuildDeadline
        rebuildTask = Task { [weak self] in
            if let stamp {
                while ContinuousClock.now < deadline {
                    try? await Task.sleep(for: poll)
                    guard !Task.isCancelled else { return }
                    if let now = try? await engine.suggestionsStamp(), now != stamp { break }
                }
            }
            guard !Task.isCancelled, let self else { return }
            self.app.rulesChanged()
        }
    }

    /// The line under a marked file whose mark no longer applies.
    static let notSensitiveStale = "No longer applies: the file changed or moved, so Grain judges it again"

    /// Show again: an item put off with Not now may be suggested at once
    /// (user decision D3).
    func showAgain(_ item: NotNowItem) async {
        guard let engine = app.engine else { return }
        busy = true
        defer { busy = false }
        do {
            try await engine.clearOverride(key: item.key)
        } catch {
            report("couldn't show \(item.key.path) again", error)
            app.toasts.show(Toast("Couldn't show \(item.name) again. Nothing was changed.", kind: .info, host: .settings))
            return
        }
        await load()
        app.rulesChanged()
    }

    /// "Suggested again from 30 November": when a Not now ends.
    static func backLine(_ item: NotNowItem, calendar: Calendar = .current, locale: Locale = .current) -> String {
        let f = DateFormatter()
        f.locale = locale
        f.calendar = calendar
        f.timeZone = calendar.timeZone
        f.setLocalizedDateFormatFromTemplate("dMMMM")
        return "Suggested again from \(f.string(from: Date(timeIntervalSince1970: TimeInterval(item.until))))"
    }

    /// Finder at the user rules folder, made first if it isn't there.
    func openRulesFolder(open: (URL) -> Void = { NSWorkspace.shared.open($0) }) {
        do {
            try FileManager.default.createDirectory(at: rulesFolder, withIntermediateDirectories: true)
        } catch {
            report("couldn't make \(rulesFolder.path)", error)
            app.toasts.show(Toast("Couldn't make the rules folder.", kind: .info, host: .settings))
            return
        }
        open(rulesFolder)
    }

    #if DEBUG
    /// The UI audit's rules, without an engine that lists them.
    func auditSeed(_ page: RulesPage, notice: String?, learning: Bool = true, confirmingReset: Bool = false) {
        loadsOnAppear = false
        self.page = page
        self.notice = notice
        self.learning = learning
        self.confirmingReset = confirmingReset
        error = nil
    }
    #endif

    private func report(_ what: String, _ error: any Error) {
        FileHandle.standardError.write(Data("Grain: \(what): \(error)\n".utf8))
    }
}

/// The Cleanup tab.
struct CleanupSettings: View {
    let model: CleanupSettingsModel

    static let rulesNote = "Rules you add as TOML files in the rules folder appear here after the next scan."
    static let notNowHeading = "Hidden for 30 days"
    static let learningHeading = "Smart suggestions"
    static let learnTitle = "Learn from my choices"
    static let learnText = "What you move to the Trash, keep or put back changes what Grain suggests next."
    static let resetTitle = "Reset what Grain learned"
    static let resetAsk = "Grain forgets what your choices taught it. Kept items, hidden items and files marked "
        + "not sensitive stay as they are."
    static let notSensitiveHeading = "Marked not sensitive"
    static let protectAgain = "Protect again"

    var body: some View {
        ScrollView {
            SettingsPage {
                if let notice = model.notice {
                    Label(notice, systemImage: "exclamationmark.triangle")
                        .symbolRenderingMode(.hierarchical)
                        .font(.system(size: 11))
                        .foregroundStyle(Tokens.ink2)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if let error = model.error {
                    Text(error).auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink3)
                } else if model.page == nil {
                    Text("Reading rules…").auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink2)
                }
                if model.page != nil || model.learning != nil {
                    VStack(alignment: .leading, spacing: 6) {
                        SettingsHeading(Self.learningHeading)
                        SettingsGroup {
                            learningRow
                            SettingsDivider()
                            resetRow
                        }
                    }
                }
                ForEach(model.packs, id: \.pack) { entry in
                    VStack(alignment: .leading, spacing: 6) {
                        SettingsHeading(CleanupSettingsModel.packTitle(entry.pack))
                        SettingsGroup {
                            ForEach(Array(entry.rules.enumerated()), id: \.element.id) { i, rule in
                                if i > 0 { SettingsDivider() }
                                ruleRow(rule)
                            }
                        }
                    }
                }
                if let errors = model.page?.loadErrors, !errors.isEmpty {
                    VStack(alignment: .leading, spacing: 6) {
                        SettingsHeading("Rule files Grain skipped")
                        SettingsGroup {
                            ForEach(Array(errors.enumerated()), id: \.offset) { i, line in
                                if i > 0 { SettingsDivider() }
                                Text(line).auditText(allowsTruncation: true)
                                    .font(.system(size: 11, design: .monospaced))
                                    .foregroundStyle(Tokens.ink3)
                                    .lineLimit(2)
                                    .truncationMode(.middle)
                                    .help(line)
                                    .padding(.vertical, 8)
                                    .padding(.horizontal, 14)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                            }
                        }
                    }
                }
                if model.page != nil {
                    VStack(alignment: .leading, spacing: 6) {
                        SettingsHeading("Kept items")
                        SettingsGroup {
                            let kept = model.page?.kept ?? []
                            if kept.isEmpty {
                                Text("None. Keep an item in Suggestions and Grain won't suggest it again.")
                                    .auditText()
                                    .font(.system(size: 11))
                                    .foregroundStyle(Tokens.ink3)
                                    .fixedSize(horizontal: false, vertical: true)
                                    .padding(.vertical, 10)
                                    .padding(.horizontal, 14)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                            }
                            ForEach(Array(kept.enumerated()), id: \.element.key) { i, item in
                                if i > 0 { SettingsDivider() }
                                keptRow(item)
                            }
                        }
                    }
                }
                if let marked = model.page?.notSensitive, !marked.isEmpty {
                    VStack(alignment: .leading, spacing: 6) {
                        SettingsHeading(Self.notSensitiveHeading)
                        SettingsGroup {
                            ForEach(Array(marked.enumerated()), id: \.element.key) { i, item in
                                if i > 0 { SettingsDivider() }
                                notSensitiveRow(item)
                            }
                        }
                    }
                }
                if let notNow = model.page?.notNow, !notNow.isEmpty {
                    VStack(alignment: .leading, spacing: 6) {
                        SettingsHeading(Self.notNowHeading)
                        SettingsGroup {
                            ForEach(Array(notNow.enumerated()), id: \.element.key) { i, item in
                                if i > 0 { SettingsDivider() }
                                notNowRow(item)
                            }
                        }
                    }
                }
                HStack(spacing: 10) {
                    Button { model.openRulesFolder() } label: { Text("Open rules folder").auditText() }
                    Text(Self.rulesNote).auditText()
                        .font(.system(size: 11))
                        .foregroundStyle(Tokens.ink3)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        // A scroll view has no height of its own: without this the Settings
        // window shrinks to its minimum and the page is cut off.
        .frame(minHeight: SettingsLayout.scrollingPageHeight)
        .task { if model.loadsOnAppear { await model.load() } }
    }

    private var learningRow: some View {
        HStack(alignment: .center, spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(Self.learnTitle).auditText()
                    .font(.system(size: 13))
                    .foregroundStyle(Tokens.ink)
                Text(Self.learnText).auditText()
                    .font(.system(size: 11))
                    .foregroundStyle(Tokens.ink3)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 0)
            Toggle("", isOn: Binding(get: { model.learning ?? true },
                                     set: { on in Task { await model.setLearning(on) } }))
                .labelsHidden()
                .toggleStyle(.switch)
                .controlSize(.small)
                .disabled(model.busy || model.learning == nil)
                .accessibilityLabel(Self.learnTitle)
        }
        .padding(.vertical, 8)
        .padding(.horizontal, 14)
    }

    @ViewBuilder private var resetRow: some View {
        if model.confirmingReset {
            VStack(alignment: .leading, spacing: 8) {
                Text(Self.resetAsk).auditText()
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink2)
                    .fixedSize(horizontal: false, vertical: true)
                HStack(spacing: 8) {
                    Spacer(minLength: 0)
                    Button { model.cancelReset() } label: { Text("Cancel").auditText() }
                        .controlSize(.small)
                        .keyboardShortcut(.cancelAction)
                    Button(role: .destructive) { Task { await model.resetLearning() } } label: {
                        Text("Reset").auditText()
                    }
                    .controlSize(.small)
                    .disabled(model.busy)
                }
            }
            .padding(.vertical, 8)
            .padding(.horizontal, 14)
        } else {
            HStack(spacing: 12) {
                Text(Self.resetTitle).auditText()
                    .font(.system(size: 13))
                    .foregroundStyle(Tokens.ink)
                Spacer(minLength: 0)
                Button { model.askReset() } label: { Text("Reset…").auditText() }
                    .controlSize(.small)
                    .disabled(model.busy)
                    .accessibilityLabel(Self.resetTitle)
            }
            .padding(.vertical, 8)
            .padding(.horizontal, 14)
        }
    }

    private func ruleRow(_ rule: RuleInfo) -> some View {
        HStack(alignment: .center, spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(rule.title).auditText(allowsTruncation: true)
                    .font(.system(size: 13))
                    .foregroundStyle(rule.on ? Tokens.ink : Tokens.ink2)
                    .lineLimit(1)
                if let problem = rule.problem, rule.on {
                    Text(problem).auditText()
                        .font(.system(size: 11))
                        .foregroundStyle(Tokens.ink3)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer(minLength: 0)
            if rule.problem == nil || !rule.on {
                Text(CleanupSettingsModel.countLine(rule)).auditText()
                    .font(.system(size: 11))
                    .monospacedDigit()
                    .foregroundStyle(Tokens.ink3)
                    .fixedSize()
            }
            Toggle("", isOn: Binding(get: { rule.on },
                                     set: { on in Task { await model.setEnabled(rule, on: on) } }))
                .labelsHidden()
                .toggleStyle(.switch)
                .controlSize(.small)
                .disabled(model.busy)
                .accessibilityLabel(rule.title)
        }
        .padding(.vertical, 8)
        .padding(.horizontal, 14)
    }

    private func notNowRow(_ item: NotNowItem) -> some View {
        HStack(spacing: 10) {
            VStack(alignment: .leading, spacing: 1) {
                Text(item.name).auditText(allowsTruncation: true)
                    .font(.system(size: 13))
                    .foregroundStyle(Tokens.ink)
                    .lineLimit(1)
                Text(item.key.path).auditText(allowsTruncation: true)
                    .font(.system(size: 11, design: .monospaced))
                    .foregroundStyle(Tokens.ink3)
                    .lineLimit(1)
                    .truncationMode(.head)
                    .help(item.key.path)
                Text(CleanupSettingsModel.backLine(item)).auditText()
                    .font(.system(size: 11))
                    .foregroundStyle(Tokens.ink3)
            }
            Spacer(minLength: 0)
            Button { Task { await model.showAgain(item) } } label: { Text("Show again").auditText() }
                .controlSize(.small)
                .disabled(model.busy)
                .help("Grain may suggest it again now")
                .accessibilityLabel("Show \(item.name) again")
        }
        .padding(.vertical, 8)
        .padding(.horizontal, 14)
    }

    private func notSensitiveRow(_ item: NotSensitiveItem) -> some View {
        HStack(spacing: 10) {
            VStack(alignment: .leading, spacing: 1) {
                Text(item.name).auditText(allowsTruncation: true)
                    .font(.system(size: 13))
                    .foregroundStyle(Tokens.ink)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Text(item.key.path).auditText(allowsTruncation: true)
                    .font(.system(size: 11, design: .monospaced))
                    .foregroundStyle(Tokens.ink3)
                    .lineLimit(1)
                    .truncationMode(.head)
                    .help(item.key.path)
                if !item.current {
                    Text(CleanupSettingsModel.notSensitiveStale).auditText()
                        .font(.system(size: 11))
                        .foregroundStyle(Tokens.ink3)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer(minLength: 0)
            Button { Task { await model.protectAgain(item) } } label: { Text(Self.protectAgain).auditText() }
                .controlSize(.small)
                .disabled(model.busy)
                .help("Keep it out of suggestions again, as it looks personal")
                .accessibilityLabel("Protect \(item.name) again")
        }
        .padding(.vertical, 8)
        .padding(.horizontal, 14)
    }

    private func keptRow(_ item: KeptItem) -> some View {
        HStack(spacing: 10) {
            VStack(alignment: .leading, spacing: 1) {
                Text(item.name).auditText(allowsTruncation: true)
                    .font(.system(size: 13))
                    .foregroundStyle(Tokens.ink)
                    .lineLimit(1)
                Text(item.key.path).auditText(allowsTruncation: true)
                    .font(.system(size: 11, design: .monospaced))
                    .foregroundStyle(Tokens.ink3)
                    .lineLimit(1)
                    .truncationMode(.head)
                    .help(item.key.path)
            }
            Spacer(minLength: 0)
            Button { Task { await model.unkeep(item) } } label: { Text("Un-keep").auditText() }
                .controlSize(.small)
                .disabled(model.busy)
                .help("Grain may suggest it again")
        }
        .padding(.vertical, 8)
        .padding(.horizontal, 14)
    }
}

/// A group's heading above its box: 11 pt semibold `ink3`.
struct SettingsHeading: View {
    let title: String

    init(_ title: String) { self.title = title }

    var body: some View {
        Text(title).auditText()
            .font(.system(size: 11, weight: .semibold))
            .foregroundStyle(Tokens.ink3)
            .padding(.leading, 2)
    }
}
