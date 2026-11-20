import SwiftUI
@preconcurrency import GrainFFI

/// What "Probably important to you" says, apart from its view (tests read
/// it).
enum ProtectedText {
    static let title = "Probably important to you"

    /// The line under the title.
    static func intro(_ total: Int) -> String {
        let files = total == 1 ? "1 file" : "\(total.formatted()) files"
        return "Grain would have suggested \(files), but kept \(total == 1 ? "it" : "them") out because "
            + "\(total == 1 ? "it looks" : "they look") personal. Nothing here is suggested, cleaned or counted in "
            + "what you could free."
    }

    static let loading = "Reading the files kept out…"
    static let empty = "Nothing is kept out right now."
    static let notSensitive = "Not sensitive"
    static let notSensitiveHelp = "Grain may suggest this file if you stop using it. Only this file, never similar ones."
    static let showMore = "Show more"

    /// The confirmation before "Not sensitive" is applied (final review
    /// I5): "Mark passport.pdf as not sensitive?"
    static func askTitle(_ name: String) -> String { "Mark \(name) as not sensitive?" }
    static let askText = "Grain will be able to suggest this file. You can protect it again in Settings › Cleanup."

    /// A category's name for its heading (the engine's stable ids, spec
    /// §6.3).
    static func category(_ id: String) -> String {
        switch id {
        case "identity": "Identity documents"
        case "financial": "Money and tax"
        case "medical": "Medical"
        case "legal": "Legal and contracts"
        case "education_work": "Education and work"
        case "credentials": "Passwords and keys"
        case "communication": "Private messages"
        case "personal_media": "Personal photos and recordings"
        case "other": "Other personal files"
        default: id.replacingOccurrences(of: "_", with: " ").capitalized
        }
    }

    /// "Show 262 more"
    static func more(_ c: ProtectedState.Category) -> String {
        "Show \((c.count - c.items.count).formatted()) more"
    }
}

