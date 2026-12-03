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

            [00:00–00:04] **You** (en, parakeet-v3): Shall we go through the launch checklist?

            [00:04–00:10] **Other** (en, parakeet-v3): Yes. The pricing page is done, the email goes out Thursday.

            [00:11–00:14] **You** (sv, parakeet-v3): Bra. Jag ritar flödet på tavlan.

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

    private func write(_ view: NSView, to url: URL) throws {
        view.layoutSubtreeIfNeeded()
        let rep = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
        (view.window?.appearance ?? view.appearance)?.performAsCurrentDrawingAppearance {
            view.cacheDisplay(in: view.bounds, to: rep)
        }
        try XCTUnwrap(rep.representation(using: .png, properties: [:])).write(to: url)
    }
}
