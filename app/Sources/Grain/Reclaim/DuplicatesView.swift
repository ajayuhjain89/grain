import AppKit
import SwiftUI
@preconcurrency import GrainFFI

/// Free up space › Duplicates (spec §A6, mockup `drawDupes`): the header
/// with the Duplicates total and the strategy menu, the groups on the left
/// in sections (Files, Folders, Similar projects, Clones), the selected
/// group's copies on the right ("Keeps" on the keeper, tick boxes on the
/// rest; a click on a row keeps that copy instead), the footer with what
/// is ticked and "Move N copies to Trash", and the inspector. The
/// confirmation of a big trash and the toasts show over it.
struct DuplicatesScreen: View {
    let model: DuplicatesModel
    var windowWidth: CGFloat = 1280
    @State private var commandsOwner: UUID?
    @State private var overlayShown = false

    private var app: AppModel { model.app }

    static let actions: Set<AppAction> = [.escape]

    var body: some View {
        let placement = InspectorPlacement(windowWidth: windowWidth)
        HStack(spacing: 0) {
            DuplicatesList(model: model)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                .overlay(alignment: .trailing) {
                    if case .overlay = placement, overlayShown {
                        panel(placement)
                            .transition(.move(edge: .trailing).combined(with: .opacity))
                    }
                }
                .overlay(alignment: .topTrailing) {
                    if case .overlay = placement {
                        InspectorToggle(isOn: $overlayShown)
                            .help("Inspector (⌥⌘I)")
                            .padding(.top, 10)
                            .padding(.trailing, 12)
                    }
                }
                .animation(Motion.reduceMotion ? Motion.reduced : .spring(duration: 0.3), value: overlayShown)
            if case .docked = placement { panel(placement) }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(ReclaimStyle.page)
        .overlay {
            if let trash = app.trash, let ask = trash.confirmation {
                ConfirmSheet(confirmation: ask, progress: trash.progress) { trash.answer($0) }
                    .transition(.opacity)
            }
        }
        .animation(Motion.reduceMotion ? Motion.reduced : Motion.snap, value: app.trash?.confirmation)
        .toasts(app.toasts)
        .background(WindowKeyMonitor { handleKey($0) })
        .onAppear {
            commandsOwner = app.commands.attach({ action in
                if action == .inspector { overlayShown.toggle() } else { perform(action) }
            }, actions: Self.actions.union([.inspector]))
            // Opened before the app started it (previews, the audit).
            if model.page == nil { Task { await model.reload() } }
        }
        .onDisappear { app.commands.detach(commandsOwner) }
    }

    private func panel(_ placement: InspectorPlacement) -> some View {
        InspectorPanel(placement: placement, surface: ReclaimStyle.page) {
            DuplicatesInspector(model: model, binary: app.settings.binary)
        }
    }

    /// Esc closes the confirmation (or stops its trash).
    @discardableResult
    private func perform(_ action: AppAction) -> Bool {
        guard action == .escape, let trash = app.trash, trash.confirmation != nil else { return false }
        trash.answer(false)
        return true
    }

    private func handleKey(_ event: NSEvent) -> Bool {
        let modified = !event.modifierFlags.intersection([.command, .option, .control, .shift]).isEmpty
        let editing = event.window?.firstResponder is NSText
        guard KeyRoute.window(KeyRoute.key(event), modified: modified, editingText: editing) == .escape else {
            return false
        }
        return perform(.escape)
    }
}

/// The screen's main column: header, the two panes and the footer, or the
/// placeholders, or the empty state.
struct DuplicatesList: View {
    let model: DuplicatesModel

    /// The narrowest the header is ever laid out: the panes' own narrowest
    /// (the 330 pt groups and about 305 pt of copies) less the header's
    /// side padding. AppKit asks the window's content for its minimum size
    /// with a zero width; a header laid out that narrow wraps a word per
    /// line ("of 1.2 GB on disk · …" alone made ~600 pt), and as it is
    /// `fixedSize` that height became the window's minimum: on the real
    /// disk ~1,100 pt, so the 800 pt window overflowed at both ends and
    /// the footer fell below it.
    static let headerMinWidth: CGFloat = 540

