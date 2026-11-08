import SwiftUI
@preconcurrency import GrainFFI

/// The list view (design §17, Task 32): the level as a table whose rows are
/// fetched a page at a time. Columns: Name (the category's square, the
/// name, its context, a lock, a chevron for folders), a size bar, Size,
/// Items, Modified, Reclaimable and Safety. Columns resize, reorder and
/// hide (remembered); a header click sorts, a second click reverses.
/// → expands a folder in place, ← collapses it, Return and a double-click
/// open it.
struct ChildListView: View {
    let model: ChildListModel
    /// Opens a row's level (the map follows).
    let open: (ChildRow) -> Void
    /// The selected row changed (the inspector follows it).
    var select: ((ChildRow?) -> Void)?
    /// A double-click or Return on a file: Quick Look on it.
    var quickLook: ((ChildRow) -> Void)?
    /// A right-click menu entry on a row.
    var menu: ((ContextAction, ChildRow) -> Void)?
    var binary = false
    /// A fly-to's pulse: the list scrolls to its row, selects it and rings
    /// its name.
    var pulse: MapViewModel.Pulse?

    @State private var selection: ListRowRef?
    /// The last row of the level selected, to select again after the
    /// level reloads (`ChildListModel.reselect`).
    @State private var remembered: ChildListModel.RememberedRow?
    @State private var sortOrder: [KeyPathComparator<ListRowRef>] = []
    @AppStorage("list.columns") private var columnsData = Data()

    var body: some View {
        ScrollViewReader { proxy in
            table
                // The rows may arrive after the pulse (a new level loading).
                .onChange(of: PulseScroll(pulse: pulse?.id, generation: model.generation), initial: true) {
                    guard let node = pulse?.node else { return }
                    Task {
                        guard let index = await model.reveal(node), pulse?.node == node else { return }
                        let ref = ListRowRef(kind: .row(index))
                        selection = ref
                        withAnimation(Motion.reduceMotion ? nil : .spring(Motion.move)) {
                            proxy.scrollTo(ref, anchor: .center)
                        }
                    }
                }
        }
    }

    private struct PulseScroll: Equatable {
        var pulse: UUID?
        var generation: Int
    }

    private var table: some View {
        let rows = model.rows
        // Ideal widths (plus the table's spacing) fit the 740 pt a 1280 pt
        // window leaves beside the sidebar and the docked inspector; wider
        // windows give the extra room to the columns.
        return Table(rows, selection: $selection, sortOrder: $sortOrder, columnCustomization: columns) {
            TableColumn(Self.header("Name"), value: \.sortName) { ref in
                NameCell(model: model, ref: ref, binary: binary, open: open, pulse: pulse)
            }
            .width(min: 120, ideal: 170)
            .customizationID("name")
            .disabledCustomizationBehavior(.visibility)
            TableColumn(Self.header("")) { ref in
                if let row = model.row(ref) { SizeBar(row: row, largest: model.largest) }
            }
            .width(min: 40, ideal: 70, max: 150)
            .customizationID("bar")
            TableColumn(Self.header("Size"), value: \.sortSize) { ref in
                NumberCell(text: model.row(ref).map { ByteFormat.string($0.bytes, binary: binary) }, strong: true)
            }
            .width(min: 56, ideal: 68)
            .alignment(.trailing)
            .customizationID("size")
            TableColumn(Self.header("Items"), value: \.sortItems) { ref in
                NumberCell(text: model.row(ref).flatMap { $0.items > 0 ? SidebarModel.fileCount($0.items) : nil })
            }
            .width(min: 40, ideal: 52)
            .alignment(.trailing)
            .customizationID("items")
            TableColumn(Self.header("Modified"), value: \.sortModified) { ref in
                NumberCell(text: model.row(ref).map { AgeFormat.string(modified: $0.modified) })
            }
            .width(min: 60, ideal: 70)
            .alignment(.trailing)
            .customizationID("modified")
            TableColumn(Self.header("Reclaimable"), value: \.sortReclaimable) { ref in
                NumberCell(text: model.row(ref).flatMap {
                    $0.reclaimable > 0 ? ByteFormat.string($0.reclaimable, binary: binary) : nil
                })
            }
            .width(min: 70, ideal: 80)
            .alignment(.trailing)
            .customizationID("reclaimable")
            TableColumn(Self.header("Safety")) { ref in
                if let row = model.row(ref), let safety = GrainSafety(rawValue: row.safety) {
                    SafetyTag(text: Self.tag(safety), safety: safety)
                }
            }
            .width(min: 64, ideal: 84)
            .alignment(.trailing)
            .customizationID("safety")
        }
        // A list that grows by thousands of rows gets a new table (see
        // `ChildListModel.tableEpoch`).
        .id(model.tableEpoch)
        .alternatingRowBackgrounds(.disabled)
        .environment(\.defaultMinListRowHeight, 32)
        .scrollContentBackground(.hidden)
        .background(Tokens.sheet)
        .contextMenu(forSelectionType: ListRowRef.self, menu: { refs in
            if refs.count == 1, let ref = refs.first, let row = model.row(ref), let menu {
                ContextMenuContent(items: ContextMenu.items(for: row, binary: binary)) {
                    menu($0, row)
                }
            }
        }, primaryAction: { refs in
            if let ref = refs.first { activate(ref) }
        })
        .onKeyPress(.rightArrow) { expandSelection() }
        .onKeyPress(.leftArrow) { collapseSelection() }
        .onKeyPress(.return) {
            guard let selection else { return .ignored }
            activate(selection)
            return .handled
        }
        .overlay {
            if model.isEmptyFiltered {
                Text("Nothing matches these filters.").auditText()
                    .font(.system(size: 13))
                    .foregroundStyle(Tokens.ink3)
            } else if let error = model.error {
                Text(error).auditText()
                    .font(.system(size: 13))
                    .foregroundStyle(Tokens.ink3)
            }
        }
        .onChange(of: sortOrder) { _, order in
            guard let key = order.first.flatMap(Self.sortKey), !matches(order) else { return }
            Task {
                await model.sort(by: key)
                syncSortOrder()
            }
        }
        .onChange(of: model.generation, initial: true) {
            syncSortOrder()
            // A new list: the same position is another item now. The same
            // level reloaded selects the last selected item again where it
            // still is (an Undo: where it came back); nothing otherwise,
            // and never another item of the same name.
            if remembered?.view != model.view { remembered = nil }
            selection = model.reselect(remembered)
        }
        .onChange(of: selection) { _, ref in
            let row = ref.flatMap(model.row)
            if let row, case .row = ref?.kind, let view = model.view {
                remembered = ChildListModel.RememberedRow(view: view, row: row)
            }
            select?(row)
        }
    }

