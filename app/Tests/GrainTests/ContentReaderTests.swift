import AppKit
import AVFoundation
import CoreText
import Foundation
@preconcurrency import GrainFFI
import PDFKit
import Testing
@testable import Grain

// Every fixture is made in a temp dir during the test (ruling F41): no
// binary files in git and no SwiftPM resources.

/// A Vision stand-in: answers `result` and counts its calls.
private struct FakeVision: VisionAnalyzing {
    var result: VisionFindings? = VisionFindings(document: false, faces: 0, text: "")
    let calls = Locked(0)
    func analyze(_ image: CGImage) -> VisionFindings? {
        calls.mutate { $0 += 1 }
        return result
    }
}

private struct Dir {
    let url = TestDirs.temp()
    init() throws { try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true) }
    func path(_ name: String) -> String { url.appending(path: name).path }
    func remove() { TestDirs.remove(url) }
}

private func request(_ path: String, _ kind: KindRec) -> ContentRequest {
    ContentRequest(key: FileKeyRec(dev: 1, inode: 1, mtime: 0, size: 0), path: path, kind: kind)
}

/// A real engine on an empty temp data dir: `textHits` needs no snapshot,
/// so the real checksums and term lists answer.
private func realEngine(_ dir: Dir) throws -> EngineClient {
    try EngineClient(config: EngineConfig(dataDir: dir.path("data"), fixtureRoot: nil))
}

/// A one-page PDF with `lines` of text drawn with Core Text (`nil`: a page
/// with only a grey box, no text layer).
private func writePDF(_ path: String, lines: [String]?) {
    var box = CGRect(x: 0, y: 0, width: 612, height: 792)
    let ctx = CGContext(URL(fileURLWithPath: path) as CFURL, mediaBox: &box, nil)!
    ctx.beginPDFPage(nil)
    if let lines {
        let font = CTFontCreateWithName("Helvetica" as CFString, 18, nil)
        for (i, line) in lines.enumerated() {
            let s = NSAttributedString(string: line, attributes: [.font: font])
            ctx.textPosition = CGPoint(x: 72, y: 700 - CGFloat(i) * 30)
            CTLineDraw(CTLineCreateWithAttributedString(s), ctx)
        }
    } else {
        ctx.setFillColor(gray: 0.5, alpha: 1)
        ctx.fill(CGRect(x: 100, y: 300, width: 400, height: 200))
    }
    ctx.endPDFPage()
    ctx.closePDF()
}

/// One page of a multi-page fixture PDF.
private enum FixturePage {
    /// A text layer with these lines.
    case text([String])
    /// No text layer: these lines drawn as a picture (a scanned page).
    case picture([String])
    /// A text layer with `watermark`, over a picture of `lines` (a scanner
    /// app's page).
    case watermarked(watermark: String, lines: [String])
    /// No text, only a grey box.
    case blank
}

/// `lines` as a white picture with black text, as a scanner would see it.
private func textPicture(_ lines: [String]) -> CGImage {
    let w = 1_224, h = 1_584
    let ctx = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: 0,
                        space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    ctx.setFillColor(red: 1, green: 1, blue: 1, alpha: 1)
    ctx.fill(CGRect(x: 0, y: 0, width: w, height: h))
    let font = CTFontCreateWithName("Helvetica-Bold" as CFString, 56, nil)
    for (i, line) in lines.enumerated() {
        let s = NSAttributedString(string: line, attributes: [.font: font, .foregroundColor: NSColor.black])
        ctx.textPosition = CGPoint(x: 100, y: CGFloat(h) - 200 - CGFloat(i) * 110)
        CTLineDraw(CTLineCreateWithAttributedString(s), ctx)
    }
    return ctx.makeImage()!
}

