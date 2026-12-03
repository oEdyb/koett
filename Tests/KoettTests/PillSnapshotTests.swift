import AppKit
@testable import Koett
import XCTest

/// Renders every pill state through the overlay controller's stage, in dark and
/// light with the glow on and off, plus one contact sheet of them all.
/// Runs only when KOETT_PILL_SNAPSHOT_DIR is set.
@MainActor
final class PillSnapshotTests: XCTestCase {
    private typealias Setup = (RecordingOverlayController) -> Void

    func testRenderEveryStateInDarkAndLight() throws {
        guard let directory = ProcessInfo.processInfo.environment["KOETT_PILL_SNAPSHOT_DIR"] else {
            throw XCTSkip("Set KOETT_PILL_SNAPSHOT_DIR to render pill snapshots.")
        }
        let folder = URL(fileURLWithPath: directory, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "PillSnapshotTests"))
        defaults.removePersistentDomain(forName: "PillSnapshotTests")

        let states = Self.states()
        var rows: [(String, [NSImage])] = []
        for (name, setup) in states {
            var cells: [NSImage] = []
            for (appearanceName, appearance) in [("dark", NSAppearance.Name.darkAqua), ("light", .aqua)] {
                for glow in [true, false] {
                    let controller = RecordingOverlayController(defaults: defaults)
                    controller.glowEnabled = glow
                    controller.stage.appearance = NSAppearance(named: appearance)
                    setup(controller)
                    let image = try render(controller.stage, dark: appearanceName == "dark")
                    let file = "\(name)-\(appearanceName)-glow-\(glow ? "on" : "off").png"
                    try png(image).write(to: folder.appendingPathComponent(file))
                    cells.append(image)
                    controller.stop()
                }
            }
            rows.append((name, cells))
        }
        try png(contactSheet(rows)).write(to: folder.appendingPathComponent("mac-contact-sheet.png"))
        defaults.removePersistentDomain(forName: "PillSnapshotTests")
    }

    // MARK: States

    nonisolated private static func speech(_ seconds: Double) -> Float {
        let word = abs(sin(seconds * 2.7)) * (seconds.truncatingRemainder(dividingBy: 3.4) < 2.6 ? 1 : 0)
        return word == 0 ? 0.002 : Float(0.03 + 0.45 * word * abs(sin(seconds * 9)))
    }

    nonisolated private static func quiet(_ seconds: Double) -> Float { 0.001 }

    private static let id = UUID(uuidString: "6F9619FF-8B86-D011-B42D-00C04FC964FF")!

    private static func meeting(
        from start: Double = 0, seconds: Double = 12, you: @escaping (Double) -> Float = speech,
        other: @escaping (Double) -> Float = { speech($0 + 1.7) },
        phase: MeetingState.Phase = .recording, armed: Bool = true,
        otherHealth: @escaping (Double) -> MeetingTrackStatus.Health = { _ in .receiving },
        silent: Bool = false, then: Setup? = nil
    ) -> Setup {
        { controller in
            let key = MeetingStopKey(id: id, token: 1)
            let now = ProcessInfo.processInfo.systemUptime
            let shown = phase == .confirmStop ? MeetingConfirmShown(key: key, since: armed ? now - 1 : now) : nil
            let steps = Int((seconds * 20).rounded())
            for step in 0...steps {
                let time = start + Double(step) / 20
                let health = otherHealth(time)
                let snapshot = MeetingSnapshot(
                    phase: step < steps ? .recording : phase, id: id,
                    confirmation: phase == .confirmStop && step == steps ? key : nil,
                    elapsedFrames: UInt64(time * 16_000),
                    tracks: ["you": .init(health: .receiving, level: you(time)),
                             "other": .init(health: health, level: health == .receiving ? other(time) : 0,
                                            issue: silent ? "System audio is silent." : nil)],
                    issue: nil, progress: nil)
                controller.showMeeting(snapshot, shown: shown)
            }
            settle(controller)
            then?(controller)
            controller.updateLane(animated: false)
        }
    }

    private static func dictation(task: PillTask = .dictation, seconds: Double = 11, content: PillContent = .recording,
                                  then: Setup? = nil) -> Setup {
        { controller in
            let pill = controller.pillView
            pill.content = content
            pill.hasRecordingControls = true
            controller.stage.cancelChip.action = {}
            controller.task = task
            for step in 0...Int(seconds * 30) {
                let time = Double(step) / 30
                let word = abs(sin(time * 2.7)) * (time.truncatingRemainder(dividingBy: 3.4) < 2.6 ? 1 : 0)
                pill.timeline.push(elapsedMs: UInt64(time * 1_000),
                                   level: word == 0 ? 0.01 : 0.25 + 0.6 * word * abs(sin(time * 9)))
            }
            pill.elapsed = seconds
            pill.spin = 1
            settle(controller)
            then?(controller)
            settle(controller)
        }
    }

    private static func row(_ content: PillContent) -> Setup {
        { controller in
            controller.pillView.content = content
            settle(controller)
        }
    }

    private static func hover(_ controller: RecordingOverlayController) {
        let pill = controller.stage.pillFrame
        let point = NSPoint(x: pill.midX, y: pill.midY)
        if let window = controller.stage.window {
            let screen = window.convertPoint(toScreen: point)
            controller.pointerLocation = { screen }
        }
        controller.stage.pointer(at: point)
        controller.updateLane(animated: false)
    }

    private static func settle(_ controller: RecordingOverlayController) {
        let pill = controller.pillView
        controller.stage.layoutPill(width: PillView.width(forClock: pill.clockText), laneBelow: controller.stage.laneBelow)
        controller.updateLane(animated: false)
        controller.stage.breath = 1
    }

    private static func states() -> [(String, Setup)] {
        let sketch = SketchEvent(index: 1, startMs: 7_500, endMs: 10_750, live: true)
        return [
            ("dictation", dictation()),
            ("dictation-hover", dictation(then: { hover($0) })),
            ("dictation-notice", dictation(then: { $0.pillView.recordingNotice = "1 min left" })),
            ("ask", dictation(task: .ask)),
            ("media", { controller in
                controller.showStatus("Transcribing locally…", task: .media)
                settle(controller)
            }),
            ("drawing", dictation(then: { $0.pillView.timeline.apply(sketch) })),
            ("transcribing", dictation(content: .transcribing(fraction: 0.55))),
            ("done", row(.done(preview: "Please buy milk and bread, and call the dentist on Friday."))),
            ("not-pasted", row(.notPasted)),
            ("error", row(.error("Dictation failed · Audio saved"))),
            ("meeting-you", meeting(other: quiet)),
            ("meeting-other", meeting(you: quiet)),
            ("meeting-both", meeting()),
            ("meeting-hover", meeting(then: { hover($0) })),
            ("meeting-confirm-unarmed", meeting(phase: .confirmStop, armed: false)),
            ("meeting-confirm", meeting(phase: .confirmStop)),
            ("meeting-confirm-below", meeting(phase: .confirmStop, then: { controller in
                controller.stage.layoutPill(width: controller.pillView.frame.width, laneBelow: true)
            })),
            ("meeting-drawing", meeting(then: {
                $0.beginMeetingSketches(session: 7)
                $0.applySketch(.upsert(sketch), session: 7)
            })),
            ("meeting-reconnecting", meeting(otherHealth: { $0 > 6 ? .reconnecting : .receiving })),
            ("meeting-silent", meeting(other: quiet, silent: true)),
            ("meeting-59m59", meeting(from: 3_587, seconds: 12.9)),
            ("meeting-1h00m00", meeting(from: 3_588, seconds: 12)),
            ("meeting-saving", meeting(phase: .saving)),
            ("meeting-failure", { controller in
                controller.showError("No system audio arrived · Audio kept", keepUntilClicked: true)
                settle(controller)
            }),
        ]
    }

    // MARK: Rendering

    private func render(_ view: NSView, dark: Bool) throws -> NSImage {
        let scale: CGFloat = 2
        let rep = try XCTUnwrap(NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: Int(view.bounds.width * scale), pixelsHigh: Int(view.bounds.height * scale),
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
            bytesPerRow: 0, bitsPerPixel: 0))
        rep.size = view.bounds.size
        let context = try XCTUnwrap(NSGraphicsContext(bitmapImageRep: rep))
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = context
        Self.background(dark: dark).setFill()
        view.bounds.fill()
        NSGraphicsContext.restoreGraphicsState()
        view.appearance?.performAsCurrentDrawingAppearance {
            view.cacheDisplay(in: view.bounds, to: rep)
        }
        let image = NSImage(size: view.bounds.size)
        image.addRepresentation(rep)
        return image
    }

    private static func background(dark: Bool) -> NSColor {
        dark ? NSColor(srgbRed: 32 / 255, green: 33 / 255, blue: 37 / 255, alpha: 1)
            : NSColor(srgbRed: 236 / 255, green: 237 / 255, blue: 239 / 255, alpha: 1)
    }

    private func png(_ image: NSImage) throws -> Data {
        let rep = try XCTUnwrap(image.representations.first as? NSBitmapImageRep
            ?? image.tiffRepresentation.flatMap(NSBitmapImageRep.init(data:)))
        return try XCTUnwrap(rep.representation(using: .png, properties: [:]))
    }

    private func contactSheet(_ rows: [(String, [NSImage])]) throws -> NSImage {
        let cell = rows.first?.1.first?.size ?? .zero
        let label: CGFloat = 170
        let header: CGFloat = 28
        let size = NSSize(width: label + cell.width * 4, height: header + cell.height * CGFloat(rows.count))
        let scale: CGFloat = 2
        let rep = try XCTUnwrap(NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: Int(size.width * scale), pixelsHigh: Int(size.height * scale),
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
            bytesPerRow: 0, bitsPerPixel: 0))
        rep.size = size
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
        NSColor(white: 0.08, alpha: 1).setFill()
        NSRect(origin: .zero, size: size).fill()
        let attributes: [NSAttributedString.Key: Any] = [
            .font: NSFont.systemFont(ofSize: 12, weight: .medium), .foregroundColor: NSColor(white: 0.85, alpha: 1),
        ]
        for (index, title) in ["Dark · glow on", "Dark · glow off", "Light · glow on", "Light · glow off"].enumerated() {
            NSAttributedString(string: title, attributes: attributes)
                .draw(at: NSPoint(x: label + CGFloat(index) * cell.width + 12, y: size.height - header + 8))
        }
        for (rowIndex, (name, cells)) in rows.enumerated() {
            let y = size.height - header - CGFloat(rowIndex + 1) * cell.height
            NSAttributedString(string: name, attributes: attributes).draw(at: NSPoint(x: 12, y: y + cell.height / 2 - 8))
            for (column, image) in cells.enumerated() {
                image.draw(in: NSRect(x: label + CGFloat(column) * cell.width, y: y, width: cell.width, height: cell.height))
            }
        }
        NSGraphicsContext.restoreGraphicsState()
        let image = NSImage(size: size)
        image.addRepresentation(rep)
        return image
    }
}
