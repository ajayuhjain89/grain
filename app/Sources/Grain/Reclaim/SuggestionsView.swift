import SwiftUI
@preconcurrency import GrainFFI

/// Free up space › Suggestions (spec §5.2): the list with its header and
/// inspector; a row opens its detail in place, like a zoom, with the
/// breadcrumb "Suggestions › <title>" (back with ⌘[ or Esc) and "Why Grain
/// suggests this" in the inspector. The confirmation of a trash and the
/// toasts show over it.
struct SuggestionsScreen: View {
    let reclaim: ReclaimModel
    var windowWidth: CGFloat = 1280
    /// Fly to an item in the map (the window switches to the map first).
    var fly: (NodeRef) -> Void = { _ in }
    @State private var model: SuggestionsModel
    @State private var commandsOwner: UUID?
    /// In a narrow window the inspector would cover the rows' sizes and
    /// the detail's action: there it starts hidden, behind the toggle.
    @State private var overlayShown = false
    @Environment(\.openSettings) private var openSettings

    init(reclaim: ReclaimModel, windowWidth: CGFloat = 1280, model: SuggestionsModel? = nil,
         fly: @escaping (NodeRef) -> Void = { _ in }) {
        self.reclaim = reclaim
        self.windowWidth = windowWidth
        self.fly = fly
        _model = State(initialValue: model ?? SuggestionsModel(reclaim: reclaim))
    }

    private var app: AppModel { reclaim.app }

    var body: some View {
        let placement = InspectorPlacement(windowWidth: windowWidth)
        HStack(spacing: 0) {
            main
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
        .background(Tokens.sheet)
        .animation(Motion.reduceMotion ? Motion.reduced : .spring(duration: 0.3), value: reclaim.detail?.detail.row.id)
        .overlay {
            if let trash = app.trash, let ask = trash.confirmation {
                ConfirmSheet(confirmation: ask, progress: trash.progress) { trash.answer($0) }
                    .transition(.opacity)
            }
        }
        .animation(Motion.reduceMotion ? Motion.reduced : Motion.snap, value: app.trash?.confirmation)
        .overlay {
            if let sheet = model.commandSheet {
                CommandSheet(model: sheet, binary: app.settings.binary) { model.closeCommand() }
                    .id(sheet.id)
                    .transition(.opacity)
            }
        }
        .animation(Motion.reduceMotion ? Motion.reduced : Motion.snap, value: model.commandSheet?.id)
        .toasts(app.toasts)
        .background(WindowKeyMonitor(onWindow: { [model] in model.hostWindow = $0 }) { model.handleKey($0) })
        .onAppear {
            commandsOwner = app.commands.attach({ action in
                if action == .inspector { overlayShown.toggle() } else { model.perform(action) }
            }, trashContext: { [model] in model.trashKeyContext() }, actions: SuggestionsModel.actions.union([.inspector]))
        }
        .onDisappear { app.commands.detach(commandsOwner) }
    }

    @ViewBuilder private var main: some View {
        if let state = reclaim.detail {
            SuggestionDetailView(model: model, state: state, fly: fly)
                .transition(.asymmetric(insertion: .offset(x: 24).combined(with: .opacity), removal: .opacity))
        } else {
            SuggestionsList(model: model)
                .transition(.opacity)
        }
    }

    private func panel(_ placement: InspectorPlacement) -> some View {
        InspectorPanel(placement: placement) {
            if let state = reclaim.detail {
                WhyInspector(detail: state.detail, openSettings: {
                    app.settings.tab = .cleanup
                    openSettings()
                })
                    .id(state.detail.row.id)
            } else {
                SuggestionsInspector(rows: reclaim.rows, binary: app.settings.binary,
                                     loading: reclaim.suggestionsState == .loading)
            }
        }
    }
}

/// The list (mockups `three-numbers.html` A and `confidence-on-rows.html`
/// C): the header with the three numbers, the rows, the rows only an
/// administrator could clean as a quiet note, or the empty state.
struct SuggestionsList: View {
    let model: SuggestionsModel

    static let emptyText = "All caught up. Grain will suggest more as things change."
    /// What VoiceOver reads for the placeholder rows before the first page.
    static let loadingText = "Finding suggestions…"

