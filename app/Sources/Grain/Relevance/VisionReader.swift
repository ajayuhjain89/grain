import CoreGraphics
import Foundation
import Vision

/// What Vision saw in one picture. `text` is what it recognised, handed to
/// the engine's term matching at once and dropped: it is never kept.
struct VisionFindings: Sendable, Equatable {
    /// A photo of a document or card.
    var document: Bool
    var faces: UInt32
    var text: String
}

/// Looks at a picture on the Mac. `nil` when Vision couldn't run on it:
/// the file is then unreadable, never "nothing found".
protocol VisionAnalyzing: Sendable {
    func analyze(_ image: CGImage) -> VisionFindings?
}

/// The real one (spec §6.1, §12): document segmentation, face rectangles
/// and accurate text recognition, in one `VNImageRequestHandler` pass. The
/// picture is downscaled to 2,048 px on its long side first. Synchronous:
/// the content reader calls it on its utility queue, never the main thread.
struct VisionReader: VisionAnalyzing {
    static let maxSide = 2_048
    /// The text languages wanted; only those Vision lists as supported are
    /// asked for (ruling F40: `hi-IN` may be missing, and that is no error).
    static let wantedLanguages = ["en-US", "hi-IN"]
    /// A document region Vision is at least this sure of.
    static let documentConfidence: Float = 0.8

    func analyze(_ image: CGImage) -> VisionFindings? {
        guard let image = Self.downscaled(image) else { return nil }
        let segment = VNDetectDocumentSegmentationRequest()
        let faces = VNDetectFaceRectanglesRequest()
        let text = VNRecognizeTextRequest()
        text.recognitionLevel = .accurate
        text.recognitionLanguages = Self.languages(for: text)
        let handler = VNImageRequestHandler(cgImage: image, options: [:])
        do {
            try handler.perform([segment, faces, text])
        } catch {
            return nil
        }
        let document = (segment.results ?? []).contains { $0.confidence >= Self.documentConfidence }
        let lines = (text.results ?? []).compactMap { $0.topCandidates(1).first?.string }
        return VisionFindings(document: document, faces: UInt32(clamping: faces.results?.count ?? 0),
                              text: lines.joined(separator: "\n"))
    }

    /// The wanted languages Vision supports here (`en-US` at least).
    static func languages(for request: VNRecognizeTextRequest) -> [String] {
        let supported = Set((try? request.supportedRecognitionLanguages()) ?? [])
        let langs = wantedLanguages.filter { supported.contains($0) }
        return langs.isEmpty ? ["en-US"] : langs
    }

    /// `image` with its long side at most `maxSide` px (the same image when
    /// it already is).
    static func downscaled(_ image: CGImage) -> CGImage? {
        let long = max(image.width, image.height)
        guard long > maxSide else { return image }
        let scale = Double(maxSide) / Double(long)
        let w = max(1, Int((Double(image.width) * scale).rounded()))
        let h = max(1, Int((Double(image.height) * scale).rounded()))
        guard let ctx = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: 0,
                                  space: CGColorSpaceCreateDeviceRGB(),
                                  bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return nil }
        ctx.interpolationQuality = .medium
        ctx.draw(image, in: CGRect(x: 0, y: 0, width: w, height: h))
        return ctx.makeImage()
    }
}
