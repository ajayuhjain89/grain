import SwiftUI
@preconcurrency import GrainFFI

/// What a history row shows on its right.
enum HistoryRowState: Equatable {
    /// Still in the Trash: the Put back button.
    case inTrash
    /// Put back: the row at 50 % with "Put back", no button.
    case putBack
    /// It left the Trash: "Emptied from the Trash", no button.
    case emptied
    /// A command run: "Ran", "Stopped" (D7) or "Failed"; nothing to put
    /// back.
    case ran
    case stopped
    case failed

    init(_ model: HistoryModel, _ e: HistoryEntry) {
        if e.kind == .command {
            self = e.stopped ? .stopped : (e.exit ?? 0) == 0 ? .ran : .failed
        } else if e.putBackAt != nil {
            self = .putBack
        } else if model.canPutBack(e) {
            self = .inTrash
        } else {
            self = .emptied
        }
    }
}

/// Over time › Cleanup history: the page (mockup `drawHistory`, §29) with
/// its inspector beside it.
struct HistoryScreen: View {
    let app: AppModel
    var windowWidth: CGFloat = 1280
    @State private var model = HistoryModel()
    private let mover: any FileMover = SystemFileMover()

    var body: some View {
        let placement = InspectorPlacement(windowWidth: windowWidth)
        HStack(spacing: 0) {
            HistoryPage(model: model, binary: app.settings.binary, putBack: putBack)
                .overlay(alignment: .trailing) {
                    if case .overlay = placement { panel(placement) }
                }
            if case .docked = placement { panel(placement) }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(ReclaimStyle.page)
        .toasts(app.toasts)
        .task(id: app.contentVersion) { await reload() }
    }

    private func panel(_ placement: InspectorPlacement) -> some View {
        InspectorPanel(placement: placement, surface: ReclaimStyle.page) {
            HistoryInspector(model: model, binary: app.settings.binary)
        }
    }

    private func reload() async {
        guard let engine = app.engine else { return }
        await model.load(engine: engine, mover: mover)
    }

    private func putBack(_ e: HistoryEntry) {
        guard let trash = app.trash else { return }
        nonisolated(unsafe) let entry = e
        Task {
            await trash.putBack([entry])
            await reload()
        }
    }
}

/// The page: the freed total, then the days and their rows.
struct HistoryPage: View {
    let model: HistoryModel
    var binary = false
    let putBack: (HistoryEntry) -> Void

    @Environment(\.colorScheme) private var scheme

    /// A source's colour in the ring and its key: the three cleanup pages
    /// keep theirs; any other source (List, Disk map, Gallery) takes the next
    /// unused one, so every part of the ring has a colour its key names (they
    /// were all grey).
    static func colour(_ source: String, among sources: [String] = []) -> Color {
        switch source {
        case SuggestionsModel.source: return Tokens.accent
        case JunkModel.source: return Color(nsColor: Palette.chartSafety(.safe, theme: .light).nsColor)
        case DuplicatesModel.source: return Color(nsColor: Palette.chartSafety(.review, theme: .light).nsColor)
        default:
            let spare: [GrainCategory] = [.archives, .photos, .audio, .projects]
            let others = sources.filter {
                ![SuggestionsModel.source, JunkModel.source, DuplicatesModel.source].contains($0)
            }
            guard let i = others.firstIndex(of: source) else { return Color(white: 0.6) }
            return Color(nsColor: Palette.fill(spare[i % spare.count], tone: 0, theme: .light).nsColor)
        }
    }

