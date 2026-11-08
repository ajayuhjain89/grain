import SwiftUI
@preconcurrency import GrainFFI

/// The map for VoiceOver: one element per block, at its rect, labelled
/// "{name}, {size spoken}, {pct} percent of disk" with the button trait
/// (design §11). Free space is "Free space, {size}".
enum MapAccessibility {
    struct Element: Identifiable, Equatable {
        var key: UInt64
        var rect: CGRect
        var label: String
        /// Free and Unscanned don't open.
        var isButton: Bool
        var id: UInt64 { key }
    }

    /// The spoken label of a block of `bytes` on a disk of `capacity`.
    static func label(name: String, bytes: UInt64, kind: MapBlockKind, capacity: UInt64, binary: Bool) -> String {
        let size = spokenSize(bytes, binary: binary)
        switch kind {
        case .free: return "Free space, \(size)"
        case .unscanned: return "Not scanned yet, \(size)"
        case .item, .more:
            let share = capacity == 0 ? 0 : Double(bytes) / Double(capacity) * 100
            let pct = Int(share.rounded())
            let percent = pct == 0 && bytes > 0 ? "less than 1 percent" : "\(pct) percent"
            return "\(name), \(size), \(percent) of disk"
        }
    }

    /// `bytes` as VoiceOver should say it: "148 gigabytes", "1 megabyte".
    static func spokenSize(_ bytes: UInt64, binary: Bool) -> String {
        let text = ByteFormat.string(bytes, binary: binary)
        guard let space = text.lastIndex(of: " ") else { return text }
        let number = String(text[..<space]), unit = String(text[text.index(after: space)...])
        let word = switch unit {
        case "MB": "megabyte"
        case "GB": "gigabyte"
        case "MiB": "mebibyte"
        case "GiB": "gibibyte"
        default: unit
        }
        return "\(number) \(word)\(number == "1" ? "" : "s")"
    }

    /// The elements of a drawn map: `render[i]` is where `blocks[i]` is.
    static func elements(for render: [RenderBlock], blocks: [MapBlock], capacity: UInt64,
                         binary: Bool) -> [Element] {
        var out: [Element] = []
        out.reserveCapacity(min(render.count, blocks.count))
        for (r, b) in zip(render, blocks) {
            let text = label(name: b.name, bytes: b.bytes, kind: b.kind, capacity: capacity, binary: binary)
            out.append(Element(key: b.key, rect: r.rect, label: text, isButton: b.kind.opens))
        }
        return out
    }
}

extension View {
    /// Give the map one accessibility child per block; `activate` gets the
    /// block's key when VoiceOver presses it.
    func mapAccessibility(_ elements: [MapAccessibility.Element],
                          activate: @escaping (UInt64) -> Void) -> some View {
        accessibilityElement(children: .contain)
            .accessibilityLabel("Disk map")
            .accessibilityChildren {
                ZStack(alignment: .topLeading) {
                    ForEach(elements) { e in
                        Color.clear
                            .frame(width: e.rect.width, height: e.rect.height)
                            .offset(x: e.rect.minX, y: e.rect.minY)
                            .accessibilityElement()
                            .accessibilityLabel(e.label)
                            .accessibilityAddTraits(e.isButton ? .isButton : [])
                            .accessibilityAction { activate(e.key) }
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            }
    }
}

extension MapBlock {
    /// Clicking it opens a level: an item or "N more" block with something
    /// inside. A file, an empty folder and the synthetic leaves (the macOS
    /// volumes, swap, Unattributed) don't: a click selects them.
    var zooms: Bool { kind.opens && view != 0 && hasChildren }
}

extension MapBlockKind {
    /// An item or a "N more" block: it zooms. Free and Unscanned don't.
    var opens: Bool {
        switch self {
        case .item, .more: true
        case .free, .unscanned: false
        }
    }
}
