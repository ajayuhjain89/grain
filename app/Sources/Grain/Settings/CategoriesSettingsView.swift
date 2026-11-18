import AppKit
import Observation
import SwiftUI
@preconcurrency import GrainFFI

/// Settings › Categories (stage 3c spec §B5): your rules, with the add or
/// edit form and its live preview; what's still in Other, each folder and
/// extension with "Put in…"; and the 17 built-in categories for
/// reference. A rule changes only where bytes are shown; every safety,
/// junk and suggestion decision keeps the built-in category (the engine's
/// part).
@MainActor
@Observable
final class CategoriesSettingsModel {
    /// Your rules, in list order (the engine's, with what each moves).
    private(set) var rules: [CategoryRuleRec] = []
    /// The categories a rule may show files in, in category order.
    private(set) var targets: [GrainCategory] = []
    /// A broken rules file set aside, or sub-groups left out; shown above
    /// the list (`category_rules().notice`).
    private(set) var notice: String?
    /// "What's still in Other"; `nil` until read, or with nothing loaded.
    private(set) var report: OtherReportRec?
    /// The draft's live preview, once the engine answered.
    private(set) var preview: RulePreviewRec?
    /// The rule `preview` is for.
    private(set) var previewed: CategoryRuleRec?
    /// Why the rules couldn't be read or saved, shown inline.
    private(set) var error: String?
    /// A save is on its way to the engine.
    private(set) var busy = false
    /// The rules have been read once.
    private(set) var loaded = false
    /// The rule being added (empty id) or edited; `nil`: no form.
    var draft: CategoryRuleRec?

    /// How long typing must pause before the preview is asked for.
    /// 70 ms plus the engine's preview (~136 ms on a 2.8M-node disk) keeps
    /// it near spec §B5's ~200 ms.
    @ObservationIgnored var debounce: Duration = .milliseconds(70)
    /// Off: the tab shows what was seeded (the UI audit).
    @ObservationIgnored var loadsOnAppear = true
    @ObservationIgnored let app: AppModel
    @ObservationIgnored private var previewTask: Task<Void, Never>?
    @ObservationIgnored private var loads = 0

    init(app: AppModel) {
        self.app = app
    }

    /// Categories no rule can move files into (spec §B2), never offered
    /// even if a page lists one.
    static let unmovable: Set<GrainCategory> = [.macOS, .systemInternals, .otherAccounts, .unattributed]

    /// "Put in…": the targets but Other (it moves files out of Other).
    var putInChoices: [GrainCategory] { targets.filter { $0 != .other } }

    /// Whether the form edits a rule already in the list.
    var editing: Bool { !(draft?.id.isEmpty ?? true) }

    // MARK: - reading

    /// The rules, the notice and the Other report again.
    func load() async {
        guard let engine = app.engine else { return }
        loads += 1
        let mine = loads
        do {
            let page = try await engine.categoryRules()
            guard mine == loads else { return }
            apply(page)
            error = nil
        } catch {
            guard mine == loads else { return }
            self.error = "Your category rules couldn't be read."
            report("couldn't read the category rules", error)
        }
        loaded = true
        await loadReport()
    }

    private func loadReport() async {
        guard let engine = app.engine else { return }
        let mine = loads
        // Nothing loaded yet answers NotFound: no report until a scan.
        let fresh = try? await engine.otherReport()
        guard mine == loads else { return }
        report = fresh
    }

    private func apply(_ page: CategoryRulesPage) {
        rules = page.rules
        notice = page.notice
        targets = page.targets.compactMap { GrainCategory(rawValue: $0) }.filter { !Self.unmovable.contains($0) }
    }

    // MARK: - the form

    /// "+": a new Folder is rule into the first target (Documents when
    /// allowed).
    func add() {
        let target = targets.contains(.documents) ? GrainCategory.documents : (targets.first ?? .documents)
        draft = CategoryRuleRec(id: "", kind: .folderIs, value: "", target: target.rawValue, subgroup: nil, moves: 0)
        preview = nil
        previewed = nil
    }

    /// Edit `rule` in the form.
    func edit(_ rule: CategoryRuleRec) {
        draft = rule
        preview = nil
        previewed = nil
        previewDraft(rule)
    }