    private var binary: Bool { model.app.settings.binary }
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            switch model.state {
            case .loading:
                VStack(alignment: .leading, spacing: 0) {
                    PlaceholderHeader()
                        .padding(.bottom, 10)
                    statusLines
                    PlaceholderRows(style: .suggestion, label: model.checkingLine ?? DuplicatesText.checking(0))
                }
                .padding(EdgeInsets(top: 16, leading: 44, bottom: 0, trailing: 44))
                .frame(maxWidth: PageLayout.maxWidth, alignment: .leading)
                .transition(.opacity)
                Spacer(minLength: 0)
            case .empty, .failed:
                empty
            case .ready:
                header
                    .frame(minWidth: Self.headerMinWidth, alignment: .leading)
                    .padding(EdgeInsets(top: 16, leading: 44, bottom: 12, trailing: 44))
                    .fixedSize(horizontal: false, vertical: true)
                // The panes give way to the header and the footer: the
                // footer (the screen's one action) is pinned to the bottom
                // however tall the header grows, down to the smallest
                // window (620 pt). The footer sits below the panes, not in
                // their bottom safe-area inset: there the lists' scroll
                // views ran on under it, and the copies' scroll area was
                // what accessibility found at "Move N copies to Trash"
                // (System Events' clicks landed on the list, not the
                // button).
                HStack(spacing: 0) {
                    DupeGroupList(model: model)
                        .frame(width: 330)
                    Rectangle().fill(Tokens.line).frame(width: 0.5)
                    DupeCopiesPane(model: model)
                        .frame(maxWidth: .infinity)
                }
                .frame(minHeight: 0, maxHeight: .infinity)
                .clipShape(RoundedRectangle(cornerRadius: ReclaimStyle.wellRadius, style: .continuous))
                .well()
                .padding(.horizontal, 44)
                .padding(.bottom, 4)
                .layoutPriority(-1)
                footer
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .animation(Motion.Rows.animation, value: String(describing: model.state))
    }

    private var header: some View {
        let page = model.reclaim.page
        let all = model.page?.totals ?? TotalsRec(onDisk: 0, reclaimable: 0, shared: 0)
        let numbers = ReclaimNumbers(totals: all, purgeable: page?.purgeable ?? 0, inTrash: page?.inTrash ?? 0,
                                     binary: binary)
        // One figure everywhere: the hero leads with what the ticked copies
        // free, the footer's number; every removable copy (the sidebar's
        // value) is the second pill and the ring's whole.
        let ticked = model.frees.reclaimable
        return ReclaimHero(shares: [HeroShare(bytes: ticked, safety: .review)], total: all.reclaimable,
                           label: JunkList.heroLabel, headline: ByteFormat.string(ticked, binary: binary)) {
            KeyChip(dot: AnyShapeStyle(SafetyTint.color(.review, scheme)), title: Self.tickedKey,
                    value: ByteFormat.string(ticked, binary: binary))
            KeyChip(dot: AnyShapeStyle(Tokens.line2), title: Self.allKey(model.groups.count),
                    value: ByteFormat.string(all.reclaimable, binary: binary))
        } side: {
            VStack(alignment: .trailing, spacing: 6) {
                inlineStatus
                strategyMenu
            }
        }
        .help(numbers.sharedHelp ?? "")
        .frame(maxWidth: PageLayout.maxWidth, alignment: .leading)
        #if DEBUG
        .background {
            GeometryReader { geo in
                Color.clear
                    .onAppear { AuditHooks.shared.dupesHeader = geo.frame(in: .global) }
                    .onChange(of: geo.frame(in: .global)) { _, f in AuditHooks.shared.dupesHeader = f }
            }
        }
        #endif
    }

    static let tickedKey = "Ticked copies"
    /// "All 81 groups" (what every removable copy frees beside it).
    static func allKey(_ n: Int) -> String { n == 1 ? "All of 1 group" : "All \(n) groups" }

    /// "Checking for duplicates… 40 %" or "Couldn't read 3 files", on the
    /// header's action row.
    @ViewBuilder private var inlineStatus: some View {
        if let line = model.checkingLine {
            HStack(spacing: 6) {
                ProgressView().controlSize(.mini)
                Text(line).auditText()
                    .lineLimit(1)
                    .fixedSize()
            }
            .font(.system(size: 12))
            .foregroundStyle(Tokens.ink3)
        } else if let line = model.unreadableLine {
            Text(line).auditText()
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink3)
                .lineLimit(1)
                .fixedSize()
        }
    }

