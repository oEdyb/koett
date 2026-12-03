import AppKit
@testable import Koett
import XCTest

@MainActor
final class MeetingPresentationTests: XCTestCase {
    private let id = UUID()
    private var first: MeetingStopKey { .init(id: id, token: 1) }
    private var second: MeetingStopKey { .init(id: id, token: 2) }

    private func snapshot(
        _ phase: MeetingState.Phase, confirmation: MeetingStopKey? = nil, seconds: Double = 3,
        you: MeetingTrackStatus = .init(health: .receiving, level: 0.2),
        other: MeetingTrackStatus = .init(health: .receiving, level: 0.1),
        issue: String? = nil, progress: Double? = nil
    ) -> MeetingSnapshot {
        MeetingSnapshot(phase: phase, id: id, confirmation: confirmation, elapsedFrames: UInt64(seconds * 16_000),
                        tracks: ["you": you, "other": other], issue: issue, progress: progress)
    }

    /// Moves the overlay's pointer to a point on its stage, as the monitors would see it.
    @discardableResult
    private func point(_ overlay: RecordingOverlayController, _ local: NSPoint) -> Bool {
        let screen = overlay.stage.window?.convertPoint(toScreen: local) ?? local
        overlay.pointerLocation = { screen }
        return overlay.stage.pointer(at: local)
    }

    // MARK: Stop choices

    func testEachChoiceAnswersTheConfirmationItWasPressedOn() {
        let shown = MeetingConfirmShown.follow(nil, key: first, now: 10)
        let at = 10 + MeetingChoice.armDelay
        XCTAssertEqual(MeetingChoice.finish.command(.init(key: first, at: at), shown: shown), .finish(first))
        XCTAssertEqual(MeetingChoice.noTranscript.command(.init(key: first, at: at), shown: shown), .cancel(first))
        XCTAssertEqual(MeetingChoice.continueMeeting.command(.init(key: first, at: at), shown: shown), .resume(first))
        for choice in MeetingChoice.allCases {
            XCTAssertNil(choice.command(.init(key: nil, at: at), shown: shown), "pressed while recording")
            XCTAssertNil(choice.command(.init(key: first, at: at), shown: nil), "confirmation gone")
        }
    }

    func testADoubleClickOnStopCannotEndTheMeeting() {
        let shown = MeetingConfirmShown.follow(nil, key: first, now: 10)
        let second = MeetingPress(key: first, at: 10.25)
        XCTAssertNil(MeetingChoice.finish.command(second, shown: shown))
        XCTAssertNil(MeetingChoice.noTranscript.command(second, shown: shown))
        XCTAssertEqual(MeetingChoice.continueMeeting.command(second, shown: shown), .resume(first))
    }

    func testAPressHeldWhileTheMeetingResumesAndStopsAgainSendsNothing() {
        let shown = MeetingConfirmShown.follow(nil, key: first, now: 10)
        let held = MeetingPress(key: first, at: 10.6)
        let renewed = MeetingConfirmShown.follow(shown, key: second, now: 10.7)
        for choice in MeetingChoice.allCases { XCTAssertNil(choice.command(held, shown: renewed)) }
    }

    func testTheEndingChoicesArmAgainForEachNewKey() {
        let shown = MeetingConfirmShown.follow(nil, key: first, now: 10)
        let kept = MeetingConfirmShown.follow(shown, key: first, now: 14)
        XCTAssertEqual(kept, shown, "a repeated Stop keeps its token and clock")
        let renewed = MeetingConfirmShown.follow(kept, key: second, now: 15)
        XCTAssertNil(MeetingChoice.finish.command(.init(key: second, at: 15.1), shown: renewed))
        XCTAssertEqual(MeetingChoice.finish.command(.init(key: second, at: 15.5), shown: renewed), .finish(second))
        XCTAssertNil(MeetingConfirmShown.follow(renewed, key: nil, now: 16))
    }

    // MARK: Pill

    func testOnlyALiveOrSavingMeetingTakesThePill() {
        XCTAssertEqual(MeetingPillState(snapshot(.recording))?.phase, .live)
        XCTAssertEqual(MeetingPillState(snapshot(.starting))?.phase, .live)
        XCTAssertEqual(MeetingPillState(snapshot(.confirmStop, confirmation: first))?.phase, .confirm(first))
        XCTAssertEqual(MeetingPillState(snapshot(.saving))?.phase, .saving)
        XCTAssertNil(MeetingPillState(snapshot(.processing, progress: 0.4)), "a new dictation can take the pill")
        XCTAssertNil(MeetingPillState(snapshot(.idle)))
        XCTAssertEqual(MeetingPillState(snapshot(.recording, seconds: 61.5))?.elapsed, 61.5)
    }

