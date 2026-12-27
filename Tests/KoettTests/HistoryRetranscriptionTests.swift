import Combine
import Foundation
@testable import Koett
import XCTest

final class HistoryRetranscriptionTests: XCTestCase {
    private func temporaryDirectory() throws -> URL {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("koett-retranscribe-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        return root
    }

    func testVersionTwoToThreeMigrationPreservesRowsAndCreatesNewTables() throws {
        let root = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: root) }
        let url = root.appendingPathComponent("History.sqlite3")
        let store = TranscriptStore(fileURL: url)

        let db = try HistoryDatabase(url: url)
        let original = TranscriptRecord(id: "v2-row", text: "original text", model: "Parakeet v3", date: Date(timeIntervalSince1970: 1_000))
        try store.save(original, in: db)
        try db.execute("DROP TABLE transcript_audio; DROP TABLE transcript_versions; PRAGMA user_version = 2")

        let migrated = try HistoryDatabase(url: url)
        let version = try migrated.statement("PRAGMA user_version") { statement in
            try migrated.step(statement)
            return migrated.integer(statement, 0)
        }
        XCTAssertEqual(version, 3)
        XCTAssertEqual(try store.get("v2-row")?.text, "original text")
        XCTAssertNil(try store.audio(for: "v2-row"))
        XCTAssertTrue(try store.versions(for: "v2-row").isEmpty)
    }

    func testRecordRetranscriptionPreservesOriginalSupportsMultiVersionAndUndoWithFTS5() throws {
        let root = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: root) }
        let store = TranscriptStore(fileURL: root.appendingPathComponent("History.sqlite3"))

        let originalDate = Date(timeIntervalSince1970: 1_700_000_000)
        let record = TranscriptRecord(
            id: "rec-1",
            text: "alpha misheard phrase",
            model: "Cohere Transcribe 2.0 Nano",
            rawText: "alpha misheard raw",
            date: originalDate
        )
        try store.append(record)
        XCTAssertEqual(try store.page(query: "misheard").map(\.id), ["rec-1"])

        let v2 = try store.recordRetranscription(
            transcriptID: record.id,
            model: "Parakeet v3 (Multilingual)",
            text: "beta corrected phrase",
            rawText: "beta raw",
            asrMS: 420,
            at: originalDate.addingTimeInterval(30)
        )
        XCTAssertEqual(v2.asrMS, 420)
        XCTAssertEqual(try store.get(record.id)?.text, "beta corrected phrase")
        XCTAssertEqual(try store.get(record.id)?.model, "Parakeet v3 (Multilingual)")
        XCTAssertTrue(try store.page(query: "misheard").isEmpty)
        XCTAssertEqual(try store.page(query: "corrected").map(\.id), ["rec-1"])

        let v3 = try store.recordRetranscription(
            transcriptID: record.id,
            model: "Cohere Transcribe 2.0 (2B)",
            text: "gamma refined phrase",
            rawText: nil,
            asrMS: 890,
            at: originalDate.addingTimeInterval(60)
        )

        let versions = try store.versions(for: record.id)
        XCTAssertEqual(versions.count, 3)
        XCTAssertEqual(versions.map(\.id), [v3.id, v2.id, versions[2].id])
        XCTAssertEqual(versions[2].text, "alpha misheard phrase")
        XCTAssertEqual(versions[2].rawText, "alpha misheard raw")
        XCTAssertEqual(versions[2].asrMS, 0)
        XCTAssertEqual(versions[2].createdAtMS, TranscriptStore.milliseconds(originalDate))

        // 1-click Undo restores newest version that differs from current (v2).
        let undone = try store.restoreVersion(transcriptID: record.id, versionID: nil)
        XCTAssertEqual(undone.text, "beta corrected phrase")
        XCTAssertEqual(undone.model, "Parakeet v3 (Multilingual)")
        XCTAssertEqual(try store.get(record.id)?.text, "beta corrected phrase")
        XCTAssertEqual(try store.versions(for: record.id).count, 3, "restore must be non-destructive")
        XCTAssertTrue(try store.page(query: "refined").isEmpty)
        XCTAssertEqual(try store.page(query: "corrected").map(\.id), ["rec-1"])

        // Explicit restore back to original v1.
        let originalVersionID = versions[2].id
        let restoredOriginal = try store.restoreVersion(transcriptID: record.id, versionID: originalVersionID)
        XCTAssertEqual(restoredOriginal.text, "alpha misheard phrase")
        XCTAssertEqual(restoredOriginal.rawText, "alpha misheard raw")
        XCTAssertEqual(try store.page(query: "misheard").map(\.id), ["rec-1"])
        XCTAssertTrue(try store.page(query: "corrected").isEmpty)
        XCTAssertEqual(try store.versions(for: record.id).count, 3)
    }

    func testHistoryAudioStoreArchivesWithPrivatePermissionsAndPrunesByAgeAndBytes() throws {
        let root = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: root) }
        let store = TranscriptStore(fileURL: root.appendingPathComponent("History.sqlite3"))
        let audioDir = root.appendingPathComponent("Audio History", isDirectory: true)
        let audioStore = HistoryAudioStore(directoryURL: audioDir, maxAgeMS: 10_000, maxBytes: 250)

        func makeWav(_ name: String, bytes: Int) throws -> URL {
            let url = root.appendingPathComponent(name)
            try Data(repeating: 0x2A, count: bytes).write(to: url)
            return url
        }

        let t0 = Date(timeIntervalSince1970: 1_000)
        let first = try audioStore.archive(
            audioURL: try makeWav("a.wav", bytes: 100),
            transcriptID: "id/with:slashes",
            durationMS: 1_200,
            store: store,
            now: t0
        )
        XCTAssertEqual(first.byteSize, 100)
        XCTAssertEqual(first.durationMS, 1_200)
        XCTAssertTrue(FileManager.default.fileExists(atPath: first.audioPath))
        let dirPerms = try FileManager.default.attributesOfItem(atPath: audioDir.path)[.posixPermissions] as? Int
        let filePerms = try FileManager.default.attributesOfItem(atPath: first.audioPath)[.posixPermissions] as? Int
        XCTAssertEqual(dirPerms, 0o700)
        XCTAssertEqual(filePerms, 0o600)

        // Archive second & third within age window, exceeding 250-byte budget (100 + 120 + 120 = 340 > 250 -> evicts first).
        let second = try audioStore.archive(
            audioURL: try makeWav("b.wav", bytes: 120),
            transcriptID: "id-2",
            durationMS: 2_000,
            store: store,
            now: t0.addingTimeInterval(2)
        )
        let third = try audioStore.archive(
            audioURL: try makeWav("c.wav", bytes: 120),
            transcriptID: "id-3",
            durationMS: 3_000,
            store: store,
            now: t0.addingTimeInterval(4)
        )
        XCTAssertNil(try store.audio(for: "id/with:slashes"))
        XCTAssertFalse(FileManager.default.fileExists(atPath: first.audioPath))
        XCTAssertNotNil(try store.audio(for: "id-2"))
        XCTAssertNotNil(try store.audio(for: "id-3"))
        XCTAssertTrue(FileManager.default.fileExists(atPath: second.audioPath))
        XCTAssertTrue(FileManager.default.fileExists(atPath: third.audioPath))

        // Archive fourth past maxAgeMS (10s) for second (t0 + 2s < t0 + 13s - 10s = t0 + 3s) -> evicts second by age.
        let fourth = try audioStore.archive(
            audioURL: try makeWav("d.wav", bytes: 100),
            transcriptID: "id-4",
            durationMS: 1_000,
            store: store,
            now: t0.addingTimeInterval(13)
        )
        XCTAssertNil(try store.audio(for: "id-2"))
        XCTAssertFalse(FileManager.default.fileExists(atPath: second.audioPath))
        XCTAssertNotNil(try store.audio(for: "id-3"))
        XCTAssertNotNil(try store.audio(for: "id-4"))
        XCTAssertTrue(FileManager.default.fileExists(atPath: fourth.audioPath))
    }

    func testWordDiffComputesAccurateCoalescedSegments() {
        XCTAssertEqual(TranscriptDiffSegment.wordDiff(from: "", to: ""), [])
        XCTAssertEqual(
            TranscriptDiffSegment.wordDiff(from: "hello world", to: "hello world"),
            [TranscriptDiffSegment(id: 0, kind: .unchanged, text: "hello world")]
        )
        XCTAssertEqual(
            TranscriptDiffSegment.wordDiff(from: "", to: "added words"),
            [TranscriptDiffSegment(id: 0, kind: .added, text: "added words")]
        )
        XCTAssertEqual(
            TranscriptDiffSegment.wordDiff(from: "removed words", to: ""),
            [TranscriptDiffSegment(id: 0, kind: .removed, text: "removed words")]
        )
        let diff = TranscriptDiffSegment.wordDiff(
            from: "the quick brown fox jumps over the lazy dog",
            to: "the fast brown fox leaps high over the lazy dog"
        )
        XCTAssertEqual(diff.map(\.kind), [.unchanged, .removed, .added, .unchanged, .removed, .added, .unchanged])
        XCTAssertEqual(diff.map(\.text), ["the", "quick", "fast", "brown fox", "jumps", "leaps high", "over the lazy dog"])
    }

    @MainActor
    func testHistoryModelRetranscribesAndRestoresVersions() async throws {
        let root = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: root) }
        let store = TranscriptStore(fileURL: root.appendingPathComponent("History.sqlite3"))
        let record = TranscriptRecord(id: "m-1", text: "hello coat", model: "Cohere Transcribe 2.0 Nano")
        try store.append(record)
        let audio = TranscriptAudio(
            transcriptID: record.id,
            audioPath: root.appendingPathComponent("m-1.wav").path,
            durationMS: 1_500,
            byteSize: 4_096,
            createdAtMS: TranscriptStore.milliseconds(record.date)
        )
        try store.attachAudio(audio)

        let model = HistoryModel(
            store: store,
            availableEngines: [.parakeetV3],
            retranscribe: { record, audio, option in
                switch option {
                case let .engine(engine):
                    XCTAssertEqual(audio?.transcriptID, record.id)
                    return RetranscribeResult(
                        model: engine.displayName,
                        text: "hello Koett",
                        rawText: "hello coat",
                        asrMS: 250
                    )
                case .reapplyDictionary:
                    return RetranscribeResult(
                        model: "\(record.model) + Custom Words",
                        text: "hello Koett!",
                        rawText: record.rawText ?? record.text,
                        asrMS: 0
                    )
                }
            }
        )

        model.select(record.id)
        for _ in 0..<200 where model.selected == nil {
            try await Task.sleep(for: .milliseconds(10))
        }

        XCTAssertEqual(model.selectedAudio, audio)
        XCTAssertTrue(model.selectedVersions.isEmpty)

        let retranscribeTask = try XCTUnwrap(model.retranscribeSelected(with: .engine(.parakeetV3)))
        await retranscribeTask.value
        XCTAssertEqual(model.selected?.text, "hello Koett")
        XCTAssertEqual(model.selectedVersions.count, 2)
        XCTAssertEqual(model.comparisonBaseline(for: try XCTUnwrap(model.selected))?.text, "hello coat")

        let restoreTask = try XCTUnwrap(model.restoreVersion(nil))
        await restoreTask.value
        XCTAssertEqual(model.selected?.text, "hello coat")
        XCTAssertEqual(model.selectedVersions.count, 2)
    }

    @MainActor
    func testControllerReapplyDictionaryUsesDictionaryAndReplacements() async throws {
        let root = try temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: root) }
        let suite = "HistoryRetranscriptionTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }

        let store = TranscriptStore(fileURL: root.appendingPathComponent("History.sqlite3"))
        let controller = try KoettController(
            defaults: defaults,
            speechEngine: .cohereTranscribe2Nano,
            transcriptPersistence: TranscriptPersistence(
                history: store,
                recovery: FailedTranscriptStore(directoryURL: root.appendingPathComponent("Failed Transcripts"))
            ),
            historyAudioStore: HistoryAudioStore(directoryURL: root.appendingPathComponent("Audio History")),
            failedRecordingStore: FailedRecordingStore(directoryURL: root.appendingPathComponent("Failed Recordings"))
        )
        try controller.dictionaryStore.save([DictionaryEntry("Koett", soundsLike: ["coat"])])
        controller.replacementStore.save([Replacement(phrase: "brb", replacement: "be right back")])

        let record = TranscriptRecord(text: "coat said brb", model: "Parakeet v3 (Multilingual)")
        let result = try await controller.retranscribeHistoryRecord(record, audio: nil, option: .reapplyDictionary)
        XCTAssertEqual(result.text, "Koett said be right back")
        XCTAssertEqual(result.rawText, "coat said brb")
        XCTAssertEqual(result.asrMS, 0)
        XCTAssertTrue(result.model.contains("Custom Words"))
    }
}