    /// Close the form without saving.
    func cancelDraft() {
        previewTask?.cancel()
        draft = nil
        preview = nil
        previewed = nil
    }

    /// Change the draft (a form field) and ask for its preview again.
    func updateDraft(_ change: (inout CategoryRuleRec) -> Void) {
        guard var d = draft else { return }
        change(&d)
        draft = d
        previewDraft(d)
    }

    /// The draft's preview, `debounce` after the last call: earlier calls
    /// are dropped, and a superseded engine call (`CancellationError`) is
    /// ignored. An empty value clears it at once without asking.
    func previewDraft(_ rule: CategoryRuleRec) {
        previewTask?.cancel()
        guard !rule.value.trimmingCharacters(in: .whitespaces).isEmpty, let engine = app.engine else {
            preview = nil
            previewed = nil
            return
        }
        let wait = debounce
        previewTask = Task { [weak self] in
            do {
                try await Task.sleep(for: wait)
                let p = try await engine.previewRule(rule: rule)
                guard !Task.isCancelled, let self else { return }
                self.preview = p
                self.previewed = rule
            } catch is CancellationError {
                // Typing went on: a newer preview answers.
            } catch {
                guard !Task.isCancelled, let self else { return }
                self.preview = nil
                self.previewed = nil
            }
        }
    }

    /// Save the draft: in place of the rule it edits, else last.
    func commitDraft() async {
        guard var d = draft else { return }
        d.value = d.value.trimmingCharacters(in: .whitespaces)
        let sub = d.subgroup?.trimmingCharacters(in: .whitespaces) ?? ""
        d.subgroup = sub.isEmpty ? nil : sub
        guard !d.value.isEmpty else { return }
        var list = rules
        if let i = list.firstIndex(where: { !d.id.isEmpty && $0.id == d.id }) {
            list[i] = d
        } else {
            list.append(d)
        }
        if await save(list) { cancelDraft() }
    }

    // MARK: - saving

    /// Save the whole list; the map, sidebar, lists and search follow
    /// (`AppModel.categoriesChanged`), and Other is read again. A refusal
    /// changes nothing. True when saved.
    @discardableResult
    func save(_ rules: [CategoryRuleRec]) async -> Bool {
        guard let engine = app.engine else { return false }
        busy = true
        defer { busy = false }
        loads += 1
        // A plain value (strings and numbers) the engine's queue only reads.
        nonisolated(unsafe) let asked = rules
        do {
            let page = try await engine.setCategoryRules(rules: asked)
            apply(page)
            error = nil
        } catch {
            report("couldn't save the category rules", error)
            self.error = "Couldn't save your rules. Nothing was changed."
            app.toasts.show(Toast("Couldn't save your category rules. Nothing was changed.", kind: .info,
                                  host: .settings))
            return false
        }
        await app.categoriesChanged()
        await loadReport()
        return true
    }

    /// "−": remove `rule`.
    func remove(_ rule: CategoryRuleRec) async {
        if draft?.id == rule.id, !rule.id.isEmpty { cancelDraft() }
        await save(rules.filter { $0.id != rule.id })
    }

    /// Drag to reorder: the rule `id` moves to where `before` is (last
    /// when `before` is nil).
    func move(_ id: String, before: String?) async {
        // A drop while a save runs would build on the rules before it and
        // undo it: ignored until the save is done.
        guard !busy, id != before, let from = rules.firstIndex(where: { $0.id == id }) else { return }
        var list = rules
        let rule = list.remove(at: from)
        let to = before.flatMap { b in list.firstIndex { $0.id == b } } ?? list.count
        list.insert(rule, at: to)
        guard list.map(\.id) != rules.map(\.id) else { return }
        await save(list)
    }

    /// "Put in…" on a folder in Other: a *Folder is* rule for it.
    func putIn(folder: OtherFolder, category: GrainCategory) async {
        guard !busy else { return }
        await save(rules + [CategoryRuleRec(id: "", kind: .folderIs, value: folder.path, target: category.rawValue,
                                            subgroup: nil, moves: 0)])
    }

