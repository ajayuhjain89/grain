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
        default: id.replacingOccurrences(of: "_", with: " ").capitalized
        }
    }

    /// "Show more · 262 left"
    static func more(_ c: ProtectedState.Category) -> String {
        "\(showMore) · \((c.count - c.items.count).formatted()) left"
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
                breadcrumb
                Text(ProtectedText.title).auditText()
                    .font(.system(size: 17, weight: .semibold))
                    .foregroundStyle(Tokens.ink)
                    .padding(.top, 8)
                    .accessibilityAddTraits(.isHeader)
                if !state.loaded {
                    Text(ProtectedText.loading).auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink3)
                        .padding(.top, 4)
                    PlaceholderRows(style: .system, label: ProtectedText.loading)
                        .padding(.top, 14)
                        .transition(.opacity)
                } else if state.categories.isEmpty {
                    Text(ProtectedText.empty).auditText()
                        .font(.system(size: 13))
                        .foregroundStyle(Tokens.ink2)
                        .padding(.top, 12)
                } else {
                    Text(ProtectedText.intro(state.total)).auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink3)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.top, 4)
                    ForEach(state.categories) { category in
                        categoryHeading(category)
                        ForEach(category.items, id: \.key) { item in
                            row(item)
                                .transition(Motion.Rows.transition)
                        }
                        if category.hasMore {
                            Button { Task { await model.reclaim.moreProtected(category.id) } } label: {
                                Text(ProtectedText.more(category)).auditText()
                                    .foregroundStyle(Tokens.accent)
                            }
                            .buttonStyle(.plain)
                            .font(.system(size: 12))
                            .disabled(category.loadingMore)
                            .padding(.vertical, 9)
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

    private var breadcrumb: some View {
        HStack(spacing: 4) {
            Button { model.back() } label: {
                HStack(spacing: 3) {
                    Image(systemName: "chevron.left").font(.system(size: 10, weight: .semibold))
                    Text("Suggestions").auditText()
                }
                .foregroundStyle(Tokens.ink2)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help("Back to Suggestions (⌘[)")
            Text("›").auditText().foregroundStyle(Tokens.ink3)
            Text(ProtectedText.title).auditText(allowsTruncation: true)
                .fontWeight(.semibold)
                .foregroundStyle(Tokens.ink)
                .lineLimit(1)
        }
        .font(.system(size: 12))
    }

    private func categoryHeading(_ c: ProtectedState.Category) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Text(ProtectedText.category(c.id)).auditText()
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(Tokens.ink)
            Text(c.count.formatted()).auditText()
                .font(.system(size: 12))
                .monospacedDigit()
                .foregroundStyle(Tokens.ink3)
        }
        .padding(.top, 22)
        .padding(.bottom, 6)
        .frame(maxWidth: .infinity, alignment: .leading)
        .overlay(alignment: .bottom) { Rectangle().fill(Tokens.line).frame(height: 0.5) }
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
    }

    private func row(_ item: ProtectedItem) -> some View {
        HStack(alignment: .center, spacing: 10) {
            VStack(alignment: .leading, spacing: 1) {
                Text(item.name).auditText(allowsTruncation: true)
                    .foregroundStyle(Tokens.ink)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .help(item.name)
                Text(item.path).auditText(allowsTruncation: true)
                    .font(.system(size: 11, design: .monospaced))
                    .foregroundStyle(Tokens.ink3)
                    .lineLimit(1)
                    .truncationMode(.head)
                    .help(item.path)
                Text(item.reason).auditText()
                    .font(.system(size: 11))
                    .foregroundStyle(Tokens.ink2)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Button { Task { await model.reclaim.notSensitive(item) } } label: {
                Text(ProtectedText.notSensitive).auditText().foregroundStyle(Tokens.accent)
            }
            .buttonStyle(.plain)
            .font(.system(size: 11))
            .help(ProtectedText.notSensitiveHelp)
            .accessibilityLabel("Not sensitive: \(item.name)")
            .fixedSize()
        }
        .font(.system(size: 12))
        .padding(.vertical, 7)
        .contentShape(Rectangle())
        .onHover { inside in
            if inside { model.hoveredPath = item.path } else if model.hoveredPath == item.path { model.hoveredPath = nil }
        }
        .overlay(alignment: .bottom) { Rectangle().fill(Tokens.line).frame(height: 0.5) }
    }
}
