import AppKit
import SwiftUI
@preconcurrency import GrainFFI

/// The file gallery (design §7, Task 33): the level's total and count, then
/// its files as cards in an adaptive grid (168 pt minimum, 22 pt apart),
/// each with a Quick Look thumbnail. Click, ⌘-click and ⇧-click select;
/// dragging on the background draws a selection rectangle. Protected files
/// show a lock and, when clicked, why. Sorting or filtering moves the cards
/// to their places; removed ones fade out.
struct GalleryView: View {
    let model: GalleryModel
    let selection: SelectionModel
    /// The level's name and bytes (the header).
    let name: String
    let levelBytes: UInt64
    /// The level's category: the cards' tint and symbol.
    let category: GrainCategory?
    var binary = false
    /// The real path of a file, for its thumbnail and Reveal.
    var path: (NodeRef) async -> String? = { _ in nil }
    var onReveal: (ChildRow) -> Void = { _ in }
    /// Quick Look on a card (its hover button, a double-click).
    var onQuickLook: (ChildRow) -> Void = { _ in }
    /// A right-click menu entry on a card.
    var onMenu: (ContextAction, ChildRow) -> Void = { _, _ in }
    /// A fly-to's pulse: the gallery scrolls to its card and rings it.
    var pulse: MapViewModel.Pulse?
    /// The pointer is over a card (`nil`: none): the inspector follows.
    var onHover: (ChildRow?) -> Void = { _ in }

    @State private var frames: [NodeRef: CGRect] = [:]
    @State private var band: CGRect?
    @Environment(\.displayScale) private var displayScale

    static let columns = [GridItem(.adaptive(minimum: 168), spacing: 22, alignment: .top)]

    var body: some View {
        ScrollViewReader { proxy in
            scroll
                // The cards may arrive after the pulse (a new level loading).
                .onChange(of: PulseScroll(pulse: pulse?.id, generation: model.generation), initial: true) {
                    guard let node = pulse?.node else { return }
                    withAnimation(Motion.reduceMotion ? nil : .spring(Motion.move)) {
                        proxy.scrollTo(node, anchor: .center)
                    }
                }
        }
    }

