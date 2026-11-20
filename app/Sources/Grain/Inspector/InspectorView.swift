import SwiftUI
@preconcurrency import GrainFFI

/// The inspector panel's content (design §8): the scan ring, the disk
/// summary or a detail, scrolling, padded 26 / 26 / 30. When a scan ends,
/// the summary slides in.
struct InspectorView: View {
    let inspector: InspectorModel
    /// The running scan, for the ring.
    let scan: ScanAnimationModel?
    var binary = false
    var onOpen: (DetailHeader) -> Void = { _ in }
    var onReveal: (DetailHeader) -> Void = { _ in }
    /// The gallery's selection at a level of files: a file's detail offers
    /// "Add to selection".
    var selection: SelectionModel?
    /// The ways to free space under the disk summary.
    var freeUp: [FreeUpRow] = []

    var body: some View {
        let content = inspector.content
        ScrollView {
            Group {
                switch content {
                case .scanning:
                    if let scan { ScanInspectorView(scan: scan) }
                case let .diskSummary(disk):
                    VStack(alignment: .leading, spacing: 0) {
                        DiskSummaryView(summary: DiskSummary(disk: disk, binary: binary))
                        if !freeUp.isEmpty {
                            FreeUpCard(rows: freeUp)
                                .padding(.top, 30)
                        }
                    }
                case let .detail(header, detail):
                    let node = header.isFile ? header.node : nil
                    DetailView(layout: DetailLayout(header: header, detail: detail,
                                                    isLevel: header == inspector.level, binary: binary,
                                                    selectable: node.map { selection?.canSelect($0) == true } ?? false,
                                                    selected: node.map { selection?.isSelected($0) == true } ?? false),
                               onOpen: { onOpen(header) }, onReveal: { onReveal(header) },
                               onAddToSelection: { if let node { selection?.toggle(node) } })
                case .history, .historyItem, .empty:
                    // Cleanup history's panel arrives with its screen (Task 38).
                    EmptyView()
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(EdgeInsets(top: 26, leading: 26, bottom: 30, trailing: 26))
            .id(content.isScanning)
            .transition(.asymmetric(insertion: .offset(x: 24).combined(with: .opacity), removal: .opacity))
        }
        .animation(Motion.reduceMotion ? Motion.reduced : .spring(duration: 0.35), value: content.isScanning)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Inspector")
    }
}

/// The inspector beside the map (a 0.5 pt `line` left border) or, in a
/// narrow window, over it (`pop`, a shadow).
struct InspectorPanel<Content: View>: View {
    let placement: InspectorPlacement
    /// The docked panel's surface: the sheet beside the map, the reclaim
    /// pages' tone beside them (one surface, split by the hairline).
    var surface: Color = Tokens.sheet
    @ViewBuilder let content: () -> Content

    var body: some View {
        let overlay: Bool = if case .overlay = placement { true } else { false }
        content()
            .frame(width: placement.width)
            .frame(maxHeight: .infinity)
            .background(overlay ? Tokens.pop : surface)
            // The overlay's popover tint over the sheet: opaque, so the map
            // or the list under it never shows through its text.
            .background(overlay ? Tokens.sheet : .clear)
            .overlay(alignment: .leading) {
                Rectangle().fill(Tokens.line).frame(width: 0.5)
            }
            .shadow(color: .black.opacity(overlay ? 0.18 : 0), radius: overlay ? 20 : 0, y: overlay ? 16 : 0)
    }
}

/// The toolbar's inspector toggle (⌥⌘I): accent-tinted while the panel
/// shows (mockup `.ib.on`).
struct InspectorToggle: View {
    @Binding var isOn: Bool

    var body: some View {
        Button { isOn.toggle() } label: {
            Image(systemName: "sidebar.right")
                .symbolRenderingMode(.hierarchical)
                .font(.system(size: 16))
                .foregroundStyle(isOn ? Tokens.accent : Tokens.ink2)
                .frame(minWidth: 30, minHeight: 28)
                .background(isOn ? Tokens.accentSoft : .clear, in: RoundedRectangle(cornerRadius: 7))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help("Inspector (⌥⌘I)")
        .accessibilityLabel("Inspector")
        .accessibilityAddTraits(isOn ? .isSelected : [])
    }
}
