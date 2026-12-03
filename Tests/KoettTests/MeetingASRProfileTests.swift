import FluidAudio
import Foundation
import MeetingASRProtocol
import XCTest
@testable import Koett

final class MeetingASRProfileTests: XCTestCase {
    func testBilingualTwoTrackProfile() async throws {
        let environment = ProcessInfo.processInfo.environment
        guard let models = environment["KOETT_MEETING_PROFILE_MODELS"],
              let worker = environment["KOETT_MEETING_PROFILE_WORKER"],
              let library = environment["KOETT_MEETING_PROFILE_LIBRARY"],
              let dictationModels = environment["KOETT_MEETING_PROFILE_DICTATION_MODELS"]
        else { throw XCTSkip("Provision the offline meeting and dictation profile assets") }
        let temporary = try meetingTestDirectory()
        defer { try? FileManager.default.removeItem(at: temporary) }
        let mode = environment["KOETT_MEETING_PROFILE_MODE"].flatMap(MeetingASRMode.init(rawValue:)) ?? .routed
        let duration = environment["KOETT_MEETING_PROFILE_SCREEN"] == "1" ? 60 : 600
        let (tracks, references, dictation) = try conversation(temporary, seconds: duration)
        let meetingSeconds = Double(tracks[0].count) / 16_000
        XCTAssertGreaterThanOrEqual(meetingSeconds, Double(duration))

        let dictationCache = URL(fileURLWithPath: dictationModels)
        guard AsrModels.modelsExist(at: dictationCache, version: .v2) else {
            throw XCTSkip("Provision the local Parakeet v2 dictation models")
        }
        let v2 = try await AsrModels.load(from: dictationCache, version: .v2)
        let manager = AsrManager(config: .init(parallelChunkConcurrency: 1))
        try await manager.loadModels(v2)
        let prewarm = try await DictationTranscriber.transcribe(dictation, using: manager)
        XCTAssertFalse(prewarm.text.isEmpty)
        let idleStart = ContinuousClock.now
        _ = try await DictationTranscriber.transcribe(dictation, using: manager)
        print("MEETING_PROFILE idle_dictation_ms \(ms(since: idleStart))")

        let client = try MeetingWorkerClient(executable: URL(fileURLWithPath: worker), models: URL(fileURLWithPath: models),
                                             library: URL(fileURLWithPath: library), mode: mode, networkDenied: true)
        defer { client.cancel() }
        var batches: [Batch] = []
        for (track, samples) in tracks.enumerated() {
            var batch = MeetingBatch()
            try batch.append(samples[...], at: 0) { first, request in
                batches.append(.init(track: track, first: Int(first), request: request))
            }
            try batch.flush { first, request in
                batches.append(.init(track: track, first: Int(first), request: request))
            }
        }
        for pass in ["cold", "warm"] {
            let start = ContinuousClock.now
            let (metrics, samples) = try await profile(client, batches, references, dictation, manager)
            print("MEETING_PROFILE \(mode.rawValue) \(pass) \(ms(since: start) * 0.06 / meetingSeconds) s/min \(meetingSeconds) meeting seconds \(metrics) dictation_ms \(samples.sorted())")
        }
    }

    private struct Batch: Sendable {
        let track: Int
        let first: Int
        let request: MeetingASRRequest
    }

