import AppKit
import AVFoundation
import Foundation
// The UniFFI records are plain values but carry no `Sendable` conformance.
@preconcurrency import GrainFFI
import ImageIO
import PDFKit

/// Pass 2 (spec §6.1): reads inside one candidate file on the Mac and hands
/// the engine what it found. Text goes to `engine.textHits` (normalised to
/// NFC first: the engine does no Unicode normalisation) and is dropped right
/// after; only categories come back. The reader keeps nothing between
/// calls (it holds no text, ever).
///
/// - PDF (final review C1): PDFKit text of the first 20 pages, checked page
///   by page. A page with under 200 characters of text (no text layer, or
///   only a scanner's watermark or a footer) is a scanned page: the first 6
///   scanned pages are rendered and read by Vision, and their recognised
///   text goes to the engine as `vision` (`document` false: a rendered page
///   is always a page). A scanned page left unread (more than 6, or one
///   after page 20 of the first 200) sends `partial`, and the engine calls
///   the file unknown unless what was read protects it. No page with text
///   → `textHits` stays `nil` (unread, never "no hits"). A PDF that needs a
///   password → unreadable.
/// - `.rtf`, `.doc`, `.docx`, `.odt`: `NSAttributedString` with the type
///   fixed by the extension (never the HTML importer).
/// - `.txt`, `.csv`, `.json`, `.md`: the first 1 MB.
/// - Images: ImageIO's camera make and AI provenance, then Vision on a copy
///   at most 2,048 px on its long side.
/// - Videos: metadata only (the camera make).
/// - `.zip`: the names in its central directory.
/// - Anything else, or anything that couldn't be read fully: unreadable.
///   Such a file is never suggested, and isn't asked for again until it
///   changes.
///
/// The reading runs on a private utility queue; nothing touches the main
/// thread.
struct ContentReader: Sendable {
    /// The most text read from any one file (spec §6.1).
    static let textCap = 1 << 20
    /// PDF pages read for text.
    static let pdfPages = 20
    /// A PDF page with fewer characters of text than this is a scanned page
    /// (final review C1: scanner apps add a one-line text watermark).
    static let scannedPageChars = 200
    /// Scanned PDF pages Vision reads (about 100 ms each); more → partial.
    static let pdfScanPages = 6
    /// PDF pages checked for scanned pages beyond the first 20 (text only,
    /// no Vision); a longer PDF is partial.
    static let pdfDensityPages = 200
    /// Rich-text files bigger than this aren't opened: `NSAttributedString`
    /// reads the whole file (Review Focus 2).
    static let richTextMaxBytes: UInt64 = 20 << 20
    /// A zip listing more names than this is unreadable: a truncated list
    /// could miss the one sensitive name.
    static let zipMaxNames = 10_000
    /// Bytes searched for AI provenance (XMP and C2PA sit near the start).
    static let provenanceScan = 2 << 20

    static let plainText: Set<String> = ["txt", "csv", "json", "md"]
    static let richText: [String: NSAttributedString.DocumentType] = [
        "rtf": .rtf, "doc": .docFormat, "docx": .officeOpenXML, "odt": .openDocument,
    ]

    let engine: any EngineAPI
    let vision: any VisionAnalyzing
    /// One per reader: the app has one (the scheduler's), so reads run one
    /// at a time at utility QoS.
    private let queue = DispatchQueue(label: "dev.grain.content", qos: .utility)

    init(engine: any EngineAPI, vision: any VisionAnalyzing = VisionReader()) {
        self.engine = engine
        self.vision = vision
    }

    /// What is inside the file `req` names. Never throws: a file Grain
    /// couldn't read is `readable = false`.
    func read(_ req: ContentRequest) async -> ContentRec {
        let url = URL(fileURLWithPath: req.path)
        let ext = url.pathExtension.lowercased()
        if Self.isVideo(req.kind) {
            return await readVideo(url)
        }
        let vision = self.vision
        let kind = req.kind
        let found = await Self.on(queue) { Self.extract(url: url, ext: ext, kind: kind, vision: vision) }
        switch found {
        case .unreadable:
            return Self.unreadable
        case .text(let text):
            guard let hits = await hits(text) else { return Self.unreadable }
            return ContentRec(textHits: hits, vision: nil, archiveNames: nil, readable: true, partial: false,
                              cameraMake: nil, aiSource: false)
        case .pdf(let text, let scanned, let partial):
            var textHits: TextHitsRec?
            if let text {
                guard let h = await hits(text) else { return Self.unreadable }
                textHits = h
            }
            var rec: VisionRec?
            if let scanned {
                guard let r = await visionRec(scanned) else { return Self.unreadable }
                rec = r
            }
            return ContentRec(textHits: textHits, vision: rec, archiveNames: nil, readable: true, partial: partial,
                              cameraMake: nil, aiSource: false)
        case .image(let make, let ai, let seen):
            guard let rec = await visionRec(seen) else { return Self.unreadable }
            return ContentRec(textHits: nil, vision: rec, archiveNames: nil, readable: true, partial: false,
                              cameraMake: make, aiSource: ai)
        case .archive(let names):
            return ContentRec(textHits: nil, vision: nil, archiveNames: names, readable: true, partial: false,
                              cameraMake: nil, aiSource: false)
        }
    }