    func testALostSourceOrSilentSystemAudioIsSaidAboveThePill() {
        let receiving = MeetingTrackStatus(health: .receiving, level: 0.2)
        let lost = MeetingTrackStatus(health: .reconnecting, level: 0)
        let silent = MeetingTrackStatus(health: .receiving, level: 0, issue: "System audio is silent. Check access.")
        let cases: [(MeetingTrackStatus, MeetingTrackStatus, String?, String?)] = [
            (receiving, receiving, nil, nil),
            (lost, receiving, nil, "Microphone reconnecting"),
            (receiving, lost, nil, "System audio reconnecting"),
            (lost, lost, nil, "Audio reconnecting"),
            (receiving, silent, nil, "System audio silent"),
            (receiving, receiving, "Could not save the stop request. Recording is still active.", "Could not save the stop request"),
        ]
        for (you, other, issue, notice) in cases {
            let state = MeetingPillState(snapshot(.recording, you: you, other: other, issue: issue))
            XCTAssertEqual(state?.notice, notice)
            XCTAssertEqual(state?.light, notice == nil ? .meeting : .issue)
        }
        let flat = MeetingPillState(snapshot(.recording, you: receiving, other: lost))
        XCTAssertNil(flat?.other, "a reconnecting lane draws flat")
        XCTAssertNotNil(flat?.you)
        XCTAssertNil(MeetingPillState(snapshot(.saving, you: lost, other: lost))?.notice, "Saving says nothing more")
        XCTAssertEqual(MeetingPillState(snapshot(.confirmStop, confirmation: first))?.light, .confirm)
    }

    func testTrackPeaksMapOntoTheDictationMeter() {
        XCTAssertEqual(MeetingPillState.level(0), 0)
        XCTAssertEqual(MeetingPillState.level(.nan), 0)
        XCTAssertEqual(MeetingPillState.level(1), Double(RecordingOverlayFormat.level(forDecibels: -10)), accuracy: 1e-6)
        XCTAssertLessThan(MeetingPillState.level(0.01), MeetingPillState.level(0.3))
    }

    func testTheStripDrawsEachSideInItsOwnLaneAndMarksLostTime() {
        var timeline = PillTimeline()
        for ms in stride(from: UInt64(0), through: 3_000, by: 50) { timeline.push(elapsedMs: ms, you: 0.6, other: 0) }
        for ms in stride(from: UInt64(3_050), through: 6_000, by: 50) { timeline.push(elapsedMs: ms, you: 0, other: 0.6) }
        for ms in stride(from: UInt64(6_050), through: 9_000, by: 50) { timeline.push(elapsedMs: ms, you: 0, other: nil) }
        let columns = timeline.bars().compactMap(\.column)
        let speaking = columns[columns.count - 50]
        let listening = columns[columns.count - 30]
        let cut = columns[columns.count - 5]
        XCTAssertGreaterThan(speaking.you, 0.5)
        XCTAssertLessThan(speaking.other, PillTimeline.silentLevel)
        XCTAssertGreaterThan(listening.other, 0.5)
        XCTAssertLessThan(listening.you, PillTimeline.silentLevel)
        XCTAssertTrue(cut.lostOther && !cut.lostYou)
        XCTAssertLessThan(cut.other, PillTimeline.silentLevel, "a lost side is flat")
        timeline.push(elapsedMs: 3_600_000, you: 0.5, other: 0.5)
        XCTAssertLessThanOrEqual(timeline.columns.count, PillTimeline.columnCount + 2, "a long gap keeps memory bounded")
    }

