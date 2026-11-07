import SwiftUI

/// The toast card (design §32, mockup `.tcard`): a 32 pt icon circle, the
/// title in 13 pt semibold over the detail in 12 pt `ink3`, Undo in the
/// accent colour, a 26 pt close button and a 2 pt countdown line along the
/// bottom. 360–520 pt wide, `pop` with blur, radius 14. Hovering holds the
/// countdown.
struct ToastView: View {
    let center: ToastCenter
    let toast: Toast

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: toast.kind.symbol)
                .symbolRenderingMode(.hierarchical)
                .font(.system(size: 15))
                .foregroundStyle(Tokens.ink2)
                .frame(width: 32, height: 32)
                .background(Tokens.hover, in: Circle())
            VStack(alignment: .leading, spacing: 1) {
                Text(toast.title).auditText()
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(Tokens.ink)
                    .lineLimit(2)
                if let detail = toast.detail {
                    Text(detail).auditText()
                        .font(.system(size: 12))
                        .monospacedDigit()
                        .foregroundStyle(Tokens.ink3)
                        .lineLimit(1)
                }
            }
            .frame(maxWidth: 330, alignment: .leading)
            .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
            if toast.undo != nil {
                Button("Undo") { center.undo() }
                    .buttonStyle(.plain)
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(Tokens.accentInk)
                    .padding(.horizontal, 10)
                    .padding(.vertical, 6)
                    .contentShape(Rectangle())
            }
            Button { center.dismiss() } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(Tokens.ink3)
                    .frame(width: 26, height: 26)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Close")
        }
        .padding(EdgeInsets(top: 12, leading: 14, bottom: 12, trailing: 12))
        .frame(minWidth: 360, maxWidth: 520)
        .fixedSize()
        .background(Tokens.pop.opacity(0.92), in: RoundedRectangle(cornerRadius: 14))
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 14))
        .overlay(alignment: .bottomLeading) {
            ToastCountdown(center: center)
        }
        .clipShape(RoundedRectangle(cornerRadius: 14))
        .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(Tokens.line2, lineWidth: 0.5))
        .shadow(color: .black.opacity(0.18), radius: 20, y: 14)
        .onHover { inside in inside ? center.pause() : center.resume() }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(toast.text)
    }
}

/// The 2 pt countdown line: accent at 50 %, shrinking to nothing.
private struct ToastCountdown: View {
    let center: ToastCenter

    var body: some View {
        TimelineView(.animation(minimumInterval: 1 / 30, paused: center.paused)) { _ in
            GeometryReader { geo in
                Rectangle()
                    .fill(Tokens.accent.opacity(0.5))
                    .frame(width: geo.size.width * center.fraction(), height: 2)
                    .frame(maxHeight: .infinity, alignment: .bottom)
            }
        }
        .frame(height: 2)
        .allowsHitTesting(false)
    }
}

/// Where a window shows its toasts: at the bottom centre, 24 pt up, with
/// a rise and fade.
struct ToastHost: ViewModifier {
    let center: ToastCenter
    var host: ToastHostID = .main

    func body(content: Content) -> some View {
        content
            .overlay(alignment: .bottom) {
                if let toast = center.current, toast.host == host {
                    ToastView(center: center, toast: toast)
                        .padding(.bottom, 24)
                        .padding(.horizontal, 16)
                        .transition(.opacity.combined(with: .offset(y: 14)))
                        .id(toast.id)
                }
            }
            .animation(Motion.reduceMotion ? Motion.reduced : Motion.snap, value: center.current)
    }
}

extension View {
    /// Show `center`'s toasts for `host` over this view.
    func toasts(_ center: ToastCenter, host: ToastHostID = .main) -> some View {
        modifier(ToastHost(center: center, host: host))
    }
}