    /// "Checking for duplicates… 40 %", or "Couldn't read 3 files".
    @ViewBuilder private var statusLines: some View {
        if let line = model.checkingLine {
            HStack(spacing: 6) {
                ProgressView().controlSize(.mini)
                Text(line).auditText()
            }
            .font(.system(size: 12))
            .foregroundStyle(Tokens.ink3)
            .padding(.bottom, 4)
        } else if let line = model.unreadableLine {
            Text(line).auditText()
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink3)
                .padding(.bottom, 4)
        }
    }

    /// "Keeps: Recommended": how every group picks the copy it keeps.
    private var strategyMenu: some View {
        let current = model.page?.strategy ?? .recommended
        return Menu {
            ForEach(DuplicatesText.strategies, id: \.self) { s in
                Button {
                    Task { await model.setStrategy(s) }
                } label: {
                    if s == current {
                        Label(DuplicatesText.strategy(s), systemImage: "checkmark")
                    } else {
                        Text(DuplicatesText.strategy(s))
                    }
                }
            }
        } label: {
            Text("Keep: \(DuplicatesText.strategy(current))").auditText()
        }
        .menuStyle(.borderlessButton)
        .fixedSize()
        .help("Which copy each group keeps; click a copy to keep it instead")
        .accessibilityLabel("Keep: \(DuplicatesText.strategy(current))")
    }

    /// "2 of 5 ticked · Frees 4.2 GB" and "Move 2 copies to Trash".
    private var footer: some View {
        HStack(spacing: 12) {
            Text(model.footer).auditText()
                .font(.system(size: 12))
                .monospacedDigit()
                .foregroundStyle(Tokens.ink2)
                .lineLimit(1)
            Spacer(minLength: 8)
            Button {
                DuplicatesModel.log.notice("Move pressed: \(model.tickedCopies.count) ticked, can act \(model.canAct)")
                Task { await model.trashTicked() }
            } label: {
                Text(model.actionTitle).auditText()
            }
            .buttonStyle(.borderedProminent)
            .controlSize(.regular)
            .disabled(!model.canAct)
            .fixedSize()
        }
        .padding(.horizontal, 60)
        .padding(.vertical, 12)
        .background(ReclaimStyle.page)
        #if DEBUG
        .background {
            GeometryReader { geo in
                Color.clear
                    .onAppear { AuditHooks.shared.dupesFooter = geo.frame(in: .global) }
                    .onChange(of: geo.frame(in: .global)) { _, f in AuditHooks.shared.dupesFooter = f }
            }
        }
        #endif
    }

    private var empty: some View {
        EmptyStateCard(symbol: model.error == nil ? "checkmark" : "exclamationmark",
                       title: model.error ?? DuplicatesText.emptyTitle,
                       text: model.error == nil ? DuplicatesText.emptyText : "") {
            if let line = model.unreadableLine {
                Text(line).auditText()
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink3)
            }
        }
        .frame(maxWidth: PageLayout.maxWidth)
        .padding(EdgeInsets(top: 16, leading: 44, bottom: 0, trailing: 44))
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
    }
}

/// The groups, in their sections; Clones collapsed behind a line that
/// says what they really free.
struct DupeGroupList: View {
    let model: DuplicatesModel

    private var binary: Bool { model.app.settings.binary }

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                ForEach(model.sections) { section in
                    if section.kind == .clones {
                        clonesHeader(section)
                        if model.clonesOpen { rows(section) }
                    } else {
                        sectionHeader(section.title)
                        rows(section)
                    }
                }
            }
            .padding(EdgeInsets(top: 8, leading: 32, bottom: 24, trailing: 12))
            .animation(Motion.Rows.animation, value: model.sections.flatMap(\.keys))
        }
    }

    @ViewBuilder private func rows(_ section: DupeSection) -> some View {
        ForEach(section.keys, id: \.self) { key in
            if let g = model.group(key) {
                DupeGroupListRow(model: model, group: g, binary: binary)
                    .transition(Motion.Rows.transition)
            } else if let s = model.similarRow(key) {
                SimilarListRow(model: model, row: s)
                    .transition(Motion.Rows.transition)
            }
        }
    }

    private func sectionHeader(_ title: String) -> some View {
        Text(title).auditText()
            .font(.system(size: 13, weight: .semibold))
            .foregroundStyle(Tokens.ink)
            .padding(.top, 14)
            .padding(.bottom, 4)
            .padding(.horizontal, 10)
            .accessibilityAddTraits(.isHeader)
    }

    private func clonesHeader(_ section: DupeSection) -> some View {
        Button { model.clonesOpen.toggle() } label: {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 4) {
                    Image(systemName: "chevron.right")
                        .font(.system(size: 9, weight: .semibold))
                        .rotationEffect(.degrees(model.clonesOpen ? 90 : 0))
                    Text(section.title).auditText()
                        .font(.system(size: 13, weight: .semibold))
                }
                .foregroundStyle(Tokens.ink)
                if let line = model.clonesLine {
                    Text(line).auditText()
                        .font(.system(size: 11))
                        .foregroundStyle(Tokens.ink3)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .padding(.top, 14)
        .padding(.bottom, 4)
        .padding(.horizontal, 10)
        .accessibilityLabel("Clones, \(model.clonesLine ?? "")")
        .accessibilityValue(model.clonesOpen ? "expanded" : "collapsed")
    }
}

