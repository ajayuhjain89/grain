import SwiftUI

/// The selection bar (design §7, mockup `.cap`): a glass capsule at the
/// bottom centre, "{n} selected · frees {reclaimable}" and the primary "Move
/// to Trash". It rises 14 pt with a fade and never shows without a
/// selection. The trash button joins with Task 37's trash flow; until then
/// `onTrash` is nil and the button stays hidden (no dead buttons).
struct SelectionCapsule: View {
    /// `SelectionModel.capsuleText`: nil hides the bar.
    let text: String?
    var onTrash: (() -> Void)?

    var body: some View {
        ZStack {
            if let text {
                HStack(spacing: 16) {
                    Text(text)
                        .font(.system(size: 12, weight: .medium))
                        .monospacedDigit()
                        .foregroundStyle(Tokens.ink)
                    if let onTrash {
                        Button("Move to Trash", action: onTrash)
                            .buttonStyle(PrimaryButtonStyle())
                    }
                }
                .padding(EdgeInsets(top: 7, leading: 18, bottom: 7, trailing: onTrash == nil ? 18 : 7))
                .frame(minHeight: 38)
                .background(Tokens.glass, in: Capsule())
                .background(.ultraThinMaterial, in: Capsule())
                .overlay(Capsule().strokeBorder(Tokens.line2, lineWidth: 0.5))
                .shadow(color: .black.opacity(0.14), radius: 15, y: 10)
                .transition(Motion.reduceMotion ? .opacity : .opacity.combined(with: .offset(y: 14)))
                .accessibilityElement(children: .contain)
                .accessibilityLabel("Selection")
            }
        }
        .animation(Motion.reduceMotion ? Motion.reduced : Motion.snap, value: text != nil)
        .padding(.bottom, 18)
    }
}

/// The one primary button of a view (mockup `.btn`): 12 pt medium white on
/// `accentFill` (white reaches 4.5:1 on it), padding 6 / 14, a capsule.
struct PrimaryButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.system(size: 12, weight: .medium))
            .foregroundStyle(.white)
            .padding(.vertical, 6)
            .padding(.horizontal, 14)
            .background(Tokens.accentFill, in: Capsule())
            .opacity(configuration.isPressed ? 0.85 : 1)
            .contentShape(Capsule())
    }
}
