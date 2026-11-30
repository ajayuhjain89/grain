import AppKit
import SwiftUI
@preconcurrency import GrainFFI

/// Free up space › Suggestions (spec §5.2): the list with its header and
/// inspector; a row opens its detail in place, like a zoom, with the
/// breadcrumb "Suggestions › <title>" (back with ⌘[ or Esc) and "Why Grain
/// suggests this" in the inspector. The confirmation of a trash and the
/// toasts show over it.
struct SuggestionsScreen: View {
    let reclaim: ReclaimModel
    /// Pass 1's state: the Spotlight-off note (ruling F44). `nil` where no
    /// passes run (previews).
    var relevance: RelevanceScheduler?
    var windowWidth: CGFloat = 1280
    /// Fly to an item in the map (the window switches to the map first).
    var fly: (NodeRef) -> Void = { _ in }
    /// "See cleanup history" in the inspector.
    var openHistory: () -> Void = {}
    @State private var model: SuggestionsModel
    @State private var commandsOwner: UUID?
    /// In a narrow window the inspector would cover the rows' sizes and
    /// the detail's action: there it starts hidden, behind the toggle.
    @State private var overlayShown = false
    @Environment(\.openSettings) private var openSettings

    init(reclaim: ReclaimModel, relevance: RelevanceScheduler? = nil, windowWidth: CGFloat = 1280,
         model: SuggestionsModel? = nil, openHistory: @escaping () -> Void = {},
         fly: @escaping (NodeRef) -> Void = { _ in }) {
        self.openHistory = openHistory
        self.reclaim = reclaim
        self.relevance = relevance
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
        .background(ReclaimStyle.page)
        .animation(Motion.reduceMotion ? Motion.reduced : .spring(duration: 0.3), value: reclaim.detail?.detail.row.id)
        .animation(Motion.reduceMotion ? Motion.reduced : .spring(duration: 0.3), value: reclaim.protected != nil)
        .overlay {
            if let trash = app.trash, let ask = trash.confirmation {
                ConfirmSheet(confirmation: ask, progress: trash.progress) { trash.answer($0) }
                    .transition(.opacity)
            }
        }
        .animation(Motion.reduceMotion ? Motion.reduced : Motion.snap, value: app.trash?.confirmation)
        .overlay {
            if let item = reclaim.askingNotSensitive {
                NotSensitiveSheet(item: item) { yes in
                    if yes { Task { await reclaim.confirmNotSensitive() } } else { reclaim.cancelNotSensitive() }
                }
                .transition(.opacity)
            }
        }
        .animation(Motion.reduceMotion ? Motion.reduced : Motion.snap, value: reclaim.askingNotSensitive?.key)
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
        // Quick Look's controller in the window's responder chain (Space in
        // the detail and the protected list).
        .background(QuickLookHost(controller: model.quickLook))
        .onAppear {
            commandsOwner = app.commands.attach({ action in
                if action == .inspector { overlayShown.toggle() } else { model.perform(action) }
            }, trashContext: { [model] in model.trashKeyContext() }, actions: SuggestionsModel.actions.union([.inspector]))
        }
        .onDisappear { app.commands.detach(commandsOwner) }
        // The menu bar's Clean and Review, here or on the way here.
        .task(id: reclaim.openRequest?.id) { await model.openRequested() }
    }

    @ViewBuilder private var main: some View {
        if let state = reclaim.detail {
            SuggestionDetailView(model: model, state: state, fly: fly)
                .transition(.asymmetric(insertion: .offset(x: 24).combined(with: .opacity), removal: .opacity))
        } else if let state = reclaim.protected {
            ProtectedListView(model: model, state: state)
                .transition(.asymmetric(insertion: .offset(x: 24).combined(with: .opacity), removal: .opacity))
        } else {
            SuggestionsList(model: model, relevance: relevance)
                .transition(.opacity)
        }
    }

