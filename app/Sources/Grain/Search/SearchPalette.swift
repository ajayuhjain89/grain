import SwiftUI
@preconcurrency import GrainFFI

/// The ⌘K palette (mockup `.pal`, design §16): a 24 % black veil, and over
/// it a 620 pt glass panel 110 pt from the top, at most 520 pt tall. The
/// field, the token chips, the hits grouped as Categories, Folders and
/// Files, then the key hints and the timing. ↑↓ move, Return flies to the
/// hit, ⌘Return reveals it in Finder, Esc (or a click on the veil) closes.
struct SearchPalette: View {
    @Bindable var model: SearchModel
    var binary = false
    /// Return on a hit.
    let fly: (SearchHit) -> Void
    /// ⌘Return on a hit.
    let reveal: (SearchHit) -> Void

    @FocusState private var fieldFocused: Bool

    var body: some View {
        ZStack(alignment: .top) {
            Color.black.opacity(0.24)
                .contentShape(Rectangle())
                .onTapGesture { model.close() }
                .accessibilityHidden(true)
            panel
                .padding(.top, 110)
        }
        .onAppear { fieldFocused = true }
    }

    private var panel: some View {
        VStack(alignment: .leading, spacing: 0) {
            field
            chips
            Rectangle().fill(Tokens.line).frame(height: 0.5)
            results
            Rectangle().fill(Tokens.line).frame(height: 0.5)
            footer
        }
        .frame(width: 620)
        .background(Tokens.pop, in: RoundedRectangle(cornerRadius: 16))
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 16))
        .overlay(RoundedRectangle(cornerRadius: 16).strokeBorder(Tokens.line2, lineWidth: 0.5))
        .clipShape(RoundedRectangle(cornerRadius: 16))
        // CSS `0 30px 80px rgba(0,0,0,.3)`: a blur of 80 is a radius of 40.
        .shadow(color: .black.opacity(0.3), radius: 40, y: 30)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Search")
    }

    // MARK: - the field

    private var field: some View {
        TextField("", text: $model.query, prompt: Text(SearchModel.placeholder).foregroundStyle(Tokens.ink3))
            .textFieldStyle(.plain)
            .font(.system(size: 20))
            .foregroundStyle(Tokens.ink)
            .focused($fieldFocused)
            .padding(EdgeInsets(top: 18, leading: 52, bottom: 16, trailing: 20))
            .overlay(alignment: .leading) {
                Image(systemName: "magnifyingglass")
                    .symbolRenderingMode(.hierarchical)
                    .font(.system(size: 20))
                    .foregroundStyle(Tokens.ink3)
                    .padding(.leading, 20)
                    .accessibilityHidden(true)
            }
            .onKeyPress(.upArrow) {
                model.move(-1)
                return .handled
            }
            .onKeyPress(.downArrow) {
                model.move(1)
                return .handled
            }
            .onKeyPress(.return, phases: .down) { press in
                guard let hit = model.selectedHit else { return .handled }
                if press.modifiers.contains(.command) { reveal(hit) } else { fly(hit) }
                return .handled
            }
            .onKeyPress(.escape) {
                model.close()
                return .handled
            }
            .accessibilityLabel("Search files, folders and categories")
    }

    private var chips: some View {
        HStack(spacing: 6) {
            if let name = model.withinName {
                Text("In \(name)").auditText()
                    .font(.system(size: 11, weight: .medium))
                    .foregroundStyle(Tokens.accentInk)
                    .padding(.horizontal, 8)
                    .frame(height: 22)
                    .background(Tokens.accentSoft, in: Capsule())
            }
            ForEach(SearchModel.tokens, id: \.self) { token in
                Button {
                    model.append(token: token)
                    fieldFocused = true
                } label: {
                    Text(token).auditText()
                        .font(.system(size: 11, design: .monospaced))
                        .foregroundStyle(Tokens.ink2)
                        .padding(.horizontal, 8)
                        .frame(height: 22)
                        .background(Tokens.hover, in: Capsule())
                        .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .help("Add \(token) to the search")
            }
            Spacer(minLength: 0)
        }
        .padding(EdgeInsets(top: 0, leading: 20, bottom: 12, trailing: 20))
    }

    // MARK: - the hits

    private var results: some View {
        ScrollViewReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    if let message = model.message {
                        Text(message).auditText()
                            .font(.system(size: 13))
                            .foregroundStyle(Tokens.ink3)
                            .padding(EdgeInsets(top: 14, leading: 20, bottom: 14, trailing: 20))
                    }
                    let groups = model.groups
                    let offsets = Self.offsets(groups)
                    ForEach(Array(groups.enumerated()), id: \.element.id) { g, group in
                        Text(group.title).auditText()
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(Tokens.ink3)
                            .padding(EdgeInsets(top: 10, leading: 20, bottom: 4, trailing: 20))
                            .accessibilityAddTraits(.isHeader)
                        ForEach(Array(group.hits.enumerated()), id: \.offset) { i, hit in
                            let index = offsets[g] + i
                            SearchRow(hit: hit, selected: index == model.selected, binary: binary)
                                .id(index)
                                .onTapGesture {
                                    model.select(index)
                                    fly(hit)
                                }
                                .onHover { inside in if inside { model.select(index) } }
                        }
                    }
                }
                .padding(.bottom, 8)
            }
            .frame(height: Self.resultsHeight(groups: model.groups, message: model.message != nil))
            .onChange(of: model.selected) { _, i in proxy.scrollTo(i) }
        }
    }

    /// The hits' height: their content, up to what keeps the panel within
    /// 520 pt (the field, chips and footer take the rest).
    static func resultsHeight(groups: [SearchModel.Group], message: Bool) -> CGFloat {
        let content = groups.reduce(CGFloat(message ? 44 : 0)) {
            $0 + rowHeaderHeight + CGFloat($1.hits.count) * rowHeight
        }
        return min(content + 8, maxResultsHeight)
    }

    static let rowHeight: CGFloat = 44
    static let rowHeaderHeight: CGFloat = 29
    /// 520 pt less the field (60), the chips (34), the footer (34) and the
    /// dividers.
    static let maxResultsHeight: CGFloat = 391

    /// Where each group's rows start in `model.rows`.
    private static func offsets(_ groups: [SearchModel.Group]) -> [Int] {
        var out: [Int] = []
        var at = 0
        for g in groups {
            out.append(at)
            at += g.hits.count
        }
        return out
    }

    private var footer: some View {
        HStack {
            Text("↑↓ move   ↩ fly to   ⌘↩ reveal   esc close").auditText()
            Spacer(minLength: 12)
            Text(model.elapsedText).auditText()
                .monospacedDigit()
        }
        .font(.system(size: 11))
        .foregroundStyle(Tokens.ink3)
        .padding(.horizontal, 20)
        .frame(height: 34)
    }
}