    static let label = "Freed with Grain"

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                let sources = model.bySource
                let names = sources.map(\.0)
                ReclaimHero(shares: sources.map { HeroShare(bytes: $0.1, colour: Self.colour($0.0, among: names)) },
                            label: Self.label, headline: ByteFormat.string(model.freedTotal, binary: binary)) {
                    ForEach(Array(sources.prefix(3).enumerated()), id: \.offset) { _, s in
                        KeyChip(dot: AnyShapeStyle(Self.colour(s.0, among: names)), title: s.0,
                                value: ByteFormat.string(s.1, binary: binary))
                    }
                    let back = model.entries.filter { $0.putBackAt != nil }.count
                    if back > 0 {
                        // Not a part of the ring: no dot.
                        KeyChip(dot: nil, title: "Put back", value: back == 1 ? "1 item" : "\(back) items")
                    }
                }
                .help(model.cleanups == 1 ? "1 cleanup" : "\(model.cleanups) cleanups")
                .padding(.bottom, 28)
                if let error = model.error {
                    Text(error).auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink3)
                        .padding(.horizontal, 16)
                }
                let days = model.days
                if days.isEmpty, model.error == nil {
                    Text("Nothing cleaned yet. Everything Grain moves to the Trash shows up here.").auditText()
                        .font(.system(size: 13))
                        .foregroundStyle(Tokens.ink2)
                        .padding(.horizontal, 16)
                }
                ForEach(days) { day in
                    GroupHeader(title: day.title, note: nil,
                                size: ByteFormat.string(day.entries.reduce(UInt64(0)) { $0.saturatingAdd($1.bytes) },
                                                        binary: binary))
                    VStack(alignment: .leading, spacing: 0) {
                        ForEach(Array(day.entries.enumerated()), id: \.element.id) { i, e in
                            if i > 0 { CardDivider() }
                            HistoryRow(model: model, entry: e, binary: binary, putBack: putBack)
                        }
                    }
                    .well()
                    .padding(.bottom, 28)
                }
            }
            .frame(maxWidth: PageLayout.maxWidth, alignment: .leading)
            .padding(EdgeInsets(top: 16, leading: 44, bottom: 56, trailing: 44))
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

/// One trashed item: the icon tile, the name over "Moved to Trash at
/// 14:05 · from Disk map", the size in a 70 pt column and Put back (or
/// its state) in a 96 pt column.
struct HistoryRow: View {
    let model: HistoryModel
    let entry: HistoryEntry
    var binary = false
    let putBack: (HistoryEntry) -> Void

    var body: some View {
        let state = HistoryRowState(model, entry)
        HStack(spacing: 12) {
            ItemIconView(id: entry.kind == .command ? "command:\(entry.source)" : nil,
                         path: entry.kind == .command ? nil
                             : FileManager.default.fileExists(atPath: entry.trashPath) ? entry.trashPath : entry.originalPath,
                         name: HistoryModel.name(entry), size: 32)
            VStack(alignment: .leading, spacing: 2) {
                Text(HistoryModel.name(entry)).auditText(allowsTruncation: true)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(Tokens.ink)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .help(HistoryModel.name(entry))
                // One line when it fits; in a narrow window the source goes
                // on a line of its own (never a line starting with "·").
                let (when, from) = model.line(entry)
                ViewThatFits(in: .horizontal) {
                    Text("\(when) \(from)").auditText()
                        .lineLimit(1)
                        .fixedSize()
                    VStack(alignment: .leading, spacing: 1) {
                        Text(when).auditText(allowsTruncation: true).lineLimit(1)
                        Text(from).auditText(allowsTruncation: true).lineLimit(1)
                    }
                }
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink3)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            SizeText(text: ByteFormat.string(entry.bytes, binary: binary))
                .frame(width: 64, alignment: .trailing)
            Group {
                switch state {
                case .inTrash:
                    Button("Put back") { putBack(entry) }
                        .controlSize(.small)
                        .accessibilityLabel("Put back \(HistoryModel.name(entry))")
                case .putBack:
                    HistoryBadge(symbol: "checkmark", title: "Put back")
                        .help("Back where it was; it frees nothing now")
                case .emptied:
                    HistoryBadge(symbol: "trash.slash", title: "Emptied")
                        .help("Emptied from the Trash, so it can't be put back")
                case .ran, .stopped, .failed:
                    Text(HistoryRow.status(state)).auditText()
                        .font(.system(size: 12))
                        .help(HistoryItemDetail.whatHappens(state))
                        .foregroundStyle(state == .ran ? Tokens.ink3 : Tokens.ink2)
                }
            }
            .frame(width: 96, alignment: .trailing)
        }
        .padding(.vertical, 9)
        .padding(.leading, 12)
        .padding(.trailing, 16)
        .contentShape(Rectangle())
        .onHover { inside in
            if inside {
                model.hovered = entry
            } else if model.hovered?.id == entry.id {
                model.hovered = nil
            }
        }
        // Its own element whose children (Put back) stay reachable: a
        // combined row hid every Put back but the first from VoiceOver.
        .accessibilityElement(children: .contain)
    }