    private func panel(_ placement: InspectorPlacement) -> some View {
        InspectorPanel(placement: placement, surface: ReclaimStyle.page) {
            if let state = reclaim.detail {
                WhyInspector(detail: state.detail, openSettings: {
                    app.settings.tab = .cleanup
                    openSettings()
                })
                    .id(state.detail.row.id)
            } else {
                SuggestionsInspector(rows: reclaim.rows, binary: app.settings.binary,
                                     loading: reclaim.suggestionsState == .loading, aboutOpen: model.aboutStartsOpen,
                                     purgeable: reclaim.page?.purgeable ?? 0, inTrash: reclaim.page?.inTrash ?? 0,
                                     engine: app.engine, disk: app.disk,
                                     freeing: reclaim.page?.totals.reclaimable ?? 0, openHistory: openHistory)
            }
        }
    }
}

/// The list (mockups `three-numbers.html` A and `confidence-on-rows.html`
/// C): the header with the three numbers, the rows, the rows only an
/// administrator could clean as a quiet note, or the empty state.
struct SuggestionsList: View {
    let model: SuggestionsModel
    /// Whether pass 1 found Spotlight off (its note).
    var relevance: RelevanceScheduler?

    static let emptyTitle = "All caught up"
    static let emptyText = "Grain will suggest more as things change."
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
    static let couldntTellText = "No Spotlight date yet"
    static let couldntTellHelp = "Spotlight has no date for these apps yet, so Grain can't say whether you use them. They aren't in what you could free, and "
        + "nothing in them is ticked."

