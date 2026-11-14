import SwiftUI
@preconcurrency import GrainFFI

/// System Data's inspector (design §23; mockup `sysInsp`): a donut of the
/// groups over System Settings' figure (unattributed stays the bare
/// track), the biggest items, why System Data is big, and the whole APFS
/// container (volumes, snapshots, purgeable, free).
struct SystemDataInspector: View {
    let page: SystemDataPage?
    var binary = false

    static let why = "System Settings puts everything that isn’t a document, app or photo into one bucket, with no "
        + "way to look inside. Grain opens it and measures each item: hidden developer data, snapshots, caches, "
        + "memory files and more."

    private func format(_ b: UInt64) -> String { ByteFormat.string(b, binary: binary) }

    /// What a volume holds, by its APFS role.
    static func roleLine(_ volume: VolumeRec) -> String {
        let roles = Set(volume.roles)
        if roles.contains("System") { return "Sealed system, read-only" }
        if roles.contains("Data") { return "Your files, apps and most System Data" }
        if roles.contains("Preboot") { return "Boot files and Cryptexes" }
        if roles.contains("Recovery") { return "macOS Recovery" }
        if roles.contains("VM") { return "Swap and sleep image" }
        if roles.contains("Update") { return "Staged updates" }
        return volume.roles.isEmpty ? "APFS volume" : volume.roles.joined(separator: ", ")
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                Text("System Data").auditText()
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(Tokens.ink3)
                if let page {
                    donut(page)
                    InspectorHeading("Biggest items")
                    RuleBars(shares: page.items.sorted { $0.bytes > $1.bytes }.prefix(5).map {
                        JunkInspector.Share(title: $0.name, bytes: $0.bytes, safety: $0.group.safety, selected: true)
                    }, binary: binary)
                    InspectorHeading("Why System Data is big")
                    Text(Self.why).auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink2)
                        .fixedSize(horizontal: false, vertical: true)
                    InspectorHeading("Whole disk · APFS container")
                    container(page.container)
                } else {
                    Text("Measuring…").auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink2)
                        .padding(.top, 8)
                }
            }
            .padding(EdgeInsets(top: 26, leading: 26, bottom: 30, trailing: 26))
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Inspector")
    }

    private func donut(_ page: SystemDataPage) -> some View {
        let groups = SystemGroup.ordered.map { ($0, SystemDataModel.bytes(page.items, in: $0)) }
        let shares = groups.enumerated().map { i, g in
            Ring.Share(key: i, category: nil, bytes: g.1, safety: g.0.safety)
        }
        var legend = groups.filter { $0.1 > 0 }.map {
            Ring.LegendItem(name: $0.0.title, bytes: $0.1, safety: $0.0.safety)
        }
        if page.unattributed > 0 {
            legend.append(Ring.LegendItem(name: "Unattributed", bytes: page.unattributed, isRest: true))
        }
        return DonutChart(arcs: Ring.arcs(shares, total: page.total, style: .donut), value: format(page.total),
                          caption: page.items.count == 1 ? "1 item" : "\(page.items.count) items",
                          legend: Ring.legend(legend, limit: 5),
                          accessibilityLabel: "System Data, \(format(page.total)): "
                              + groups.map { "\(format($0.1)) \($0.0.title.lowercased())" }.joined(separator: ", "),
                          binary: binary)
    }

    private func container(_ c: ContainerRec) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(Array(c.volumes.enumerated()), id: \.offset) { _, v in
                ContainerRow(symbol: "cylinder", title: v.name, detail: Self.roleLine(v), value: format(v.inUse))
            }
            ContainerRow(symbol: "camera", title: "Local snapshots", detail: nil,
                         value: c.snapshots.isEmpty ? "None" : "\(c.snapshots.count)")
            ContainerRow(symbol: "circle.dashed", title: "Purgeable", detail: "macOS can free it by itself",
                         value: c.purgeable.map(format) ?? "unknown")
            ContainerRow(symbol: "square", title: "Free", detail: nil, value: format(c.free))
        }
    }
}

/// A row of the container: icon, name over an `ink3` line, the size.
private struct ContainerRow: View {
    let symbol: String
    let title: String
    let detail: String?
    let value: String

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Image(systemName: symbol)
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink3)
                .frame(width: 16)
            VStack(alignment: .leading, spacing: 1) {
                Text(title).auditText(allowsTruncation: true)
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink)
                    .lineLimit(1)
                if let detail {
                    Text(detail).auditText()
                        .font(.system(size: 11))
                        .foregroundStyle(Tokens.ink3)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer(minLength: 4)
            Text(value).auditText()
                .font(.system(size: 12, weight: .semibold))
                .monospacedDigit()
                .foregroundStyle(Tokens.ink)
                .fixedSize()
        }
        .accessibilityElement(children: .combine)
    }
}

/// macOS's inspector (mockup `macInsp`): the version and build, sealed,
/// what each part is, and whether it can get smaller.
struct MacOSInspector: View {
    let items: [SystemDataItem]
    var openSystemData: () -> Void = {}

    static let smaller = "Not directly. macOS replaces this as a whole on every update, and removing anything would "
        + "break the seal. The space you can get back is in System Data."

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: 10) {
                    RoundedRectangle(cornerRadius: 9)
                        .fill(Tokens.hover)
                        .frame(width: 34, height: 34)
                        .overlay { Image(systemName: "apple.logo").font(.system(size: 17)).foregroundStyle(Tokens.ink2) }
                    VStack(alignment: .leading, spacing: 1) {
                        Text("macOS \(MacOSVersion.version)").auditText()
                            .font(.system(size: 15, weight: .semibold))
                            .foregroundStyle(Tokens.ink)
                        if let build = MacOSVersion.build {
                            Text("Build \(build)").auditText()
                                .font(.system(size: 11))
                                .foregroundStyle(Tokens.ink3)
                        }
                    }
                }
                HStack(spacing: 8) {
                    Text("sealed").auditText()
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(Tokens.ink2)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(Tokens.hover, in: RoundedRectangle(cornerRadius: 5))
                    Text("Verified at every start").auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink2)
                }
                .padding(.top, 12)
                if !items.isEmpty {
                    InspectorHeading("What each part is")
                    VStack(alignment: .leading, spacing: 8) {
                        ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                            VStack(alignment: .leading, spacing: 1) {
                                Text(item.name).auditText()
                                    .font(.system(size: 12, weight: .medium))
                                    .foregroundStyle(Tokens.ink)
                                Text(item.explanation).auditText()
                                    .font(.system(size: 11))
                                    .foregroundStyle(Tokens.ink3)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                        }
                    }
                }
                InspectorHeading("Can it get smaller?")
                Text(Self.smaller).auditText()
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink2)
                    .fixedSize(horizontal: false, vertical: true)
                Button(action: openSystemData) { Text("Open System Data").auditText() }
                    .padding(.top, 12)
            }
            .padding(EdgeInsets(top: 26, leading: 26, bottom: 30, trailing: 26))
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Inspector")
    }
}
