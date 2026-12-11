import Foundation
import MeetingASRProtocol

/// Keeps the meeting worker's pinned model files on disk. Passes run one at a
/// time, so a transcription waits for a download that its meeting started.
actor MeetingModels {
    typealias Report = @Sendable (Double) -> Void

    nonisolated let root: URL
    private let pins: @Sendable (MeetingASRMode) throws -> [MeetingModelPins.Pin]
    private let fetch: @Sendable (URL, @escaping Report) async throws -> URL
    private var last: Task<Void, any Error>?
    private var report: Report?
    private var percent = -1

    init(
        root: URL = URL.cachesDirectory.appending(path: "koett-meeting-models"),
        pins: @escaping @Sendable (MeetingASRMode) throws -> [MeetingModelPins.Pin] = MeetingModelPins.required,
        fetch: @escaping @Sendable (URL, @escaping Report) async throws -> URL = MeetingModels.download
    ) {
        self.root = root
        self.pins = pins
        self.fetch = fetch
    }

    /// Downloads what is missing. `verify` also replaces damaged files.
    func prepare(_ mode: MeetingASRMode, verify: Bool = false, report: Report? = nil) async throws {
        if let report { self.report = report }
        let previous = last
        let pass = Task {
            _ = await previous?.result
            try await run(mode, verify: verify)
        }
        last = pass
        try await pass.value
    }

    private func run(_ mode: MeetingASRMode, verify: Bool) async throws {
        let missing = try pins(mode).filter { pin in
            verify ? (try? pin.verify(in: root)) == nil : !pin.isPresent(in: root)
        }
        let total = Double(missing.reduce(0) { $0 + $1.bytes })
        var done = 0.0
        for pin in missing {
            let start = done
            let file = try await fetch(pin.source) { [weak self] fraction in
                Task { await self?.reached((start + fraction * Double(pin.bytes)) / total) }
            }
            defer { try? FileManager.default.removeItem(at: file) }
            try install(file, as: pin)
            done += Double(pin.bytes)
        }
    }

    private func install(_ file: URL, as pin: MeetingModelPins.Pin) throws {
        let target = root.appending(path: pin.relative)
        let staged = target.appendingPathExtension("download.\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: target.deletingLastPathComponent(), withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: staged) }
        try FileManager.default.moveItem(at: file, to: staged)
        try pin.verify(file: staged)
        guard rename(staged.path, target.path) == 0 else { throw MeetingFiles.posixError }
    }

    private func reached(_ fraction: Double) {
        let next = Int(fraction * 100)
        guard next != percent else { return }
        percent = next
        report?(fraction)
    }

    static func download(_ url: URL, report: @escaping Report) async throws -> URL {
        let (file, response) = try await URLSession.shared.download(from: url, delegate: DownloadReport(report))
        guard (response as? HTTPURLResponse)?.statusCode == 200 else {
            try? FileManager.default.removeItem(at: file)
            throw URLError(.badServerResponse)
        }
        return file
    }
}

private final class DownloadReport: NSObject, URLSessionTaskDelegate, @unchecked Sendable {
    private let report: MeetingModels.Report
    private var observation: NSKeyValueObservation?

    init(_ report: @escaping MeetingModels.Report) { self.report = report }

    func urlSession(_ session: URLSession, didCreateTask task: URLSessionTask) {
        observation = task.progress.observe(\.fractionCompleted) { [report] progress, _ in
            report(progress.fractionCompleted)
        }
    }
}
