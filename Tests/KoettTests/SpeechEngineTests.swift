import AppKit
import FluidAudio
@testable import Koett
import XCTest

final class SpeechEngineTests: XCTestCase {
    func testEveryModelSurvivesRelaunchWithoutChangingTheSavedChoice() throws {
        let name = "koett-models-\(UUID())"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        XCTAssertEqual(SpeechEngine.selected(arguments: [], defaults: defaults), .cohereTranscribe2Nano)
        defaults.set(SpeechEngine.parakeetV3.rawValue, forKey: "speechEngine")
        for engine in SpeechEngine.allCases {
            XCTAssertEqual(SpeechEngine.selected(arguments: [engine.launchArgument], defaults: defaults), engine)
            XCTAssertEqual(defaults.string(forKey: "speechEngine"), SpeechEngine.parakeetV3.rawValue)
        }
        XCTAssertEqual(SpeechEngine.selected(arguments: [], defaults: defaults), .parakeetV3)
    }

    func testLegacyPreferenceMigratesAndLegacyFlagOnlyOverridesOneLaunch() throws {
        let name = "koett-models-\(UUID())"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        defaults.set("parakeet", forKey: "speechEngine")
        XCTAssertEqual(SpeechEngine.selected(arguments: [], defaults: defaults), .cohereTranscribe2Nano)
        XCTAssertEqual(defaults.string(forKey: "speechEngine"), "cohere-transcribe-2-nano")

        defaults.set("parakeet-v3", forKey: "speechEngine")
        XCTAssertEqual(SpeechEngine.selected(arguments: ["--parakeet"], defaults: defaults), .cohereTranscribe2Nano)
        XCTAssertEqual(defaults.string(forKey: "speechEngine"), "parakeet-v3")
    }

    func testModelVersionsAndNemotronRecoveryRemainExplicit() {
        XCTAssertEqual(SpeechEngine.cohereTranscribe2Nano.offlineModel, .cohere(.transcribe2Nano))
        XCTAssertEqual(SpeechEngine.cohereTranscribe2.offlineModel, .cohere(.transcribe2))
        XCTAssertEqual(SpeechEngine.parakeetV3.offlineModel, .parakeet(.v3))
        XCTAssertEqual(SpeechEngine.parakeet110m.offlineModel, .parakeet(.tdtCtc110m))
        XCTAssertEqual(SpeechEngine.nemotron.offlineEngine, .cohereTranscribe2Nano)
        XCTAssertEqual(SpeechEngine.nemotron.offlineModel, .cohere(.transcribe2Nano))
    }

    @MainActor
    func testModelMenuOffersEveryEngineAndChecksTheActiveOne() throws {
        let name = "koett-models-\(UUID())"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        let controller = try KoettController(defaults: defaults, speechEngine: .cohereTranscribe2Nano)
        let statusItem = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        defer { NSStatusBar.system.removeStatusItem(statusItem) }
        controller.statusItem = statusItem
        controller.rebuildMenu()
        let models = try XCTUnwrap(statusItem.menu).items.filter { $0.title.hasPrefix("Model: ") }
        XCTAssertEqual(models.map(\.title), [
            "Model: Cohere Transcribe 2.0 Nano",
            "Model: Cohere Transcribe 2.0 (2B)",
            "Model: Parakeet v3 (Multilingual)",
            "Model: Parakeet 110M",
            "Model: Nemotron 560 ms (Test)",
        ])
        XCTAssertEqual(models.filter { $0.state == .on }.map(\.title), ["Model: Cohere Transcribe 2.0 Nano"])
    }
}