    private var reclaim: ReclaimModel { model.reclaim }
    private var binary: Bool { reclaim.app.settings.binary }
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        @Bindable var model = model
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                header
                    .padding(.bottom, 6)
                    .id(Self.top)
                if let error = reclaim.error {
                    Text(error).auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink3)
                        .padding(.horizontal, 8)
                        .padding(.vertical, 12)
                }
                let rows = reclaim.rows
                switch reclaim.suggestionsState {
                case .loading:
                    PlaceholderRows(style: .suggestion, label: Self.loadingText)
                        .padding(.top, 20)
                        .transition(.opacity)
                case .empty:
                    EmptyStateCard(title: Self.emptyTitle, text: Self.emptyText) {
                        ScanStatus(app: reclaim.app)
                    }
                    .transition(.opacity)
                case .failed, .ready:
                    EmptyView()
                }
                ForEach(SuggestionGroups(rows: rows).ordered, id: \.safety) { group in
                    card(title: SuggestionGroups.title(group.safety), note: SuggestionGroups.note(group.safety),
                         rows: group.rows, key: group.key) {
                        if group.safety == .safe { cleanAll }
                    }
                }
                let unsure = reclaim.couldntTellRows
                if !unsure.isEmpty {
                    card(title: Self.couldntTellTitle,
                         note: Self.couldntTellText, rows: unsure, key: SuggestionGroups.couldntTellKey,
                         act: { row in Task { await model.open(row) } }) {
                        Image(systemName: "info.circle")
                            .font(.system(size: 12))
                            .foregroundStyle(Tokens.ink3)
                            .help(Self.couldntTellHelp)
                            .accessibilityLabel(Self.couldntTellHelp)
                    }
                }
                if let note = Self.adminNote(reclaim.adminOnlyRows) {
                    Text(note).auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink3)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.horizontal, 16)
                        .padding(.top, 4)
                }
                if let reading = Self.readingLine(reclaim.page?.pendingImages ?? 0) {
                    Text(reading).auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink3)
                        .padding(.horizontal, 16)
                        .padding(.top, 10)
                }
                if let relevance, relevance.spotlightOff {
                    SpotlightNote(fallback: relevance.fallback, open: model.howStartsOpen)
                        .padding(.horizontal, 16)
                        .padding(.top, 10)
                }
                if let line = Self.protectedLine(reclaim.page?.protectedCount ?? 0) {
                    Button { Task { await model.openProtected() } } label: {
                        HStack(spacing: 5) {
                            Image(systemName: "lock.shield").font(.system(size: 11))
                            Text(line).auditText()
                            Image(systemName: "chevron.right").font(.system(size: 9, weight: .semibold))
                        }
                        .foregroundStyle(Tokens.ink3)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .font(.system(size: 12))
                    .help("See the files Grain kept out of suggestions")
                    .accessibilityLabel(line)
                    .padding(.horizontal, 16)
                    .padding(.top, 14)
                }
            }
            .scrollTargetLayout()
            .frame(maxWidth: PageLayout.maxWidth, alignment: .leading)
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
        // Nothing to suggest: the empty state says so; no "0 KB" hero.
        if let page = reclaim.page, reclaim.suggestionsState != .empty {
            let numbers = ReclaimNumbers(totals: page.totals, purgeable: page.purgeable, inTrash: page.inTrash,
                                         binary: binary)
            let groups = SuggestionGroups(rows: reclaim.rows)
            let review = groups.ordered.first { $0.safety == .review }?.bytes ?? 0
            let safe = groups.ordered.first { $0.safety == .safe }?.bytes ?? 0
            ReclaimHero(shares: [HeroShare(bytes: review, safety: .review), HeroShare(bytes: safe, safety: .safe)],
                        label: ReclaimNumbers.label, headline: numbers.headline) {
                if review > 0 {
                    KeyChip(dot: AnyShapeStyle(SafetyTint.color(.review, scheme)), title: Self.reviewKey,
                            value: ByteFormat.string(review, binary: binary)) { jump("review") }
                }
                if safe > 0 {
                    KeyChip(dot: AnyShapeStyle(SafetyTint.color(.safe, scheme)), title: Self.safeKey,
                            value: ByteFormat.string(safe, binary: binary)) { jump("safe") }
                }
            } side: {
                ScanStatus(app: reclaim.app)
            }
            .help(numbers.sharedHelp ?? "")
            .padding(.bottom, 28)
        } else if reclaim.error == nil, reclaim.suggestionsState != .empty {
            PlaceholderHeader(compact: true)
        }
    }

    /// The group says "Fairly sure" once when Spotlight is off and any of
    /// its rows is fairly sure (it's why, not each item).
    static func saysFairlySure(spotlightOff: Bool, rows: [SuggestionRow]) -> Bool {
        spotlightOff && rows.contains { $0.confidence == .medium }
    }

    /// A group header's scroll anchor (the hero's pills jump to it).
    static func groupAnchor(_ key: String) -> String { "\u{0}group:\(key)" }

    /// Scrolls to a group's header.
    private func jump(_ key: String) {
        withAnimation(Motion.reduceMotion ? Motion.reduced : .spring(duration: 0.4)) {
            model.listAnchor = Self.groupAnchor(key)
        }
    }

    static let reviewKey = "Review"
    static let safeKey = "Safe to clean"

    /// The safe group's action: cleans every safe item (`SafeClean`); its
    /// tooltip and VoiceOver label say how many and how much.
    static let cleanAllTitle = "Clean all"

    private var cleanAll: some View {
        let safe = reclaim.safe
        let full = safe?.title(binary: binary) ?? "Clean all safe items"
        return Button { Task { await model.cleanSafe() } } label: {
            Text(Self.cleanAllTitle).auditText()
        }
        .buttonStyle(.borderedProminent)
        .controlSize(.small)
        .disabled((safe?.count ?? 0) == 0 || model.trashing)
        .fixedSize()
        .help(full)
        .accessibilityLabel(full)
    }

    /// A group: its header above a well drawn as segments, so each row
    /// stays a direct child of the lazy stack (the scroll anchor finds it):
    /// the rows (the first `SuggestionGroups.shown`, then "Show 26 more"
    /// with its size, or "Show fewer"). `act` defaults to the row's
    /// action: a safe row goes straight to the confirmation.
    @ViewBuilder private func card<A: View>(title: String, note: String?,
                                            rows: [SuggestionRow], key: String,
                                            act: ((SuggestionRow) -> Void)? = nil,
                                            @ViewBuilder action: @escaping () -> A) -> some View {
        let bytes = rows.reduce(UInt64(0)) { $0.saturatingAdd($1.reclaimable) }
        let expanded = model.expandedGroups.contains(key)
        let shown = SuggestionGroups.visible(rows, expanded: expanded)
        let toggle = SuggestionGroups.toggle(rows, expanded: expanded, binary: binary)
        let fairly = Self.saysFairlySure(spotlightOff: relevance?.spotlightOff == true, rows: rows)
        GroupHeader(title: title, note: note, size: ByteFormat.string(bytes, binary: binary)) {
            if fairly { FairlySureNote() }
            action()
        }
        .id(Self.groupAnchor(key))
        ForEach(Array(shown.enumerated()), id: \.element.id) { i, row in
            let first = i == 0
            let last = i == shown.count - 1 && toggle == nil
            SuggestionRowView(row: row, binary: binary,
                              open: { Task { await model.open(row) } },
                              act: {
                                  if let act { act(row) } else {
                                      Task { await model.open(row, act: row.safety == .safe) }
                                  }
                              }, groupSaysFairlySure: fairly)
                .overlay(alignment: .top) { if !first { CardDivider() } }
                .clipShape(UnevenRoundedRectangle(
                    topLeadingRadius: first ? ReclaimStyle.wellRadius : 0,
                    bottomLeadingRadius: last ? ReclaimStyle.wellRadius : 0,
                    bottomTrailingRadius: last ? ReclaimStyle.wellRadius : 0,
                    topTrailingRadius: first ? ReclaimStyle.wellRadius : 0, style: .continuous))
                .cardPart(first && last ? .whole : first ? .top : last ? .bottom : .middle)
                .padding(.bottom, last ? 28 : 0)
                .id(row.id)
                .transition(Motion.Rows.transition)
        }
        if let toggle {
            CardFooterButton(title: toggle.title, size: toggle.size, expanded: expanded) {
                if expanded { model.expandedGroups.remove(key) } else { model.expandedGroups.insert(key) }
            }
            .cardPart(.bottom)
            .padding(.bottom, 28)
        }
    }

    /// "312 files kept out because they look personal" (spec §6.5): the
    /// quiet line that opens "Probably important to you"; none at 0.
    static func protectedLine(_ count: UInt32) -> String? {
        switch count {
        case 0: nil
        case 1: "1 file kept out because it looks personal"
        default: "\(Int(count).formatted()) files kept out because they look personal"
        }
    }

    /// "Still reading 788 images" (spec §8): images in smart groups not
    /// judged yet; none at 0.
    static func readingLine(_ count: UInt32) -> String? {
        switch count {
        case 0: nil
        case 1: "Still reading 1 image"
        default: "Still reading \(Int(count).formatted()) images"
        }
    }

    /// "Slim GarageBand needs an administrator, which comes with the admin
    /// helper.": rows that free nothing without one.
    static func adminNote(_ rows: [SuggestionRow]) -> String? {
        guard !rows.isEmpty else { return nil }
        let names = SafeClean.list(rows.map(\.title))
        return "\(names) \(rows.count == 1 ? "needs" : "need") an administrator, which comes with the admin helper."
    }
}