/// A hit: a 26 pt tinted icon with radius 7, the name (cut at the end; the
/// whole name in the help tag) over the path in 11 pt `ink3`, and the size
/// in 12 pt tabular figures on the right. The selected row is the accent
/// with white text.
struct SearchRow: View {
    let hit: SearchHit
    let selected: Bool
    var binary = false

    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let theme: ThemeID = colorScheme == .dark ? .dark : .light
        let category = GrainCategory(rawValue: hit.category)
        let ramp = category?.ramp ?? .gray
        HStack(spacing: 10) {
            Image(systemName: symbol(category))
                .symbolRenderingMode(.hierarchical)
                .font(.system(size: 13))
                .foregroundStyle(Color(nsColor: Palette.ink(ramp, theme: theme).nsColor))
                .frame(width: 26, height: 26)
                .background(Color(nsColor: Palette.fill(ramp, tone: 0, theme: theme).nsColor),
                            in: RoundedRectangle(cornerRadius: 7))
            VStack(alignment: .leading, spacing: 1) {
                Text(hit.name).auditText(allowsTruncation: true)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(selected ? Color.white : Tokens.ink)
                    .lineLimit(1)
                    .truncationMode(.tail)
                    .help(hit.name)
                if !hit.path.isEmpty {
                    Text(hit.path).auditText(allowsTruncation: true)
                        .font(.system(size: 11))
                        .foregroundStyle(selected ? Color.white.opacity(0.85) : Tokens.ink3)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .help(hit.path)
                }
            }
            Spacer(minLength: 12)
            Text(ByteFormat.string(hit.bytes, binary: binary)).auditText()
                .font(.system(size: 12))
                .monospacedDigit()
                .tracking(-0.24)
                .foregroundStyle(selected ? Color.white : Tokens.ink2)
        }
        .padding(.horizontal, 12)
        .frame(height: SearchPalette.rowHeight)
        .background(selected ? Tokens.accentFill : .clear, in: RoundedRectangle(cornerRadius: 9))
        .padding(.horizontal, 8)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
    }

    private func symbol(_ category: GrainCategory?) -> String {
        switch hit.group {
        case .folder: "folder.fill"
        case .category, .file: category?.symbol ?? "doc"
        }
    }
}