    static let unreadable = ContentRec(textHits: nil, vision: nil, archiveNames: nil, readable: false,
                                       partial: false, cameraMake: nil, aiSource: false)

    // MARK: - through the engine

    /// The categories `text` hits. The text is normalised, sent and dropped.
    private func hits(_ text: String) async -> TextHitsRec? {
        try? await engine.textHits(text: text.precomposedStringWithCanonicalMapping)
    }

    private func visionRec(_ seen: VisionFindings?) async -> VisionRec? {
        guard let seen else { return nil }
        let empty = TextHitsRec(validated: [], formatOnly: [], strongTerms: [], weakTerms: [])
        let textHits: TextHitsRec?
        if seen.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            textHits = empty
        } else {
            textHits = await hits(seen.text)
        }
        guard let textHits else { return nil }
        return VisionRec(document: seen.document, faces: seen.faces, textHits: textHits)
    }

    // MARK: - extraction (on the utility queue)

    /// What one file holds, before the engine sees any text.
    enum Found {
        case unreadable
        case text(String)
        /// A PDF: the text of its pages (`nil`: no page has text), what
        /// Vision recognised on its scanned pages (`nil`: none), and whether
        /// a scanned page was left unread.
        case pdf(text: String?, scanned: VisionFindings?, partial: Bool)
        case image(make: String?, ai: Bool, vision: VisionFindings?)
        case archive([String])
    }

    static func extract(url: URL, ext: String, kind: KindRec, vision: any VisionAnalyzing) -> Found {
        if ext == "pdf" { return pdf(url, vision: vision) }
        if let type = richText[ext] { return rich(url, type: type) }
        if plainText.contains(ext) { return plain(url) }
        if ext == "zip" { return zip(url) }
        if isImage(kind) { return image(url, vision: vision) }
        return .unreadable
    }

    static func pdf(_ url: URL, vision: any VisionAnalyzing) -> Found {
        guard let doc = PDFDocument(url: url), !doc.isLocked, doc.pageCount > 0 else { return .unreadable }
        var text = ""
        var scanned: [Int] = []
        var partial = doc.pageCount > pdfDensityPages
        for i in 0..<min(doc.pageCount, pdfDensityPages) {
            let page = doc.page(at: i)?.string ?? ""
            let sparse = page.unicodeScalars.lazy.filter { !CharacterSet.whitespacesAndNewlines.contains($0) }
                .count < scannedPageChars
            if i >= pdfPages {
                // Past the pages read: a scanned one there is unread.
                if sparse {
                    partial = true
                    break
                }
                continue
            }
            if sparse { scanned.append(i) }
            if text.utf8.count < textCap {
                text += page
                text += "\n"
            }
        }
        if scanned.count > pdfScanPages { partial = true }
        var seen: VisionFindings?
        if !scanned.isEmpty {
            var lines: [String] = []
            var faces: UInt32 = 0
            for i in scanned.prefix(pdfScanPages) {
                // A page Vision couldn't read makes the whole file unreadable.
                guard let page = doc.page(at: i), let image = render(page), let found = vision.analyze(image)
                else { return .unreadable }
                lines.append(found.text)
                faces = max(faces, found.faces)
            }
            // A rendered page is always a page: the document flag says
            // nothing here (final review I3).
            seen = VisionFindings(document: false, faces: faces, text: lines.joined(separator: "\n"))
        }
        let hasText = !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        return .pdf(text: hasText ? capped(text) : nil, scanned: seen, partial: partial)
    }

    /// A page as a picture, its long side at most `VisionReader.maxSide`.
    static func render(_ page: PDFPage) -> CGImage? {
        let box = page.bounds(for: .mediaBox)
        guard box.width > 0, box.height > 0, let ref = page.pageRef else { return nil }
        let scale = min(2.0, Double(VisionReader.maxSide) / Double(max(box.width, box.height)))
        let w = max(1, Int((box.width * scale).rounded()))
        let h = max(1, Int((box.height * scale).rounded()))
        guard let ctx = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: 0,
                                  space: CGColorSpaceCreateDeviceRGB(),
                                  bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return nil }
        ctx.setFillColor(CGColor(gray: 1, alpha: 1))
        ctx.fill(CGRect(x: 0, y: 0, width: w, height: h))
        ctx.scaleBy(x: scale, y: scale)
        ctx.translateBy(x: -box.minX, y: -box.minY)
        ctx.drawPDFPage(ref)
        return ctx.makeImage()
    }

    static func rich(_ url: URL, type: NSAttributedString.DocumentType) -> Found {
        guard let size = fileSize(url), size <= richTextMaxBytes,
              let s = try? NSAttributedString(url: url, options: [.documentType: type], documentAttributes: nil)
        else { return .unreadable }
        return .text(capped(s.string))
    }

    static func plain(_ url: URL) -> Found {
        guard let handle = try? FileHandle(forReadingFrom: url) else { return .unreadable }
        defer { try? handle.close() }
        guard let data = try? handle.read(upToCount: textCap) else { return .unreadable }
        return .text(decode(data ?? Data()))
    }

    /// UTF-16 when it starts with a byte-order mark, else UTF-8 (invalid
    /// bytes, such as a character cut at the 1 MB mark, are replaced).
    static func decode(_ data: Data) -> String {
        if data.starts(with: [0xFF, 0xFE]) || data.starts(with: [0xFE, 0xFF]) {
            return String(data: data, encoding: .utf16) ?? String(decoding: data, as: UTF8.self)
        }
        return String(decoding: data, as: UTF8.self)
    }

    static func image(_ url: URL, vision: any VisionAnalyzing) -> Found {
        let options = [kCGImageSourceShouldCache: false] as CFDictionary
        guard let src = CGImageSourceCreateWithURL(url as CFURL, options), CGImageSourceGetCount(src) > 0
        else { return .unreadable }
        let props = CGImageSourceCopyPropertiesAtIndex(src, 0, nil) as? [CFString: Any] ?? [:]
        let tiff = props[kCGImagePropertyTIFFDictionary] as? [CFString: Any] ?? [:]
        let make = nonEmpty(tiff[kCGImagePropertyTIFFMake]) ?? nonEmpty(tiff[kCGImagePropertyTIFFModel])
        let thumb = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: VisionReader.maxSide,
            kCGImageSourceShouldCacheImmediately: false,
        ] as CFDictionary
        guard let picture = CGImageSourceCreateThumbnailAtIndex(src, 0, thumb) else { return .unreadable }
        return .image(make: make, ai: madeByAI(url, source: src), vision: vision.analyze(picture))
    }

    /// The IPTC digital source type says "trained algorithmic media", in the
    /// XMP or in a C2PA manifest (its JUMBF box). A C2PA box alone doesn't
    /// count: cameras sign real photos too, and an AI image's faces don't
    /// count as personal. "Composite with trained algorithmic media" (a
    /// real photo with AI edits) doesn't count either.
    static func madeByAI(_ url: URL, source: CGImageSource) -> Bool {
        if let meta = CGImageSourceCopyMetadataAtIndex(source, 0, nil),
           let value = CGImageMetadataCopyStringValueWithPath(meta, nil, "Iptc4xmpExt:DigitalSourceType" as CFString) {
            if (value as String).hasSuffix("/trainedAlgorithmicMedia") { return true }
        }
        guard let handle = try? FileHandle(forReadingFrom: url) else { return false }
        defer { try? handle.close() }
        guard let head = try? handle.read(upToCount: provenanceScan) else { return false }
        return head.range(of: Data("digitalsourcetype/trainedAlgorithmicMedia".utf8)) != nil
    }

    /// The names in a `.zip`'s central directory, or unreadable (no end
    /// record, Zip64, more than `zipMaxNames`, or damaged).
    static func zip(_ url: URL) -> Found {
        guard let names = ZipListing.names(url, max: zipMaxNames) else { return .unreadable }
        return .archive(names)
    }

    // MARK: - videos (async AVFoundation)

    private func readVideo(_ url: URL) async -> ContentRec {
        let asset = AVURLAsset(url: url)
        guard let items = try? await asset.load(.commonMetadata) else { return Self.unreadable }
        var make: String?
        for item in items where item.commonKey == .commonKeyMake {
            if let s = try? await item.load(.stringValue), let m = Self.nonEmpty(s) {
                make = m
                break
            }
        }
        return ContentRec(textHits: nil, vision: nil, archiveNames: nil, readable: true, partial: false,
                          cameraMake: make, aiSource: false)
    }

    // MARK: - helpers

    static func isImage(_ kind: KindRec) -> Bool {
        switch kind {
        case .screenshots, .aiImages, .cameraPhotos, .otherImages: return true
        default: return false
        }
    }

    static func isVideo(_ kind: KindRec) -> Bool {
        kind == .videos || kind == .screenRecordings
    }

    /// At most `textCap` UTF-8 bytes, cut on a character boundary.
    static func capped(_ text: String) -> String {
        guard text.utf8.count > textCap else { return text }
        var end = text.utf8.index(text.utf8.startIndex, offsetBy: textCap)
        while end > text.startIndex && end.samePosition(in: text) == nil {
            end = text.utf8.index(before: end)
        }
        return String(text[..<end])
    }

    private static func fileSize(_ url: URL) -> UInt64? {
        var st = stat()
        guard lstat(url.path, &st) == 0 else { return nil }
        return UInt64(max(st.st_size, 0))
    }

    private static func nonEmpty(_ value: Any?) -> String? {
        guard let s = (value as? String)?.trimmingCharacters(in: .whitespaces), !s.isEmpty else { return nil }
        return s
    }

    private static func on<T>(_ queue: DispatchQueue, _ body: @escaping @Sendable () -> T) async -> T {
        await withCheckedContinuation { (c: CheckedContinuation<T, Never>) in
            queue.async {
                let value = body()
                nonisolated(unsafe) let sent = value
                c.resume(returning: sent)
            }
        }
    }
}