/// A group in the list: its icon, name, "2.1 GB × 3 · Movies, Desktop" and
/// what removing its extra copies frees.
struct DupeGroupListRow: View {
    let model: DuplicatesModel
    let group: DupeGroupRow
    var binary = false
    @State private var hovered = false

    private var selected: Bool { model.selection == group.key }

    /// "3 copies in Exports, Desktop and Downloads", or "3 copies in 2
    /// folders" when the folders' names wouldn't fit.
    static func subtitle(_ group: DupeGroupRow, binary: Bool) -> String {
        let places = places(group.copies)
        let folders = Set(group.copies.map { URL(filePath: $0.path).deletingLastPathComponent().path }).count
        if places.count > 24, folders > 1 { return "\(group.copies.count) copies in \(folders) folders" }
        return "\(group.copies.count) copies in \(places)"
    }

    /// Where the copies live: each copy's folder name, once each.
    static func places(_ copies: [DupeCopy]) -> String {
        var names: [String] = []
        for c in copies {
            let parent = URL(filePath: c.path).deletingLastPathComponent().lastPathComponent
            let name = parent.isEmpty || parent == "~" ? "Home" : parent
            if !names.contains(name) { names.append(name) }
        }
        return SafeClean.list(names)
    }

    static func symbol(_ group: DupeGroupRow) -> String {
        switch group.kind {
        case .folder: "folder"
        case .clone: "square.on.square"
        case .file: GrainCategory(rawValue: group.category)?.symbol ?? "doc"
        }
    }

    var body: some View {
        HStack(spacing: 10) {
            ThumbnailView(path: group.copies.first.map { SuggestionsModel.expanded($0.path) } ?? "", name: group.name,
                          size: 32)
            VStack(alignment: .leading, spacing: 2) {
                Text(group.name).auditText(allowsTruncation: true)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(Tokens.ink)
                    .lineLimit(1)
                    .truncationMode(.middle)
                // The personal or skipped mark sits on the subtitle's line.
                HStack(spacing: 4) {
                    if model.skipReason(group.key) != nil || group.personal != .clear {
                        Image(systemName: model.skipReason(group.key) != nil ? "exclamationmark.circle" : "person.crop.circle")
                            .font(.system(size: 10))
                            .foregroundStyle(Tokens.ink3)
                            .accessibilityHidden(true)
                    }
                    Text(Self.subtitle(group, binary: binary)).auditText(allowsTruncation: true)
                        .font(.system(size: 11))
                        .monospacedDigit()
                        .foregroundStyle(Tokens.ink3)
                        .lineLimit(1)
                        .help(Self.subtitle(group, binary: binary))
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            SizeText(text: ByteFormat.string(group.frees, binary: binary))
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
        .background {
            RoundedRectangle(cornerRadius: 8)
                .fill(selected ? Tokens.active : hovered ? Tokens.hover : .clear)
        }
        .contentShape(RoundedRectangle(cornerRadius: 8))
        .onHover { hovered = $0 }
        .onTapGesture { model.selection = group.key }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(group.name)
        .accessibilityValue("\(Self.subtitle(group, binary: binary)), frees \(ByteFormat.string(group.frees, binary: binary))")
        .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
        .accessibilityAction { model.selection = group.key }
        .accessibilityIdentifier(group.key)
    }
}

/// Similar projects in the list: the folders' names and why they look
/// alike.
struct SimilarListRow: View {
    let model: DuplicatesModel
    let row: SimilarProjectsRow
    @State private var hovered = false

    private var selected: Bool { model.selection == row.key }

    static func title(_ row: SimilarProjectsRow) -> String {
        SafeClean.list(row.folders.map { URL(filePath: $0.path).lastPathComponent })
    }

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: "folder.badge.questionmark")
                .font(.system(size: 14))
                .foregroundStyle(Tokens.ink2)
                .frame(width: 22)
            VStack(alignment: .leading, spacing: 2) {
                Text(Self.title(row)).auditText(allowsTruncation: true)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(Tokens.ink)
                    .lineLimit(1)
                Text(row.reason).auditText(allowsTruncation: true)
                    .font(.system(size: 11))
                    .foregroundStyle(Tokens.ink3)
                    .lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
        .background {
            RoundedRectangle(cornerRadius: 8)
                .fill(selected ? Tokens.active : hovered ? Tokens.hover : .clear)
        }
        .contentShape(RoundedRectangle(cornerRadius: 8))
        .onHover { hovered = $0 }
        .onTapGesture { model.selection = row.key }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Self.title(row))
        .accessibilityValue(row.reason)
        .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
        .accessibilityAction { model.selection = row.key }
        .accessibilityIdentifier(row.key)
    }
}

/// The selected group's copies: its name and size, the personal and
/// skipped lines, Keep · Not now, and a row per copy.
struct DupeCopiesPane: View {
    let model: DuplicatesModel