    // MARK: - sorting

    /// The header arrow follows the model's sort (Rust sorts; the table
    /// only reports clicks).
    private func syncSortOrder() {
        let want = [Self.comparator(model.sort, descending: model.descending)]
        if sortOrder != want { sortOrder = want }
    }

    private func matches(_ order: [KeyPathComparator<ListRowRef>]) -> Bool {
        order == [Self.comparator(model.sort, descending: model.descending)]
    }

    static func comparator(_ key: SortBy, descending: Bool) -> KeyPathComparator<ListRowRef> {
        let order: SortOrder = descending ? .reverse : .forward
        return switch key {
        case .size: KeyPathComparator(\.sortSize, order: order)
        case .name: KeyPathComparator(\.sortName, order: order)
        case .modified: KeyPathComparator(\.sortModified, order: order)
        case .items: KeyPathComparator(\.sortItems, order: order)
        case .reclaimable: KeyPathComparator(\.sortReclaimable, order: order)
        }
    }

    /// The key a header's comparator stands for.
    static func sortKey(_ c: KeyPathComparator<ListRowRef>) -> SortBy? {
        SortBy.all.first { comparator($0, descending: true).keyPath == c.keyPath }
    }

    // MARK: - keys

    private func activate(_ ref: ListRowRef) {
        if let target = model.showAllTarget(ref) {
            open(target)
        } else if let row = model.row(ref), row.hasChildren, row.view != 0 {
            open(row)
        } else if let row = model.row(ref), row.view == 0, row.node != nil {
            quickLook?(row)
        }
    }

    private func expandSelection() -> KeyPress.Result {
        guard let selection, case let .row(i) = selection.kind, let row = model.row(selection),
              ChildListModel.expands(row) else { return .ignored }
        Task { await model.expand(i) }
        return .handled
    }

    private func collapseSelection() -> KeyPress.Result {
        guard let selection else { return .ignored }
        let parent = selection.topIndex
        guard model.expansions[parent] != nil else { return .ignored }
        model.collapse(parent)
        self.selection = ListRowRef(kind: .row(parent))
        return .handled
    }

    // MARK: - columns

    private var columns: Binding<TableColumnCustomization<ListRowRef>> {
        Binding(get: {
            (try? JSONDecoder().decode(TableColumnCustomization<ListRowRef>.self, from: columnsData))
                ?? TableColumnCustomization()
        }, set: { new in
            if let data = try? JSONEncoder().encode(new) { columnsData = data }
        })
    }

    /// A header: 11 pt `ink3`.
    static func header(_ title: String) -> Text {
        Text(title).font(.system(size: 11)).foregroundColor(Tokens.ink3)
    }

    static func tag(_ s: GrainSafety) -> String {
        switch s {
        case .safe: "safe"
        case .review: "review"
        case .managed: "macOS manages"
        case .protected: "protected"
        }
    }
}

