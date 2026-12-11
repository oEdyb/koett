import FluidAudio
import Foundation
import XCTest
@testable import Koett

@MainActor
final class CohereMetalTests: XCTestCase {
    private actor FakeMetal: CohereMetalTranscribing {
        private let failure: (any Error)?
        private(set) var warmed = 0
        init(failure: (any Error)? = nil) { self.failure = failure }
        func keepWarm() { warmed += 1 }
        func transcribe(_ url: URL, mode: CohereAsrConfig.TranscriptMode) throws -> ASRResult {
            if let failure { throw failure }
            return ASRResult(text: "metal", confidence: 0, duration: 1, processingTime: 0)
        }
    }

    private struct FakeCoreML: CohereTranscribing {
        func transcribe(_ url: URL, mode: CohereAsrConfig.TranscriptMode) async throws -> ASRResult {
            ASRResult(text: mode == .clean ? "clean" : "verbatim", confidence: 0, duration: 1, processingTime: 0)
        }
    }

    private let audio = URL(fileURLWithPath: "/dev/null")

    private func app(_ metal: FakeMetal) throws -> KoettController {
        let name = "CohereMetalTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        addTeardownBlock { defaults.removePersistentDomain(forName: name) }
        let app = try KoettController(defaults: defaults, speechEngine: .cohereTranscribe2Nano,
                                      availableMicrophones: { [] }, defaultMicrophoneID: { 0 })
        app.batchTranscriber = .cohereMetal(metal)
        return app
    }

    func testMissingWeightsLeaveMetalOut() throws {
        let root = try meetingTestDirectory()
        defer { try? FileManager.default.removeItem(at: root) }
        XCTAssertFalse(CohereMetalTranscriber.isAvailable(in: root))
        for name in ["index.json", "vocab.json", "alignment.json"] { try Data().write(to: root.appending(path: name)) }
        XCTAssertFalse(CohereMetalTranscriber.isAvailable(in: root))
    }

    func testDamagedWeightsThrowInsteadOfCrashing() async throws {
        let root = try meetingTestDirectory()
        defer { try? FileManager.default.removeItem(at: root) }
        for name in ["index.json", "vocab.json", "alignment.json", "weights.bin"] {
            try Data("{}".utf8).write(to: root.appending(path: name))
        }
        do {
            _ = try await CohereMetalTranscriber.load(from: root)
            XCTFail("loaded damaged weights")
        } catch {}
    }

    func testAnEngineErrorTranscribesTheSameAudioThroughCoreMLFromThenOn() async throws {
        let app = try app(FakeMetal(failure: POSIXError(.EIO)))
        var loads = 0
        app.loadFallback = { loads += 1; return FakeCoreML() }
        let dictation = try await app.transcribeAudio(audio, for: .dictation)
        let media = try await app.transcribeAudio(audio, for: .media)
        XCTAssertEqual(dictation.text, "clean")
        XCTAssertEqual(media.text, "verbatim")
        XCTAssertEqual(loads, 1)
    }

    func testAWorkingEngineNeverLoadsCoreML() async throws {
        let app = try app(FakeMetal())
        app.loadFallback = { XCTFail("loaded Core ML"); return FakeCoreML() }
        let result = try await app.transcribeAudio(audio, for: .dictation)
        XCTAssertEqual(result.text, "metal")
    }

    func testBothEnginesFailingThrowsSoTheAudioIsKept() async throws {
        let app = try app(FakeMetal(failure: POSIXError(.EIO)))
        app.loadFallback = { throw URLError(.notConnectedToInternet) }
        do {
            _ = try await app.transcribeAudio(audio, for: .dictation)
            XCTFail("no engine")
        } catch is URLError {}
        guard case .cohereMetal = app.batchTranscriber else { return XCTFail("the next dictation has no engine") }
    }

    func testTheGPUStaysWarmOnlyWhileRecording() async throws {
        let metal = FakeMetal()
        let app = try app(metal)
        app.state = .ready
        try await Task.sleep(for: .milliseconds(50))
        var warmed = await metal.warmed
        XCTAssertEqual(warmed, 0)
        app.state = .recording
        try await Task.sleep(for: .milliseconds(450))
        app.state = .transcribing
        try await Task.sleep(for: .milliseconds(20))
        warmed = await metal.warmed
        XCTAssertGreaterThanOrEqual(warmed, 2)
        try await Task.sleep(for: .milliseconds(450))
        let after = await metal.warmed
        XCTAssertEqual(after, warmed)
    }

    func testRealWordTimesMatchTheTranscriptsWholeWords() async throws {
        guard let path = ProcessInfo.processInfo.environment["KOETT_COHERE_METAL_TEST_AUDIO"] else {
            throw XCTSkip("Set KOETT_COHERE_METAL_TEST_AUDIO to an English recording.")
        }
        try XCTSkipUnless(CohereMetalTranscriber.isAvailable())
        let result = try await CohereMetalTranscriber.load().transcribe(URL(fileURLWithPath: path), mode: .clean)
        let timings = try XCTUnwrap(result.tokenTimings)
        let words = try XCTUnwrap(SketchLinking.wordsFromTokens(
            text: result.text, tokens: timings.map(\.token), timestamps: timings.map { Float($0.startTime) },
            offset: 0, duration: Float(result.duration)), result.text)
        XCTAssertEqual(words.map(\.text), SketchLinking.split(result.text))
        XCTAssertTrue(zip(words, words.dropFirst()).allSatisfy { $0.start <= $1.start })
    }
}