    private var scroll: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                header
                if let reason = selection.reason {
                    Label(reason, systemImage: "lock.fill")
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink2)
                        .padding(EdgeInsets(top: 0, leading: 30, bottom: 10, trailing: 30))
                        .transition(.opacity)
                }
                grid
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .coordinateSpace(name: Self.space)
        .onPreferenceChange(CardFrames.self) { frames = $0 }
        .overlay {
            if model.isEmptyFiltered {
                Text("Nothing matches these filters.").auditText()
                    .font(.system(size: 13))
                    .foregroundStyle(Tokens.ink3)
            }
        }
        .animation(Motion.reduceMotion ? Motion.reduced : Motion.snap, value: selection.reason)
    }

    nonisolated static let space = "gallery"

    private struct PulseScroll: Equatable {
        var pulse: UUID?
        var generation: Int
    }

    // MARK: - header

    private var header: some View {
        HStack(alignment: .bottom) {
            VStack(alignment: .leading, spacing: 4) {
                Text(ByteFormat.string(levelBytes, binary: binary)).auditText()
                    .font(.system(size: 36, weight: .semibold))
                    .monospacedDigit()
                    .tracking(-0.72)
                    .foregroundStyle(Tokens.ink)
                Text(model.countLine(name: name)).auditText()
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink3)
            }
            Spacer(minLength: 12)
            HStack(spacing: 4) {
                GallerySortButton(model: model)
                GalleryGroupButton(model: model)
            }
        }
        .padding(EdgeInsets(top: 10, leading: 30, bottom: 14, trailing: 30))
    }

    // MARK: - grid

    private var grid: some View {
        LazyVGrid(columns: Self.columns, alignment: .leading, spacing: 22, pinnedViews: []) {
            ForEach(model.sections) { section in
                Section {
                    ForEach(section.rows, id: \.cardID) { row in
                        card(row)
                    }
                } header: {
                    if let title = section.title {
                        Text(title).auditText()
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(Tokens.ink3)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.top, 6)
                            .accessibilityAddTraits(.isHeader)
                    }
                }
            }
        }
        .animation(Motion.reduceMotion ? Motion.reduced : .spring(Motion.move), value: model.generation)
        .padding(EdgeInsets(top: 8, leading: 28, bottom: 90, trailing: 28))
        .background {
            // The background takes the drags: a selection rectangle.
            Color.clear
                .contentShape(Rectangle())
                .gesture(bandGesture)
                .onTapGesture { selection.clear() }
        }
        .overlay(alignment: .topLeading) {
            if let band {
                Rectangle()
                    .fill(Tokens.accentSoft)
                    .overlay(Rectangle().strokeBorder(Tokens.accent, lineWidth: 1))
                    .frame(width: band.width, height: band.height)
                    .offset(x: band.minX - gridOrigin.x, y: band.minY - gridOrigin.y)
                    .allowsHitTesting(false)
            }
        }
        .onGeometryChange(for: CGPoint.self) { $0.frame(in: .named(Self.space)).origin } action: { gridOrigin = $0 }
    }

    @State private var gridOrigin: CGPoint = .zero

    private func card(_ row: ChildRow) -> some View {
        let id = row.cardID
        let locked = selection.locked[id] != nil
        return GalleryCard(row: row, category: category, selected: selection.isSelected(id), locked: locked,
                           binary: binary, scale: displayScale, pulse: pulse?.node == id ? pulse : nil,
                           path: path,
                           click: {
                               // The second click of a double-click previews the file.
                               if (NSApp.currentEvent?.clickCount ?? 1) >= 2 {
                                   onQuickLook(row)
                                   return
                               }
                               let flags = NSEvent.modifierFlags
                               selection.click(id, modifier: flags.contains(.shift) ? .shift
                                                   : flags.contains(.command) ? .command : .none)
                           },
                           reveal: { onReveal(row) }, quickLook: { onQuickLook(row) },
                           hover: { onHover($0 ? row : nil) })
            .contextMenu {
                ContextMenuContent(items: ContextMenu.items(for: row, binary: binary)) {
                    onMenu($0, row)
                }
            }
            .background {
                GeometryReader { geo in
                    Color.clear.preference(key: CardFrames.self, value: [id: geo.frame(in: .named(Self.space))])
                }
            }
            .transition(.opacity.animation(.easeOut(duration: 0.12)))
    }

    private var bandGesture: some Gesture {
        DragGesture(minimumDistance: 4, coordinateSpace: .named(Self.space))
            .onChanged { drag in
                if band == nil {
                    let flags = NSEvent.modifierFlags
                    selection.beginBand(extending: flags.contains(.command) || flags.contains(.shift))
                }
                let rect = CGRect(x: min(drag.startLocation.x, drag.location.x),
                                  y: min(drag.startLocation.y, drag.location.y),
                                  width: abs(drag.location.x - drag.startLocation.x),
                                  height: abs(drag.location.y - drag.startLocation.y))
                band = rect
                selection.updateBand(rect, frames: frames)
            }
            .onEnded { _ in
                band = nil
                selection.endBand()
            }
    }
}

extension ChildRow {
    /// A card's identity: its node (every file has one).
    var cardID: NodeRef { node ?? NodeRef(generation: 0, id: .max) }
}

/// Each card's frame in the gallery's space, for the selection rectangle.
struct CardFrames: PreferenceKey {
    static let defaultValue: [NodeRef: CGRect] = [:]
    static func reduce(value: inout [NodeRef: CGRect], nextValue: () -> [NodeRef: CGRect]) {
        value.merge(nextValue()) { $1 }
    }
}