/// The Name column: disclosure, the category's square (its mid tone), the
/// name, "· {context}" in `ink3`, a lock when protected, a chevron for a
/// folder. A "Show all" row reads "Show all {n} in {name}".
private struct NameCell: View {
    let model: ChildListModel
    let ref: ListRowRef
    let binary: Bool
    let open: (ChildRow) -> Void
    var pulse: MapViewModel.Pulse?
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.backgroundProminence) private var prominence

    var body: some View {
        content
            .overlay {
                // The fly-to's two rings, as around a gallery card.
                if let pulse, case .row = ref.kind, let node = pulse.node, model.row(ref)?.node == node {
                    TimelineView(.animation) { context in
                        PulseRing(phase: pulse.phase(at: context.date.timeIntervalSinceReferenceDate), radius: 6)
                    }
                    .padding(.horizontal, -4)
                    .allowsHitTesting(false)
                }
            }
    }

    private var content: some View {
        let selected = prominence == .increased
        return HStack(spacing: 7) {
            if case .row = ref.kind {} else { Color.clear.frame(width: 18) }
            if let text = model.showAllText(ref) {
                Button(text) { if let target = model.showAllTarget(ref) { open(target) } }
                    .buttonStyle(.plain)
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(selected ? Color.white : Tokens.accentInk)
            } else if let row = model.row(ref) {
                disclosure(row)
                RoundedRectangle(cornerRadius: 3)
                    .fill(Color(nsColor: square(row).nsColor))
                    .frame(width: 10, height: 10)
                // The name keeps its room; the context gives way first.
                Text(row.name).auditText(allowsTruncation: true)
                    .font(.system(size: 12))
                    .foregroundStyle(selected ? Color.white : Tokens.ink)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .help(row.name)
                    .layoutPriority(1)
                if let context = row.context {
                    Text("· \(context)").auditText(allowsTruncation: true)
                        .font(.system(size: 12))
                        .foregroundStyle(selected ? Color.white : Tokens.ink3)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .help(context)
                        .padding(.leading, -3)
                }
                if row.locked {
                    Image(systemName: "lock.fill")
                        .font(.system(size: 10))
                        .foregroundStyle(selected ? Color.white : Tokens.ink3)
                        .help(row.lockReason ?? "Protected")
                        .accessibilityLabel("Protected")
                }
                if row.isDir && row.hasChildren {
                    Image(systemName: "chevron.right")
                        .font(.system(size: 9, weight: .semibold))
                        .foregroundStyle(selected ? Color.white : Tokens.ink3)
                        .accessibilityHidden(true)
                }
            }
        }
    }

    @ViewBuilder private func disclosure(_ row: ChildRow) -> some View {
        if case let .row(i) = ref.kind, ChildListModel.expands(row) {
            let expanded = model.isExpanded(ref)
            Button {
                if expanded { model.collapse(i) } else { Task { await model.expand(i) } }
            } label: {
                Image(systemName: "chevron.right")
                    .font(.system(size: 9, weight: .bold))
                    .rotationEffect(.degrees(expanded ? 90 : 0))
                    .frame(width: 12, height: 12)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .foregroundStyle(Tokens.ink2)
            .accessibilityLabel(expanded ? "Collapse \(row.name)" : "Expand \(row.name)")
        } else {
            Color.clear.frame(width: 12, height: 12)
        }
    }

    private func square(_ row: ChildRow) -> RGBA {
        let theme: ThemeID = colorScheme == .dark ? .dark : .light
        return GrainCategory(rawValue: row.category).map { Palette.fill($0, tone: 1, theme: theme) }
            ?? Palette.fill(.gray, tone: 1, theme: theme)
    }
}

/// The size bar: 5 pt tall, radius 3, as wide as the row's share of the
/// largest row, in the category's mid tone.
private struct SizeBar: View {
    let row: ChildRow
    let largest: UInt64
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let theme: ThemeID = colorScheme == .dark ? .dark : .light
        let fill = GrainCategory(rawValue: row.category).map { Palette.fill($0, tone: 1, theme: theme) }
            ?? Palette.fill(.gray, tone: 1, theme: theme)
        GeometryReader { geo in
            RoundedRectangle(cornerRadius: 3)
                .fill(Color(nsColor: fill.nsColor))
                .frame(width: max(2, geo.size.width * SizeBar.fraction(row.bytes, of: largest)), height: 5)
                .frame(maxHeight: .infinity)
        }
        .frame(height: 12)
        .accessibilityHidden(true)
    }

    static func fraction(_ bytes: UInt64, of largest: UInt64) -> CGFloat {
        largest == 0 ? 0 : min(1, CGFloat(Double(bytes) / Double(largest)))
    }
}

/// A right-aligned number in tabular digits.
private struct NumberCell: View {
    let text: String?
    var strong = false
    @Environment(\.backgroundProminence) private var prominence

    var body: some View {
        Text(text ?? "").auditText()
            .font(.system(size: 12, weight: strong ? .medium : .regular))
            .monospacedDigit()
            .tracking(-0.24)
            .foregroundStyle(prominence == .increased ? Color.white : strong ? Tokens.ink : Tokens.ink2)
    }
}
