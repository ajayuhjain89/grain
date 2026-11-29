import AppKit
import SwiftUI

/// The Settings window's tabs.
enum SettingsTab: String, Hashable, Sendable, CaseIterable {
    case general, scanning, appearance, cleanup, notifications, categories

    /// The tab's name.
    var title: String {
        switch self {
        case .general: "General"
        case .scanning: "Scanning"
        case .appearance: "Appearance"
        case .cleanup: "Cleanup"
        case .notifications: "Notifications"
        case .categories: "Categories"
        }
    }

    /// Its SF Symbol.
    var symbol: String {
        switch self {
        case .general: "gearshape"
        case .scanning: "dot.radiowaves.left.and.right"
        case .appearance: "paintpalette"
        case .cleanup: "trash"
        case .notifications: "bell.badge"
        case .categories: "square.grid.2x2"
        }
    }
}

/// The Settings window (design §19): General, Scanning, Appearance,
/// Cleanup, Notifications and Categories (stage 3c, milestone 4).
struct SettingsView: View {
    @Bindable var settings: SettingsStore
    let toasts: ToastCenter
    @State private var cleanup: CleanupSettingsModel
    @State private var categories: CategoriesSettingsModel
    private let notifications: NotificationService

    init(settings: SettingsStore, toasts: ToastCenter, app: AppModel) {
        self.settings = settings
        self.toasts = toasts
        notifications = app.notifications
        _cleanup = State(initialValue: CleanupSettingsModel(app: app))
        _categories = State(initialValue: CategoriesSettingsModel(app: app))
    }

    private func label(_ tab: SettingsTab) -> some View {
        Label(tab.title, systemImage: tab.symbol)
    }

    var body: some View {
        TabView(selection: $settings.tab) {
            GeneralSettings(settings: settings)
                .tabItem { label(.general) }
                .tag(SettingsTab.general)
            ScanningSettings(settings: settings, toasts: toasts)
                .tabItem { label(.scanning) }
                .tag(SettingsTab.scanning)
            AppearanceSettings(settings: settings)
                .tabItem { label(.appearance) }
                .tag(SettingsTab.appearance)
            CleanupSettings(model: cleanup)
                .tabItem { label(.cleanup) }
                .tag(SettingsTab.cleanup)
            NotificationsSettings(settings: settings, service: notifications)
                .tabItem { label(.notifications) }
                .tag(SettingsTab.notifications)
            CategoriesSettings(model: categories)
                .tabItem { label(.categories) }
                .tag(SettingsTab.categories)
        }
        .frame(width: 520)
        .toasts(toasts, host: .settings)
        .onAppear { settings.refreshLaunchAtLogin() }
        // What the user decided in System Settings, read when this opens
        // (it never asks).
        .task { await notifications.refresh() }
    }
}

struct GeneralSettings: View {
    @Bindable var settings: SettingsStore

    var body: some View {
        SettingsPage {
            SettingsGroup {
                SettingsRow("Show in menu bar", detail: "Closing the window keeps Grain running there") {
                    Toggle("", isOn: $settings.showInMenuBar)
                        .labelsHidden()
                        .toggleStyle(.switch)
                }
                SettingsDivider()
                SettingsRow("Launch at login", error: settings.launchAtLoginError) {
                    HStack(spacing: 10) {
                        if settings.launchAtLoginError != nil {
                            Button("Open Login Items") {
                                if let url = URL(string: "x-apple.systempreferences:com.apple.LoginItems-Settings.extension") {
                                    NSWorkspace.shared.open(url)
                                }
                            }
                            .controlSize(.small)
                        }
                        Toggle("", isOn: Binding(get: { settings.launchAtLogin },
                                                 set: { settings.setLaunchAtLogin($0) }))
                            .labelsHidden()
                            .toggleStyle(.switch)
                    }
                }
                SettingsDivider()
                SettingsRow("Size units") {
                    Picker("", selection: $settings.units) {
                        Text("Decimal (GB, like Finder)").tag(SizeUnits.decimal)
                        Text("Binary (GiB)").tag(SizeUnits.binary)
                    }
                    .labelsHidden()
                    .fixedSize()
                }
                SettingsDivider()
                SettingsRow("Open at") {
                    Picker("", selection: $settings.openAt) {
                        Text("Disk map").tag(OpenAt.diskMap)
                        Text("Last place").tag(OpenAt.lastPlace)
                    }
                    .labelsHidden()
                    .fixedSize()
                }
            }
        }
    }
}

struct ScanningSettings: View {
    @Bindable var settings: SettingsStore
    let toasts: ToastCenter

    static let dupesMinTitle = "Check duplicates for files over"

