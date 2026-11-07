import SwiftUI

/// The first launch (design §10): the empty map outline, the scan button
/// and a note on Full Disk Access. Grain watches for the grant and starts
/// the scan by itself (`AppModel`).
struct OnboardingView: View {
    static let scanTitle = "Scan Macintosh HD"
    static let note = "Grain needs Full Disk Access to see everything, including Mail, Messages and Safari data. "
        + "It never uploads anything."
    static let settingsTitle = "Open Settings"

    let model: AppModel

    var body: some View {
        VStack(spacing: 0) {
            RoundedRectangle(cornerRadius: 12)
                .strokeBorder(Tokens.line2, lineWidth: 1)
                .frame(width: 360, height: 220)
                .accessibilityHidden(true)
            Button(Self.scanTitle) {
                Task { await model.scanTapped() }
            }
            .buttonStyle(.borderedProminent)
            .controlSize(.large)
            .keyboardShortcut(.defaultAction)
            .padding(.top, 28)
            Text(Self.note).auditText()
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink2)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: 360)
                .padding(.top, 14)
            Button(Self.settingsTitle) { FullDiskAccess.openSettings() }
                .controlSize(.regular)
                .padding(.top, 12)
            if let error = model.scanError {
                Text(error).auditText()
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink3)
                    .padding(.top, 12)
            }
        }
        .padding(40)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Tokens.sheet)
    }
}
