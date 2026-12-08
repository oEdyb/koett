import FluidAudio
import Foundation

enum SpeechEngine: String, CaseIterable {
    case cohereTranscribe2Nano = "cohere-transcribe-2-nano"
    case cohereTranscribe2 = "cohere-transcribe-2"
    case parakeetV3 = "parakeet-v3"
    case parakeet110m = "parakeet-110m"
    case nemotron

    static let defaultEngine: Self = .cohereTranscribe2Nano

    var displayName: String {
        switch self {
        case .cohereTranscribe2Nano: "Cohere Transcribe 2.0 Nano"
        case .cohereTranscribe2: "Cohere Transcribe 2.0 (2B)"
        case .parakeetV3: "Parakeet v3 (Multilingual)"
        case .parakeet110m: "Parakeet 110M"
        case .nemotron: "Nemotron 560 ms"
        }
    }

    var offlineEngine: Self {
        self == .nemotron ? .cohereTranscribe2Nano : self
    }

    enum Model: Equatable {
        case cohere(CohereAsrConfig.Model)
        case parakeet(AsrModelVersion)
    }

    var offlineModel: Model {
        switch self {
        case .cohereTranscribe2Nano, .nemotron: .cohere(.transcribe2Nano)
        case .cohereTranscribe2: .cohere(.transcribe2)
        case .parakeetV3: .parakeet(.v3)
        case .parakeet110m: .parakeet(.tdtCtc110m)
        }
    }

    var launchArgument: String { "--\(rawValue)" }

    static func selected(arguments: [String], defaults: UserDefaults) -> Self {
        let saved = defaults.string(forKey: "speechEngine")
        if saved == "parakeet" {
            defaults.set(Self.defaultEngine.rawValue, forKey: "speechEngine")
        }
        if let override = allCases.reversed().first(where: { arguments.contains($0.launchArgument) }) {
            return override
        }
        if arguments.contains("--parakeet") { return .defaultEngine }
        return saved.flatMap(Self.init(rawValue:)) ?? .defaultEngine
    }
}