private func writePDF(_ path: String, pages: [FixturePage]) {
    var box = CGRect(x: 0, y: 0, width: 612, height: 792)
    let ctx = CGContext(URL(fileURLWithPath: path) as CFURL, mediaBox: &box, nil)!
    let font = CTFontCreateWithName("Helvetica" as CFString, 12, nil)
    func draw(_ lines: [String]) {
        for (i, line) in lines.enumerated() {
            let s = NSAttributedString(string: line, attributes: [.font: font])
            ctx.textPosition = CGPoint(x: 72, y: 720 - CGFloat(i) * 16)
            CTLineDraw(CTLineCreateWithAttributedString(s), ctx)
        }
    }
    for page in pages {
        ctx.beginPDFPage(nil)
        switch page {
        case .text(let lines):
            draw(lines)
        case .picture(let lines):
            ctx.draw(textPicture(lines), in: box)
        case .watermarked(let watermark, let lines):
            ctx.draw(textPicture(lines), in: box)
            let s = NSAttributedString(string: watermark, attributes: [.font: font])
            ctx.textPosition = CGPoint(x: 72, y: 30)
            CTLineDraw(CTLineCreateWithAttributedString(s), ctx)
        case .blank:
            ctx.setFillColor(gray: 0.5, alpha: 1)
            ctx.fill(CGRect(x: 100, y: 300, width: 400, height: 200))
        }
        ctx.endPDFPage()
    }
    ctx.closePDF()
}

/// Lecture-like text, well over 200 characters a page.
private let lectureLines = [
    "Karnaugh maps group adjacent minterms to simplify a Boolean expression.",
    "Each group must hold a power of two cells, and groups may wrap around edges.",
    "Larger groups give simpler terms, so always look for the largest group first.",
    "Don't-care cells may be grouped when that makes a group larger.",
]

/// Real Vision, counting its calls.
private struct CountingVision: VisionAnalyzing {
    let real = VisionReader()
    let calls = Locked(0)
    func analyze(_ image: CGImage) -> VisionFindings? {
        calls.mutate { $0 += 1 }
        return real.analyze(image)
    }
}

/// A photo-like picture of a document: a white page with dark text on a
/// dark, slightly tilted background.
private func writeDocumentImage(_ path: String) throws {
    let w = 1_800, h = 1_350
    let ctx = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: 0,
                        space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    ctx.setFillColor(red: 0.18, green: 0.16, blue: 0.14, alpha: 1)
    ctx.fill(CGRect(x: 0, y: 0, width: w, height: h))
    ctx.saveGState()
    ctx.translateBy(x: CGFloat(w) / 2, y: CGFloat(h) / 2)
    ctx.rotate(by: 0.06)
    let page = CGRect(x: -560, y: -380, width: 1_120, height: 760)
    ctx.setFillColor(red: 0.97, green: 0.97, blue: 0.95, alpha: 1)
    ctx.fill(page)
    let font = CTFontCreateWithName("Helvetica-Bold" as CFString, 64, nil)
    let lines = ["REPUBLIC OF INDIA", "PASSPORT NUMBER", "K1234567", "Date of birth 01/02/1990"]
    for (i, line) in lines.enumerated() {
        let s = NSAttributedString(string: line, attributes: [.font: font, .foregroundColor: NSColor.black])
        ctx.textPosition = CGPoint(x: page.minX + 70, y: page.maxY - 140 - CGFloat(i) * 150)
        CTLineDraw(CTLineCreateWithAttributedString(s), ctx)
    }
    ctx.restoreGState()
    let image = ctx.makeImage()!
    let dest = CGImageDestinationCreateWithURL(URL(fileURLWithPath: path) as CFURL, "public.png" as CFString, 1, nil)!
    CGImageDestinationAddImage(dest, image, nil)
    #expect(CGImageDestinationFinalize(dest))
}

/// A stored (uncompressed) `.zip`, written by hand: local headers, data,
/// central directory, end record.
private func writeZip(_ path: String, files: [(String, Data)]) throws {
    var out = Data()
    var central = Data()
    func le16(_ v: Int) -> Data { withUnsafeBytes(of: UInt16(v).littleEndian) { Data($0) } }
    func le32(_ v: Int) -> Data { withUnsafeBytes(of: UInt32(v).littleEndian) { Data($0) } }
    for (name, body) in files {
        let offset = out.count
        let n = Data(name.utf8)
        out += le32(0x0403_4B50) + le16(20) + le16(0) + le16(0) + le16(0) + le16(0) + le32(0)
        out += le32(body.count) + le32(body.count) + le16(n.count) + le16(0) + n + body
        central += le32(0x0201_4B50) + le16(20) + le16(20) + le16(0) + le16(0) + le16(0) + le16(0) + le32(0)
        central += le32(body.count) + le32(body.count) + le16(n.count) + le16(0) + le16(0) + le16(0) + le16(0)
        central += le32(0) + le32(offset) + n
    }
    let dirOffset = out.count
    out += central
    out += le32(0x0605_4B50) + le16(0) + le16(0) + le16(files.count) + le16(files.count)
    out += le32(central.count) + le32(dirOffset) + le16(0)
    try out.write(to: URL(fileURLWithPath: path))
}