/// The rows split by safety, in their order (design 2026-11-18, B,
/// refined): the group that frees more first (safe first on a tie), each
/// showing its first `shown` rows until opened.
struct SuggestionGroups {
    struct Group {
        var safety: SafetyLevel
        var rows: [SuggestionRow]
        var bytes: UInt64 { rows.reduce(0) { $0.saturatingAdd($1.reclaimable) } }
        var key: String { safety == .safe ? "safe" : "review" }
    }

    var safe: [SuggestionRow]
    var review: [SuggestionRow]

    /// "Couldn't tell"'s key in `SuggestionsModel.expandedGroups`.
    static let couldntTellKey = "couldntTell"
    /// How many rows a closed group shows.
    static let shown = 4

    init(rows: [SuggestionRow]) {
        safe = rows.filter { $0.safety == .safe }
        review = rows.filter { $0.safety == .review }
    }

    /// The non-empty groups, the one that frees more first.
    var ordered: [Group] {
        let s = Group(safety: .safe, rows: safe), r = Group(safety: .review, rows: review)
        return (r.bytes > s.bytes ? [r, s] : [s, r]).filter { !$0.rows.isEmpty }
    }

    /// The rows a group shows: all when open, or when hiding would leave
    /// just one row behind "Show 1 more".
    static func visible(_ rows: [SuggestionRow], expanded: Bool) -> [SuggestionRow] {
        expanded || rows.count <= shown + 1 ? rows : Array(rows.prefix(shown))
    }

