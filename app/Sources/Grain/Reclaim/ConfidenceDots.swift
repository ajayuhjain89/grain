import SwiftUI
@preconcurrency import GrainFFI

extension ConfidenceLevel {
    /// How many of the three dots are filled: 3 / 2 / 1.
    var filledDots: Int {
        switch self {
        case .high: 3
        case .medium: 2
        case .low: 1
        }
    }

    /// The detail view's wording ("Fairly sure · 2 of 3 signals").
    var label: String {
        switch self {
        case .high: "Sure"
        case .medium: "Fairly sure"
        case .low: "Not sure"
        }
    }

    /// The word a suggestion row shows (design 2026-11-18, refined): none
    /// when Grain is sure, so only the exceptions draw the eye.
    var rowWord: String? {
        switch self {
        case .high: nil
        case .medium: "Fairly sure"
        case .low: "Not sure"
        }
    }

    /// The dots' hover text (design §34).
    var help: String {
        switch self {
        case .high: "High confidence: 3 signals agree"
        case .medium: "Medium confidence: 1 signal"
        case .low: "Low confidence: a signal is missing"
        }
    }
}

extension SafetyLevel {
    /// The tag's word.
    var tag: String {
        switch self {
        case .safe: "safe"
        case .review: "review"
        }
    }

    /// The map's safety level, for the tag's and the charts' colours.
    var grain: GrainSafety {
        switch self {
        case .safe: .safe
        case .review: .review
        }
    }
}

/// Three 5 pt confidence dots, 2 pt apart, in `ink3`: the filled ones at
/// 0.9 opacity, the rest at 0.25 (mockup `confidence-on-rows.html`, C).
/// The hover text says what they mean.
struct ConfidenceDots: View {
    let confidence: ConfidenceLevel

    /// Each dot, filled or not, left to right.
    var dots: [Bool] { (0..<3).map { $0 < confidence.filledDots } }

    var body: some View {
        HStack(spacing: 2) {
            ForEach(Array(dots.enumerated()), id: \.offset) { _, on in
                Circle()
                    .fill(Tokens.ink3)
                    .opacity(on ? 0.9 : 0.25)
                    .frame(width: 5, height: 5)
            }
        }
        .padding(.vertical, 3)
        .contentShape(Rectangle())
        .help(confidence.help)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(confidence.help)
    }
}
