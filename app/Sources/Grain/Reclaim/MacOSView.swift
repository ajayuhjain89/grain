import SwiftUI
@preconcurrency import GrainFFI

/// The running macOS's version and build ("26.1", "25B78").
enum MacOSVersion {
    static var version: String {
        let v = ProcessInfo.processInfo.operatingSystemVersion
        return v.patchVersion == 0 ? "\(v.majorVersion).\(v.minorVersion)"
            : "\(v.majorVersion).\(v.minorVersion).\(v.patchVersion)"
    }

    /// The build from "Version 26.1 (Build 25B78)".
    static var build: String? {
        let s = ProcessInfo.processInfo.operatingSystemVersionString
        guard let r = s.range(of: "Build ") else { return nil }
        return String(s[r.upperBound...].prefix { $0 != ")" })
    }

    /// "Sealed and read-only · macOS 26.1 · verified at every start"
    static var sealedLine: String { "Sealed and read-only · macOS \(version) · verified at every start" }
}

/// Your Mac › macOS (design §27): the sealed system, read-only. The same
/// rows as System Data, monochrome, with Details only; nothing here moves.
struct MacOSScreen: View {
    let reclaim: ReclaimModel
    var windowWidth: CGFloat = 1280
    /// "See System Data": switch the sidebar to it.
    var openSystemData: () -> Void = {}
    @State private var overlayShown = false

    private var app: AppModel { reclaim.app }

    var body: some View {
        let placement = InspectorPlacement(windowWidth: windowWidth)
        HStack(spacing: 0) {
            MacOSList(reclaim: reclaim, openSystemData: openSystemData)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                .overlay(alignment: .trailing) {
                    if case .overlay = placement, overlayShown {
                        panel(placement).transition(.move(edge: .trailing).combined(with: .opacity))
                    }
                }
                .overlay(alignment: .topTrailing) {
                    if case .overlay = placement {
                        InspectorToggle(isOn: $overlayShown)
                            .help("Inspector (⌥⌘I)")
                            .padding(.top, 10)
                            .padding(.trailing, 12)
                    }
                }
                .animation(Motion.reduceMotion ? Motion.reduced : .spring(duration: 0.3), value: overlayShown)
            if case .docked = placement { panel(placement) }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Tokens.sheet)
    }

    private func panel(_ placement: InspectorPlacement) -> some View {
        InspectorPanel(placement: placement) {
            MacOSInspector(items: reclaim.macos, openSystemData: openSystemData)
        }
    }
}

/// The macOS list: the sealed line, the total, the parts (Details only)
/// and the way to System Data.
struct MacOSList: View {
    let reclaim: ReclaimModel
    var openSystemData: () -> Void = {}

    static let seeSystemData = "Nothing here can be removed. See System Data"

    private var binary: Bool { reclaim.app.settings.binary }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: 6) {
                    Image(systemName: "checkmark.shield")
                        .font(.system(size: 13))
                        .foregroundStyle(Tokens.ok)
                    Text(MacOSVersion.sealedLine).auditText(allowsTruncation: true)
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink2)
                        .lineLimit(1)
                }
                .padding(.bottom, 12)
                let items = reclaim.macos
                if items.isEmpty {
                    Text("Reading macOS…").auditText()
                        .font(.system(size: 13))
                        .foregroundStyle(Tokens.ink2)
                } else {
                    Text("macOS").auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink3)
                    Text(ByteFormat.string(items.reduce(UInt64(0)) { $0.saturatingAdd($1.bytes) }, binary: binary))
                        .auditText()
                        .font(.system(size: 30, weight: .semibold))
                        .monospacedDigit()
                        .tracking(-0.3)
                        .foregroundStyle(Tokens.ink)
                        .fixedSize()
                    Text(items.count == 1 ? "1 part, read-only" : "\(items.count) parts, read-only").auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink2)
                        .padding(.bottom, 12)
                    ForEach(items.sorted { $0.bytes > $1.bytes }, id: \.rowID) { item in
                        SystemItemRow(item: item, binary: binary, readOnly: true)
                    }
                }
                Button(action: openSystemData) {
                    HStack(spacing: 4) {
                        Text(Self.seeSystemData).auditText()
                        Image(systemName: "arrow.right").font(.system(size: 11))
                    }
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.accent)
                }
                .buttonStyle(.plain)
                .padding(.top, 16)
            }
            .frame(maxWidth: 860, alignment: .leading)
            .padding(EdgeInsets(top: 16, leading: 44, bottom: 56, trailing: 44))
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}
