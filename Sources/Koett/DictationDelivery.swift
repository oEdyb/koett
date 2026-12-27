import AppKit

@MainActor
enum DictationDelivery {
    private struct Failure: LocalizedError {
        let message: String
        let storageWarning: String?

        var errorDescription: String? {
            [message, storageWarning].compactMap { $0 }.joined(separator: " ")
        }
    }

    private static let copyFailure = "The transcript could not be copied to the clipboard."

    /// Both delivery paths must save once and stop before any writes, including recovery.
    static func beginPaste(
        _ board: NSPasteboard,
        defaults: UserDefaults,
        snapshotTimeout: Duration,
        clipboardFailure: (PasteBlockReason) -> Void,
        persist: () -> TranscriptPersistence.Outcome
    ) async throws -> ClipboardRestore {
        switch await ClipboardRestore.begin(board, defaults: defaults, snapshotTimeout: snapshotTimeout) {
        case .ready(let paste):
            return paste
        case .clipboardChanged:
            clipboardFailure(.clipboardChanged)
            throw Failure(message: copyFailure, storageWarning: persist().warning)
        }
    }

    static func pasteText(
        _ text: String,
        pasteboard: NSPasteboard = .general,
        targetBundleID: String?,
        defaults: UserDefaults = .standard,
        schedule: ClipboardRestore.Schedule = ClipboardRestore.schedule,
        readTimeout: Duration = SketchPaste.readTimeout,
        snapshotTimeout: Duration = ClipboardRestore.snapshotTimeout,
        postPaste: () -> Bool,
        clipboardFailure: (PasteBlockReason) -> Void,
        persist: () -> TranscriptPersistence.Outcome
    ) async throws -> TimeInterval {
        let paste = try await beginPaste(
            pasteboard, defaults: defaults, snapshotTimeout: snapshotTimeout,
            clipboardFailure: clipboardFailure, persist: persist
        )
        let initialCount = paste.changeCount
        let provider = LazyTextProvider(text: text)
        let item = NSPasteboardItem()
        let prepared = item.setDataProvider(provider, forTypes: [.string])
        var posted: ContinuousClock.Instant?
        var restoring = false
        defer {
            if !restoring {
                // A failed shortcut or an unread offer must survive for manual paste.
                if paste.changeCount != initialCount, paste.ownsClipboard,
                   !SketchClipboard(text: text, png: nil).write(to: pasteboard, recovery: paste) {
                    clipboardFailure(paste.ownsClipboard ? .clipboardUnavailable : .clipboardChanged)
                }
                paste.cancel()
            }
        }
        let time = try await deliverItem(
            prepared ? item : nil, clipboard: paste, targetBundleID: targetBundleID,
            postPaste: {
                posted = .now
                return postPaste()
            },
            clipboardFailure: clipboardFailure, persist: persist
        )
        if let posted,
           await provider.waitForRead(after: posted, until: .now + readTimeout, clipboard: paste),
           paste.ownsClipboard {
            restoring = true
            paste.finish(bundleID: targetBundleID, schedule: schedule)
        }
        return time
    }

    /// The clipboard must still be ours after a remote client has had time to sync it.
    static func deliverItem(
        _ item: NSPasteboardItem?,
        clipboard: ClipboardRestore,
        targetBundleID: String?,
        postPaste: () -> Bool,
        clipboardFailure: (PasteBlockReason) -> Void,
        persist: () -> TranscriptPersistence.Outcome
    ) async throws -> TimeInterval {
        let written = item.map { clipboard.write($0) } ?? false
        if written { await PastePacing.waitForSync(bundleID: targetBundleID) }
        let ready = written && clipboard.ownsClipboard
        if !ready { clipboardFailure(clipboard.ownsClipboard ? .clipboardUnavailable : .clipboardChanged) }
        return try complete(copied: ready, postPaste: { !Task.isCancelled && postPaste() }, persist: persist)
    }

    static func deliver(
        _ text: String,
        writeToClipboard: (String) -> Bool,
        postPaste: () -> Bool,
        persist: () -> TranscriptPersistence.Outcome,
        clock: () -> TimeInterval = { ProcessInfo.processInfo.systemUptime }
    ) throws -> TimeInterval {
        try complete(copied: writeToClipboard(text), postPaste: postPaste, persist: persist, clock: clock)
    }

    private static func complete(
        copied: Bool,
        postPaste: () -> Bool,
        persist: () -> TranscriptPersistence.Outcome,
        clock: () -> TimeInterval = { ProcessInfo.processInfo.systemUptime }
    ) throws -> TimeInterval {
        let deliveryFailure: String?
        if !copied {
            deliveryFailure = copyFailure
        } else if !postPaste() {
            deliveryFailure = "The transcript is on the clipboard, but Command-V could not be sent."
        } else {
            deliveryFailure = nil
        }
        let pastePostedAt = clock()
        let saved = persist()
        if let deliveryFailure {
            throw Failure(message: deliveryFailure, storageWarning: saved.warning)
        }
        return pastePostedAt
    }
}