    /// "Show 26 more · 9.4 GB" while closed, "Show fewer" while open; none
    /// when the group shows everything anyway.
    /// The footer's two parts: "Show 23 more" and the hidden rows' size.
    static func toggle(_ rows: [SuggestionRow], expanded: Bool,
                       binary: Bool = false) -> (title: String, size: String?)? {
        guard rows.count > shown + 1 else { return nil }
        if expanded { return ("Show fewer", nil) }
        let hidden = rows.dropFirst(shown)
        let bytes = hidden.reduce(UInt64(0)) { $0.saturatingAdd($1.reclaimable) }
        return ("Show \(hidden.count) more", ByteFormat.string(bytes, binary: binary))
    }

    static func toggleLine(_ rows: [SuggestionRow], expanded: Bool, binary: Bool = false) -> String? {
        guard rows.count > shown + 1 else { return nil }
        if expanded { return "Show fewer" }
        let hidden = rows.dropFirst(shown)
        let bytes = hidden.reduce(UInt64(0)) { $0.saturatingAdd($1.reclaimable) }
        return "Show \(hidden.count) more · \(ByteFormat.string(bytes, binary: binary))"
    }

    static func title(_ safety: SafetyLevel) -> String {
        switch safety {
        case .safe: "Safe to clean"
        case .review: "Review first"
        }
    }

    /// The card's note beside its title.
    static func note(_ safety: SafetyLevel) -> String? {
        switch safety {
        case .safe: "Nothing breaks"
        case .review: nil // "Review first" already says you decide
        }
    }

    /// The card's symbol, in its safety's colour.
    static func symbol(_ safety: SafetyLevel) -> String {
        switch safety {
        case .safe: "checkmark.circle"
        case .review: "eye"
        }
    }

    /// "Safe to clean · 7.3 GB"
    static func heading(_ safety: SafetyLevel, bytes: UInt64, binary: Bool = false) -> String {
        "\(title(safety)) · \(ByteFormat.string(bytes, binary: binary))"
    }
}

/// An 8 pt rounded square in a safety level's chart colour (the
/// inspector ring's).
struct SafetySwatch: View {
    let safety: GrainSafety
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let theme: ThemeID = colorScheme == .dark ? .dark : .light
        RoundedRectangle(cornerRadius: 2)
            .fill(Color(nsColor: Palette.chartSafety(safety, theme: theme).nsColor))
            .frame(width: 8, height: 8)
            .accessibilityHidden(true)
    }
}

/// The quiet note when pass 1 found Spotlight off (spec §6.1, §8): what
/// Grain goes by instead, and how to turn Spotlight on behind "Show how".
struct SpotlightNote: View {
    /// The last-opened fallback found dates (else: nothing to go by).
    var fallback: Bool
    @State private var showing: Bool

    init(fallback: Bool, open: Bool = false) {
        self.fallback = fallback
        _showing = State(initialValue: open)
    }

    /// One sentence, always shown.
    static func text(fallback: Bool) -> String {
        fallback ? "Spotlight is off, so Grain goes by the dates files keep themselves."
            : "Spotlight is off, so Grain can't tell which files you've stopped using."
    }

    /// The rest, behind "Show how", before how to turn Spotlight on.
    static func more(fallback: Bool) -> String {
        fallback ? "Some suggestions use fixed waits instead of your habits, and go no higher than "
            + "\u{201C}Fairly sure\u{201D}. With Spotlight on, Grain learns your habits sooner."
            : "Turning Spotlight on lets it suggest them."
    }