/// A short QuickTime movie (a few grey frames) whose metadata says it was
/// made by `make`.
private func writeMovie(_ path: String, make: String) async throws {
    let url = URL(fileURLWithPath: path)
    let writer = try AVAssetWriter(outputURL: url, fileType: .mov)
    let item = AVMutableMetadataItem()
    item.keySpace = .common
    item.key = AVMetadataKey.commonKeyMake.rawValue as NSString
    item.value = make as NSString
    writer.metadata = [item]
    let input = AVAssetWriterInput(mediaType: .video, outputSettings: [
        AVVideoCodecKey: AVVideoCodecType.h264, AVVideoWidthKey: 64, AVVideoHeightKey: 64,
    ])
    let adaptor = AVAssetWriterInputPixelBufferAdaptor(assetWriterInput: input, sourcePixelBufferAttributes: [
        kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA,
        kCVPixelBufferWidthKey as String: 64, kCVPixelBufferHeightKey as String: 64,
    ])
    writer.add(input)
    #expect(writer.startWriting())
    writer.startSession(atSourceTime: .zero)
    for frame in 0..<5 {
        var buffer: CVPixelBuffer?
        CVPixelBufferCreate(nil, 64, 64, kCVPixelFormatType_32BGRA, nil, &buffer)
        guard let buffer else { break }
        CVPixelBufferLockBaseAddress(buffer, [])
        memset(CVPixelBufferGetBaseAddress(buffer), 0x80, CVPixelBufferGetDataSize(buffer))
        CVPixelBufferUnlockBaseAddress(buffer, [])
        let deadline = Date().addingTimeInterval(5)
        while !input.isReadyForMoreMediaData && Date() < deadline { usleep(1_000) }
        adaptor.append(buffer, withPresentationTime: CMTime(value: CMTimeValue(frame), timescale: 10))
    }
    input.markAsFinished()
    await writer.finishWriting()
    #expect(writer.status == .completed, "\(String(describing: writer.error))")
}

@Test func pdfCardNumberIsFound() async throws {
    let dir = try Dir()
    defer { dir.remove() }
    let path = dir.path("statement.pdf")
    writePDF(path, lines: ["Monthly statement", "Card number 4111 1111 1111 1111"] + lectureLines)
    let vision = FakeVision()
    let rec = await ContentReader(engine: try realEngine(dir), vision: vision).read(request(path, .documents))
    #expect(rec.readable)
    #expect(rec.textHits?.validated.contains(.financial) == true, "\(String(describing: rec.textHits))")
    #expect(rec.vision == nil)
    #expect(vision.calls.value == 0, "a PDF whose pages have text needs no Vision")
    #expect(rec.partial == false)
}

@Test func rtfCVIsFound() async throws {
    let dir = try Dir()
    defer { dir.remove() }
    let path = dir.path("cv.rtf")
    let cv = NSAttributedString(string: "Curriculum Vitae\nAnita Rao\nEducation: B.Tech, 2024\nWork experience\n")
    let data = try cv.data(from: NSRange(location: 0, length: cv.length),
                           documentAttributes: [.documentType: NSAttributedString.DocumentType.rtf])
    try data.write(to: URL(fileURLWithPath: path))
    let rec = await ContentReader(engine: try realEngine(dir), vision: FakeVision()).read(request(path, .documents))
    #expect(rec.readable)
    #expect(rec.textHits?.strongTerms.contains(.educationWork) == true, "\(String(describing: rec.textHits))")
}

@Test func encryptedPDFIsUnreadable() async throws {
    let dir = try Dir()
    defer { dir.remove() }
    let plain = dir.path("plain.pdf")
    writePDF(plain, lines: ["Card number 4111 1111 1111 1111"])
    let locked = dir.path("locked.pdf")
    let doc = try #require(PDFDocument(url: URL(fileURLWithPath: plain)))
    #expect(doc.write(to: URL(fileURLWithPath: locked),
                      withOptions: [.userPasswordOption: "secret", .ownerPasswordOption: "owner"]))
    let fake = FakeEngine()
    let vision = FakeVision()
    let rec = await ContentReader(engine: EngineClient(engine: fake), vision: vision).read(request(locked, .documents))
    #expect(rec == ContentReader.unreadable)
    #expect(fake.texts.isEmpty)
    #expect(vision.calls.value == 0)
    // A damaged PDF too.
    let broken = dir.path("broken.pdf")
    try Data("%PDF-1.7 not really".utf8).write(to: URL(fileURLWithPath: broken))
    let rec2 = await ContentReader(engine: EngineClient(engine: fake), vision: vision).read(request(broken, .documents))
    #expect(rec2.readable == false)
}

