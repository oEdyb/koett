import CoreGraphics
@testable import Koett
import XCTest

final class MeetingMarkTests: XCTestCase {
    private func bundle() throws -> (URL, URL) {
        let root = try meetingTestDirectory()
        let directory = root.appending(path: "bundle")
        try FileManager.default.createDirectory(at: directory.appending(path: "assets"), withIntermediateDirectories: true)
        return (root, directory)
    }

    private func image() throws -> CGImage {
        let context = try XCTUnwrap(CGContext(data: nil, width: 4, height: 4, bitsPerComponent: 8, bytesPerRow: 0,
                                              space: CGColorSpaceCreateDeviceRGB(),
                                              bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        context.setFillColor(red: 1, green: 0, blue: 0, alpha: 1)
        context.fill(CGRect(x: 0, y: 0, width: 4, height: 4))
        return try XCTUnwrap(context.makeImage())
    }

    private func assets(_ directory: URL) throws -> [String] {
        try FileManager.default.contentsOfDirectory(atPath: directory.appending(path: "assets").path).sorted()
    }

    func testEachMarkIsSavedOnItsOwnAtItsFirstInk() async throws {
        let (root, directory) = try bundle()
        defer { try? FileManager.default.removeItem(at: root) }
        let marks = MeetingMarks(bundle: directory)
        marks.begin(1)
        marks.begin(2)
        marks.submit(1, frame: 32_000, image: try image())
        marks.submit(2, frame: 80_000, image: try image())
        let issues = await marks.close(timeout: .seconds(2))
        XCTAssertEqual(issues, [])
        XCTAssertEqual(try assets(directory), ["mark-32000-1.png", "mark-80000-2.png"])
        XCTAssertTrue(try assets(directory).allSatisfy { MeetingPublication.validAsset("assets/" + $0) },
                      "the publication reader accepts every mark name")
    }

    func testUndoWinsWhetherItLandsBeforeOrAfterTheImage() async throws {
        let (root, directory) = try bundle()
        defer { try? FileManager.default.removeItem(at: root) }
        let marks = MeetingMarks(bundle: directory)
        marks.begin(1)
        marks.undo(1)
        marks.submit(1, frame: 16_000, image: try image())
        marks.begin(2)
        marks.submit(2, frame: 48_000, image: try image())
        marks.undo(2)
        let issues = await marks.close(timeout: .seconds(2))
        XCTAssertEqual(issues, [])
        XCTAssertEqual(try assets(directory), [], "an undone mark leaves no file")
    }

    func testFinishWaitsForAdmittedMarksAndSealsThoseThatNeverLanded() async throws {
        let (root, directory) = try bundle()
        defer { try? FileManager.default.removeItem(at: root) }
        let marks = MeetingMarks(bundle: directory)
        marks.begin(1)
        marks.begin(2)
        marks.begin(3)
        marks.miss(2, issue: "A drawing could not be captured. Screen Recording is off.")
        let late = try image()
        Task {
            try await Task.sleep(for: .milliseconds(150))
            marks.submit(1, frame: 16_000, image: late)
        }
        let issues = await marks.close(timeout: .milliseconds(600))
        XCTAssertEqual(try assets(directory), ["mark-16000-1.png"], "an in-flight mark joins the seal")
        XCTAssertEqual(issues, ["A drawing could not be captured. Screen Recording is off.",
                                "A drawing was still capturing when the meeting ended."])
        marks.begin(4)
        marks.submit(4, frame: 99, image: late)
        _ = await marks.close(timeout: .milliseconds(50))
        XCTAssertEqual(try assets(directory), ["mark-16000-1.png"], "nothing lands after the seal")
    }

    func testTheSealRecordsMarkIssues() async throws {
        let root = try meetingTestDirectory()
        defer { try? FileManager.default.removeItem(at: root) }
        let bundle = try MeetingBundle.create(in: root, manifest: .init(id: UUID(), startedAt: .now))
        let writer = try MeetingAudioWriter(bundle: bundle, clock: MeetingAudioClock())
        try await writer.finish(.init(cutoff: 0, goal: .hold), markIssues: ["A drawing could not be saved."])
        let seal: MeetingSeal? = try bundle.read("seal.json")
        XCTAssertEqual(seal?.markIssues, ["A drawing could not be saved."])
    }
}