/// "Probably important to you" opened in place from the quiet line at the
/// end of Suggestions (spec §6.5, ruling F43): the breadcrumb back (⌘[ or
/// Esc), then each category with its count, its first 50 files and "Show
/// more"; each file with its reason and "Not sensitive". Lazy: a category
/// can hold hundreds of files. Space previews the file under the pointer.
struct ProtectedListView: View {
    let model: SuggestionsModel
    let state: ProtectedState

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                backButton
                header
                    .padding(.top, 18)
                    .padding(.bottom, 26)
                if !state.loaded {
                    PlaceholderRows(style: .system, label: ProtectedText.loading)
                        .transition(.opacity)
                } else if state.categories.isEmpty {
                    EmptyStateCard(symbol: "lock.shield.fill", title: ProtectedText.title, text: ProtectedText.empty)
                } else {
                    ForEach(state.categories) { category in
                        GroupHeader(title: ProtectedText.category(category.id), note: nil, size: nil) {
                            Text(category.count.formatted()).auditText()
                                .font(.system(size: 15, weight: .semibold))
                                .monospacedDigit()
                                .foregroundStyle(Tokens.ink)
                        }
                        ForEach(Array(category.items.enumerated()), id: \.element.key) { i, item in
                            let last = i == category.items.count - 1 && !category.hasMore
                            row(item)
                                .overlay(alignment: .top) { if i > 0 { CardDivider(leading: Self.dividerInset) } }
                                .cardPart(i == 0 && last ? .whole : i == 0 ? .top : last ? .bottom : .middle)
                                .padding(.bottom, last ? 28 : 0)
                                .transition(Motion.Rows.transition)
                        }
                        if category.hasMore {
                            CardFooterButton(title: ProtectedText.more(category), expanded: false,
                                             leading: Self.dividerInset) {
                                Task { await model.reclaim.moreProtected(category.id) }
                            }
                            .disabled(category.loadingMore)
                            .cardPart(.bottom)
                            .padding(.bottom, 28)
                        }
                    }
                }
            }
            .padding(EdgeInsets(top: 16, leading: 44, bottom: 40, trailing: 44))
            .frame(maxWidth: 860 + 88, alignment: .leading)
            .frame(maxWidth: .infinity, alignment: .leading)
            .animation(Motion.Rows.animation, value: state.items.map(\.key))
        }
    }

    /// The icon (20) past the row's 14 pt edge.
    private static let dividerInset: CGFloat = 14 + 20 + 12

    /// "‹ Suggestions": back to the list (⌘[).
    private var backButton: some View {
        Button { model.back() } label: {
            HStack(spacing: 4) {
                Image(systemName: "chevron.left").font(.system(size: 10, weight: .semibold))
                Text("Suggestions").auditText()
            }
            .font(.system(size: 12, weight: .medium))
            .foregroundStyle(Tokens.ink2)
            .padding(.leading, 8)
            .padding(.trailing, 10)
            .padding(.vertical, 4)
            .background(Tokens.hover, in: Capsule())
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .help("Back to Suggestions (⌘[)")
    }

    /// A shield, the title and what this list is.
    private var header: some View {
        HStack(alignment: .center, spacing: 16) {
            SymbolTile(symbol: "lock.shield.fill", fill: AnyShapeStyle(Color(nsColor: .systemIndigo).gradient), size: 48)
            VStack(alignment: .leading, spacing: 4) {
                Text(ProtectedText.title).auditText()
                    .font(.system(size: 22, weight: .semibold))
                    .tracking(-0.3)
                    .foregroundStyle(Tokens.ink)
                    .accessibilityAddTraits(.isHeader)
                Text(state.loaded && !state.categories.isEmpty ? ProtectedText.intro(state.total)
                     : ProtectedText.loading).auditText()
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink3)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private func row(_ item: ProtectedItem) -> some View {
        HStack(alignment: .center, spacing: 12) {
            ItemIconView(path: SuggestionsModel.expanded(item.path), name: item.name, size: 20)
            VStack(alignment: .leading, spacing: 2) {
                Text(item.name).auditText(allowsTruncation: true)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(Tokens.ink)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .help(item.name)
                Text(item.reason).auditText()
                    .font(.system(size: 11))
                    .foregroundStyle(Tokens.ink2)
                    .fixedSize(horizontal: false, vertical: true)
                Text(item.path).auditText(allowsTruncation: true)
                    .font(.system(size: 11))
                    .foregroundStyle(Tokens.ink3)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .help(item.path)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            // VoiceOver reads the file as one element: name, place, reason.
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("\(item.name), \(item.path). \(item.reason)")
            Button { model.reclaim.askNotSensitive(item) } label: {
                Text(ProtectedText.notSensitive).auditText()
            }
            .controlSize(.small)
            .help(ProtectedText.notSensitiveHelp)
            .accessibilityLabel("Not sensitive: \(item.name)")
            .fixedSize()
        }
        .font(.system(size: 12))
        .padding(.vertical, 9)
        .padding(.horizontal, 14)
        .contentShape(Rectangle())
        .onHover { inside in
            if inside { model.hoveredPath = item.path } else if model.hoveredPath == item.path { model.hoveredPath = nil }
        }
    }
}

/// The confirmation before "Not sensitive" (final review I5), over a veil
/// like the trash's (`ConfirmSheet`): the file's name, what changes, where
/// to undo it, Cancel (focused, Esc) and "Not sensitive". Return never
/// applies it.
struct NotSensitiveSheet: View {
    let item: ProtectedItem
    let answer: (Bool) -> Void
    @FocusState private var cancelFocused: Bool

    var body: some View {
        ZStack(alignment: .top) {
            Color.black.opacity(0.24)
                .ignoresSafeArea()
                .contentShape(Rectangle())
                .onTapGesture { answer(false) }
                .accessibilityHidden(true)
            card
                .padding(.top, 150)
        }
    }

    private var card: some View {
        VStack(spacing: 0) {
            SymbolTile(symbol: "lock.open.fill", fill: AnyShapeStyle(Color(nsColor: .systemIndigo).gradient), size: 52)
                .shadow(color: Color(nsColor: .systemIndigo).opacity(0.35), radius: 8, y: 4)
                .padding(.bottom, 14)
            Text(ProtectedText.askTitle(item.name)).auditText()
                .font(.system(size: 17, weight: .semibold))
                .foregroundStyle(Tokens.ink)
                .multilineTextAlignment(.center)
                .lineLimit(3)
                .truncationMode(.middle)
                .fixedSize(horizontal: false, vertical: true)
            Text(ProtectedText.askText).auditText()
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink2)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.top, 8)
            HStack(spacing: 10) {
                Button { answer(false) } label: {
                    Text("Cancel").auditText().frame(maxWidth: .infinity)
                }
                .controlSize(.large)
                .keyboardShortcut(.cancelAction)
                .focused($cancelFocused)
                Button { answer(true) } label: {
                    Text(ProtectedText.notSensitive).auditText().frame(maxWidth: .infinity)
                }
                .controlSize(.large)
                .buttonStyle(.borderedProminent)
                .accessibilityLabel("Not sensitive: \(item.name)")
            }
            .padding(.top, 20)
        }
        .padding(26)
        .frame(width: 420)
        .background(Tokens.pop.opacity(0.94), in: RoundedRectangle(cornerRadius: 20, style: .continuous))
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 20, style: .continuous).strokeBorder(Tokens.line2, lineWidth: 0.5))
        .shadow(color: .black.opacity(0.3), radius: 40, y: 30)
        .onAppear { cancelFocused = true }
        .accessibilityElement(children: .contain)
        .accessibilityAddTraits(.isModal)
    }
}
