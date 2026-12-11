import AppKit
@testable import Koett
import SwiftUI
import XCTest

/// Renders the History and Permissions windows with a finished meeting, off
/// screen, in dark and light. Runs only when KOETT_PILL_SNAPSHOT_DIR is set.
@MainActor
final class MeetingScreensSnapshotTests: XCTestCase {
    func testRenderHistoryAndPermissions() async throws {
        guard let directory = ProcessInfo.processInfo.environment["KOETT_PILL_SNAPSHOT_DIR"] else {
            throw XCTSkip("Set KOETT_PILL_SNAPSHOT_DIR to render screens.")
        }
        let folder = URL(fileURLWithPath: directory, isDirectory: true)
        let root = try meetingTestDirectory()
        defer { try? FileManager.default.removeItem(at: root) }
        let suite = "MeetingScreensSnapshotTests"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defaults.removePersistentDomain(forName: suite)
        defer { defaults.removePersistentDomain(forName: suite) }

        let store = TranscriptStore(fileURL: root.appending(path: "History.sqlite3"))
        let start = Date(timeIntervalSince1970: 1_796_300_000)
        try store.append("Remind me to send the invoice to Lena before Friday.", model: "Parakeet v2",
                         at: start.addingTimeInterval(-3_600))
        let meeting = UUID()
        try store.upsertMeeting(id: meeting, date: start, model: "parakeet-v3", text: """
            # Meeting

            [00:00] **You:** Shall we go through the launch checklist?

            [00:04] **Other:** Yes. The pricing page is done, the email goes out Thursday.

            [00:11] **You:** Bra. Jag ritar flödet på tavlan.

            [00:12] ![Meeting mark](assets/mark-192000-1.png)

            """)

        for (name, appearance) in [("dark", NSAppearance.Name.darkAqua), ("light", .aqua)] {
            let history = HistoryWindowController(store: store, dictionary: DictionaryStore(defaults: defaults),
                                                  meetingRoot: root.appending(path: "Meetings")) {}
            history.window.appearance = NSAppearance(named: appearance)
            history.window.styleMask = [.borderless]
            history.window.setFrame(NSRect(x: -30_000, y: -30_000, width: 960, height: 560), display: false)
            history.window.orderBack(nil)
            defer { history.window.orderOut(nil) }
            history.model.refresh()
            for _ in 0..<100 where history.model.rows.count < 2 { try await Task.sleep(for: .milliseconds(20)) }
            history.model.select("meeting:\(meeting.uuidString.lowercased())")
            for _ in 0..<100 where history.model.selected == nil { try await Task.sleep(for: .milliseconds(20)) }
            try await Task.sleep(for: .milliseconds(200))
            try write(try XCTUnwrap(history.window.contentView), to: folder.appending(path: "history-meeting-\(name).png"))

            let center = PermissionCenter(defaults: defaults, granted: { $0 != .systemAudio })
            let model = PermissionsModel(center: center)
            let view = NSHostingView(rootView: PermissionsView(model: model, close: {}))
            view.appearance = NSAppearance(named: appearance)
            view.frame = NSRect(origin: .zero, size: view.fittingSize)
            let window = NSWindow(contentRect: view.frame, styleMask: [.titled], backing: .buffered, defer: false)
            window.appearance = NSAppearance(named: appearance)
            window.contentView = view
            view.layoutSubtreeIfNeeded()
            try await Task.sleep(for: .milliseconds(100))
            try write(view, to: folder.appending(path: "permissions-\(name).png"))
        }
    }

