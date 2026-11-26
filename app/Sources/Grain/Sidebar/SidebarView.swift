import SwiftUI

/// The sidebar (mockup `.side`): Storage › the disk card, Free up space ›
/// Suggestions, Duplicates and Junk files, Your Mac › macOS and System Data, Over time
/// › Storage Health, Growth, Live activity and Cleanup history, the forecast card and the footer with
/// Rescan and Settings.
struct SidebarView: View {
    let model: SidebarModel

    /// How much of the forecast card shows: all of it, its first line, or
    /// none, whichever fits the window (the minimum height is 620 pt).
    private enum Card { case full, compact, hidden }

    var body: some View {
        ViewThatFits(in: .vertical) {
            column(.full)
            column(.compact)
            column(.hidden)
        }
        .padding(.top, 52)
        .padding(.horizontal, 12)
        .padding(.bottom, 12)
        .frame(width: 228)
        .frame(maxHeight: .infinity, alignment: .top)
        .ignoresSafeArea(edges: .top)
    }

    private func column(_ card: Card) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(SidebarModel.sections.enumerated()), id: \.offset) { index, section in
                SectionHeader(title: section.title, top: index == 0 ? 2 : 20)
                ForEach(section.items, id: \.self) { item in
                    if item == .disk {
                        DiskCard(model: model)
                        LiveStatusLine(model: model)
                    } else {
                        SidebarRow(title: item.title, symbol: item.symbol, item: item, model: model)
                    }
                }
            }
            Spacer(minLength: 12)
            if card != .hidden {
                ForecastCard(model: model, compact: card == .compact)
                    .padding(.horizontal, 4)
                    .padding(.bottom, 8)
            }
            HStack(spacing: 2) {
                FooterButton(symbol: "arrow.clockwise", label: "Rescan", help: model.rescanHelp) { model.rescan() }
                    .disabled(!model.canRescan)
                Spacer()
                SettingsLink {
                    FooterIcon(symbol: "gear")
                }
                .buttonStyle(FooterButtonStyle())
                .help("Settings (⌘,)")
                .accessibilityLabel("Settings")
            }
            .padding(.top, 4)
            .padding(.leading, 4)
        }
    }
}

/// "Storage", "Over time": 11 pt semibold `ink3`.
private struct SectionHeader: View {
    let title: String
    var top: CGFloat = 20

    var body: some View {
        Text(title).auditText()
            .font(.system(size: 11, weight: .semibold))
            .foregroundStyle(Tokens.ink3)
            .padding(.top, top)
            .padding(.horizontal, 10)
            .padding(.bottom, 6)
            .accessibilityAddTraits(.isHeader)
    }
}

/// A 30 pt row: symbol, title and its trailing value (11 pt `ink3`, tabular
/// digits); `active` when selected, `hover` under the pointer, the symbol in
/// the accent colour when selected.
struct SidebarRow: View {
    let title: String
    let symbol: String
    let item: SidebarItem
    let model: SidebarModel
    @State private var hovered = false

    private var selected: Bool { model.selection == item }

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: symbol)
                .symbolRenderingMode(.hierarchical)
                .font(.system(size: 16))
                .foregroundStyle(selected ? Tokens.accent : Tokens.ink2)
                .frame(width: 18)
            Text(title).auditText()
                .font(.system(size: 13))
                .foregroundStyle(Tokens.ink)
                .lineLimit(1)
            Spacer(minLength: 0)
            if let count = model.badge(for: item) {
                AmberCount(count: count)
            } else if let value = model.value(for: item) {
                HStack(spacing: 5) {
                    if model.isChecking(item) {
                        // A re-check: the last total stays beside it.
                        ProgressView()
                            .controlSize(.mini)
                            .help(model.checkingText(for: item) ?? "")
                    }
                    Text(value).auditText()
                        .font(.system(size: 11).monospacedDigit())
                        .foregroundStyle(Tokens.ink3)
                        .lineLimit(1)
                        .fixedSize()
                }
                .transition(.opacity)
            } else if model.isChecking(item) {
                // Duplicates' check runs (spec §A6).
                ProgressView()
                    .controlSize(.mini)
                    .help(model.checkingText(for: item) ?? "")
                    .transition(.opacity)
            } else if model.valuePending(for: item) {
                // Where the value will be, until it is known.
                RoundedRectangle(cornerRadius: 4)
                    .fill(Tokens.hover)
                    .frame(width: 34, height: 9)
                    .transition(.opacity)
            }
        }
        .animation(Motion.Launch.animation, value: model.value(for: item) == nil)
        .padding(.horizontal, 10)
        .frame(height: 30)
        .background {
            RoundedRectangle(cornerRadius: 7)
                .fill(selected ? Tokens.active : hovered ? Tokens.hover : .clear)
        }
        .contentShape(RoundedRectangle(cornerRadius: 7))
        .onHover { hovered = $0 }
        .onTapGesture { model.selection = item }
        // A tap gesture alone gives VoiceOver (and AXPress) a button that
        // does nothing and has no name: name it and make pressing select.
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(title)
        .accessibilityValue(model.badge(for: item).map { "\($0) unusual" } ?? model.value(for: item)
            ?? model.checkingText(for: item) ?? (model.valuePending(for: item) ? "Loading" : ""))
        .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
        .accessibilityAction { model.selection = item }
    }
}

/// Storage Health's count of unusual findings (mockup `.cnt`): amber on a
/// soft amber pill, shown only when there are some.
struct AmberCount: View {
    let count: Int
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        Text("\(count)").auditText()
            .font(.system(size: 11, weight: .semibold))
            .monospacedDigit()
            .foregroundStyle(HealthStyle.amberInk(scheme))
            .padding(.horizontal, 5)
            .frame(minWidth: 18, minHeight: 17)
            .background(HealthStyle.amber(scheme).opacity(scheme == .dark ? 0.15 : 0.12), in: Capsule())
            .fixedSize()
            .transition(.opacity)
    }
}

/// A 28 pt icon button of the footer.
private struct FooterButton: View {
    let symbol: String
    let label: String
    let help: String
    let action: () -> Void

    var body: some View {
        Button(action: action) { FooterIcon(symbol: symbol) }
            .buttonStyle(FooterButtonStyle())
            .help(help)
            .accessibilityLabel(label)
    }
}

private struct FooterIcon: View {
    let symbol: String

    var body: some View {
        Image(systemName: symbol)
            .symbolRenderingMode(.hierarchical)
            .font(.system(size: 15))
            .padding(.horizontal, 7)
            .frame(minWidth: 30, minHeight: 28)
            .contentShape(Rectangle())
    }
}

/// `ink2`, a `hover` background under the pointer, dimmed when disabled.
private struct FooterButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        FooterButtonBody(configuration: configuration)
    }
}

private struct FooterButtonBody: View {
    let configuration: ButtonStyle.Configuration
    @Environment(\.isEnabled) private var isEnabled
    @State private var hovered = false

    var body: some View {
        configuration.label
            .foregroundStyle(Tokens.ink2)
            .background {
                RoundedRectangle(cornerRadius: 7)
                    .fill(hovered || configuration.isPressed ? Tokens.hover : .clear)
            }
            .opacity(isEnabled ? 1 : 0.3)
            .onHover { hovered = $0 }
    }
}