    private func profile(_ client: MeetingWorkerClient, _ batches: [Batch], _ references: [Utterance],
                         _ dictation: URL, _ manager: AsrManager) async throws -> (String, [Double]) {
        let (starts, notify) = AsyncStream.makeStream(of: Void.self, bufferingPolicy: .bufferingNewest(1))
        async let latencies: [Double] = Self.measureDictation(starts, dictation, manager)
        defer { notify.finish() }
        var outputs = Array(repeating: [String](), count: references.count)
        var languages = Array(repeating: [String](), count: references.count)
        var peak: UInt64 = 0
        var fallback = false
        for (index, batch) in batches.enumerated() {
            if index % 8 == 3 { notify.yield(()) }
            let reply = try client.decode(batch.request)
            peak = max(reply.peakBytes, peak)
            fallback = fallback || reply.fallback
            for turn in reply.turns {
                let first = turn.first + batch.first
                let end = turn.end + batch.first
                let best = references.indices.filter { references[$0].track == batch.track }.min {
                    let lhs = references[$0].range
                    let rhs = references[$1].range
                    func score(_ range: Range<Int>) -> (Int, Int) {
                        (max(0, first - range.upperBound, range.lowerBound - end),
                         -max(0, min(end, range.upperBound) - max(first, range.lowerBound)))
                    }
                    return score(lhs) < score(rhs)
                }
                guard let best else { continue }
                outputs[best].append(turn.text)
                if let language = turn.language { languages[best].append(language) }
            }
        }
        notify.finish()
        XCTAssertFalse(fallback, "The profiled primary backend fell back")
        let errors = ["sv", "en"].map { language in
            var edits = 0, count = 0
            for index in references.indices where references[index].language == language {
                let expected = words(references[index].reference)
                edits += distance(expected, words(outputs[index].joined(separator: " ")))
                count += expected.count
            }
            return "\(language)=\(edits)/\(count)"
        }
        let wrong = references.indices.count { index in
            !languages[index].isEmpty && languages[index].contains { $0 != references[index].language }
        }
        let unlabelled = languages.count(where: \.isEmpty)
        let missing = outputs.count(where: \.isEmpty)
        XCTAssertLessThan(missing, references.count)
        return ("\(errors.joined(separator: " ")) wrong=\(wrong)/\(references.count) unlabelled=\(unlabelled) missing=\(missing) peak=\(peak)", try await latencies)
    }

    @concurrent
    private static func measureDictation(_ starts: AsyncStream<Void>, _ wav: URL, _ manager: AsrManager) async throws -> [Double] {
        var measurements: [Double] = []
        for await _ in starts {
            let start = ContinuousClock.now
            let result = try await DictationTranscriber.transcribe(wav, using: manager)
            guard !result.text.isEmpty else { throw POSIXError(.EIO) }
            let elapsed = start.duration(to: .now).components
            measurements.append(Double(elapsed.seconds) * 1_000 + Double(elapsed.attoseconds) / 1e15)
        }
        return measurements
    }

    private func conversation(_ root: URL, seconds: Int) throws -> ([[Int16]], [Utterance], URL) {
        let dialogue: [(Int, String, String)] = [
            (0, "sv", "Hej! Har du tittat på förslaget från Margareta om att flytta presentationen till tisdag?"),
            (1, "sv", "Ja, precis."),
            (0, "sv", "Det är inte klart än."),
            (1, "sv", "Vad saknas?"),
            (0, "sv", "Vi måste stämma av med Åsa om listan och kontrollera att siffrorna i kalkylbladet verkligen stämmer."),
            (1, "sv", "Jag förstår."),
            (1, "sv", "Förra veckan hade vi nästan samma problem. Oskar råkade spara den gamla filen i mappen."),
            (0, "sv", "Just det."),
            (1, "en", "The spreadsheet is in the shared folder, and the final budget is on the second tab."),
            (0, "sv", "Okej."),
            (0, "sv", "Skicka den inte till kunden före torsdag. Jag vill gärna läsa igenom allt en gång till."),
            (1, "sv", "Absolut."),
            (0, "sv", "Vilken version gäller?"),
            (1, "sv", "Den senaste."),
            (0, "sv", "Med bilagan?"),
            (1, "sv", "Nej, utan bilagan."),
            (1, "sv", "Förresten, den nya rapporten visar att priset måste sänkas om vi ska hinna beställa före semestern."),
            (0, "sv", "Hur mycket?"),
            (1, "en", "Don't change the price until Eleanor confirms it."),
            (0, "en", "Sounds good."),
            (0, "sv", "Då hinner vi ringa Karin på måndag efter lunch och be henne förbereda ett nytt underlag."),
            (1, "sv", "Det blir bra."),
            (0, "sv", "Vem tar mötet?"),
            (1, "sv", "Jag kan."),
            (0, "sv", "Toppen, tack."),
            (1, "sv", "Men bjud inte in vår leverantör ännu. Jag har ett par frågor om fakturan som vi behöver lösa först."),
            (0, "sv", "Ingen fara."),
            (1, "en", "I'll send a draft later this afternoon."),
            (0, "en", "Please do."),
            (0, "sv", "Glöm inte att anteckna varför vi valde det andra alternativet. Det kommer nog upp på nästa möte."),
            (1, "sv", "Redan gjort."),
            (0, "sv", "Vad bra.")
        ]
        let pcm = try dialogue.enumerated().map { index, line in
            try synthesize(line.2, voice: line.1 == "sv" ? "Alva" : "Samantha", rate: 165 + index % 4 * 13, index: index, root: root)
        }
        let dictation = root.appending(path: "8.wav")
        var tracks = [[Int16](), [Int16]()]
        var references = [Utterance]()
        var cursor = 12_800
        var cycle = 0
        while cursor < seconds * 16_000 {
            for (index, line) in dialogue.enumerated() {
                let track = (line.0 + cycle) % 2
                let overlap = index % 11 == 3 ? 5_600 : 0
                let first = max(tracks[track].count + 9_600, cursor - overlap)
                let end = first + pcm[index].count
                tracks[track].append(contentsOf: repeatElement(0, count: first - tracks[track].count))
                tracks[track].append(contentsOf: pcm[index])
                references.append(.init(track: track, language: line.1, reference: line.2, range: first..<end))
                cursor = end + 5_600 + (index + cycle) % 5 * 2_400
            }
            cycle += 1
        }
        for track in tracks.indices {
            tracks[track].append(contentsOf: repeatElement(0, count: cursor - tracks[track].count))
        }
        return (tracks, references, dictation)
    }