@Test func scannedPDFGetsVisionAndNoTextHits() async throws {
    let dir = try Dir()
    defer { dir.remove() }
    let path = dir.path("scan.pdf")
    writePDF(path, lines: nil)
    let fake = FakeEngine()
    let vision = FakeVision(result: VisionFindings(document: true, faces: 0, text: ""))
    let rec = await ContentReader(engine: EngineClient(engine: fake), vision: vision).read(request(path, .documents))
    #expect(rec.readable)
    // Unread, never "no hits": a scanned ID must not pass as clean.
    #expect(rec.textHits == nil)
    // A rendered page is always a page: the flag says nothing (I3).
    #expect(rec.vision?.document == false)
    #expect(rec.partial == false)
    #expect(vision.calls.value == 1)
}

/// Final review C1: a PDF with a text page and a scanned page holding an
/// ID number gets Vision on the scanned page.
@Test func pdfWithTextAndAScannedPageReadsTheScannedPage() async throws {
    let dir = try Dir()
    defer { dir.remove() }
    let path = dir.path("notes_and_scan.pdf")
    writePDF(path, pages: [.text(lectureLines + lectureLines), .picture(["PASSPORT NUMBER", "K1234567"])])
    let vision = CountingVision()
    let rec = await ContentReader(engine: try realEngine(dir), vision: vision).read(request(path, .documents))
    #expect(rec.readable)
    #expect(vision.calls.value == 1, "only the scanned page")
    #expect(rec.textHits != nil)
    let seen = try #require(rec.vision)
    #expect(seen.document == false)
    #expect(seen.textHits.strongTerms.contains(.identity), "\(seen)")
    #expect(rec.partial == false)
}

/// Final review C1: a scanner app's one-line text layer doesn't make a
/// scanned page a text page.
@Test func scannerWatermarkStillGetsVision() async throws {
    let dir = try Dir()
    defer { dir.remove() }
    let path = dir.path("scan_2023_04.pdf")
    writePDF(path, pages: [.watermarked(watermark: "Scanned with CamScanner",
                                        lines: ["XYZ BANK", "BANK STATEMENT", "ACCOUNT NUMBER 001234567890"])])
    let vision = CountingVision()
    let rec = await ContentReader(engine: try realEngine(dir), vision: vision).read(request(path, .documents))
    #expect(rec.readable)
    #expect(vision.calls.value == 1)
    let seen = try #require(rec.vision)
    #expect(seen.textHits.strongTerms.contains(.financial), "\(seen)")
}

/// Final review C1: more scanned pages than Vision reads → partial (the
/// engine calls it unknown), and Vision stops at the cap.
@Test func tooManyScannedPagesIsPartial() async throws {
    let dir = try Dir()
    defer { dir.remove() }
    let path = dir.path("long_scan.pdf")
    let n = ContentReader.pdfScanPages + 2
    writePDF(path, pages: Array(repeating: .blank, count: n))
    let fake = FakeEngine()
    let vision = FakeVision()
    let rec = await ContentReader(engine: EngineClient(engine: fake), vision: vision).read(request(path, .documents))
    #expect(rec.readable)
    #expect(rec.partial)
    #expect(vision.calls.value == ContentReader.pdfScanPages)
    // Exactly at the cap: all read, not partial.
    let exact = dir.path("exact_scan.pdf")
    writePDF(exact, pages: Array(repeating: .blank, count: ContentReader.pdfScanPages))
    let rec2 = await ContentReader(engine: EngineClient(engine: fake), vision: FakeVision())
        .read(request(exact, .documents))
    #expect(rec2.partial == false)
    // A scanned page after the pages read for text is unread too.
    let tail = dir.path("tail_scan.pdf")
    let text = Array(repeating: FixturePage.text(lectureLines + lectureLines), count: ContentReader.pdfPages)
    writePDF(tail, pages: text + [.blank])
    let vision3 = FakeVision()
    let rec3 = await ContentReader(engine: EngineClient(engine: fake), vision: vision3).read(request(tail, .documents))
    #expect(rec3.partial)
    #expect(vision3.calls.value == 0)
}

