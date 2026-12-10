import CohereMetal
import FluidAudio
import Foundation

protocol CohereMetalTranscribing: CohereTranscribing {
    func keepWarm() async throws
}

struct CohereMetalTranscriber: CohereMetalTranscribing {
    static let folder = URL.applicationSupportDirectory.appending(path: "Koett/Models/cohere-metal-nano-q8q4")

    private let engine: CohereMetal.CohereTranscriber

    static func isAvailable(in folder: URL = folder) -> Bool {
        guard #available(macOS 26, *), hasKernels else { return false }
        return ["index.json", "vocab.json", "alignment.json", "weights.bin"].allSatisfy {
            FileManager.default.fileExists(atPath: folder.appending(path: $0).path)
        }
    }

    /// CohereMetal traps, rather than throws, when its kernels are not beside the app.
    private static var hasKernels: Bool {
        [Bundle.main.resourceURL, Bundle(for: KoettController.self).resourceURL, Bundle.main.bundleURL].contains {
            $0.flatMap { Bundle(url: $0.appending(path: "cohere-metal_CohereMetal.bundle")) } != nil
        }
    }

    @concurrent
    static func load(from folder: URL = folder) async throws -> Self {
        let engine = try CohereMetal.CohereTranscriber(folder: folder)
        _ = try await engine.transcribe([Float](repeating: 0, count: 4_800), language: "en", timestamps: true)
        try await engine.keepWarm()
        return Self(engine: engine)
    }

    func keepWarm() async throws { try await engine.keepWarm() }

    @concurrent
    func transcribe(_ url: URL, mode: CohereAsrConfig.TranscriptMode) async throws -> ASRResult {
        let samples = try CohereTranscriber.samples(url)
        let duration = Double(samples.count) / Double(CohereAsrConfig.sampleRate)
        let language = CohereTranscriber.language(for: duration) == .english ? "en" : "auto"
        let result = try await engine.transcribe(samples, mode: mode == .clean ? .clean : .verbatim, language: language,
                                                 timestamps: mode == .clean)
        return ASRResult(
            text: result.text, confidence: 0, duration: duration, processingTime: result.timing.total + result.alignSeconds,
            tokenTimings: result.words.isEmpty ? nil : result.words.map {
                TokenTiming(token: " " + $0.text, tokenId: 0, startTime: $0.start, endTime: $0.end, confidence: 0)
            })
    }
}