    private func synthesize(_ text: String, voice: String, rate: Int, index: Int, root: URL) throws -> [Int16] {
        let aiff = root.appending(path: "\(index).aiff")
        let wave = root.appending(path: "\(index).wav")
        try run("/usr/bin/say", ["-v", voice, "-r", String(rate), "-o", aiff.path, text])
        try run("/usr/bin/afconvert", ["-f", "WAVE", "-d", "LEI16@16000", "-c", "1", aiff.path, wave.path])
        return try XCTUnwrap(DictationTranscriber.loadSamples(wave)).map { Int16(clamping: Int($0 * 32768)) }
    }

    func testPublishesBilingualWorkerOutputOffline() async throws {
        let environment = ProcessInfo.processInfo.environment
        guard let models = environment["KOETT_MEETING_PROFILE_MODELS"],
              let worker = environment["KOETT_MEETING_PROFILE_WORKER"],
              let library = environment["KOETT_MEETING_PROFILE_LIBRARY"]
        else { throw XCTSkip("Provision the offline meeting profile assets") }
        let temporary = try meetingTestDirectory()
        defer { try? FileManager.default.removeItem(at: temporary) }
        let silence = Array(repeating: Int16(0), count: 8_000)
        let tracks = [
            try silence + synthesize("Ta inte bort Åsas namn från listan.", voice: "Alva", rate: 175, index: 0, root: temporary) + silence,
            try silence + synthesize("Do not send the invoice until Eleanor approves.", voice: "Samantha", rate: 175, index: 1, root: temporary) + silence
        ]
        let id = UUID()
        let history = TranscriptStore(fileURL: temporary.appending(path: "history.sqlite3"))
        try writeMeeting(id, root: temporary, tracks: tracks)
        let transcription = MeetingTranscription(root: temporary, history: history, mode: .routed,
                                                 models: URL(fileURLWithPath: models), executable: URL(fileURLWithPath: worker),
                                                 library: URL(fileURLWithPath: library), networkDenied: true)
        try await transcription.run(id, progress: { _ in })
        let directory = MeetingBundle.directory(in: temporary, id: id)
        let (receipt, markdown) = try XCTUnwrap(MeetingPublication.receipt(at: directory))
        XCTAssertFalse(receipt.fallback)
        XCTAssertTrue(markdown.contains("**You:** "))
        XCTAssertTrue(markdown.contains("<!-- sv "))
        XCTAssertTrue(markdown.contains("**Other:** "))
        XCTAssertTrue(markdown.contains("<!-- en "))
        XCTAssertTrue(words(markdown).contains("listan"))
        XCTAssertTrue(words(markdown).contains("invoice"))
        XCTAssertFalse(FileManager.default.fileExists(atPath: directory.appending(path: "audio/you.journal").path))
        XCTAssertFalse(try MeetingControl.inspect(id: id, root: temporary).recoverable)
        XCTAssertTrue(try MeetingPublication.projections(at: directory, receipt: receipt).historyIndexed)
        XCTAssertEqual(receipt.backends, ["kb-whisper-large-q5_0": 1, "whisper-large-v3-turbo-q5_0": 1])
    }