    /// "Stopped", "Failed", "Ran": a command run's status.
    static func status(_ state: HistoryRowState) -> String {
        switch state {
        case .stopped: "Stopped"
        case .failed: "Failed"
        default: "Ran"
        }
    }

    /// A terminal for a command run; a folder for a name without an
    /// extension, else a document.
    static func symbol(_ e: HistoryEntry) -> String {
        if e.kind == .command { return "terminal" }
        return URL(filePath: e.originalPath).pathExtension.isEmpty ? "folder" : "doc"
    }
}

/// The inspector: "Freed with Grain", the total, the count, by month and
/// by source, and "How it works"; a hovered row shows its own detail.
struct HistoryInspector: View {
    let model: HistoryModel
    var binary = false

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                if let e = model.hovered {
                    HistoryItemDetail(model: model, entry: e, binary: binary)
                } else {
                    summary
                }
            }
            .padding(26)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private var summary: some View {
        // The total and the sources are the page's hero: the inspector
        // shows what the page can't.
        VStack(alignment: .leading, spacing: 0) {
            Text(model.cleanups == 1 ? "1 cleanup" : "\(model.cleanups) cleanups").auditText()
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(Tokens.ink)
            InspectorHeading("By month")
            MonthColumns(months: model.byMonth)
            // What the rows show one at a time (option A, 2026-11-29).
            let trashes = model.entries.filter { $0.kind == .trash && $0.putBackAt == nil }
            if !trashes.isEmpty {
                let still = trashes.filter { model.canPutBack($0) }.reduce(UInt64(0)) { $0.saturatingAdd($1.reclaimable) }
                let gone = trashes.filter { model.isEmptied($0) }.reduce(UInt64(0)) { $0.saturatingAdd($1.reclaimable) }
                InspectorHeading("Where it is now")
                PanelRow(title: "Still in the Trash", value: ByteFormat.string(still, binary: binary),
                         detail: "Put back works until the Trash is emptied", first: true)
                PanelRow(title: "Emptied for good", value: ByteFormat.string(gone, binary: binary))
                if let biggest = trashes.max(by: { $0.reclaimable < $1.reclaimable }) {
                    InspectorHeading("Largest cleanup")
                    PanelRow(title: (biggest.originalPath as NSString).lastPathComponent,
                             value: ByteFormat.string(biggest.reclaimable, binary: binary),
                             detail: biggest.originalPath, first: true)
                    PanelRow(title: "From", value: biggest.source)
                }
            }
            HowItWorks()
                .padding(.top, 30)
        }
    }
}

/// A row's quiet state: a symbol and a word in a capsule.
struct HistoryBadge: View {
    let symbol: String
    let title: String

    var body: some View {
        // Plain text, no capsule: a state, never mistaken for the Put back
        // button of a row still in the Trash.
        HStack(spacing: 4) {
            Image(systemName: symbol).font(.system(size: 10, weight: .semibold))
            Text(title).auditText()
        }
        .font(.system(size: 12))
        .foregroundStyle(Tokens.ink3)
        .fixedSize()
    }
}

/// Six 90 pt columns in `ok`; the earlier months at 35 %. With nothing
/// freed in them, a sentence instead of six empty columns.
private struct MonthColumns: View {
    let months: [(String, UInt64)]

    static let none = "Nothing freed in the last six months. What you clean up shows here, month by month."