    func testThePillShowsStopOnHoverAndTheChoicesWhileConfirming() {
        let overlay = RecordingOverlayController()
        defer { overlay.stop() }
        var sent: [MeetingCommand] = []
        overlay.onMeetingCommand = { sent.append($0) }
        overlay.pointerLocation = { NSPoint(x: -10_000, y: -10_000) }
        overlay.showMeeting(snapshot(.recording), shown: nil)
        XCTAssertEqual(overlay.pillView.content, .meeting)
        XCTAssertTrue(overlay.stage.shownChips.isEmpty)
        XCTAssertEqual(overlay.light, .meeting)
        let pill = overlay.stage.pillFrame
        point(overlay, NSPoint(x: pill.midX, y: pill.midY))
        XCTAssertEqual(overlay.stage.shownChips.map(\.title), ["Stop"])
        XCTAssertEqual(overlay.stage.stopChip.accessibilityLabel(), "Stop meeting")
        XCTAssertTrue(overlay.stage.stopChip.accessibilityPerformPress())
        XCTAssertEqual(sent, [.stop(id)])

        let shown = MeetingConfirmShown.follow(nil, key: first, now: ProcessInfo.processInfo.systemUptime)
        overlay.showMeeting(snapshot(.confirmStop, confirmation: first), shown: shown)
        XCTAssertEqual(overlay.stage.shownChips.map(\.title), ["Finish", "No transcript", "Continue"])
        XCTAssertEqual(overlay.light, .confirm)
        let finish = overlay.stage.choiceChips[.finish]!
        XCTAssertTrue(finish.waiting, "Finish arms after 500 ms")
        XCTAssertTrue(finish.accessibilityPerformPress())
        XCTAssertEqual(sent, [.stop(id)], "an unarmed Finish sends nothing")
        XCTAssertTrue(overlay.stage.choiceChips[.continueMeeting]!.accessibilityPerformPress())
        XCTAssertEqual(sent, [.stop(id), .resume(first)])

        let armed = MeetingConfirmShown(key: first, since: ProcessInfo.processInfo.systemUptime - 1)
        overlay.showMeeting(snapshot(.confirmStop, confirmation: first), shown: armed)
        XCTAssertFalse(finish.waiting)
        XCTAssertTrue(finish.accessibilityPerformPress())
        XCTAssertEqual(sent.last, .finish(first))
        for chip in overlay.stage.shownChips {
            let frame = chip.convert(chip.bounds, to: overlay.stage)
            XCTAssertGreaterThanOrEqual(frame.minY, overlay.stage.pillFrame.maxY + PillStage.laneGap - 0.5)
            XCTAssertLessThanOrEqual(frame.maxX, overlay.stage.pillFrame.maxX + 0.5, "chips stay over the pill")
        }
    }

    func testSavingFreezesTheClockHoldsThenLeaves() async throws {
        let overlay = RecordingOverlayController()
        defer { overlay.stop() }
        overlay.pointerLocation = { NSPoint(x: -10_000, y: -10_000) }
        overlay.showMeeting(snapshot(.recording, seconds: 42), shown: nil)
        overlay.showMeeting(snapshot(.saving, seconds: 43), shown: nil)
        XCTAssertEqual(overlay.pillView.content, .meetingSaving)
        XCTAssertEqual(overlay.pillView.clockText, "0:43")
        XCTAssertFalse(overlay.pillView.acceptsMouse)
        XCTAssertEqual(overlay.light, .calm)
        overlay.showMeeting(snapshot(.processing, seconds: 43, progress: 0), shown: nil)
        XCTAssertTrue(overlay.isPresented, "Saving holds at least 1.2 s")
        try await Task.sleep(for: .seconds(RecordingOverlayController.savingHold + RecordingOverlayController.fadeDuration + 0.3))
        XCTAssertFalse(overlay.isPresented)
    }

    func testAnInterruptedMeetingLeavesItsIssueUntilClicked() async throws {
        let overlay = RecordingOverlayController()
        defer { overlay.stop() }
        overlay.pointerLocation = { NSPoint(x: -10_000, y: -10_000) }
        overlay.showMeeting(snapshot(.saving), shown: nil)
        overlay.showMeeting(snapshot(.idle, issue: "No system audio arrived. Check System Audio Recording access and retry."),
                            shown: nil)
        try await Task.sleep(for: .seconds(RecordingOverlayController.savingHold + 0.2))
        XCTAssertEqual(overlay.pillView.content, .error("No system audio arrived · Audio kept"))
    }

    func testADictationClaimsThePillDuringTheSavingHold() async throws {
        let overlay = RecordingOverlayController()
        defer { overlay.stop() }
        overlay.pointerLocation = { NSPoint(x: -10_000, y: -10_000) }
        overlay.showMeeting(snapshot(.saving), shown: nil)
        overlay.showMeeting(snapshot(.processing, progress: 0), shown: nil)
        overlay.showStatus("Loading")
        try await Task.sleep(for: .seconds(RecordingOverlayController.savingHold + 0.4))
        XCTAssertEqual(overlay.pillView.content, .status("Loading"))
        XCTAssertTrue(overlay.isPresented)
        overlay.showMeeting(snapshot(.idle), shown: nil)
        XCTAssertEqual(overlay.pillView.content, .status("Loading"), "a finished meeting leaves another pill alone")
    }

