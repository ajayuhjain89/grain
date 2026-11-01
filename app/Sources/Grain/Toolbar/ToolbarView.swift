import SwiftUI
@preconcurrency import GrainFFI

/// The toolbar above the map (mockup `toolbar()`, design §4, §29): back,
/// the breadcrumbs, the lens control at the disk root, and on the right the
/// controls whose features exist. 56 pt tall; the map screen draws the
/// scan's progress line along its bottom (`ScanProgressLine`).
struct ToolbarView: View {
    let map: MapViewModel
    /// The root crumb.
    var diskName = "Macintosh HD"
    /// Whether the inspector shows; `nil` hides its toggle (the inspector
    /// has nothing to show, §29).
    var inspectorShown: Binding<Bool>?
    /// Esc asks this first (the inspector's lock); `true` means it was used.
    var escape: (() -> Bool)?
    /// Esc has something to do even at the root (a lock to release).
    var escapeEnabled = false
    /// The view switch: the styles offered here, the one shown, and the
    /// choice; `nil` hides it (during the first scan).
    var styles: [ContentStyle] = []
    var style: ContentStyle = .map
    var chooseStyle: ((ContentStyle) -> Void)?
    /// The list or the gallery, while one shows: Arrange sorts it.
    var list: (any SortableLevel)?

    var body: some View {
        ZStack {
            HStack(spacing: 4) {
                BackButton(enabled: map.canGoBack, escapeEnabled: map.canGoBack || escapeEnabled,
                           action: { Task { await map.back() } },
                           escape: {
                               if escape?() == true { return }
                               Task { await map.back() }
                           })
                Breadcrumbs(titles: Breadcrumbs.titles(root: diskName, path: map.path)) { i in
                    Task { await map.go(toCrumb: i) }
                }
                .layoutPriority(-1)
                Spacer(minLength: 12)
                if let chooseStyle, styles.count > 1 {
                    ViewSwitchControl(options: styles, selected: style, choose: chooseStyle)
                }
                ArrangeMenu(map: map, list: style == .map ? nil : list)
                FilterButton(model: map.filters, present: map.presentCategories)
                if let inspectorShown {
                    InspectorToggle(isOn: inspectorShown)
                }
            }
            if map.isAtRoot {
                LensControl(selected: map.lens) { lens in Task { await map.setLens(lens) } }
            }
        }
        .padding(.leading, 12)
        .padding(.trailing, 16)
        .frame(height: 56)
    }
}

/// The scan's progress along the toolbar's bottom edge (design §27): a
/// 1.5 pt neutral line, `ink3` at 55 %. When the scan ends it keeps its
/// width and fades out over 0.5 s.
struct ScanProgressLine: View {
    /// The running scan's fraction; `nil` once it has ended (or before).
    let progress: Double?
    @State private var width: Double = 0

    var body: some View {
        GeometryReader { geo in
            Rectangle()
                .fill(Tokens.ink3.opacity(0.55))
                .frame(width: geo.size.width * min(max(width, 0), 1), height: 1.5)
        }
        .frame(height: 1.5)
        .opacity(progress == nil ? 0 : 1)
        .animation(.easeOut(duration: Motion.Scan.progressFade), value: progress == nil)
        .onChange(of: progress, initial: true) { _, p in
            if let p { width = p }
        }
        .accessibilityHidden(progress == nil)
        .accessibilityLabel("Scan progress")
        .accessibilityValue("\(Int((progress ?? width) * 100)) percent")
    }
}

/// `chevron.left`: up a level (⌘[, Esc); disabled at the root.
private struct BackButton: View {
    let enabled: Bool
    let escapeEnabled: Bool
    let action: () -> Void
    let escape: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: "chevron.left")
                .font(.system(size: 17))
                .frame(minWidth: 30, minHeight: 28)
                .contentShape(Rectangle())
        }
        .buttonStyle(ToolbarButtonStyle())
        .keyboardShortcut("[", modifiers: .command)
        .disabled(!enabled)
        .help("Back")
        .accessibilityLabel("Back")
        .background {
            // Esc releases the inspector's lock first, then goes back
            // (Task 36 routes Esc through every layer).
            Button("", action: escape)
                .keyboardShortcut(.cancelAction)
                .disabled(!escapeEnabled)
                .opacity(0)
                .accessibilityHidden(true)
        }
    }
}

/// "Type · App · Age", centred, at the disk root only.
private struct LensControl: View {
    let selected: Lens
    let choose: (Lens) -> Void

    private static let lenses: [(Lens, String)] = [(.type, "Type"), (.app, "App"), (.age, "Age")]

    var body: some View {
        HStack(spacing: 0) {
            ForEach(Self.lenses, id: \.1) { lens, title in
                let on = lens == selected
                Button { choose(lens) } label: {
                    Text(title)
                        .font(.system(size: 12, weight: on ? .medium : .regular))
                        .foregroundStyle(on ? Tokens.ink : Tokens.ink2)
                        .padding(.vertical, 4)
                        .padding(.horizontal, 12)
                        .background {
                            if on {
                                RoundedRectangle(cornerRadius: 7)
                                    .fill(Tokens.sheet)
                                    .shadow(color: .black.opacity(0.08), radius: 1, y: 1)
                                    .overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(Tokens.line2, lineWidth: 0.5))
                            }
                        }
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .help("Group by \(title.lowercased())")
                .accessibilityAddTraits(on ? .isSelected : [])
            }
        }
        .padding(2)
        .background(Tokens.hover, in: RoundedRectangle(cornerRadius: 9))
        .overlay(RoundedRectangle(cornerRadius: 9).strokeBorder(Tokens.line, lineWidth: 0.5))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Group by")
    }
}

/// The toolbar's icon buttons (mockup `.ib`): `ink2`, a `hover` fill on
/// hover, 30 % when disabled.
struct ToolbarButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        Styled(configuration: configuration)
    }

    private struct Styled: View {
        let configuration: Configuration
        @Environment(\.isEnabled) private var enabled
        @State private var hovering = false

        var body: some View {
            configuration.label
                .foregroundStyle(Tokens.ink2)
                .background(hovering || configuration.isPressed ? Tokens.hover : .clear,
                            in: RoundedRectangle(cornerRadius: 7))
                .opacity(enabled ? 1 : 0.3)
                .onHover { hovering = $0 }
        }
    }
}
