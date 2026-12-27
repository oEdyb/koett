import AVFoundation
import CoreAudio
import Foundation
@testable import Koett
import XCTest

@MainActor
private final class FakeSimultaneousMeetingSource: MeetingAudioSource {
    let ring = MeetingAudioRing(rate: 16_000)
    var isConnected = true
    func stop() { ring.stop() }
}

final class MeetingSimultaneousDictationTests: XCTestCase {
    func testAllowsConcurrentDictationAcrossAllMeetingPhases() throws {
        var state = MeetingState()
        XCTAssertEqual(state.phase, .idle)
        XCTAssertTrue(state.allowsConcurrentDictation)

        let id = UUID()
        XCTAssertEqual(state.transition(.start(id)), .changed)
        XCTAssertEqual(state.phase, .starting)
        XCTAssertFalse(state.allowsConcurrentDictation)

        let attempt = state.attempt
        XCTAssertEqual(state.transition(.opened(attempt)), .changed)
        XCTAssertEqual(state.phase, .recording)
        XCTAssertTrue(state.allowsConcurrentDictation)

        XCTAssertEqual(state.transition(.stop(id)), .changed)
        XCTAssertEqual(state.phase, .confirmStop)
        XCTAssertTrue(state.allowsConcurrentDictation)

        let key = try XCTUnwrap(state.confirmation)
        XCTAssertEqual(state.transition(.closing(key, .finish, 1_600)), .changed)
        XCTAssertEqual(state.phase, .saving)
        XCTAssertFalse(state.allowsConcurrentDictation)

        XCTAssertEqual(state.transition(.sealed(attempt, process: true)), .changed)
        XCTAssertEqual(state.phase, .processing)
        XCTAssertTrue(state.allowsConcurrentDictation)
    }

    func testBackwardCompatibleMeetingSealDecodeWithoutDictationSpans() throws {
        let legacyJSON = """
        {
          "intent": { "cutoff": 32000, "goal": "finish" },
          "tracks": [
            "you", { "validBytes": 128, "capturedUntil": 32000 }
          ]
        }
        """
        let decoded = try JSONDecoder().decode(MeetingSeal.self, from: Data(legacyJSON.utf8))
        XCTAssertEqual(decoded.intent.cutoff, 32_000)
        XCTAssertEqual(decoded.intent.goal, .finish)
        XCTAssertEqual(decoded.tracks[.you]?.validBytes, 128)
        XCTAssertEqual(decoded.markIssues, [])
        XCTAssertEqual(decoded.dictationSpans, [])
    }

    func testExcludeDictationsDefaultsToTrueAndRespectsExplicitPreference() throws {
        let suite = "MeetingSimultaneousDictationTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }

        XCTAssertTrue(MeetingBundle.excludeDictations(in: defaults))
        defaults.set(false, forKey: MeetingBundle.excludeDictationsDefaultsKey)
        XCTAssertFalse(MeetingBundle.excludeDictations(in: defaults))
        defaults.set(true, forKey: MeetingBundle.excludeDictationsDefaultsKey)
        XCTAssertTrue(MeetingBundle.excludeDictations(in: defaults))
    }

    func testMeetingBundleSealLoadsAndClampsDictationSpans() throws {
        let root = try meetingTestDirectory()
        defer { try? FileManager.default.removeItem(at: root) }
        let id = UUID()
        let bundle = try MeetingBundle.create(in: root, manifest: .init(id: id, startedAt: .now))
        let writer = try MeetingJournal.Writer(bundle.audio(.you))
        try writer.append(.pcm(first: 0, samples: [1, 2, 3, 4]))
        try writer.sync()

        try bundle.writeDictations([
            MeetingSpan(first: 100, end: 500),
            MeetingSpan(first: 800, end: 1_500),
            MeetingSpan(first: 2_000, end: 3_000),
        ])
        let seal = try bundle.seal(.init(cutoff: 1_000, goal: .finish))
        XCTAssertEqual(seal.dictationSpans, [
            MeetingSpan(first: 100, end: 500),
            MeetingSpan(first: 800, end: 1_000),
        ])
    }

