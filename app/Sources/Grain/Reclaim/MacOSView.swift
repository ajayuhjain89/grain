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

    /// "Sealed and read-only, verified at every start"
    static let sealedLine = "Sealed and read-only, verified at every start"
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
        .background(ReclaimStyle.page)
    }

    private func panel(_ placement: InspectorPlacement) -> some View {
        InspectorPanel(placement: placement, surface: ReclaimStyle.page) {
            MacOSInspector(items: reclaim.macos, openSystemData: openSystemData)
        }
    }
}

/// The macOS list: the hero (a grey ring of the parts beside their sum,
/// sealed), one well of the parts (Details only) and the way to System
/// Data.
struct MacOSList: View {
    let reclaim: ReclaimModel
    var openSystemData: () -> Void = {}

    static let seeSystemData = "Nothing here can be removed. See System Data"

    private var binary: Bool { reclaim.app.settings.binary }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                let items = reclaim.macos.sorted { $0.bytes > $1.bytes }
                if items.isEmpty {
                    Text("Reading macOS…").auditText()
                        .font(.system(size: 13))
                        .foregroundStyle(Tokens.ink2)
                } else {
                    let total = items.reduce(UInt64(0)) { $0.saturatingAdd($1.bytes) }
                    ReclaimHero(shares: items.enumerated().map { HeroShare(bytes: $0.element.bytes, grey: $0.offset) },
                                label: "macOS \(MacOSVersion.version)",
                                headline: ByteFormat.string(total, binary: binary)) {
                        HStack(spacing: 6) {
                            Image(systemName: "checkmark.shield.fill")
                                .font(.system(size: 12))
                                .foregroundStyle(Tokens.ok)
                            Text(MacOSVersion.sealedLine).auditText()
                                .font(.system(size: 12))
                                .foregroundStyle(Tokens.ink2)
                        }
                        .fixedSize()
                        .padding(.leading, 8)
                        .padding(.trailing, 10)
                        .padding(.vertical, 4)
                        .background(Tokens.hover, in: Capsule())
                    }
                    .padding(.bottom, 28)
                    GroupHeader(title: items.count == 1 ? "1 part" : "\(items.count) parts",
                                  note: "Replaced as a whole on every update", size: nil)
                    VStack(alignment: .leading, spacing: 0) {
                        ForEach(Array(items.enumerated()), id: \.element.rowID) { i, item in
                            if i > 0 { CardDivider(leading: SystemItemRow.dividerInset) }
                            SystemItemRow(item: item, binary: binary, readOnly: true)
                        }
                    }
                    .well()
                }
                Button(action: openSystemData) {
                    HStack(spacing: 4) {
                        Text(Self.seeSystemData).auditText()
                        Image(systemName: "chevron.right").font(.system(size: 9, weight: .semibold))
                    }
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(Tokens.accentInk)
                }
                .buttonStyle(.plain)
                .padding(.horizontal, 16)
                .padding(.top, 14)
            }
            .frame(maxWidth: PageLayout.maxWidth, alignment: .leading)
            .padding(EdgeInsets(top: 16, leading: 44, bottom: 56, trailing: 44))
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}
