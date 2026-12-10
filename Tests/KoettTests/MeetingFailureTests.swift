import CryptoKit
import Foundation
import MeetingASRProtocol
import XCTest
@testable import Koett

@MainActor
final class MeetingFailureTests: XCTestCase {
    private func defaults() throws -> UserDefaults {
        let name = "MeetingFailureTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        addTeardownBlock { defaults.removePersistentDomain(forName: name) }
        return defaults
    }

    private func app(_ root: URL, defaults: UserDefaults) throws -> KoettController {
        let controller = try KoettController(
            defaults: defaults, speechEngine: .cohereTranscribe2Nano,
            transcriptPersistence: TranscriptPersistence(
                history: TranscriptStore(fileURL: root.appending(path: "History.sqlite3")),
                recovery: FailedTranscriptStore(directoryURL: root.appending(path: "Failed"))),
            availableMicrophones: { [] }, defaultMicrophoneID: { 0 })
        controller.connectMeetingUI()
        return controller
    }

    @discardableResult
    private func sealed(_ root: URL, samples: [Int16] = [1, 2], job: Bool = false, seal: Bool = true) throws -> UUID {
        let id = UUID()
        let bundle = try MeetingBundle.create(in: root.appending(path: "Meetings"), manifest: .init(id: id, startedAt: .now))
        let writer = try MeetingJournal.Writer(bundle.audio(.you))
        if !samples.isEmpty { try writer.append(.pcm(first: 0, samples: samples)) }
        try writer.sync()
        if seal { _ = try bundle.seal(.init(cutoff: UInt64(samples.count), goal: .finish)) }
        if job { try bundle.write(MeetingJobFailure(stage: "decode", message: "/path/model.bin", reason: nil), "job.json") }
        return id
    }

    func testAFailedMeetingStaysThroughADictationUntilItsRetrySucceeds() async throws {
        let root = try meetingTestDirectory()
        defer { try? FileManager.default.removeItem(at: root) }
        let app = try app(root, defaults: defaults())
        defer { app.closeMeetingFailure() }
        let id = try sealed(root)
        var fails = true
        app.meeting.process = { _, _ in if fails { throw URLError(.notConnectedToInternet) } }
        app.meeting.enqueuePending([id])
        await waitForMeeting { app.meeting.snapshot.phase == .idle }
        let failure = MeetingFailure(id: id, kept: .recording,
                                     reason: "Koett couldn't download the speech model. Check your internet connection.")
        XCTAssertEqual(app.meetingUI.failure, .failed(failure))
        XCTAssertTrue(app.meetingFailurePanel.isShown)

        app.state = .ready
        XCTAssertTrue(app.canStartSession, "dictation still starts")
        app.recordingOverlay.showTranscribing()
        app.recordingOverlay.showDone(text: "Hello")
        app.recordingOverlay.stop()
        XCTAssertTrue(app.meetingFailurePanel.isShown, "a dictation's pill comes and goes without it")

        app.meetingFailurePanel.onRetry?()
        XCTAssertEqual(app.meetingUI.failure, .retrying(failure))
        await waitForMeeting { app.meeting.snapshot.phase == .idle }
        XCTAssertEqual(app.meetingUI.failure, .failed(failure), "a failed retry keeps it")

        fails = false
        app.meetingFailurePanel.onRetry?()
        await waitForMeeting { app.meeting.snapshot.phase == .idle }
        XCTAssertEqual(app.meetingUI.failure, .none)
        XCTAssertFalse(app.meetingFailurePanel.isShown)
    }

    func testAnUnresolvedFailureReturnsAfterRestartUnlessClosed() async throws {
        let root = try meetingTestDirectory()
        defer { try? FileManager.default.removeItem(at: root) }
        let defaults = try defaults()
        let id = try sealed(root, job: true)
        let first = try app(root, defaults: defaults)
        await waitForMeeting { first.meetingUI.failure.current?.id == id }
        XCTAssertTrue(first.meetingFailurePanel.isShown)
        first.meetingFailurePanel.onClose?()
        XCTAssertEqual(first.meetingUI.failure, .none)
        XCTAssertFalse(first.meetingFailurePanel.isShown)

        let second = try app(root, defaults: defaults)
        await waitForMeeting { second.meetingUI.recoverable.map(\.id) == [id] }
        XCTAssertEqual(second.meetingUI.failure, .none, "closed for that meeting; Recover Meeting still lists it")
    }