    func testEveryModeHasItsOwnLightAndTheGlowSettingPersists() throws {
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "MeetingPresentationTests.glow"))
        defaults.removePersistentDomain(forName: "MeetingPresentationTests.glow")
        let overlay = RecordingOverlayController(defaults: defaults)
        XCTAssertTrue(overlay.glowEnabled, "on by default")
        overlay.glowEnabled = false
        XCTAssertFalse(RecordingOverlayController(defaults: defaults).glowEnabled)
        XCTAssertFalse(overlay.stage.glowEnabled)
        let lights: [PillLight] = [.dictation, .ask, .media, .drawing, .meeting, .meetingDrawing, .confirm, .issue]
        for palette in [PillPalette.dark, .light] {
            XCTAssertTrue(palette.glow(.calm).isEmpty)
            for light in lights {
                let layers = palette.glow(light)
                XCTAssertEqual(layers.map(\.blur), [6, 14], "\(light) fades out within about 15 pt")
                XCTAssertTrue(layers.allSatisfy { $0.color.alphaComponent <= 0.3 }, "\(light) stays faint")
            }
        }
        XCTAssertNotEqual(PillPalette.dark.glow(.meetingDrawing)[0].color, PillPalette.dark.glow(.meetingDrawing)[1].color,
                          "meeting drawing runs red into indigo")
        overlay.task = .ask
        overlay.pillView.content = .recording
        XCTAssertEqual(overlay.light, .ask)
        overlay.pillView.timeline.apply(SketchEvent(index: 1, startMs: 0, endMs: 10, live: true))
        XCTAssertEqual(overlay.light, .drawing)
        overlay.pillView.content = .done(preview: "Hi")
        XCTAssertEqual(overlay.light, .calm)
        defaults.removePersistentDomain(forName: "MeetingPresentationTests.glow")
    }

    func testTheGlowMarginNeverTakesThePointer() {
        let overlay = RecordingOverlayController()
        defer { overlay.stop() }
        overlay.pointerLocation = { NSPoint(x: -10_000, y: -10_000) }
        overlay.showMeeting(snapshot(.recording), shown: nil)
        let stage = overlay.stage
        let pill = stage.pillFrame
        for point in [NSPoint(x: pill.minX - 8, y: pill.midY), NSPoint(x: pill.midX, y: pill.minY - 8),
                      NSPoint(x: pill.maxX + 8, y: pill.midY), NSPoint(x: 2, y: 2)] {
            XCTAssertFalse(self.point(overlay, point), "\(point) is glow, not a target")
            XCTAssertNil(stage.hitTest(point))
        }
        XCTAssertTrue(point(overlay, NSPoint(x: pill.midX, y: pill.midY)))
        let stop = stage.stopChip.convert(stage.stopChip.bounds, to: stage)
        XCTAssertTrue(point(overlay, NSPoint(x: stop.midX, y: pill.maxY + PillStage.laneGap / 2)),
                      "the gap between pill and chip keeps the hover")
        XCTAssertTrue(point(overlay, NSPoint(x: stop.midX, y: stop.midY)))
        XCTAssertFalse(point(overlay, NSPoint(x: pill.minX + 10, y: pill.maxY + PillStage.laneGap / 2)),
                       "only the gap under a chip counts")
    }

    // MARK: Menu

    func testTheMenuOffersOneMeetingActionPerPhase() {
        XCTAssertEqual(MeetingMenu.entries(snapshot(.idle)), [.init(title: "Start Meeting", action: .start)])
        XCTAssertEqual(MeetingMenu.entries(snapshot(.recording)), [.init(title: "Stop Meeting…", action: .stop(id))])
        XCTAssertEqual(MeetingMenu.entries(snapshot(.confirmStop, confirmation: first)).map(\.title),
                       ["Finish Meeting", "Finish Without Transcript", "Continue Meeting"])
        XCTAssertEqual(MeetingMenu.entries(snapshot(.confirmStop, confirmation: first)).last?.action,
                       .choose(.continueMeeting, first))
        XCTAssertEqual(MeetingMenu.entries(snapshot(.saving)), [.init(title: "Saving Meeting…", action: nil)])
        XCTAssertEqual(MeetingMenu.entries(snapshot(.processing, progress: 0.42)),
                       [.init(title: "Transcribing Meeting… 42%", action: nil)])
        var held = MeetingDiskStatus(id: id, phase: "held", startedAt: Date(timeIntervalSince1970: 0), bundlePath: "/tmp")
        XCTAssertTrue(MeetingMenu.recoverTitle(held).hasSuffix(" · No transcript"))
        held.phase = "failed"
        XCTAssertTrue(MeetingMenu.recoverTitle(held).hasSuffix(" · Failed"))
    }
}

extension MeetingCommand: Equatable {
    public static func == (lhs: MeetingCommand, rhs: MeetingCommand) -> Bool {
        String(describing: lhs) == String(describing: rhs)
    }
}
