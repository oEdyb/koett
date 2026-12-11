import Foundation
import MeetingASRProtocol

/// A meeting that did not end in a transcript, in words for its owner.
struct MeetingFailure: Equatable, Sendable {
    enum Kept: Equatable, Sendable { case transcript, recording, part, nothing }

    let id: UUID
    let kept: Kept
    let reason: String

    var title: String {
        switch kept {
        case .transcript: "Your meeting transcript is saved"
        case .recording: "Your meeting recording is safe"
        case .part: "Part of your meeting recording is saved"
        case .nothing: "No meeting audio was saved"
        }
    }

    init(id: UUID, kept: Kept, reason: String) {
        self.id = id
        self.kept = kept
        self.reason = reason
    }

    /// Reads what the bundle really holds, and why it failed unless `reason` says.
    init(_ id: UUID, in root: URL, reason: String? = nil) {
        let directory = MeetingBundle.directory(in: root, id: id)
        let job: MeetingJobFailure? = reason == nil ? try? MeetingFiles.optional(directory.appending(path: "job.json")) : nil
        self.init(id: id, kept: Self.kept(at: directory), reason: reason ?? job?.reason ?? Self.stopped)
    }

    static func kept(at directory: URL) -> Kept {
        if (try? MeetingPublication.receipt(at: directory)) != nil { return .transcript }
        func size(_ track: MeetingTrack) -> UInt64 {
            let path = directory.appending(path: "audio/\(track.rawValue).journal").path
            return (try? FileManager.default.attributesOfItem(atPath: path)[.size] as? UInt64) ?? 0
        }
        guard let seal: MeetingSeal = try? MeetingFiles.read(directory.appending(path: "seal.json")) else {
            return MeetingTrack.allCases.contains { size($0) > UInt64(MeetingJournal.header.count) } ? .part : .nothing
        }
        let captured = seal.tracks.filter { $0.value.capturedUntil > 0 }
        let present = captured.filter { size($0.key) >= $0.value.validBytes }
        return present.isEmpty ? .nothing : present.count == captured.count ? .recording : .part
    }

    private static let stopped = "Transcribing stopped unexpectedly."

    static func reason(_ error: any Error, otherwise: String = stopped) -> String {
        switch error {
        case let MeetingBundleError.beforeCommit(cause), let MeetingBundleError.commitUncertain(cause):
            return reason(cause, otherwise: otherwise)
        case let error as POSIXError where error.code == .ENOSPC:
            return diskFull
        case let error as CocoaError where error.code == .fileWriteOutOfSpace:
            return diskFull
        case let error as URLError where [.cannotWriteToFile, .cannotCreateFile, .cannotMoveFile].contains(error.code):
            return diskFull
        case let error as URLError where error.code == .badServerResponse:
            return "Koett couldn't download the speech model."
        case is URLError:
            return "Koett couldn't download the speech model. Check your internet connection."
        case MeetingASRError.model:
            return "The speech model is damaged."
        case let error as MeetingCommandError where ["not_in_history", "not_exported"].contains(error.code):
            return error.message
        case let error as MeetingCommandError where error.code == "no_audio":
            return "Koett heard no sound."
        default:
            return otherwise
        }
    }

    static func reason(interruption: String) -> String {
        interruption.hasPrefix("No ") ? interruption.replacingOccurrences(of: " and retry.", with: ".")
            : "The recording stopped unexpectedly."
    }

    private static let diskFull = "Your Mac's disk is full."
}

enum MeetingFailureState: Equatable {
    case none, failed(MeetingFailure), retrying(MeetingFailure)

    enum Event {
        case failed(MeetingFailure), processing(UUID?), transcribed(UUID), closed
    }

    var current: MeetingFailure? {
        switch self {
        case .none: nil
        case let .failed(failure), let .retrying(failure): failure
        }
    }

    mutating func transition(_ event: Event) {
        switch event {
        case let .failed(failure): self = .failed(failure)
        case let .processing(id):
            guard let current else { return }
            self = current.id == id ? .retrying(current) : .failed(current)
        case let .transcribed(id): if current?.id == id { self = .none }
        case .closed: self = .none
        }
    }
}