    var body: some View {
        if months.allSatisfy({ $0.1 == 0 }) {
            Text(Self.none).auditText()
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink2)
                .fixedSize(horizontal: false, vertical: true)
        } else {
            columns
        }
    }

    @ViewBuilder private var columns: some View {
        let top = max(1, months.map(\.1).max() ?? 1)
        HStack(alignment: .bottom, spacing: 8) {
            ForEach(Array(months.enumerated()), id: \.offset) { i, m in
                VStack(spacing: 4) {
                    RoundedRectangle(cornerRadius: 3)
                        .fill(Tokens.ok.opacity(i == months.count - 1 ? 1 : 0.35))
                        .frame(height: max(2, 90 * CGFloat(Double(m.1) / Double(top))))
                        .frame(height: 90, alignment: .bottom)
                    Text(m.0).auditText()
                        .font(.system(size: 10))
                        .foregroundStyle(Tokens.ink3)
                }
                .frame(maxWidth: .infinity)
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(months.map { "\($0.0) \(ByteFormat.string($0.1))" }.joined(separator: ", "))
    }
}

/// Horizontal bars: source, value, a bar of its share.
private struct SourceBars: View {
    let sources: [(String, UInt64)]
    var binary = false

    var body: some View {
        let top = max(1, sources.first?.1 ?? 1)
        VStack(alignment: .leading, spacing: 10) {
            ForEach(Array(sources.enumerated()), id: \.offset) { _, s in
                VStack(alignment: .leading, spacing: 4) {
                    HStack {
                        Text(s.0).auditText().font(.system(size: 12)).foregroundStyle(Tokens.ink)
                        Spacer()
                        Text(ByteFormat.string(s.1, binary: binary)).auditText()
                            .font(.system(size: 12)).monospacedDigit().foregroundStyle(Tokens.ink2)
                    }
                    GeometryReader { geo in
                        Capsule().fill(Tokens.hover)
                            .overlay(alignment: .leading) {
                                Capsule().fill(Tokens.ok)
                                    .frame(width: max(4, geo.size.width * CGFloat(Double(s.1) / Double(top))))
                            }
                    }
                    .frame(height: 5)
                }
                .accessibilityElement(children: .combine)
            }
        }
    }
}

/// The collapsed "How it works".
private struct HowItWorks: View {
    // The same quiet link as every other panel's "How it works".
    var body: some View {
        InspectorAbout(title: "How it works",
                       text: "Grain only ever moves things to the Trash. While an item is still there, Put back "
                           + "returns it to exactly where it was.")
    }
}

/// A hovered row (`.historyItem`): name, when, size, source, its share of
/// everything freed, the original location and what Put back does.
struct HistoryItemDetail: View {
    let model: HistoryModel
    let entry: HistoryEntry
    var binary = false

    static func whatHappens(_ state: HistoryRowState) -> String {
        switch state {
        case .inTrash: "In the Trash. Put back returns it exactly where it was."
        case .putBack: "Put back. It's in its original location again."
        case .emptied: "Emptied from the Trash. It can't be put back."
        case .ran: "A command Grain ran. It can't be undone."
        case .stopped: "You stopped this command. What it removed before it stopped can't be undone."
        case .failed: "The command failed, so Grain counts nothing as freed."
        }
    }

    var body: some View {
        let share = model.freedTotal == 0 ? 0 : min(1, Double(entry.reclaimable) / Double(model.freedTotal))
        VStack(alignment: .leading, spacing: 0) {
            Text(HistoryModel.name(entry)).auditText()
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(Tokens.ink)
                .lineLimit(2)
            Text(model.when(entry)).auditText()
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink3)
                .padding(.top, 2)
            Text(ByteFormat.string(entry.bytes, binary: binary)).auditText()
                .font(.system(size: 32, weight: .semibold))
                .monospacedDigit()
                .tracking(-0.64)
                .foregroundStyle(Tokens.ink)
                .padding(.top, 14)
            Text("from \(entry.source)").auditText()
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink2)
            InspectorHeading("Share of everything freed")
            GeometryReader { geo in
                Capsule().fill(Tokens.hover)
                    .overlay(alignment: .leading) {
                        Capsule().fill(Tokens.ok).frame(width: max(4, geo.size.width * share))
                    }
            }
            .frame(height: 6)
            Text("\(Int((share * 100).rounded()))% of \(ByteFormat.string(model.freedTotal, binary: binary))").auditText()
                .font(.system(size: 11))
                .monospacedDigit()
                .foregroundStyle(Tokens.ink3)
                .padding(.top, 4)
            InspectorHeading(entry.kind == .command ? "Command" : "Original location")
            Text(entry.kind == .command ? HistoryModel.name(entry) : entry.originalPath).auditText()
                .font(.system(size: 11, design: .monospaced))
                .foregroundStyle(Tokens.ink2)
                .textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
            Text(Self.whatHappens(HistoryRowState(model, entry))).auditText()
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink2)
                .fixedSize(horizontal: false, vertical: true)
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Tokens.hover, in: RoundedRectangle(cornerRadius: 10))
                .padding(.top, 30)
        }
    }
}