/// One file (mockup `.card`): padding 7, radius 12, `hover` under the
/// pointer and `accentSoft` when selected. The 4:3 thumbnail sits on the
/// category's lightest tint with its symbol until Quick Look's arrives; the
/// name takes two lines; then "{size} · modified {age}". A selected card
/// shows the check, popping in from 0.6; a protected one a lock. On hover,
/// Quick Look and Reveal appear on the thumbnail.
struct GalleryCard: View {
    let row: ChildRow
    let category: GrainCategory?
    let selected: Bool
    let locked: Bool
    let binary: Bool
    let scale: CGFloat
    /// The fly-to's pulse on this card, if any.
    var pulse: MapViewModel.Pulse?
    let path: (NodeRef) async -> String?
    let click: () -> Void
    let reveal: () -> Void
    let quickLook: () -> Void
    let hover: (Bool) -> Void

    @State private var hovering = false
    @State private var image: NSImage?
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let theme: ThemeID = colorScheme == .dark ? .dark : .light
        let ramp = (GrainCategory(rawValue: row.category) ?? category)?.ramp ?? .gray
        VStack(alignment: .leading, spacing: 0) {
            thumbnail(ramp: ramp, theme: theme)
            Text(row.name).auditText(allowsTruncation: true)
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(Tokens.ink)
                .lineLimit(2)
                .help(row.name)
                .multilineTextAlignment(.leading)
                .frame(maxWidth: .infinity, minHeight: 31, alignment: .topLeading)
                .padding(.top, 9)
            Text(subtitle).auditText()
                .font(.system(size: 11))
                .monospacedDigit()
                .foregroundStyle(Tokens.ink3)
                .lineLimit(1)
                .padding(.top, 1)
        }
        .padding(7)
        .background(selected ? Tokens.accentSoft : hovering ? Tokens.hover : .clear,
                    in: RoundedRectangle(cornerRadius: 12))
        .overlay {
            if let pulse {
                TimelineView(.animation) { context in
                    PulseRing(phase: pulse.phase(at: context.date.timeIntervalSinceReferenceDate), radius: 12)
                }
                .allowsHitTesting(false)
            }
        }
        .contentShape(RoundedRectangle(cornerRadius: 12))
        .onTapGesture(perform: click)
        .onHover { inside in
            hovering = inside
            hover(inside)
        }
        .animation(Motion.snap, value: hovering)
        .task(id: row.cardID) { await loadThumbnail() }
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(row.name), \(subtitle)\(locked ? ", protected" : "")")
        .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
    }

    var subtitle: String {
        let age = AgeFormat.string(modified: row.modified)
        let size = ByteFormat.string(row.bytes, binary: binary)
        return age.isEmpty ? size : "\(size) · modified \(age)"
    }

    private func thumbnail(ramp: Ramp, theme: ThemeID) -> some View {
        Color(nsColor: Palette.fill(ramp, tone: 2, theme: theme).nsColor)
            .aspectRatio(4 / 3, contentMode: .fit)
            .overlay {
                if let image, !locked {
                    Image(nsImage: image)
                        .resizable()
                        .scaledToFill()
                        .transition(.opacity)
                } else {
                    Image(systemName: locked ? "lock.fill" : (GrainCategory(rawValue: row.category) ?? category)?
                        .symbol ?? "doc")
                        .symbolRenderingMode(.hierarchical)
                        .font(.system(size: 30))
                        .foregroundStyle(Color(nsColor: Palette.ink(ramp, theme: theme).nsColor))
                        .opacity(0.7)
                }
            }
            .clipShape(RoundedRectangle(cornerRadius: 9))
            .overlay(alignment: .topTrailing) {
                if selected {
                    Image(systemName: "checkmark.circle.fill")
                        .symbolRenderingMode(.palette)
                        .foregroundStyle(.white, Tokens.accent)
                        .font(.system(size: 20))
                        .padding(9)
                        .transition(Motion.reduceMotion ? .opacity : .scale(scale: 0.6).combined(with: .opacity))
                        .accessibilityHidden(true)
                }
            }
            .overlay(alignment: .bottomTrailing) {
                if hovering && row.node != nil {
                    HStack(spacing: 5) {
                        thumbnailButton("eye", help: "Quick Look", label: "Quick Look \(row.name)",
                                        action: quickLook)
                        thumbnailButton("magnifyingglass", help: "Reveal in Finder",
                                        label: "Reveal \(row.name) in Finder", action: reveal)
                    }
                    .padding(7)
                    .transition(.opacity)
                }
            }
            .animation(Motion.reduceMotion ? Motion.reduced : Motion.snap, value: selected)
    }

    /// A 24 pt glass button on the thumbnail.
    private func thumbnailButton(_ symbol: String, help: String, label: String,
                                 action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(Tokens.ink)
                .frame(width: 24, height: 24)
                .background(Tokens.glass, in: Circle())
                .background(.ultraThinMaterial, in: Circle())
        }
        .buttonStyle(.plain)
        .help(help)
        .accessibilityLabel(label)
    }

    private func loadThumbnail() async {
        guard let node = row.node, let path = await path(node) else { return }
        let made = await ThumbnailCache.shared.thumbnail(path: path, mtime: row.modified, size: row.bytes,
                                                         scale: scale)
        guard !Task.isCancelled, let made else { return }
        withAnimation(Motion.reduceMotion ? nil : .easeOut(duration: 0.2)) { image = made }
    }
}

