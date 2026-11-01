import SwiftUI

/// The toolbar's filter button (mockup `#flt`): `ink2`, or accent-tinted on
/// `accentSoft` while a filter is on, with the count badge. It opens the
/// popover; ⌥⌘F clears every condition.
struct FilterButton: View {
    let model: FilterModel
    /// The categories the current level holds (the Type section).
    let present: [GrainCategory]
    @State private var open = false

    var body: some View {
        let active = model.isActive
        Button { open.toggle() } label: {
            Image(systemName: "line.3.horizontal.decrease")
                .font(.system(size: 15))
                .symbolRenderingMode(.hierarchical)
                .foregroundStyle(active ? Tokens.accentInk : Tokens.ink2)
                .frame(minWidth: 30, minHeight: 28)
                .background(active ? Tokens.accentSoft : .clear, in: RoundedRectangle(cornerRadius: 7))
                .overlay(alignment: .topTrailing) {
                    if active { FilterBadge(count: model.count).offset(x: -2, y: 2) }
                }
                .contentShape(Rectangle())
        }
        .buttonStyle(ToolbarButtonStyle())
        .help("Filter")
        .accessibilityLabel("Filter")
        .accessibilityValue(active ? "\(model.count) on" : "Off")
        .popover(isPresented: $open, arrowEdge: .bottom) {
            FilterPopover(model: model, present: present)
        }
        .background {
            Button("", action: model.clear)
                .keyboardShortcut("f", modifiers: [.command, .option])
                .disabled(!active)
                .opacity(0)
                .accessibilityHidden(true)
        }
    }
}

/// The count on the filter button: a 14 pt accent circle, 9 pt semibold
/// white (`accentFill`, so white reaches 4.5:1).
struct FilterBadge: View {
    let count: Int

    var body: some View {
        Text("\(count)")
            .font(.system(size: 9, weight: .semibold))
            .monospacedDigit()
            .foregroundStyle(.white)
            .padding(.horizontal, 3)
            .frame(minWidth: 14, minHeight: 14)
            .background(Tokens.accentFill, in: Capsule())
            .accessibilityHidden(true)
    }
}

/// The filter popover (Task 31, mockup `#flt`): 280 pt on `pop`. Size,
/// age, safety and the current level's categories as chips; the switch to
/// hide what macOS protects or manages; "Clear all".
struct FilterPopover: View {
    @Bindable var model: FilterModel
    let present: [GrainCategory]

    /// The categories to offer: those at the level, plus any still chosen.
    var types: [GrainCategory] {
        GrainCategory.allCases.filter { present.contains($0) || model.categories.contains($0) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            header("Size at least")
            chips {
                ForEach(FilterModel.sizeOptions, id: \.bytes) { option in
                    OptionChip(title: option.title, selected: model.minBytes == option.bytes) {
                        model.minBytes = option.bytes
                    }
                }
            }
            header("Not modified in")
            chips {
                ForEach(FilterModel.ageOptions, id: \.months) { option in
                    OptionChip(title: option.title, selected: model.notModifiedMonths == option.months) {
                        model.notModifiedMonths = option.months
                    }
                }
            }
            header("Safety")
            chips {
                ForEach(FilterModel.safetyOptions, id: \.self) { s in
                    OptionChip(title: FilterModel.safetyTitle(s), selected: model.safety.contains(s)) {
                        model.safety.formSymmetricDifference([s])
                    }
                }
            }
            if !types.isEmpty {
                header("Type")
                chips {
                    ForEach(types, id: \.self) { c in
                        OptionChip(title: c.label, selected: model.categories.contains(c)) {
                            model.categories.formSymmetricDifference([c])
                        }
                    }
                }
            }
            Toggle(isOn: $model.hideProtected) {
                // Wraps rather than truncating (§28).
                Text("Hide items macOS protects or manages")
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .toggleStyle(.switch)
            .controlSize(.mini)
            .padding(EdgeInsets(top: 8, leading: 10, bottom: 6, trailing: 10))
            HStack {
                Button("Clear all", action: model.clear)
                    .buttonStyle(SecondaryButtonStyle())
                    .disabled(!model.isActive)
                Spacer()
                Text("⌥⌘F clears")
                    .font(.system(size: 11))
                    .foregroundStyle(Tokens.ink3)
            }
            .padding(EdgeInsets(top: 6, leading: 8, bottom: 4, trailing: 8))
            .overlay(alignment: .top) { Rectangle().fill(Tokens.line).frame(height: 0.5) }
            .padding(.top, 4)
        }
        .padding(6)
        .frame(width: 280)
        .presentationBackground(Tokens.pop)
    }

    /// A group of chips: the mockup's `.cz`, gap 6, padding 2 8 8.
    private func chips<C: View>(@ViewBuilder _ content: () -> C) -> some View {
        ChipFlow(spacing: 6) { content() }
            .padding(EdgeInsets(top: 2, leading: 8, bottom: 8, trailing: 8))
    }

    private func header(_ title: String) -> some View {
        Text(title)
            .font(.system(size: 11, weight: .semibold))
            .foregroundStyle(Tokens.ink3)
            .padding(EdgeInsets(top: 8, leading: 10, bottom: 4, trailing: 10))
            .accessibilityAddTraits(.isHeader)
    }
}

/// One choice in the popover: a 12 pt capsule, padding 4 / 10, with a
/// `line2` ring; selected, accent-filled with white text.
struct OptionChip: View {
    let title: String
    let selected: Bool
    let action: () -> Void
    @State private var hovering = false

    var body: some View {
        Button(action: action) {
            Text(title)
                .font(.system(size: 12))
                .foregroundStyle(selected ? Color.white : Tokens.ink)
                .padding(.vertical, 4)
                .padding(.horizontal, 10)
                .background {
                    Capsule().fill(selected ? Tokens.accentFill : hovering ? Tokens.hover : .clear)
                }
                .overlay {
                    if !selected { Capsule().strokeBorder(Tokens.line2, lineWidth: 0.5) }
                }
                .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .animation(Motion.snap, value: selected)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

/// The mockup's `.btn2`: 12 pt medium, padding 5 / 12, radius 8, a `line2`
/// ring, `hover` under the pointer.
struct SecondaryButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        Styled(configuration: configuration)
    }

    private struct Styled: View {
        let configuration: Configuration
        @Environment(\.isEnabled) private var enabled
        @State private var hovering = false

        var body: some View {
            configuration.label
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(Tokens.ink)
                .padding(.vertical, 5)
                .padding(.horizontal, 12)
                .background(hovering || configuration.isPressed ? Tokens.hover : .clear,
                            in: RoundedRectangle(cornerRadius: 8))
                .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Tokens.line2, lineWidth: 0.5))
                .opacity(enabled ? 1 : 0.4)
                .contentShape(RoundedRectangle(cornerRadius: 8))
                .onHover { hovering = $0 }
        }
    }
}
