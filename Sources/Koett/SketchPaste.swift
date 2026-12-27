import AppKit
import Synchronization

/// Pastes the contact sheet before the text. The image is offered lazily, so
/// Koett sees when the target actually reads it, then waits for the target to
/// finish attaching it before the clipboard switches to text. The text lands
/// last, so an Enter pressed as soon as it shows sends both in one message.
@MainActor
enum SketchPaste {
    static let readTimeout: Duration = .milliseconds(1_500)
    static let afterRead: Duration = .milliseconds(160)
    /// Gap from the target reading the drawing to the text key. Contact sheets are capped at
    /// 2000 px, T3 Code's re-encode threshold, so it attaches them well within 250 ms; a text
    /// pasted while that runs can be wiped by the editor reset that ends it. Linux uses 250 ms too.
    static let drawingSettle: Duration = .milliseconds(250)
    static let transientType = ClipboardRestore.transientType

    /// A posted shortcut alone doesn't prove the target read the image.
    static func paste(
        png: Data,
        pasteboard: NSPasteboard = .general,
        targetBundleID: String? = nil,
        transaction: ClipboardRestore? = nil,
        defaults: UserDefaults = .standard,
        postPaste: () -> Bool,
        didWrite: (Int) -> Void = { _ in }
    ) async -> Bool {
        let clipboard: ClipboardRestore
        if let transaction {
            clipboard = transaction
        } else {
            guard case .ready(let paste) = await ClipboardRestore.begin(pasteboard, defaults: defaults) else { return false }
            clipboard = paste
        }
        defer { if transaction == nil { clipboard.cancel() } }
        let provider = SketchImageProvider(png: png)
        let item = NSPasteboardItem()
        guard item.setDataProvider(provider, forTypes: [.png, .tiff]), clipboard.write(item) else { return false }
        didWrite(clipboard.changeCount)
        await PastePacing.waitForSync(bundleID: targetBundleID)
        let posted = ContinuousClock.now
        guard clipboard.ownsClipboard, !Task.isCancelled, postPaste() else { return false }
        let deadline = posted + readTimeout
        while ContinuousClock.now < deadline, clipboard.ownsClipboard, !Task.isCancelled {
            if let readAt = provider.readAt, readAt >= posted { break }
            try? await Task.sleep(for: .milliseconds(10))
        }
        let read = provider.readAt.map { $0 >= posted } ?? false
        try? await Task.sleep(for: read ? drawingSettle : afterRead)
        return read
    }