    private func writeMeeting(_ id: UUID, root: URL, tracks: [[Int16]]) throws {
        let cutoff = UInt64(tracks.map(\.count).max() ?? 0)
        let bundle = try MeetingBundle.create(in: root, manifest: .init(id: id, startedAt: .now))
        for (track, samples) in zip(MeetingTrack.allCases, tracks) {
            let writer = try MeetingJournal.Writer(bundle.audio(track))
            try writer.append(.epoch(first: 0, generation: 1))
            for first in stride(from: 0, to: samples.count, by: MeetingJournal.maxFrames) {
                let end = min(first + MeetingJournal.maxFrames, samples.count)
                try writer.append(.pcm(first: UInt64(first), samples: Array(samples[first..<end])))
            }
            try writer.sync()
        }
        _ = try bundle.seal(.init(cutoff: cutoff, goal: .finish))
    }

    func testWorkerFallsBackWithMissingAndCorruptTurboOffline() throws {
        let environment = ProcessInfo.processInfo.environment
        guard let path = environment["KOETT_MEETING_PROFILE_MODELS"],
              let worker = environment["KOETT_MEETING_PROFILE_WORKER"],
              let library = environment["KOETT_MEETING_PROFILE_LIBRARY"]
        else { throw XCTSkip("Provision the pinned meeting profile assets") }
        let root = URL(fileURLWithPath: path)
        let temporary = try meetingTestDirectory()
        defer { try? FileManager.default.removeItem(at: temporary) }
        let audio = try synthesize("Be Åsa ta fram den andra rapporten.", voice: "Alva", rate: 175, index: 0, root: temporary)
        for component in [MeetingModelPins.parakeet, MeetingModelPins.vad] {
            try FileManager.default.createSymbolicLink(at: temporary.appending(path: component),
                                                       withDestinationURL: root.appending(path: component))
        }
        for corrupt in [false, true] {
            if corrupt {
                try Data([0, 1, 2]).write(to: temporary.appending(path: MeetingModelPins.turbo))
            }
            let client = try MeetingWorkerClient(executable: URL(fileURLWithPath: worker), models: temporary,
                                                 library: URL(fileURLWithPath: library), mode: .routed, networkDenied: true)
            defer { client.cancel() }
            let reply = try client.decode(.init(pcm: audio, ownershipStart: 0, ownershipEnd: audio.count))
            XCTAssertTrue(reply.fallback)
            XCTAssertFalse(reply.turns.isEmpty)
            XCTAssertEqual(Set(reply.turns.map(\.backend)), ["parakeet-v3-int8"])
        }
    }

    private struct Utterance: Sendable {
        let track: Int
        let language: String
        let reference: String
        let range: Range<Int>
    }

    private func ms(since point: ContinuousClock.Instant) -> Double {
        let duration = point.duration(to: .now).components
        return Double(duration.seconds) * 1_000 + Double(duration.attoseconds) / 1e15
    }

    private func words(_ value: String) -> [String] {
        value.lowercased().split { !$0.isLetter && !$0.isNumber }.map(String.init)
    }

    private func distance(_ reference: [String], _ output: [String]) -> Int {
        var row = Array(0...output.count)
        for (index, token) in reference.enumerated() {
            var diagonal = row[0]
            row[0] = index + 1
            for (position, candidate) in output.enumerated() {
                let column = position + 1
                let above = row[column]
                row[column] = min(above + 1, row[column - 1] + 1, diagonal + (token == candidate ? 0 : 1))
                diagonal = above
            }
        }
        return row[output.count]
    }

    private func run(_ command: String, _ args: [String]) throws {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: command)
        process.arguments = args
        try process.run()
        process.waitUntilExit()
        guard process.terminationStatus == 0 else { throw POSIXError(.EIO) }
    }
}