    @MainActor
    func testMeetingControllerRecordsCompletedAndOpenDictationSpansOnSeal() async throws {
        let root = try meetingTestDirectory()
        defer { try? FileManager.default.removeItem(at: root) }
        let you = FakeSimultaneousMeetingSource()
        let other = FakeSimultaneousMeetingSource()
        let controller = MeetingController(
            root: root,
            canStart: { true },
            reserve: { _ in },
            makeSource: { $0 == .you ? you : other }
        )

        let id = UUID()
        try controller.send(.start(id))
        try await Task.sleep(for: .milliseconds(5))

        // First dictation completes while meeting keeps recording.
        controller.beginDictation()
        try await Task.sleep(for: .milliseconds(5))
        controller.endDictation()

        let persisted = try MeetingBundle.readDictations(in: MeetingBundle.directory(in: root, id: id))
        XCTAssertEqual(persisted.count, 1)
        XCTAssertLessThanOrEqual(persisted[0].first, persisted[0].end)

        // Second dictation is still open when the meeting stops.
        try await Task.sleep(for: .milliseconds(5))
        controller.beginDictation()
        try await Task.sleep(for: .milliseconds(5))

        let key = try XCTUnwrap(controller.send(.stop(id)).confirmation)
        try controller.send(.cancel(key))
        await waitForMeeting { controller.snapshot.phase == .idle }

        let bundle = try MeetingBundle.open(in: root, id: id)
        let spansOnDisk = try bundle.readDictations()
        XCTAssertEqual(spansOnDisk.count, 2)
        let seal = try bundle.recoverSeal()
        XCTAssertEqual(seal.dictationSpans.count, 2)
        XCTAssertEqual(seal.dictationSpans[1].end, seal.intent.cutoff)
    }

    func testMeetingTranscriptionFiltersYouTurnsInsideDictationSpansAndAlwaysKeepsOther() {
        let seal = MeetingSeal(
            intent: MeetingIntent(cutoff: 480_000, goal: .finish),
            tracks: [
                .you: MeetingTrackSeal(validBytes: 1_000, capturedUntil: 480_000),
                .other: MeetingTrackSeal(validBytes: 1_000, capturedUntil: 480_000),
            ],
            dictationSpans: [MeetingSpan(first: 160_000, end: 320_000)]
        )
        var decoded = MeetingTranscription.Decoded()
        decoded.turns = [
            .init(first: 16_000, end: 80_000, track: .you, text: "Before dictation", language: "en", backend: "test"),
            .init(first: 176_000, end: 240_000, track: .you, text: "Private Slack dictation", language: "en", backend: "test"),
            .init(first: 176_000, end: 240_000, track: .other, text: "Remote colleague speaking", language: "en", backend: "test"),
            .init(first: 352_000, end: 400_000, track: .you, text: "Back in the meeting", language: "en", backend: "test"),
        ]

        let filtered = decoded.render(seal: seal, excludeDictations: true)
        XCTAssertTrue(filtered.contains("Before dictation"))
        XCTAssertFalse(filtered.contains("Private Slack dictation"))
        XCTAssertTrue(filtered.contains("Remote colleague speaking"))
        XCTAssertTrue(filtered.contains("Back in the meeting"))

        let unfiltered = decoded.render(seal: seal, excludeDictations: false)
        XCTAssertTrue(unfiltered.contains("Before dictation"))
        XCTAssertTrue(unfiltered.contains("Private Slack dictation"))
        XCTAssertTrue(unfiltered.contains("Remote colleague speaking"))
        XCTAssertTrue(unfiltered.contains("Back in the meeting"))
    }

    @MainActor
    func testSimultaneousDictationAdmissionAndPillSharingDuringActiveMeeting() async throws {
        let root = try meetingTestDirectory()
        defer { try? FileManager.default.removeItem(at: root) }
        let suite = "MeetingSimultaneousDictationTests.UI.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }

        let controller = try KoettController(
            defaults: defaults,
            speechEngine: .cohereTranscribe2Nano,
            transcriptPersistence: TranscriptPersistence(
                history: TranscriptStore(fileURL: root.appending(path: "History.sqlite3")),
                recovery: FailedTranscriptStore(directoryURL: root.appending(path: "Failed"))
            ),
            availableMicrophones: { [] },
            defaultMicrophoneID: { 0 }
        )
        let you = FakeSimultaneousMeetingSource()
        let other = FakeSimultaneousMeetingSource()
        let testMeeting = MeetingController(
            root: root.appending(path: "Meetings"),
            canStart: { [weak controller] in controller?.canStartMeeting == true },
            reserve: { _ in },
            makeSource: { $0 == .you ? you : other }
        )
        controller.meeting = testMeeting
        controller.connectMeetingUI()
        controller.state = .ready

        try controller.meeting.send(.start(UUID()))
        XCTAssertEqual(controller.meeting.state.phase, .recording)
        XCTAssertFalse(controller.canStartMeeting)
        XCTAssertTrue(controller.canStartDictation)
        XCTAssertFalse(controller.isIdleForUpdates, "auto-updates must still never interrupt a live meeting")

        // Dictation takes the pill; incoming meeting poll snapshots must not clobber it.
        controller.state = .transcribing
        controller.recordingOverlay.showTranscribing()
        controller.meetingSnapshotChanged(controller.meeting.snapshot)
        XCTAssertTrue(controller.recordingOverlay.isShowingTranscribing)

        // When dictation finishes and returns to .ready, the meeting pill is restored.
        controller.recordingOverlay.endTranscribing()
        controller.state = .ready
        XCTAssertEqual(controller.recordingOverlay.pillView.content, .meeting)

        controller.meeting.shutdown()
        await waitForMeeting { controller.meeting.snapshot.phase == .idle }
        controller.recordingOverlay.stop()
    }
}