    static func deliver(
        png: Data,
        text: String,
        pasteboard: NSPasteboard = .general,
        targetBundleID: String? = nil,
        defaults: UserDefaults = .standard,
        fallbackDirectory: URL = SketchTerminalFallback.defaultDirectory,
        schedule: ClipboardRestore.Schedule = ClipboardRestore.schedule,
        snapshotTimeout: Duration = ClipboardRestore.snapshotTimeout,
        postImage: () -> Bool,
        postText: () -> Bool,
        prepareImage: () async -> Bool = { true },
        prepareText: () async -> Bool = { true },
        clipboardFailure: (PasteBlockReason) -> Void = { _ in },
        persist: () -> TranscriptPersistence.Outcome
    ) async throws -> SketchDelivery {
        let imageReady = await prepareImage()
        let clipboard = try await DictationDelivery.beginPaste(
            pasteboard, defaults: defaults, snapshotTimeout: snapshotTimeout,
            clipboardFailure: clipboardFailure, persist: persist
        )
        var wroteImage = false
        var imagePosted = false
        let imageRead = await paste(png: png, pasteboard: pasteboard, targetBundleID: targetBundleID,
                                    transaction: clipboard, postPaste: {
                                        guard imageReady else { return false }
                                        let posted = postImage()
                                        if posted { imagePosted = true }
                                        return posted
                                    },
                                    didWrite: { _ in wroteImage = true })
        if !wroteImage { clipboardFailure(.clipboardUnavailable) }

        let textReady = await prepareText()
        var fallbackPath: URL?
        if imagePosted, !imageRead, SketchPasteChord.isTerminal(targetBundleID), textReady,
           clipboard.ownsClipboard, !Task.isCancelled {
            fallbackPath = try? await SketchTerminalFallback(directory: fallbackDirectory).save(png)
        }
        // Only the outgoing paste includes the path. History and recovery keep the actual drawing.
        let outgoing = fallbackPath.map { "[Attached sketch: \($0.path)]\n\n" + text } ?? text
        let provider = LazyTextProvider(text: outgoing)
        let item = NSPasteboardItem()
        let prepared = item.setDataProvider(provider, forTypes: [.string])
        var textPostedAt: ContinuousClock.Instant?
        var result: Result<TimeInterval, Error>
        do {
            result = .success(try await DictationDelivery.deliverItem(
                prepared ? item : nil, clipboard: clipboard, targetBundleID: targetBundleID,
                postPaste: {
                    guard textReady else { return false }
                    textPostedAt = .now
                    let posted = postText()
                    if !posted { textPostedAt = nil }
                    return posted
                },
                clipboardFailure: clipboardFailure,
                persist: persist
            ))
        } catch {
            result = .failure(error)
        }
        if let posted = textPostedAt {
            let textRead = await provider.waitForRead(after: posted, until: posted + readTimeout, clipboard: clipboard)
            if !textRead {
                result = .failure(NSError(domain: "Koett.Sketch", code: 4, userInfo: [
                    NSLocalizedDescriptionKey: "The app did not read the transcript in time."
                ]))
            }
            try? await Task.sleep(for: afterRead)
        }

        let textDelivered = (try? result.get()) != nil
        if !textDelivered, let unusedFallback = fallbackPath {
            try? FileManager.default.removeItem(at: unusedFallback)
            fallbackPath = nil
        }
        let drawingLanded = imageRead || fallbackPath != nil
        let complete = drawingLanded && textDelivered
        // Without prior content, keep the same immediately repeatable item as before.
        // On failure it must survive indefinitely, unless someone else copied first.
        if (!complete || !clipboard.hasOriginalContents), clipboard.ownsClipboard,
           !SketchClipboard(text: text, png: png).write(to: pasteboard, recovery: clipboard) {
            clipboard.cancel()
            clipboardFailure(.clipboardUnavailable)
            throw NSError(domain: "Koett.Sketch", code: 3, userInfo: [
                NSLocalizedDescriptionKey: "Image and text could not be kept on the clipboard. Use Copy to retry."
            ])
        }
        if complete {
            clipboard.finish(bundleID: targetBundleID, schedule: schedule)
        } else {
            clipboard.cancel()
        }
        do {
            return SketchDelivery(postedAt: try result.get(), drawingLanded: drawingLanded, fallbackPath: fallbackPath)
        } catch {
            // A path only lands with the text. A saved file alone is never a partial paste.
            if imageRead { throw SketchPartialPaste(underlying: error) }
            throw error
        }
    }
}

struct SketchDelivery {
    let postedAt: TimeInterval
    let drawingLanded: Bool
    let fallbackPath: URL?
}

/// The drawing landed and its text didn't. Pasting again would repeat the drawing.
struct SketchPartialPaste: LocalizedError {
    let underlying: Error
    var errorDescription: String? { underlying.localizedDescription }
}

/// Supplies the sheet when a target reads it and remembers when that happened.
final class SketchImageProvider: NSObject, NSPasteboardItemDataProvider, Sendable {
    let png: Data
    private let read = Mutex<ContinuousClock.Instant?>(nil)

    var readAt: ContinuousClock.Instant? { read.withLock { $0 } }

    init(png: Data) {
        self.png = png
    }

    func pasteboard(
        _ pasteboard: NSPasteboard?,
        item: NSPasteboardItem,
        provideDataForType type: NSPasteboard.PasteboardType
    ) {
        read.withLock { $0 = ContinuousClock.now }
        if type == .png {
            item.setData(png, forType: .png)
        } else if type == .tiff, let tiff = NSBitmapImageRep(data: png)?.tiffRepresentation {
            item.setData(tiff, forType: .tiff)
        }
    }
}

/// A sync client can request text before Command-V. Only a later request confirms the paste.
final class LazyTextProvider: NSObject, NSPasteboardItemDataProvider, Sendable {
    let text: String
    private let read = Mutex<ContinuousClock.Instant?>(nil)
    var readAt: ContinuousClock.Instant? { read.withLock { $0 } }

    init(text: String) { self.text = text }

    @MainActor
    func waitForRead(
        after posted: ContinuousClock.Instant,
        until deadline: ContinuousClock.Instant,
        clipboard: ClipboardRestore
    ) async -> Bool {
        while ContinuousClock.now < deadline, clipboard.ownsClipboard, !Task.isCancelled {
            if let readAt, readAt >= posted { break }
            try? await Task.sleep(until: min(deadline, ContinuousClock.now + .milliseconds(10)), clock: .continuous)
        }
        guard let readAt else { return false }
        return readAt >= posted && readAt <= deadline
    }

    func pasteboard(_ pasteboard: NSPasteboard?, item: NSPasteboardItem, provideDataForType type: NSPasteboard.PasteboardType) {
        read.withLock { $0 = ContinuousClock.now }
        item.setString(text, forType: .string)
    }
}
