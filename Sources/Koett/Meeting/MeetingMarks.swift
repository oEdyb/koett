import CoreGraphics
import ImageIO
import Foundation

/// Drawings and pins made during one meeting. Each capture is saved on its
/// own as `assets/mark-<frame>-<id>.png`, so a failed mark never touches the
/// audio. One serial queue orders admission, writes and undo: an undo that
/// lands after its PNG was written deletes it, and a capture that lands after
/// its undo is dropped. `close` drains admitted marks before the seal and
/// reports the ones that never landed.
final class MeetingMarks: @unchecked Sendable {
    static let drainTimeout: Duration = .seconds(8)

    private enum Mark {
        case pending, written(URL), undone, failed(String)
    }

    private let assets: URL
    private let queue = DispatchQueue(label: "com.olledyberg.Koett.meeting-marks", qos: .userInitiated)
    private var marks: [UInt64: Mark] = [:]
    private var closed = false

    init(bundle directory: URL) {
        assets = directory.appending(path: "assets", directoryHint: .isDirectory)
    }

    static func fileName(frame: UInt64, id: UInt64) -> String { "mark-\(frame)-\(id).png" }

    /// A mark began capturing; the seal waits for it.
    func begin(_ id: UInt64) {
        queue.async { [self] in
            guard !closed, marks[id] == nil else { return }
            marks[id] = .pending
        }
    }

    /// Saves a captured mark that first appeared at `frame` on the meeting clock.
    func submit(_ id: UInt64, frame: UInt64, image: CGImage) {
        nonisolated(unsafe) let image = image
        queue.async { [self] in
            guard !closed else { return }
            switch marks[id] {
            case .undone, .written: return
            case .pending, .failed, nil: break
            }
            guard let png = Self.png(image) else {
                marks[id] = .failed("A drawing could not be encoded.")
                return
            }
            let url = assets.appending(path: Self.fileName(frame: frame, id: id))
            do {
                try MeetingFiles.write(png, to: url, replace: false)
                marks[id] = .written(url)
            } catch {
                marks[id] = .failed("A drawing could not be saved. \(error.localizedDescription)")
            }
        }
    }

    /// Marks `name` as withdrawn when its PNG could not be deleted; publication skips it.
    static func tombstone(_ name: String) -> String { name + ".undone" }

    func undo(_ id: UInt64) {
        queue.async { [self] in
            if case let .written(url) = marks[id] {
                do { try FileManager.default.removeItem(at: url) }
                catch {
                    let tombstone = url.deletingLastPathComponent().appending(path: Self.tombstone(url.lastPathComponent))
                    try? MeetingFiles.write(Data(), to: tombstone, replace: false)
                }
            }
            marks[id] = .undone
        }
    }

    func miss(_ id: UInt64, issue: String) {
        queue.async { [self] in
            guard !closed else { return }
            switch marks[id] {
            case .undone, .written: return
            case .pending, .failed, nil: marks[id] = .failed(issue)
            }
        }
    }

    /// Waits for admitted marks, then refuses new ones. Returns what the seal records.
    func close(timeout: Duration = drainTimeout) async -> [String] {
        let deadline = ContinuousClock.now + timeout
        while await pending() > 0, ContinuousClock.now < deadline {
            try? await Task.sleep(for: .milliseconds(20))
        }
        return await withCheckedContinuation { continuation in
            queue.async { [self] in
                closed = true
                let issues = marks.keys.sorted().compactMap { id -> String? in
                    switch marks[id] {
                    case .pending: "A drawing was still capturing when the meeting ended."
                    case let .failed(issue): issue
                    default: nil
                    }
                }
                continuation.resume(returning: issues)
            }
        }
    }

    private func pending() async -> Int {
        await withCheckedContinuation { continuation in
            queue.async { [self] in
                continuation.resume(returning: marks.values.filter { if case .pending = $0 { true } else { false } }.count)
            }
        }
    }

    private static func png(_ image: CGImage) -> Data? {
        let data = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(data, "public.png" as CFString, 1, nil) else { return nil }
        CGImageDestinationAddImage(destination, image, nil)
        return CGImageDestinationFinalize(destination) ? data as Data : nil
    }
}