    /// "Put in…" on an extension in Other: an *Extension is* rule for it.
    func putIn(ext: OtherExt, category: GrainCategory) async {
        await save(rules + [CategoryRuleRec(id: "", kind: .extensionIs, value: ext.ext, target: category.rawValue,
                                            subgroup: nil, moves: 0)])
    }

    // MARK: - text

    /// The rule kinds' names (Copy list).
    static func kindTitle(_ kind: RuleKindRec) -> String {
        switch kind {
        case .folderIs: "Folder is"
        case .extensionIs: "Extension is"
        case .nameContains: "Name contains"
        }
    }

    /// The value field's placeholder.
    static func placeholder(_ kind: RuleKindRec) -> String {
        switch kind {
        case .folderIs: "~/Work/Renders"
        case .extensionIs: "mov, mp4"
        case .nameContains: "Course"
        }
    }

    /// "Videos › Renders", or "Videos" without a sub-group.
    static func destination(_ rule: CategoryRuleRec) -> String {
        let name = GrainCategory(rawValue: rule.target)?.label ?? "Category \(rule.target)"
        guard let sub = rule.subgroup, !sub.isEmpty else { return name }
        return "\(name) › \(sub)"
    }

    /// The draft's preview as a line, `nil` before one arrived.
    var previewLine: String? {
        guard let preview, let previewed else { return nil }
        return Self.previewLine(preview, target: previewed.target, binary: app.settings.binary)
    }

    /// "Moves 12 GB · 3,210 files — 11.9 GB from Other, 500 MB from
    /// Documents": the target's own bytes are in `bytes` but not listed
    /// as a source.
    static func previewLine(_ p: RulePreviewRec, target: UInt8, binary: Bool) -> String {
        let files = p.files == 1 ? "1 file" : "\(p.files.formatted()) files"
        let head = "Moves \(ByteFormat.string(p.bytes, binary: binary)) · \(files)"
        let from = p.from.filter { $0.category != target && $0.bytes > 0 }.map {
            "\(ByteFormat.string($0.bytes, binary: binary)) from \(GrainCategory(rawValue: $0.category)?.label ?? "?")"
        }
        return from.isEmpty ? head : "\(head) — \(from.joined(separator: ", "))"
    }

    /// "Other: 2.1 % · 18 GB": Other's share of used space.
    static func shareLine(_ r: OtherReportRec, binary: Bool) -> String {
        // Tenths, rounded half up, with a point like `ByteFormat`'s sizes.
        let tenths = r.usedBytes == 0 ? 0 : UInt64((Double(r.otherBytes) / Double(r.usedBytes) * 1000).rounded())
        let percent = "\(tenths / 10).\(tenths % 10)"
        return "Other: \(percent) % · \(ByteFormat.string(r.otherBytes, binary: binary))"
    }

    #if DEBUG
    /// The UI audit's tab, without an engine that lists rules.
    func auditSeed(rules: [CategoryRuleRec], targets: [GrainCategory], notice: String?, report: OtherReportRec?,
                   draft: CategoryRuleRec? = nil, preview: RulePreviewRec? = nil) {
        loadsOnAppear = false
        self.rules = rules
        self.targets = targets
        self.notice = notice
        self.report = report
        self.draft = draft
        self.preview = preview
        previewed = preview == nil ? nil : draft
        loaded = true
        error = nil
    }
    #endif

    private func report(_ what: String, _ error: any Error) {
        FileHandle.standardError.write(Data("Grain: \(what): \(error)\n".utf8))
    }
}

/// The Categories tab.
struct CategoriesSettings: View {
    let model: CategoriesSettingsModel
    @Environment(\.colorScheme) private var colorScheme

    static let rulesHeading = "Your rules"
    static let otherHeading = "What's still in Other"
    static let builtInHeading = "Built-in categories"
    static let putIn = "Put in…"
    static let noRules = "None yet. A rule shows files in the category you choose, here and on the map. "
        + "Safety and cleanup suggestions don't change."
    static let noReport = "Grain lists what's in Other after a scan."

    private var theme: ThemeID { colorScheme == .dark ? .dark : .light }
    private var binary: Bool { model.app.settings.binary }