    func testRenderMeetingFailure() throws {
        guard let directory = ProcessInfo.processInfo.environment["KOETT_PILL_SNAPSHOT_DIR"] else {
            throw XCTSkip("Set KOETT_PILL_SNAPSHOT_DIR to render screens.")
        }
        let folder = URL(fileURLWithPath: directory, isDirectory: true)
        func failure(_ kept: MeetingFailure.Kept, _ reason: String) -> MeetingFailure { .init(id: UUID(), kept: kept, reason: reason) }
        func snapshot(_ phase: MeetingState.Phase, _ step: MeetingStep? = nil, _ progress: Double? = nil) -> MeetingSnapshot {
            MeetingSnapshot(phase: phase, elapsedFrames: 0, tracks: [:], progress: progress, step: step)
        }
        let offline = failure(.recording, MeetingFailure.reason(URLError(.notConnectedToInternet)))
        let states: [(String, MeetingFailureState, MeetingSnapshot, Bool)] = [
            ("offline", .failed(offline), snapshot(.idle), false),
            ("short", .failed(failure(.recording, "Your Mac's disk is full.")), snapshot(.idle), false),
            ("long", .failed(failure(.part, "System audio stopped arriving and the microphone disconnected before the meeting ended. Check Microphone and System Audio Recording access in System Settings.")), snapshot(.idle), false),
            ("nothing", .failed(failure(.nothing, "No microphone audio arrived. Check Microphone access.")), snapshot(.idle), false),
            ("transcript", .failed(failure(.transcript, "Koett couldn't add it to your meeting notes folder.")), snapshot(.idle), false),
            ("downloading", .retrying(offline), snapshot(.processing, .downloading, 0.34), false),
            ("transcribing", .retrying(offline), snapshot(.processing, .transcribing, 0.12), false),
            ("busy", .failed(offline), snapshot(.recording), false),
            ("beside-dictation", .failed(offline), snapshot(.idle), true),
            ("retrying-beside-dictation", .retrying(offline), snapshot(.processing, .downloading, 0.34), true),
        ]
        for (name, appearance) in [("dark", NSAppearance.Name.darkAqua), ("light", .aqua)] {
            for (title, state, snapshot, besideDictation) in states {
                let view = MeetingFailureView()
                view.appearance = NSAppearance(named: appearance)
                view.update(state, snapshot: snapshot)
                view.spin = 1
                view.setFrameSize(NSSize(width: MeetingFailureView.width, height: view.fittingHeight))
                let stage = PillStage(pill: PillView(frame: NSRect(x: 0, y: 0, width: PillView.width, height: PillView.rowHeight)))
                let canvas = SnapshotCanvas(frame: NSRect(x: 0, y: 0, width: 500, height: besideDictation ? 300 : view.frame.height + 60))
                canvas.appearance = NSAppearance(named: appearance)
                canvas.dark = name == "dark"
                if besideDictation {
                    stage.pill.content = .recording
                    stage.pill.elapsed = 11
                    for step in 0...330 { stage.pill.timeline.push(elapsedMs: UInt64(step * 33), level: abs(sin(Double(step) / 9))) }
                    stage.pill.hasRecordingControls = true
                    stage.light = .dictation
                    stage.setFrameOrigin(NSPoint(x: 250 - stage.frame.width / 2, y: 0))
                    stage.showLane(notice: nil, chips: [stage.cancelChip], animated: false)
                    canvas.addSubview(stage)
                    let pill = stage.pillFrame.offsetBy(dx: stage.frame.minX, dy: stage.frame.minY)
                    view.setFrameOrigin(PillPosition.beyondLane(view.frame.size, pill: pill,
                        displays: [.init(id: 1, visibleFrame: canvas.bounds)]).origin)
                } else {
                    view.setFrameOrigin(NSPoint(x: 40, y: 30))
                }
                canvas.addSubview(view)
                let window = NSWindow(contentRect: canvas.frame, styleMask: [.borderless], backing: .buffered, defer: false)
                window.appearance = canvas.appearance
                window.contentView = canvas
                try write(canvas, to: folder.appending(path: "meeting-failed-\(title)-\(name).png"))
            }
        }
    }

    private func write(_ view: NSView, to url: URL) throws {
        view.layoutSubtreeIfNeeded()
        let rep = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
        (view.window?.appearance ?? view.appearance)?.performAsCurrentDrawingAppearance {
            view.cacheDisplay(in: view.bounds, to: rep)
        }
        try XCTUnwrap(rep.representation(using: .png, properties: [:])).write(to: url)
    }
}

private final class SnapshotCanvas: NSView {
    var dark = false
    override func draw(_ dirtyRect: NSRect) {
        NSColor(white: dark ? 0.13 : 0.93, alpha: 1).setFill()
        bounds.fill()
    }
}