    static let showHow = "Show how"
    static let how = "In System Settings \u{203A} Spotlight, open Spotlight Privacy and remove your home folder or "
        + "disk if it is listed. If indexing was turned off in Terminal, turn it on again with: "
        + "sudo mdutil -i on /System/Volumes/Data"
    static let settingsURL = URL(string: "x-apple.systempreferences:com.apple.Spotlight-Settings.extension")!

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(Self.text(fallback: fallback)).auditText()
                .foregroundStyle(Tokens.ink3)
                .fixedSize(horizontal: false, vertical: true)
            Button { showing.toggle() } label: {
                HStack(spacing: 3) {
                    Text(Self.showHow).auditText()
                    Image(systemName: "chevron.right")
                        .font(.system(size: 9, weight: .semibold))
                        .rotationEffect(.degrees(showing ? 90 : 0))
                }
                .foregroundStyle(Tokens.accent)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityValue(showing ? "expanded" : "collapsed")
            if showing {
                VStack(alignment: .leading, spacing: 6) {
                    Text(Self.more(fallback: fallback)).auditText()
                        .foregroundStyle(Tokens.ink2)
                        .fixedSize(horizontal: false, vertical: true)
                    Text(Self.how).auditText()
                        .foregroundStyle(Tokens.ink2)
                        .textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                    Button { NSWorkspace.shared.open(Self.settingsURL) } label: {
                        Text("Open Spotlight settings").auditText()
                    }
                    .controlSize(.small)
                }
                .transition(.opacity)
            }
        }
        .font(.system(size: 12))
        .animation(Motion.reduceMotion ? Motion.reduced : Motion.snap, value: showing)
    }
}

/// The hero's quiet side on Suggestions: when the disk was last scanned
/// and "Scan again".
struct ScanStatus: View {
    let app: AppModel
    @State private var asking = false

    static let askTitle = "Scan the disk again?"
    static let askText = "A full scan takes a few minutes. Grain stays usable meanwhile, and suggestions update "
        + "when it ends."

    var body: some View {
        if let line = Self.line(app.lastScanned, now: Date()) {
            VStack(alignment: .trailing, spacing: 6) {
                HStack(spacing: 5) {
                    Image(systemName: "clock.arrow.circlepath").font(.system(size: 11))
                    Text(line).auditText()
                }
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink3)
                Button { asking = true } label: { Text(Self.again).auditText() }
                    .controlSize(.small)
                    .confirmationDialog(Self.askTitle, isPresented: $asking) {
                        Button("Scan") { Task { await app.scanTapped() } }
                        Button("Cancel", role: .cancel) {}
                    } message: {
                        Text(Self.askText).auditText()
                    }
                    .disabled({ if case .scanning = app.phase { true } else { false } }())
                    .help("Scans the whole disk again (a few minutes), so suggestions reflect what's there now")
            }
            .fixedSize()
        }
    }

    static let again = "Scan again"

    /// "Scanned 2 minutes ago"
    static func line(_ last: Date?, now: Date) -> String? {
        guard let last else { return nil }
        return "Scanned \(ScanAge.ago(seconds: now.timeIntervalSince(last)))"
    }
}

/// "Fairly sure" said once on a group, with why: Spotlight is off, so
/// Grain goes by the dates files keep themselves.
struct FairlySureNote: View {
    static let help = "Spotlight is off, so Grain goes by the dates files keep themselves and is fairly sure, not "
        + "sure, about these. Turn Spotlight on for surer suggestions."

    var body: some View {
        HStack(spacing: 4) {
            Image(systemName: "info.circle").font(.system(size: 11))
            Text(ConfidenceLevel.medium.rowWord ?? "Fairly sure").auditText()
        }
        .font(.system(size: 11))
        .foregroundStyle(Tokens.ink3)
        .fixedSize()
        .help(Self.help)
        .accessibilityElement(children: .combine)
        .accessibilityHint(Self.help)
    }
}