@Test func documentImageIsDocumentWithText() async throws {
    let dir = try Dir()
    defer { dir.remove() }
    let path = dir.path("IMG_scan.png")
    try writeDocumentImage(path)
    let rec = await ContentReader(engine: try realEngine(dir), vision: VisionReader()).read(request(path, .otherImages))
    #expect(rec.readable)
    let vision = try #require(rec.vision)
    #expect(vision.document, "\(vision)")
    #expect(vision.textHits.strongTerms.contains(.identity), "\(vision)")
    #expect(rec.textHits == nil)
}

@Test func imageMetadataGivesCameraMakeAndAIProvenance() async throws {
    let dir = try Dir()
    defer { dir.remove() }
    func write(_ name: String, props: [CFString: Any]) -> String {
        let path = dir.path(name)
        let ctx = CGContext(data: nil, width: 32, height: 32, bitsPerComponent: 8, bytesPerRow: 0,
                            space: CGColorSpaceCreateDeviceRGB(),
                            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
        let dest = CGImageDestinationCreateWithURL(URL(fileURLWithPath: path) as CFURL, "public.jpeg" as CFString, 1,
                                                   nil)!
        CGImageDestinationAddImage(dest, ctx.makeImage()!, props as CFDictionary)
        #expect(CGImageDestinationFinalize(dest))
        return path
    }
    let camera = write("photo.jpg", props: [kCGImagePropertyTIFFDictionary: [kCGImagePropertyTIFFMake: "Apple"]])
    let reader = ContentReader(engine: EngineClient(engine: FakeEngine()), vision: FakeVision())
    let a = await reader.read(request(camera, .otherImages))
    #expect(a.cameraMake == "Apple")
    #expect(a.aiSource == false)
    #expect(a.vision != nil)
    // XMP with IPTC's "trained algorithmic media".
    let ai = dir.path("ai.jpg")
    try Data(contentsOf: URL(fileURLWithPath: camera)).write(to: URL(fileURLWithPath: ai))
    let xmp = "<x:xmpmeta><rdf:Description Iptc4xmpExt:DigitalSourceType="
        + "\"http://cv.iptc.org/newscodes/digitalsourcetype/trainedAlgorithmicMedia\"/></x:xmpmeta>"
    let h = try FileHandle(forWritingTo: URL(fileURLWithPath: ai))
    try h.seekToEnd()
    try h.write(contentsOf: Data(xmp.utf8))
    try h.close()
    #expect(await reader.read(request(ai, .otherImages)).aiSource)
    // A real photo with AI edits is not "made by AI".
    let edited = dir.path("edited.jpg")
    try Data(contentsOf: URL(fileURLWithPath: camera)).write(to: URL(fileURLWithPath: edited))
    let h2 = try FileHandle(forWritingTo: URL(fileURLWithPath: edited))
    try h2.seekToEnd()
    try h2.write(contentsOf: Data("digitalsourcetype/compositeWithTrainedAlgorithmicMedia".utf8))
    try h2.close()
    #expect(await reader.read(request(edited, .otherImages)).aiSource == false)
    // Vision failing on a picture: unreadable, never "nothing found".
    let failing = ContentReader(engine: EngineClient(engine: FakeEngine()), vision: FakeVision(result: nil))
    #expect(await failing.read(request(camera, .otherImages)).readable == false)
    // Not an image at all.
    let fake = dir.path("fake.png")
    try Data("nope".utf8).write(to: URL(fileURLWithPath: fake))
    #expect(await reader.read(request(fake, .screenshots)).readable == false)
}

@Test func zipListsNames() async throws {
    let dir = try Dir()
    defer { dir.remove() }
    let path = dir.path("backup.zip")
    try writeZip(path, files: [("keys/id_ed25519", Data("-----BEGIN OPENSSH PRIVATE KEY-----".utf8)),
                               ("notes.txt", Data("hello".utf8))])
    let fake = FakeEngine()
    let rec = await ContentReader(engine: EngineClient(engine: fake), vision: FakeVision()).read(request(path, .archives))
    #expect(rec.readable)
    #expect(rec.archiveNames == ["keys/id_ed25519", "notes.txt"])
    #expect(fake.texts.isEmpty, "names only, never contents")
    // Not a zip.
    let bad = dir.path("bad.zip")
    try Data(repeating: 1, count: 100).write(to: URL(fileURLWithPath: bad))
    let rec2 = await ContentReader(engine: EngineClient(engine: fake), vision: FakeVision()).read(request(bad, .archives))
    #expect(rec2.readable == false)
}

@Test func hugeTextIsCappedAt1MB() async throws {
    let dir = try Dir()
    defer { dir.remove() }
    let path = dir.path("huge.txt")
    #expect(FileManager.default.createFile(atPath: path, contents: nil))
    let h = try FileHandle(forWritingTo: URL(fileURLWithPath: path))
    let chunk = Data(String(repeating: "lorem ipsum dolor sit amet ", count: 40_000).utf8)
    var written = 0
    while written < 50 << 20 {
        try h.write(contentsOf: chunk)
        written += chunk.count
    }
    try h.close()
    // The reading itself (timed here, off the utility queues, which the
    // parallel suite's Vision tests can starve): only the first 1 MB.
    let start = ContinuousClock.now
    guard case .text(let text) = ContentReader.extract(url: URL(fileURLWithPath: path), ext: "txt", kind: .other,
                                                         vision: FakeVision()) else {
        Issue.record("not read as text")
        return
    }
    let took = ContinuousClock.now - start
    #expect(took < .seconds(1), "\(took)")
    #expect(text.utf8.count <= ContentReader.textCap)
    // Through the engine: the capped text is what it gets.
    let fake = FakeEngine()
    let rec = await ContentReader(engine: EngineClient(engine: fake), vision: FakeVision()).read(request(path, .other))
    #expect(rec.readable)
    let sent = try #require(fake.texts.first)
    #expect(sent.utf8.count <= ContentReader.textCap)
    #expect(sent.utf8.count > ContentReader.textCap - 64)
}

@Test func textIsNormalisedToNFC() async throws {
    let dir = try Dir()
    defer { dir.remove() }
    let path = dir.path("notes.md")
    // "résumé" with combining accents (NFD), as some apps write it.
    try Data("re\u{301}sume\u{301}".utf8).write(to: URL(fileURLWithPath: path))
    let fake = FakeEngine()
    _ = await ContentReader(engine: EngineClient(engine: fake), vision: FakeVision()).read(request(path, .documents))
    let sent = try #require(fake.texts.first)
    #expect(Array(sent.unicodeScalars) == Array("r\u{E9}sum\u{E9}".unicodeScalars))
}

@Test func videoIsMetadataOnly() async throws {
    let dir = try Dir()
    defer { dir.remove() }
    let path = dir.path("clip.mov")
    try await writeMovie(path, make: "Apple")
    let fake = FakeEngine()
    let vision = FakeVision()
    let rec = await ContentReader(engine: EngineClient(engine: fake), vision: vision).read(request(path, .videos))
    #expect(rec.readable)
    #expect(rec.cameraMake == "Apple")
    #expect(rec.textHits == nil && rec.vision == nil && rec.archiveNames == nil)
    #expect(vision.calls.value == 0, "no frame is looked at")
    #expect(fake.texts.isEmpty)
}

@Test func otherFormatsAreUnreadable() async throws {
    let dir = try Dir()
    defer { dir.remove() }
    let path = dir.path("budget.numbers")
    try Data("x".utf8).write(to: URL(fileURLWithPath: path))
    let rec = await ContentReader(engine: EngineClient(engine: FakeEngine()), vision: FakeVision())
        .read(request(path, .spreadsheets))
    #expect(rec == ContentReader.unreadable)
}

@Test func textIsNotRetained() async throws {
    let dir = try Dir()
    defer { dir.remove() }
    let path = dir.path("secret.txt")
    try Data("Card number 4111 1111 1111 1111".utf8).write(to: URL(fileURLWithPath: path))
    let fake = FakeEngine()
    let reader = ContentReader(engine: EngineClient(engine: fake), vision: VisionReader())
    _ = await reader.read(request(path, .documents))
    #expect(fake.texts.count == 1, "the engine was asked")
    // The reader holds no text: no stored property is a string or bytes.
    func holdsText(_ value: Any, depth: Int = 0) -> Bool {
        if value is String || value is Substring || value is Data || value is [String] { return true }
        guard depth < 3 else { return false }
        return Mirror(reflecting: value).children.contains { holdsText($0.value, depth: depth + 1) }
    }
    #expect(Mirror(reflecting: reader).children.allSatisfy { !(($0.value as Any) is String) })
    #expect(!holdsText(reader.vision))
    #expect(!Mirror(reflecting: reader).children.contains { $0.label != "engine" && holdsText($0.value) })
}
