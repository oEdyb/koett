import FluidAudio
import Foundation

protocol CohereTranscribing: Sendable {
    func transcribe(_ url: URL, mode: CohereAsrConfig.TranscriptMode) async throws -> ASRResult
}

struct CohereTranscriber: CohereTranscribing {
    let pipeline: CoherePipeline
    let models: CoherePipeline.LoadedModels

    static func configureModelRevisions() {
        ModelRegistry.revisionOverrides[Repo.cohereTranscribe2NanoCoreml.remotePath] =
            "e662d2c9cf781c4a6303f023d99999e8acfcbe87"
        ModelRegistry.revisionOverrides[Repo.cohereTranscribe2Coreml.remotePath] =
            "3e9a4f2e3a86282173b26554533434beae79d29e"
    }

    static func load(
        _ model: CohereAsrConfig.Model,
        progressHandler: ProgressHandler? = nil,
        onLoading: @escaping @Sendable () async -> Void = {}
    ) async throws -> Self {
        let root = MLModelConfigurationUtils.defaultModelsDirectory()
        let directory = root.appendingPathComponent(model.repo.folderName, isDirectory: true)
        let models = try await ModelHub.loadWithRecovery(
            model.repo,
            directory: root,
            requiredFiles: ModelNames.CohereTranscribe.requiredModels,
            progressHandler: progressHandler
        ) {
            await onLoading()
            return try await CoherePipeline.loadModels(
                encoderDir: directory, decoderDir: directory, vocabDir: directory, model: model
            )
        }
        return Self(pipeline: CoherePipeline(), models: models)
    }

    func warmUp() async throws {
        // Exercise both Core ML graphs before Ready, even though no words are expected.
        _ = try await pipeline.transcribe(
            audio: [Float](repeating: 0, count: 4_800), models: models,
            language: .english, transcriptMode: .clean
        )
    }

    @concurrent
    func transcribe(_ url: URL, mode: CohereAsrConfig.TranscriptMode) async throws -> ASRResult {
        let samples = try Self.samples(url)
        let duration = Double(samples.count) / Double(CohereAsrConfig.sampleRate)
        let result = try await pipeline.transcribeLong(
            audio: samples, models: models, language: Self.language(for: duration),
            transcriptMode: mode, skipSilentWindows: true
        )
        return ASRResult(text: result.text, confidence: 0, duration: duration, processingTime: result.totalSeconds)
    }

    static func samples(_ url: URL) throws -> [Float] {
        try Task.checkCancellation()
        let samples = try DictationTranscriber.loadSamples(url) ?? AudioConverter().resampleAudioFile(url)
        try Task.checkCancellation()
        return samples
    }

    static func language(for duration: TimeInterval) -> CohereAsrConfig.Language? {
        duration < 4 ? .english : nil
    }
}