/// The file names in a `.zip`, read from its central directory only (never
/// the contents).
enum ZipListing {
    private static let endSignature: UInt32 = 0x0605_4B50
    private static let entrySignature: UInt32 = 0x0201_4B50
    /// The end record is 22 bytes plus a comment of up to 65,535.
    private static let endSearch = 22 + 65_535
    /// A central directory bigger than this isn't read.
    private static let maxDirectory = 16 << 20

    static func names(_ url: URL, max: Int) -> [String]? {
        guard let handle = try? FileHandle(forReadingFrom: url) else { return nil }
        defer { try? handle.close() }
        guard let size = try? handle.seekToEnd(), size >= 22 else { return nil }
        let tailStart = size > UInt64(endSearch) ? size - UInt64(endSearch) : 0
        guard (try? handle.seek(toOffset: tailStart)) != nil,
              let tail = try? handle.readToEnd(), tail.count >= 22 else { return nil }
        let bytes = [UInt8](tail)
        // The last end record in the tail.
        var end = -1
        var i = bytes.count - 22
        while i >= 0 {
            if u32(bytes, i) == endSignature {
                end = i
                break
            }
            i -= 1
        }
        guard end >= 0 else { return nil }
        let count = Int(u16(bytes, end + 10))
        let dirSize = Int(u32(bytes, end + 12))
        let dirOffset = UInt64(u32(bytes, end + 16))
        // Zip64 (or a field at its limit): not read.
        guard count != 0xFFFF, dirSize != 0xFFFF_FFFF, dirOffset != 0xFFFF_FFFF else { return nil }
        guard count <= max, dirSize <= maxDirectory, dirOffset + UInt64(dirSize) <= size else { return nil }
        guard (try? handle.seek(toOffset: dirOffset)) != nil,
              let raw = try? handle.read(upToCount: dirSize), raw.count == dirSize else { return nil }
        let dir = [UInt8](raw)
        var names: [String] = []
        var p = 0
        for _ in 0..<count {
            guard p + 46 <= dir.count, u32(dir, p) == entrySignature else { return nil }
            let nameLen = Int(u16(dir, p + 28))
            let extraLen = Int(u16(dir, p + 30))
            let commentLen = Int(u16(dir, p + 32))
            guard p + 46 + nameLen <= dir.count else { return nil }
            names.append(String(decoding: dir[(p + 46)..<(p + 46 + nameLen)], as: UTF8.self))
            p += 46 + nameLen + extraLen + commentLen
        }
        return names
    }

    private static func u16(_ b: [UInt8], _ i: Int) -> UInt16 {
        UInt16(b[i]) | UInt16(b[i + 1]) << 8
    }

    private static func u32(_ b: [UInt8], _ i: Int) -> UInt32 {
        UInt32(b[i]) | UInt32(b[i + 1]) << 8 | UInt32(b[i + 2]) << 16 | UInt32(b[i + 3]) << 24
    }
}