    func testAStartThatRecordsNothingIsNotAFailedMeeting() async throws {
        let root = try meetingTestDirectory()
        defer { try? FileManager.default.removeItem(at: root) }
        let controller = MeetingController(root: root, canStart: { true }, reserve: { _ in },
                                           makeSource: { _ in throw POSIXError(.EPERM) })
        controller.onOutcome = { _, _ in XCTFail("nothing was recorded") }
        XCTAssertThrowsError(try controller.send(.start(UUID())))
        await waitForMeeting { controller.snapshot.phase == .idle }
    }

    func testItSaysOnlyWhatIsOnDisk() throws {
        let root = try meetingTestDirectory()
        defer { try? FileManager.default.removeItem(at: root) }
        let meetings = root.appending(path: "Meetings")
        func kept(_ id: UUID) -> MeetingFailure.Kept { MeetingFailure.kept(at: MeetingBundle.directory(in: meetings, id: id)) }
        let safe = try sealed(root)
        XCTAssertEqual(kept(safe), .recording)
        let audio = MeetingBundle.directory(in: meetings, id: safe).appending(path: "audio/you.journal")
        let whole = try Data(contentsOf: audio)
        try whole.dropLast().write(to: audio)
        XCTAssertEqual(kept(safe), .nothing, "cut short after the seal")
        try FileManager.default.removeItem(at: audio)
        XCTAssertEqual(kept(safe), .nothing)
        XCTAssertEqual(kept(try sealed(root, samples: [])), .nothing)
        XCTAssertEqual(kept(try sealed(root, seal: false)), .part)
        XCTAssertEqual(kept(UUID()), .nothing)
    }

    func testReasonsNeverShowPathsOrModelFiles() {
        let errors: [any Error] = [
            MeetingASRError.model("parakeet-tdt-0.6b-v3/Decoder.mlmodelc"), MeetingASRError.inference("/Users/x ggml-silero.bin"),
            URLError(.notConnectedToInternet), URLError(.badServerResponse), POSIXError(.EIO),
            MeetingBundleError.beforeCommit(POSIXError(.ENOSPC)), MeetingCommandError(code: "x", message: "/a/b.bin"),
        ]
        for error in errors {
            let reason = MeetingFailure.reason(error)
            XCTAssertNil(reason.range(of: "[/_]|ggml|\\.bin|mlmodelc", options: .regularExpression), reason)
        }
        XCTAssertEqual(MeetingFailure.reason(errors[5]), "Your Mac's disk is full.")
        XCTAssertEqual(MeetingFailure.reason(interruption: "Meeting audio could not be saved. /Users/x"),
                       "The recording stopped unexpectedly.")
        XCTAssertEqual(MeetingFailure.reason(interruption: "No microphone audio arrived. Check Microphone access and retry."),
                       "No microphone audio arrived. Check Microphone access.")
    }
}

final class MeetingModelsTests: XCTestCase {
    private actor Server {
        var body: Data?
        private(set) var requests = 0
        init(_ body: Data?) { self.body = body }
        func serve(_ data: Data?) { body = data }
        func fetch() throws -> URL {
            requests += 1
            guard let body else { throw URLError(.notConnectedToInternet) }
            let file = FileManager.default.temporaryDirectory.appending(path: "ktt-model-\(UUID().uuidString)")
            try body.write(to: file)
            return file
        }
    }

    private let good = Data("model".utf8)

    private func fixture(_ body: Data?) throws -> (MeetingModels, Server, URL) {
        let root = try meetingTestDirectory()
        addTeardownBlock { try? FileManager.default.removeItem(at: root) }
        let hash = SHA256.hash(data: good).map { String(format: "%02x", $0) }.joined()
        let pin = MeetingModelPins.Pin(relative: "v3/a/weight.bin", bytes: 5, hash: hash, source: URL(string: "https://example.invalid/a")!)
        let server = Server(body)
        let models = MeetingModels(root: root, pins: { _ in [pin] }) { _, report in
            report(0.5)
            return try await server.fetch()
        }
        return (models, server, root.appending(path: pin.relative))
    }