    var body: some View {
        ScrollView {
            SettingsPage {
                if let notice = model.notice {
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Image(systemName: "exclamationmark.triangle")
                            .symbolRenderingMode(.hierarchical)
                        Text(notice).auditText()
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    .font(.system(size: 11))
                    .foregroundStyle(Tokens.ink2)
                }
                if let error = model.error {
                    Text(error).auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink3)
                        .fixedSize(horizontal: false, vertical: true)
                } else if !model.loaded {
                    Text("Reading rules…").auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink2)
                }
                rulesSection
                otherSection
                builtInSection
            }
        }
        // A scroll view has no height of its own: without this the Settings
        // window shrinks to its minimum and the page is cut off.
        .frame(minHeight: SettingsLayout.scrollingPageHeight)
        .task { if model.loadsOnAppear { await model.load() } }
    }

    // MARK: - your rules

    private var rulesSection: some View {
        VStack(alignment: .leading, spacing: 6) {
            SettingsHeading(Self.rulesHeading)
            SettingsGroup {
                if model.rules.isEmpty && model.draft == nil {
                    Text(Self.noRules).auditText()
                        .font(.system(size: 11))
                        .foregroundStyle(Tokens.ink3)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.vertical, 10)
                        .padding(.horizontal, 14)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                ForEach(Array(model.rules.enumerated()), id: \.element.id) { i, rule in
                    if i > 0 { SettingsDivider() }
                    if model.editing && model.draft?.id == rule.id {
                        RuleForm(model: model, theme: theme)
                    } else {
                        ruleRow(rule, index: i)
                    }
                }
                if model.draft != nil && !model.editing {
                    if !model.rules.isEmpty { SettingsDivider() }
                    RuleForm(model: model, theme: theme)
                }
                SettingsDivider()
                HStack(spacing: 8) {
                    Button { model.add() } label: {
                        Label { Text("Add rule").auditText() } icon: { Image(systemName: "plus") }
                    }
                    .controlSize(.small)
                    .disabled(model.busy || model.draft != nil || model.targets.isEmpty)
                    Spacer(minLength: 0)
                    if model.rules.count > 1 {
                        Text("Drag to reorder. The deepest folder wins, then names, then extensions.").auditText()
                            .font(.system(size: 11))
                            .foregroundStyle(Tokens.ink3)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .padding(.vertical, 8)
                .padding(.horizontal, 14)
                .dropDestination(for: String.self) { ids, _ in
                    guard let id = ids.first else { return false }
                    Task { await model.move(id, before: nil) }
                    return true
                }
            }
        }
    }

    private func ruleRow(_ rule: CategoryRuleRec, index: Int) -> some View {
        HStack(alignment: .center, spacing: 10) {
            Image(systemName: "line.3.horizontal")
                .font(.system(size: 11))
                .foregroundStyle(Tokens.ink3)
                .help("Drag to reorder")
            VStack(alignment: .leading, spacing: 2) {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text(CategoriesSettingsModel.kindTitle(rule.kind)).auditText()
                        .font(.system(size: 11))
                        .foregroundStyle(Tokens.ink3)
                        .fixedSize()
                    Text(rule.value).auditText(allowsTruncation: true)
                        .font(.system(size: 12, design: .monospaced))
                        .foregroundStyle(Tokens.ink)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .help(rule.value)
                }
                HStack(spacing: 5) {
                    CategoryDot(category: GrainCategory(rawValue: rule.target), theme: theme)
                    Text(CategoriesSettingsModel.destination(rule)).auditText(allowsTruncation: true)
                        .font(.system(size: 11))
                        .foregroundStyle(Tokens.ink2)
                        .lineLimit(1)
                        .help(CategoriesSettingsModel.destination(rule))
                }
            }
            Spacer(minLength: 0)
            Text(ByteFormat.string(rule.moves, binary: binary)).auditText()
                .font(.system(size: 11))
                .monospacedDigit()
                .foregroundStyle(Tokens.ink3)
                .fixedSize()
                .help("What this rule moves now")
            Button { Task { await model.remove(rule) } } label: {
                Image(systemName: "minus").frame(width: 16, height: 16)
            }
            .buttonStyle(.borderless)
            .disabled(model.busy)
            .accessibilityLabel("Remove the rule \(CategoriesSettingsModel.kindTitle(rule.kind)) \(rule.value)")
        }
        .padding(.vertical, 8)
        .padding(.horizontal, 14)
        .contentShape(Rectangle())
        .onTapGesture { if model.draft == nil { model.edit(rule) } }
        .draggable(rule.id)
        .dropDestination(for: String.self) { ids, _ in
            guard let id = ids.first else { return false }
            Task { await model.move(id, before: rule.id) }
            return true
        }
        .accessibilityElement(children: .combine)
        .accessibilityAction(named: "Edit") { if model.draft == nil { model.edit(rule) } }
        .accessibilityAction(named: "Move up") {
            guard index > 0 else { return }
            let before = model.rules[index - 1].id
            Task { await model.move(rule.id, before: before) }
        }
        .accessibilityAction(named: "Move down") {
            guard index + 1 < model.rules.count else { return }
            let before = index + 2 < model.rules.count ? model.rules[index + 2].id : nil
            Task { await model.move(rule.id, before: before) }
        }
    }

    // MARK: - what's still in Other

    @ViewBuilder private var otherSection: some View {
        if model.loaded {
            VStack(alignment: .leading, spacing: 6) {
                SettingsHeading(Self.otherHeading)
                SettingsGroup {
                    if let report = model.report {
                        Text(CategoriesSettingsModel.shareLine(report, binary: binary)).auditText()
                            .font(.system(size: 13))
                            .monospacedDigit()
                            .foregroundStyle(Tokens.ink)
                            .padding(.vertical, 10)
                            .padding(.horizontal, 14)
                            .frame(maxWidth: .infinity, alignment: .leading)
                        ForEach(report.folders, id: \.path) { folder in
                            SettingsDivider()
                            otherRow(Text(folder.path), mono: true, help: folder.path, bytes: folder.bytes) { c in
                                await model.putIn(folder: folder, category: c)
                            }
                        }
                        ForEach(report.extensions, id: \.ext) { ext in
                            SettingsDivider()
                            otherRow(Text(".\(ext.ext)"), mono: true, help: ".\(ext.ext) files",
                                     bytes: ext.bytes) { c in
                                await model.putIn(ext: ext, category: c)
                            }
                        }
                    } else {
                        Text(Self.noReport).auditText()
                            .font(.system(size: 11))
                            .foregroundStyle(Tokens.ink3)
                            .padding(.vertical, 10)
                            .padding(.horizontal, 14)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            }
        }
    }

    private func otherRow(_ name: Text, mono: Bool, help: String, bytes: UInt64,
                          put: @escaping @MainActor (GrainCategory) async -> Void) -> some View {
        HStack(spacing: 10) {
            name.auditText(allowsTruncation: true)
                .font(.system(size: 11, design: mono ? .monospaced : .default))
                .foregroundStyle(Tokens.ink2)
                .lineLimit(1)
                .truncationMode(.head)
                .help(help)
            Spacer(minLength: 0)
            Text(ByteFormat.string(bytes, binary: binary)).auditText()
                .font(.system(size: 11))
                .monospacedDigit()
                .foregroundStyle(Tokens.ink3)
                .fixedSize()
            Menu {
                ForEach(model.putInChoices, id: \.self) { c in
                    Button(c.label) { Task { await put(c) } }
                }
            } label: {
                Text(Self.putIn).auditText()
            }
            .menuStyle(.borderlessButton)
            .fixedSize()
            .disabled(model.busy || model.putInChoices.isEmpty)
            .help("Show these files in another category")
            .accessibilityLabel("Put \(help) in a category")
        }
        .padding(.vertical, 7)
        .padding(.horizontal, 14)
    }

    // MARK: - built-in categories

    private var builtInSection: some View {
        VStack(alignment: .leading, spacing: 6) {
            SettingsHeading(Self.builtInHeading)
            SettingsGroup {
                LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 8, alignment: .leading), count: 3),
                          alignment: .leading, spacing: 8) {
                    ForEach(GrainCategory.allCases, id: \.self) { c in
                        HStack(spacing: 7) {
                            RoundedRectangle(cornerRadius: 3)
                                .fill(Color(nsColor: Palette.fill(c, tone: Self.swatchTone(c), theme: theme).nsColor))
                                .frame(width: 12, height: 12)
                            Text(c.label).auditText()
                                .font(.system(size: 12))
                                .foregroundStyle(Tokens.ink)
                                .lineLimit(1)
                                .fixedSize()
                        }
                        .accessibilityElement(children: .combine)
                    }
                }
                .padding(.vertical, 10)
                .padding(.horizontal, 14)
            }
        }
    }

    /// The mockup's swatch: tone 0, the greys of Other, Other accounts and
    /// Unattributed at tone 2.
    static func swatchTone(_ c: GrainCategory) -> Int {
        [.other, .otherAccounts, .unattributed].contains(c) ? 2 : 0
    }
}