    /// Changes whenever the rows shown (or the state) do: rows arriving,
    /// leaving or replacing the placeholders animate (`Motion.Rows`).
    static func signature(_ reclaim: ReclaimModel) -> [String] {
        [String(describing: reclaim.suggestionsState)]
            + reclaim.rows.map { "\($0.id):\($0.reclaimable)" }
            + reclaim.couldntTellRows.map(\.id)
    }
    /// The line of apps Spotlight has no date for (user decision, I3).
    static let couldntTellTitle = "Couldn't tell"
    static let couldntTellText = "Spotlight has no date for these apps, so Grain can't say whether you use them. "
        + "They aren't in what you could free, and nothing in them is ticked."

    private var reclaim: ReclaimModel { model.reclaim }
    private var binary: Bool { reclaim.app.settings.binary }

    var body: some View {
        @Bindable var model = model
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                header
                    .padding(.bottom, 14)
                    .id(Self.top)
                if let error = reclaim.error {
                    Text(error).auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink3)
                        .padding(.vertical, 12)
                }
                let rows = reclaim.rows
                switch reclaim.suggestionsState {
                case .loading:
                    PlaceholderRows(style: .suggestion, label: Self.loadingText)
                        .transition(.opacity)
                case .empty:
                    Text(Self.emptyText).auditText()
                        .font(.system(size: 13))
                        .foregroundStyle(Tokens.ink2)
                        .padding(.top, 18)
                        .transition(.opacity)
                case .failed, .ready:
                    EmptyView()
                }
                ForEach(rows, id: \.id) { row in
                    SuggestionRowView(row: row, binary: binary,
                                      open: { Task { await model.open(row) } },
                                      act: { Task { await model.open(row, act: row.safety == .safe) } })
                        .id(row.id)
                        .transition(Motion.Rows.transition)
                }
                let unsure = reclaim.couldntTellRows
                if !unsure.isEmpty {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(Self.couldntTellTitle).auditText()
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(Tokens.ink)
                            .accessibilityAddTraits(.isHeader)
                        Text(Self.couldntTellText).auditText()
                            .font(.system(size: 12))
                            .foregroundStyle(Tokens.ink3)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    .padding(.top, 22)
                    .padding(.bottom, 2)
                    ForEach(unsure, id: \.id) { row in
                        SuggestionRowView(row: row, binary: binary,
                                          open: { Task { await model.open(row) } },
                                          act: { Task { await model.open(row) } })
                            .id(row.id)
                    }
                }
                if let note = Self.adminNote(reclaim.adminOnlyRows) {
                    Text(note).auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink3)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.top, 14)
                }
            }
            .scrollTargetLayout()
            .frame(maxWidth: 860, alignment: .leading)
            .padding(EdgeInsets(top: 16, leading: 44, bottom: 56, trailing: 44))
            .frame(maxWidth: .infinity, alignment: .leading)
            .animation(Motion.Rows.animation, value: Self.signature(reclaim))
        }
        .scrollPosition(id: $model.listAnchor, anchor: .top)
        .onScrollGeometryChange(for: CGFloat.self) { $0.contentOffset.y } action: { _, y in model.listOffset = y }
    }

    /// The header's anchor (the list's top).
    static let top = "\u{0}top"

    @ViewBuilder private var header: some View {
        if let page = reclaim.page {
            let numbers = ReclaimNumbers(totals: page.totals, purgeable: page.purgeable, inTrash: page.inTrash,
                                         binary: binary)
            ReclaimHeader(numbers: numbers) {
                let safe = reclaim.safe
                Button { Task { await model.cleanSafe() } } label: {
                    Text(safe?.title(binary: binary) ?? "Clean safe items").auditText()
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.regular)
                .disabled((safe?.count ?? 0) == 0 || model.trashing)
                .fixedSize()
            }
        } else if reclaim.error == nil {
            PlaceholderHeader()
        }
    }

    /// "Slim GarageBand needs an administrator · Comes with the admin
    /// helper (milestone 4)": rows that free nothing without one.
    static func adminNote(_ rows: [SuggestionRow]) -> String? {
        guard !rows.isEmpty else { return nil }
        let names = SafeClean.list(rows.map(\.title))
        return "\(names) \(rows.count == 1 ? "needs" : "need") an administrator · Comes with the admin helper "
            + "(milestone 4)"
    }
}