    func testMissingIsDownloadedAndPresentIsNot() async throws {
        let (models, server, file) = try fixture(good)
        try await models.prepare(.parakeet)
        XCTAssertEqual(try Data(contentsOf: file), good)
        try await models.prepare(.parakeet, verify: true)
        let requests = await server.requests
        XCTAssertEqual(requests, 1)
    }

    func testWrongSizeIsReplacedAtStartAndDamageBeforeTranscribing() async throws {
        let (models, server, file) = try fixture(good)
        try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("mod".utf8).write(to: file)
        try await models.prepare(.parakeet)
        XCTAssertEqual(try Data(contentsOf: file), good)
        try Data("MODEL".utf8).write(to: file)
        try await models.prepare(.parakeet)
        var requests = await server.requests
        XCTAssertEqual(requests, 1, "the start check only looks at size")
        try await models.prepare(.parakeet, verify: true)
        requests = await server.requests
        XCTAssertEqual(requests, 2)
        XCTAssertEqual(try Data(contentsOf: file), good)
    }

    func testABadDownloadIsNeverInstalled() async throws {
        let (models, _, file) = try fixture(Data("wrong".utf8))
        do {
            try await models.prepare(.parakeet)
            XCTFail("installed a bad file")
        } catch MeetingASRError.model {}
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: file.deletingLastPathComponent().path), [])
    }

    func testOfflineFailsAndTheNextTryDownloads() async throws {
        let (models, server, file) = try fixture(nil)
        do {
            try await models.prepare(.parakeet)
            XCTFail("offline")
        } catch is URLError {}
        await server.serve(good)
        try await models.prepare(.parakeet)
        XCTAssertEqual(try Data(contentsOf: file), good)
    }

    func testTranscriptionWaitsForTheDownloadItsMeetingStarted() async throws {
        let (models, server, file) = try fixture(good)
        async let start: Void = models.prepare(.parakeet)
        async let transcription: Void = models.prepare(.parakeet, verify: true)
        _ = try await (start, transcription)
        let requests = await server.requests
        XCTAssertEqual(requests, 1)
        XCTAssertEqual(try Data(contentsOf: file), good)
    }

    func testAFailedDownloadLeavesTheRecordingAndAJob() async throws {
        let root = try meetingTestDirectory()
        defer { try? FileManager.default.removeItem(at: root) }
        let id = UUID()
        do {
            let bundle = try MeetingBundle.create(in: root, manifest: .init(id: id, startedAt: .now))
            let writer = try MeetingJournal.Writer(bundle.audio(.you))
            try writer.append(.pcm(first: 0, samples: [1]))
            try writer.sync()
            _ = try bundle.seal(.init(cutoff: 1, goal: .finish))
        }
        let (models, _, _) = try fixture(nil)
        let transcription = MeetingTranscription(root: root, history: TranscriptStore(fileURL: root.appending(path: "h.sqlite3"))) {
            try await models.prepare(.parakeet, verify: true)
        }
        do {
            try await transcription.run(id) { _ in }
            XCTFail("offline")
        } catch is URLError {}
        let failure = MeetingFailure(id, in: root)
        XCTAssertEqual(failure.kept, .recording)
        XCTAssertEqual(failure.reason, "Koett couldn't download the speech model. Check your internet connection.")
    }

    func testEachModeNeedsParakeetAndItsOwnFiles() throws {
        let parakeet = try MeetingModelPins.required(for: .parakeet)
        XCTAssertEqual(parakeet.count, 24)
        XCTAssertFalse(parakeet.contains { $0.relative == MeetingModelPins.turbo })
        XCTAssertEqual(try MeetingModelPins.required(for: .routed), try MeetingModelPins.load())
        XCTAssertEqual(parakeet[0].source.absoluteString,
                       "https://huggingface.co/FluidInference/parakeet-tdt-0.6b-v3-coreml/resolve/7dd20fe6b1797d35f5e3307e8b1732d9a178edfe/Decoder.mlmodelc/analytics/coremldata.bin?download=true")
    }
}
