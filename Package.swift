// swift-tools-version: 6.2

import PackageDescription

let package = Package(
    name: "Koett",
    platforms: [.macOS(.v15)],
    products: [
        .executable(name: "audio-microscope", targets: ["AudioMicroscope"]),
        .executable(name: "apple-speech-baseline", targets: ["AppleSpeechBaseline"]),
        .executable(name: "noise-mixer", targets: ["NoiseMixer"]),
        .executable(name: "nemotron-streaming-baseline", targets: ["NemotronStreamingBaseline"]),
        .executable(name: "parakeet-baseline", targets: ["ParakeetBaseline"]),
        .executable(name: "sentence-recorder", targets: ["SentenceRecorder"]),
        .executable(name: "koett-meeting-asr", targets: ["MeetingASRWorker"]),
        .executable(name: "koett", targets: ["Koett"]),
    ],
    dependencies: [
        .package(url: "https://github.com/sparkle-project/Sparkle", exact: "2.10.1"),
        .package(
            url: "https://github.com/FluidInference/FluidAudio.git",
            exact: "0.18.6"
        ),
        .package(
            url: "https://github.com/BradleyFarquharson/cohere-metal",
            revision: "03ee5b8c0597c8bd414875944ddacbac96985d58"
        ),
    ],
    targets: [
        .systemLibrary(name: "CSQLite", pkgConfig: "sqlite3"),
        .executableTarget(
            name: "AudioMicroscope",
            dependencies: [
                .product(name: "FluidAudio", package: "FluidAudio"),
            ]
        ),
        .executableTarget(name: "AppleSpeechBaseline"),
        .executableTarget(name: "NoiseMixer"),
        .executableTarget(
            name: "NemotronStreamingBaseline",
            dependencies: [
                .product(name: "FluidAudio", package: "FluidAudio"),
            ]
        ),
        .executableTarget(
            name: "ParakeetBaseline",
            dependencies: [
                .product(name: "FluidAudio", package: "FluidAudio"),
            ]
        ),
        .executableTarget(
            name: "LongDictationBenchmark",
            dependencies: [.product(name: "FluidAudio", package: "FluidAudio")]
        ),
        .executableTarget(name: "SentenceRecorder"),
        .target(name: "MeetingASRProtocol", resources: [.copy("Resources/Models.tsv")]),
        .executableTarget(
            name: "MeetingASRWorker",
            dependencies: ["MeetingASRProtocol", .product(name: "FluidAudio", package: "FluidAudio")],
            exclude: ["Native"]
        ),
        .executableTarget(
            name: "Koett",
            dependencies: [
                "CSQLite",
                "MeetingASRProtocol",
                .product(name: "Sparkle", package: "Sparkle"),
                .product(name: "FluidAudio", package: "FluidAudio"),
                .product(name: "CohereMetal", package: "cohere-metal"),
            ],
            resources: [
                .copy("Resources/AssistantRenderer"),
                .copy("Resources/History"),
                .copy("Resources/Dictionary"),
            ],
            linkerSettings: [.unsafeFlags(["-Xlinker", "-rpath", "-Xlinker", "@executable_path/../Frameworks"])]
        ),
        .testTarget(
            name: "KoettTests",
            dependencies: ["Koett", "MeetingASRProtocol"]
        ),
    ],
    swiftLanguageModes: [.v6]
)