    private var binary: Bool { model.app.settings.binary }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                if let g = model.selectedGroup {
                    groupHeader(g)
                    ForEach(g.copies, id: \.node) { c in
                        DupeCopyRow(model: model, group: g, copy: c)
                    }
                } else if let s = model.selectedSimilar {
                    similar(s)
                }
            }
            .padding(EdgeInsets(top: 18, leading: 24, bottom: 24, trailing: 32))
            .frame(maxWidth: 640, alignment: .leading)
        }
    }

    private func groupHeader(_ g: DupeGroupRow) -> some View {
        let what = g.kind == .folder ? "identical folders" : "identical copies"
        return VStack(alignment: .leading, spacing: 4) {
            if let first = g.copies.first {
                // A big preview: which picture or document this is, at a
                // glance, before choosing the copy to keep.
                ThumbnailView(path: SuggestionsModel.expanded(first.path), name: g.name, size: 96)
                    .padding(.bottom, 10)
            }
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                Text(g.name).auditText(allowsTruncation: true)
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(Tokens.ink)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Spacer(minLength: 8)
                HStack(spacing: 14) {
                    link("Keep", help: "Never show this group again", label: "Keep \(g.name)") {
                        await model.keep(g.key)
                    }
                    link("Not now", help: "Hide it for 30 days", label: "Not now: \(g.name)") {
                        await model.notNow(g.key)
                    }
                }
                .font(.system(size: 12))
                .fixedSize()
            }
            Text("\(g.copies.count) \(what), \(ByteFormat.string(g.bytesEach, binary: binary)) each").auditText()
                .font(.system(size: 12))
                .monospacedDigit()
                .foregroundStyle(Tokens.ink3)
            if let line = model.personalLine(g) {
                Label { Text(line).auditText() } icon: { Image(systemName: "person.crop.circle") }
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink2)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.top, 6)
            }
            if let reason = model.skipReason(g.key) {
                Label { Text(reason).auditText() } icon: { Image(systemName: "exclamationmark.circle") }
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink2)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.top, 6)
            }
        }
        .padding(.bottom, 10)
    }

    private func similar(_ s: SimilarProjectsRow) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(DupeSection(kind: .similar, keys: []).title).auditText()
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(Tokens.ink)
            Text(s.reason).auditText()
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink3)
                .padding(.bottom, 10)
            ForEach(s.folders, id: \.node) { f in
                HStack(spacing: 12) {
                    Image(systemName: "folder")
                        .font(.system(size: 14))
                        .foregroundStyle(Tokens.ink3)
                        .frame(width: 18)
                    Text(f.path).auditText(allowsTruncation: true)
                        .font(.system(size: 12, design: .monospaced))
                        .foregroundStyle(Tokens.ink2)
                        .lineLimit(1)
                        .truncationMode(.head)
                        .help(f.path)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    if f.path == s.newestPath {
                        Text("Newer").auditText()
                            .font(.system(size: 11, weight: .medium))
                            .foregroundStyle(Tokens.accent)
                    }
                    Text(DupeCopyRow.modified(f)).auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink3)
                        .fixedSize()
                    Button { DupeCopyRow.reveal(f.path) } label: {
                        Image(systemName: "magnifyingglass")
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(Tokens.ink3)
                    .help("Show in Finder")
                    .accessibilityLabel("Show \(f.path) in Finder")
                }
                .padding(.vertical, 9)
                .padding(.horizontal, 10)
            }
        }
    }

    private func link(_ title: String, help: String, label: String,
                      _ run: @escaping @MainActor () async -> Void) -> some View {
        Button { Task { await run() } } label: {
            Text(title).auditText().foregroundStyle(Tokens.accent)
        }
        .buttonStyle(.plain)
        .help(help)
        .accessibilityLabel(label)
    }
}

