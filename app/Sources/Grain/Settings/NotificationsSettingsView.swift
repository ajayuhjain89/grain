import SwiftUI
@preconcurrency import GrainFFI

/// Settings › Notifications (mockup "Settings › Notifications", spec
/// §5.8 and §5.10): the five kinds, the limits, Storage Health's two
/// thresholds and Reset to defaults. Turning a kind on asks macOS for
/// permission if it hasn't been asked; the kinds that are on by default
/// say "Needs permission" until it is given.
struct NotificationsSettings: View {
    @Bindable var settings: SettingsStore
    let service: NotificationService
    @Environment(\.colorScheme) private var scheme

    static let kindsHeading = "Let me know when"
    static let limitsHeading = "Limits"
    static let healthHeading = "Storage Health"
    static let resetTitle = "Reset to defaults"
    static let footnote = "Every alert is also kept under Recent alerts in Live activity, whether or not notifications are allowed."

    var body: some View {
        ScrollView {
            SettingsPage {
                VStack(alignment: .leading, spacing: 6) {
                    SettingsHeading(Self.kindsHeading)
                    SettingsGroup {
                        kind("Something grows fast", detail: "An app's data grows by the amount below",
                             isOn: $settings.notifyFastGrowth)
                        SettingsDivider()
                        kind("Free space runs low", detail: "Below the level set below", isOn: $settings.notifyLowSpace)
                        SettingsDivider()
                        kind("Storage Health finds something unusual", detail: "At most once a day",
                             isOn: $settings.notifyHealth)
                        SettingsDivider()
                        kind("Weekly summary", detail: "This week: +19 GB, mostly Docker. Full in about 4 months.",
                             isOn: $settings.notifyWeekly)
                        SettingsDivider()
                        kind("A scan finds more than 20 GB to free up", detail: nil,
                             isOn: $settings.notifyNewReclaimable)
                    }
                }
                VStack(alignment: .leading, spacing: 6) {
                    SettingsHeading(Self.limitsHeading)
                    SettingsGroup {
                        SettingsRow("Grows fast means") {
                            HStack(spacing: 8) {
                                Picker("Amount", selection: $settings.alertBytes) {
                                    ForEach(SettingsStore.alertBytesChoices, id: \.bytes) { Text($0.label).tag($0.bytes) }
                                }
                                .labelsHidden()
                                .fixedSize()
                                Text("in").auditText()
                                    .font(.system(size: 12))
                                    .foregroundStyle(Tokens.ink3)
                                Picker("Window", selection: $settings.alertWindowSecs) {
                                    ForEach(SettingsStore.alertWindowChoices, id: \.secs) { Text($0.label).tag($0.secs) }
                                }
                                .labelsHidden()
                                .fixedSize()
                            }
                        }
                        SettingsDivider()
                        SettingsRow("Low space means free space below") {
                            Picker("Low space level", selection: $settings.lowSpacePercent) {
                                ForEach(SettingsStore.lowSpaceChoices, id: \.self) { Text("\($0)%").tag($0) }
                            }
                            .labelsHidden()
                            .fixedSize()
                        }
                    }
                }
                VStack(alignment: .leading, spacing: 6) {
                    SettingsHeading(Self.healthHeading)
                    SettingsGroup {
                        SettingsRow("Jump sensitivity", detail: "How far above its usual growth a jump has to be") {
                            Picker("Jump sensitivity", selection: $settings.sensitivity) {
                                ForEach([Sensitivity.low, .normal, .high], id: \.key) { Text($0.title).tag($0) }
                            }
                            .labelsHidden()
                            .pickerStyle(.segmented)
                            .fixedSize()
                        }
                        SettingsDivider()
                        SettingsRow("Build artifacts piling up",
                                    detail: "Build output and dependencies growing in 30 days") {
                            Picker("Build artifacts", selection: $settings.buildBytes) {
                                ForEach(SettingsStore.buildBytesChoices, id: \.bytes) { Text($0.label).tag($0.bytes) }
                            }
                            .labelsHidden()
                            .fixedSize()
                        }
                        SettingsDivider()
                        HStack {
                            Spacer(minLength: 0)
                            Button { settings.resetNotificationDefaults() } label: { Text(Self.resetTitle).auditText() }
                                .controlSize(.small)
                        }
                        .padding(.vertical, 8)
                        .padding(.horizontal, 14)
                    }
                }
                Text(Self.footnote).auditText()
                    .font(.system(size: 11))
                    .foregroundStyle(Tokens.ink3)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, 4)
            }
        }
        // A scroll view has no height of its own (see Cleanup).
        .frame(minHeight: SettingsLayout.scrollingPageHeight)
    }

    /// One kind: its switch, with "Needs permission" beside it while it is
    /// on and macOS hasn't allowed notifications. Turning it on asks.
    private func kind(_ title: String, detail: String?, isOn: Binding<Bool>) -> some View {
        SettingsRow(title, detail: detail) {
            HStack(spacing: 10) {
                if service.needsPermission(kindOn: isOn.wrappedValue) {
                    Text(NotificationService.needsPermission).auditText()
                        .font(.system(size: 11))
                        .foregroundStyle(HealthStyle.amberInk(scheme))
                        .fixedSize()
                }
                Toggle("", isOn: Binding(get: { isOn.wrappedValue }, set: { on in
                    isOn.wrappedValue = on
                    if on { Task { await service.switchedOn() } }
                }))
                .labelsHidden()
                .toggleStyle(.switch)
                .accessibilityLabel(title)
            }
        }
    }
}