/// A category's colour dot (the mid tone).
struct CategoryDot: View {
    let category: GrainCategory?
    let theme: ThemeID

    var body: some View {
        Circle()
            .fill(category.map { Color(nsColor: Palette.barFill($0, theme: theme).nsColor) } ?? Tokens.ink3)
            .frame(width: 8, height: 8)
            .accessibilityHidden(true)
    }
}

/// The add or edit form: kind, value, category and sub-group, the live
/// preview line, Cancel and Save.
private struct RuleForm: View {
    let model: CategoriesSettingsModel
    let theme: ThemeID

    var body: some View {
        let d = model.draft ?? CategoryRuleRec(id: "", kind: .folderIs, value: "", target: 11, subgroup: nil, moves: 0)
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Picker("", selection: Binding(get: { d.kind }, set: { k in model.updateDraft { $0.kind = k } })) {
                    ForEach([RuleKindRec.folderIs, .extensionIs, .nameContains], id: \.self) { k in
                        Text(CategoriesSettingsModel.kindTitle(k)).tag(k)
                    }
                }
                .labelsHidden()
                .fixedSize()
                .accessibilityLabel("Rule kind")
                TextField(CategoriesSettingsModel.placeholder(d.kind),
                          text: Binding(get: { d.value }, set: { v in model.updateDraft { $0.value = v } }))
                    .textFieldStyle(.roundedBorder)
                    .font(.system(size: 12, design: d.kind == .folderIs ? .monospaced : .default))
                    .accessibilityLabel(CategoriesSettingsModel.kindTitle(d.kind))
                if d.kind == .folderIs {
                    Button { chooseFolder() } label: { Text("Choose…").auditText() }
                        .controlSize(.small)
                }
            }
            HStack(spacing: 8) {
                Text("Show in").auditText()
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink2)
                    .fixedSize()
                CategoryDot(category: GrainCategory(rawValue: d.target), theme: theme)
                Picker("", selection: Binding(get: { d.target }, set: { t in model.updateDraft { $0.target = t } })) {
                    ForEach(model.targets, id: \.self) { c in
                        Text(c.label).tag(c.rawValue)
                    }
                }
                .labelsHidden()
                .fixedSize()
                .accessibilityLabel("Category")
                TextField("Sub-group (optional)",
                          text: Binding(get: { d.subgroup ?? "" },
                                        set: { s in model.updateDraft { $0.subgroup = s.isEmpty ? nil : s } }))
                    .textFieldStyle(.roundedBorder)
                    .font(.system(size: 12))
                    .accessibilityLabel("Sub-group")
            }
            Text(model.previewLine ?? " ").auditText()
                .font(.system(size: 11))
                .monospacedDigit()
                .foregroundStyle(Tokens.ink2)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityHidden(model.previewLine == nil)
            HStack(spacing: 8) {
                Spacer(minLength: 0)
                Button { model.cancelDraft() } label: { Text("Cancel").auditText() }
                    .controlSize(.small)
                    .keyboardShortcut(.cancelAction)
                Button { Task { await model.commitDraft() } } label: {
                    Text(model.editing ? "Save" : "Add").auditText()
                }
                .controlSize(.small)
                .keyboardShortcut(.defaultAction)
                .disabled(model.busy || d.value.trimmingCharacters(in: .whitespaces).isEmpty)
            }
        }
        .padding(.vertical, 10)
        .padding(.horizontal, 14)
    }

    private func chooseFolder() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = false
        panel.prompt = "Choose"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        let path = url.path(percentEncoded: false)
        model.updateDraft { $0.value = path }
    }
}