/// The fly-to's two rings around a card (design §9.4), as the map draws
/// them around a block: each grows out to 10 pt over 1.1 s and fades.
struct PulseRing: View {
    let phase: Double?
    let radius: CGFloat

    var body: some View {
        if let phase, phase >= 0, phase < Double(Motion.Pulse.count) {
            let t = phase - phase.rounded(.down)
            let eased = 1 - (1 - t) * (1 - t)
            let grow = Motion.Pulse.radius.upperBound * CGFloat(eased)
            RoundedRectangle(cornerRadius: radius + grow)
                .strokeBorder(Tokens.accent, lineWidth: 2)
                .padding(-grow)
                .opacity(1 - eased)
        }
    }
}

/// "Sort: Size ⌄" in the gallery header.
private struct GallerySortButton: View {
    let model: GalleryModel
    @State private var open = false

    var body: some View {
        QuietMenuButton(title: model.sortTitle) { open.toggle() }
            .popover(isPresented: $open, arrowEdge: .bottom) {
                SortMenuContent(sort: model.sort, descending: model.descending) { key, descending in
                    Task { await model.setSort(key, descending: descending) }
                    open = false
                }
            }
    }
}

/// "Group: None ⌄" in the gallery header.
private struct GalleryGroupButton: View {
    @Bindable var model: GalleryModel
    @State private var open = false

    var body: some View {
        QuietMenuButton(title: model.groupTitle) { open.toggle() }
            .popover(isPresented: $open, arrowEdge: .bottom) {
                VStack(alignment: .leading, spacing: 0) {
                    Text("Group by").auditText()
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(Tokens.ink3)
                        .padding(EdgeInsets(top: 8, leading: 10, bottom: 4, trailing: 10))
                    ForEach(GalleryGroup.allCases, id: \.self) { g in
                        Button {
                            withAnimation(Motion.reduceMotion ? Motion.reduced : .spring(Motion.move)) {
                                model.group = g
                            }
                            open = false
                        } label: {
                            HStack(spacing: 8) {
                                Image(systemName: "checkmark")
                                    .font(.system(size: 11, weight: .semibold))
                                    .opacity(g == model.group ? 1 : 0)
                                    .frame(width: 14)
                                Text(g.title).auditText().font(.system(size: 13))
                                Spacer(minLength: 0)
                            }
                            .foregroundStyle(Tokens.ink)
                            .padding(.horizontal, 10)
                            .padding(.vertical, 5)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityAddTraits(g == model.group ? .isSelected : [])
                    }
                }
                .padding(6)
                .frame(width: 180)
            }
    }
}

/// A quiet "{title} ⌄" button (the gallery header's).
private struct QuietMenuButton: View {
    let title: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 4) {
                Text(title).auditText()
                Image(systemName: "chevron.down").font(.system(size: 9, weight: .semibold))
            }
            .font(.system(size: 12))
            .foregroundStyle(Tokens.ink2)
            .padding(.horizontal, 7)
            .frame(height: 26)
            .contentShape(Rectangle())
        }
        .buttonStyle(ToolbarButtonStyle())
    }
}