/// A copy (mockup `.drow`): the keeper with a green check and "Keeps",
/// the others with their tick box; the mono path and when it was last
/// changed. A click on the row keeps that copy instead.
struct DupeCopyRow: View {
    let model: DuplicatesModel
    let group: DupeGroupRow
    let copy: DupeCopy
    @State private var hovered = false

    static func modified(_ c: DupeCopy) -> String {
        "Modified " + DuplicatesText.age(seconds: Date().timeIntervalSince1970 - Double(c.modified))
    }

    /// "Downloads" for "~/Downloads/a.png"; "Home" for a file in ~.
    static func folder(_ path: String) -> String {
        let parent = URL(filePath: path).deletingLastPathComponent().lastPathComponent
        return parent.isEmpty || parent == "~" ? "Home" : parent
    }

    /// "~/Work/Exports" for "~/Work/Exports/a.png".
    static func parentPath(_ path: String) -> String {
        let parent = (path as NSString).deletingLastPathComponent
        return parent.isEmpty ? path : parent
    }

    static func reveal(_ path: String) {
        NSWorkspace.shared.activateFileViewerSelecting([URL(filePath: SuggestionsModel.expanded(path))])
    }

    var body: some View {
        HStack(spacing: 12) {
            if copy.keeps {
                Image(systemName: "checkmark.circle.fill")
                    .font(.system(size: 15))
                    .foregroundStyle(Tokens.ok)
                    .frame(width: 18)
                    .accessibilityHidden(true)
            } else {
                Toggle(copy.path, isOn: Binding(get: { model.isTicked(copy) }, set: { _ in model.toggle(copy.node) }))
                    .toggleStyle(.checkbox)
                    .labelsHidden()
                    .disabled(!model.isTickable(copy))
                    .frame(width: 18)
            }
            // Where the copy lives: its folder by name, over when it was
            // modified; the whole path is the tooltip.
            VStack(alignment: .leading, spacing: 2) {
                Text(Self.folder(copy.path)).auditText(allowsTruncation: true)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(Tokens.ink)
                    .lineLimit(1)
                Text(Self.modified(copy)).auditText(allowsTruncation: true)
                    .font(.system(size: 11))
                    .foregroundStyle(Tokens.ink3)
                    .lineLimit(1)
            }
            .help(Self.parentPath(copy.path))
            .frame(maxWidth: .infinity, alignment: .leading)
            Text(copy.keeps ? DuplicatesText.keeps : "").auditText()
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(Tokens.ok)
                .frame(width: 44, alignment: .trailing)
        }
        .padding(.vertical, 9)
        .padding(.horizontal, 10)
        .background {
            RoundedRectangle(cornerRadius: 8)
                .fill(copy.keeps || hovered ? Tokens.hover : .clear)
        }
        .contentShape(RoundedRectangle(cornerRadius: 8))
        .onHover { hovered = $0 }
        .onTapGesture {
            guard !copy.keeps else { return }
            Task { await model.makeKeeper(copy.node, in: group.key) }
        }
        .help(copy.keeps ? "Grain keeps this copy" : "Click to keep this copy instead")
        .accessibilityElement(children: .combine)
        .accessibilityValue(copy.keeps ? DuplicatesText.keeps : model.isTicked(copy) ? "ticked" : "not ticked")
        .accessibilityAction(named: "Keep this copy") {
            Task { await model.makeKeeper(copy.node, in: group.key) }
        }
        .accessibilityIdentifier("\(group.key)/\(copy.node.id)")
    }
}