    var body: some View {
        SettingsPage {
            SettingsGroup {
                SettingsRow("Scan the whole disk", detail: "Every APFS volume, snapshots, swap and System Data") {
                    // On and locked in M2.
                    Toggle("", isOn: .constant(true))
                        .labelsHidden()
                        .toggleStyle(.switch)
                        .disabled(true)
                }
                SettingsDivider()
                SettingsRow("Keep up to date in the background",
                            detail: "Follows changes while Grain runs") {
                    Toggle("", isOn: $settings.keepUpToDate)
                        .labelsHidden()
                        .toggleStyle(.switch)
                }
                SettingsDivider()
                SettingsRow("Include purgeable space", detail: "Shows space macOS can free on its own") {
                    Toggle("", isOn: $settings.includePurgeable)
                        .labelsHidden()
                        .toggleStyle(.switch)
                }
                SettingsDivider()
                SettingsRow(Self.dupesMinTitle) {
                    Picker("", selection: $settings.dupesMinBytes) {
                        ForEach(SettingsStore.dupesMinChoices, id: \.bytes) { choice in
                            Text(choice.label).tag(choice.bytes)
                        }
                    }
                    .labelsHidden()
                    .fixedSize()
                    .accessibilityLabel(Self.dupesMinTitle)
                }
            }
            SettingsGroup {
                VStack(alignment: .leading, spacing: 8) {
                    Text("Excluded folders").auditText()
                        .font(.system(size: 13))
                        .foregroundStyle(Tokens.ink)
                    if settings.excludedFolders.isEmpty {
                        Text("None").auditText()
                            .font(.system(size: 11))
                            .foregroundStyle(Tokens.ink3)
                    }
                    ForEach(settings.excludedFolders, id: \.self) { path in
                        HStack(spacing: 8) {
                            Text(path).auditText(allowsTruncation: true)
                                .font(.system(size: 11, design: .monospaced))
                                .foregroundStyle(Tokens.ink2)
                                .lineLimit(1)
                                .truncationMode(.middle)
                                .help(path)
                            Spacer(minLength: 0)
                            Button {
                                remove(path)
                            } label: {
                                Image(systemName: "minus")
                                    .frame(width: 16, height: 16)
                            }
                            .buttonStyle(.borderless)
                            .accessibilityLabel("Scan \(path) again")
                        }
                    }
                    Button("Add folder…", action: addFolder)
                        .padding(.top, 2)
                }
                .padding(.vertical, 12)
                .padding(.horizontal, 14)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            Text("Changes apply from the next scan.").auditText()
                .font(.system(size: 11))
                .foregroundStyle(Tokens.ink3)
        }
    }

    private func addFolder() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = false
        panel.prompt = "Exclude"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        SettingsActions.exclude(url.path(percentEncoded: false), settings: settings, toasts: toasts)
    }

    private func remove(_ path: String) {
        SettingsActions.include(path, settings: settings, toasts: toasts)
    }
}

/// The excluded folders' changes, each with Undo in the Settings window's
/// toast.
@MainActor
enum SettingsActions {
    static func exclude(_ path: String, settings: SettingsStore, toasts: ToastCenter) {
        guard settings.exclude(path) else { return }
        toasts.show(Toast("Excluded \(path) from scans", kind: .exclude, undo: {
            settings.include(path)
        }, host: .settings))
    }

    static func include(_ path: String, settings: SettingsStore, toasts: ToastCenter) {
        guard settings.include(path) else { return }
        toasts.show(Toast("\(path) will be scanned again", kind: .check, undo: {
            settings.exclude(path)
        }, host: .settings))
    }
}

struct AppearanceSettings: View {
    @Bindable var settings: SettingsStore

    var body: some View {
        SettingsPage {
            SettingsGroup {
                SettingsRow("Theme") {
                    Picker("", selection: $settings.theme) {
                        Text("System").tag(ThemePreference.system)
                        Text("Light").tag(ThemePreference.light)
                        Text("Dark").tag(ThemePreference.dark)
                    }
                    .labelsHidden()
                    .pickerStyle(.segmented)
                    .fixedSize()
                }
                SettingsDivider()
                SettingsRow("Show free space in map") {
                    Toggle("", isOn: $settings.showFree)
                        .labelsHidden()
                        .toggleStyle(.switch)
                }
                SettingsDivider()
                SettingsRow("Animations", detail: "Follow system uses your Reduce Motion setting") {
                    Picker("", selection: $settings.animations) {
                        Text("Follow system").tag(AnimationPreference.followSystem)
                        Text("Full").tag(AnimationPreference.full)
                        Text("Reduced").tag(AnimationPreference.reduced)
                    }
                    .labelsHidden()
                    .fixedSize()
                }
            }
        }
    }
}

// MARK: - building blocks

/// A tab's content: the groups 16 pt apart, padded 20.
struct SettingsPage<Content: View>: View {
    @ViewBuilder let content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            content()
        }
        .padding(20)
        .frame(maxWidth: .infinity, alignment: .topLeading)
    }
}

/// Rows in a 10 pt radius box with a `line2` ring.
struct SettingsGroup<Content: View>: View {
    @ViewBuilder let content: () -> Content

    var body: some View {
        VStack(spacing: 0) {
            content()
        }
        .background(Tokens.pop, in: RoundedRectangle(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Tokens.line2, lineWidth: 0.5))
    }
}

/// The title in 13 pt, an optional description (or error) in 11 pt
/// `ink3`, the control on the right.
struct SettingsRow<Control: View>: View {
    let title: String
    var detail: String?
    var error: String?
    @ViewBuilder let control: () -> Control

    init(_ title: String, detail: String? = nil, error: String? = nil, @ViewBuilder control: @escaping () -> Control) {
        self.title = title
        self.detail = detail
        self.error = error
        self.control = control
    }

    var body: some View {
        HStack(alignment: .center, spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(title).auditText()
                    .font(.system(size: 13))
                    .foregroundStyle(Tokens.ink)
                if let detail {
                    Text(detail).auditText()
                        .font(.system(size: 11))
                        .foregroundStyle(Tokens.ink3)
                }
                if let error {
                    Label(error, systemImage: "exclamationmark.triangle")
                        .symbolRenderingMode(.hierarchical)
                        .font(.system(size: 11))
                        .foregroundStyle(Tokens.ink2)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer(minLength: 0)
            control()
        }
        .padding(.vertical, 10)
        .padding(.horizontal, 14)
        .accessibilityElement(children: .contain)
    }
}

struct SettingsDivider: View {
    var body: some View {
        Rectangle().fill(Tokens.line).frame(height: 0.5).padding(.leading, 14)
    }
}

/// Sizes shared by the Settings tabs.
enum SettingsLayout {
    /// The height a scrolling tab (Cleanup, Categories) opens at.
    static let scrollingPageHeight: CGFloat = 480
}
