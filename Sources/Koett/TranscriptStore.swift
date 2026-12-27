import Foundation

struct TranscriptStore: Sendable {
    let fileURL: URL
    let lastTranscriptURL: URL

    init() {
        let directoryURL = URL.applicationSupportDirectory
            .appendingPathComponent("Koett", isDirectory: true)
        fileURL = directoryURL.appendingPathComponent("Transcripts.md")
        lastTranscriptURL = directoryURL.appendingPathComponent("Last Transcript.txt")
    }

    init(fileURL: URL, lastTranscriptURL: URL? = nil) {
        self.fileURL = fileURL
        self.lastTranscriptURL = lastTranscriptURL
            ?? fileURL.deletingLastPathComponent()
                .appendingPathComponent("Last Transcript.txt")
    }

    var databaseURL: URL {
        fileURL.pathExtension == "md"
            ? fileURL.deletingLastPathComponent().appendingPathComponent("History.sqlite3")
            : fileURL
    }

    func prepare() throws {
        _ = try HistoryDatabase(url: databaseURL)
        if fileURL.pathExtension == "md" {
            if FileManager.default.fileExists(atPath: fileURL.path) { try importLegacy(fileURL) }
            let media = fileURL.deletingLastPathComponent().appendingPathComponent("Media Transcripts")
            if let files = FileManager.default.enumerator(at: media, includingPropertiesForKeys: [.isRegularFileKey], options: [.skipsHiddenFiles]) {
                for case let url as URL in files where url.pathExtension == "md" {
                    if try url.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile == true {
                        try importLegacy(url)
                    }
                }
            }
        }
    }

    func append(
        _ text: String,
        model: String,
        rawText: String? = nil,
        at date: Date = Date()
    ) throws {
        try append(TranscriptRecord(text: text, model: model, rawText: rawText, date: date))
    }

    @discardableResult
    func append(_ record: TranscriptRecord) throws -> Bool {
        guard record.hasText else { return false }
        return try save(record, in: HistoryDatabase(url: databaseURL))
    }

    @discardableResult
    func save(_ record: TranscriptRecord, in database: HistoryDatabase) throws -> Bool {
        try database.transaction {
            let inserted = try insert(record, in: database)
            try database.statement("INSERT INTO history_native_records(transcript_id) VALUES (?) ON CONFLICT DO NOTHING") { statement in
                try database.bind(record.id, to: 1, in: statement)
                try database.step(statement)
            }
            return inserted
        }
    }

    /// Import callers already own the encompassing reconciliation transaction.
    @discardableResult
    func insert(_ record: TranscriptRecord, in database: HistoryDatabase) throws -> Bool {
        if let previous = try get(record.id, in: database) {
            guard previous.text == record.text, previous.rawText == record.rawText,
                  previous.model == record.model,
                  Self.milliseconds(previous.date) == Self.milliseconds(record.date) else {
                throw HistoryFailure(message: "A transcript with this ID has different content. Recovery was retained.")
            }
            return false
        }
        try database.statement("INSERT INTO transcripts(id, created_at_ms, model, text, raw_text) VALUES (?, ?, ?, ?, ?)") { statement in
            try database.bind(record.id, to: 1, in: statement)
            try database.bind(Self.milliseconds(record.date), to: 2, in: statement)
            try database.bind(record.model, to: 3, in: statement)
            try database.bind(record.text, to: 4, in: statement)
            try database.bind(record.rawText, to: 5, in: statement)
            try database.step(statement)
        }
        return true
    }

    func upsertMeeting(id: UUID, date: Date, model: String, text: String) throws {
        let id = "meeting:\(id.uuidString.lowercased())"
        let database = try HistoryDatabase(url: databaseURL)
        try database.transaction {
            try database.statement("""
                INSERT INTO transcripts(id, created_at_ms, model, text, raw_text) VALUES (?, ?, ?, ?, NULL)
                ON CONFLICT(id) DO UPDATE SET model=excluded.model, text=excluded.text, raw_text=NULL
                WHERE transcripts.model != excluded.model OR transcripts.text != excluded.text
                """) { statement in
                try database.bind(id, to: 1, in: statement)
                try database.bind(Self.milliseconds(date), to: 2, in: statement)
                try database.bind(model, to: 3, in: statement)
                try database.bind(text, to: 4, in: statement)
                try database.step(statement)
            }
            try database.statement("INSERT INTO history_native_records(transcript_id) VALUES (?) ON CONFLICT DO NOTHING") { statement in
                try database.bind(id, to: 1, in: statement)
                try database.step(statement)
            }
        }
    }

    func get(_ id: String) throws -> TranscriptRecord? {
        try get(id, in: HistoryDatabase(url: databaseURL))
    }

    private func get(_ id: String, in database: HistoryDatabase) throws -> TranscriptRecord? {
        try database.statement("SELECT id, created_at_ms, model, text, raw_text FROM transcripts WHERE id = ?") { statement in
            try database.bind(id, to: 1, in: statement)
            guard try database.step(statement) else { return nil }
            return TranscriptRecord(
                id: database.string(statement, 0) ?? "",
                text: database.string(statement, 3) ?? "",
                model: database.string(statement, 2) ?? "",
                rawText: database.string(statement, 4),
                date: Date(timeIntervalSince1970: Double(database.integer(statement, 1)) / 1000)
            )
        }
    }

    func page(query: String = "", before: HistoryCursor? = nil) throws -> [HistorySummary] {
        let database = try HistoryDatabase(url: databaseURL)
        let terms = query.split(whereSeparator: { $0.isWhitespace })
        let search = terms.map { "\"" + $0.replacingOccurrences(of: "\"", with: "\"\"") + "\"" }.joined(separator: " AND ")
        let matching = search.isEmpty ? "" : "AND t.rowid IN (SELECT rowid FROM transcripts_fts WHERE transcripts_fts MATCH ?3)"
        return try database.statement("""
            SELECT t.id, t.created_at_ms, t.model, substr(t.text, 1, 240)
            FROM transcripts t
            WHERE (?1 IS NULL OR (t.created_at_ms, t.id) < (?1, ?2))
            \(matching)
            ORDER BY t.created_at_ms DESC, t.id DESC LIMIT 50
            """) { statement in
            if let before {
                try database.bind(before.createdAtMS, to: 1, in: statement)
                try database.bind(before.id, to: 2, in: statement)
            }
            if !search.isEmpty { try database.bind(search, to: 3, in: statement) }
            var rows: [HistorySummary] = []
            while try database.step(statement) {
                rows.append(HistorySummary(
                    id: database.string(statement, 0) ?? "",
                    createdAtMS: database.integer(statement, 1),
                    model: database.string(statement, 2) ?? "",
                    preview: database.string(statement, 3) ?? ""
                ))
            }
            return rows
        }
    }

    func searchMeetings(_ query: String) throws -> [HistorySummary] {
        guard FileManager.default.fileExists(atPath: databaseURL.path) else { return [] }
        let database = try HistoryDatabase(url: databaseURL, readOnly: true)
        let search = query.split(whereSeparator: { $0.isWhitespace }).map {
            "\"" + $0.replacingOccurrences(of: "\"", with: "\"\"") + "\""
        }.joined(separator: " AND ")
        return try database.statement("""
            SELECT t.id, t.created_at_ms, t.model, substr(t.text, 1, 120)
            FROM transcripts_fts JOIN transcripts t ON t.rowid = transcripts_fts.rowid
            WHERE transcripts_fts MATCH ? AND t.id GLOB 'meeting:*'
            ORDER BY t.created_at_ms DESC, t.id DESC LIMIT 15
            """) { statement in
            try database.bind(search, to: 1, in: statement)
            var rows: [HistorySummary] = []
            while try database.step(statement) {
                rows.append(.init(id: database.string(statement, 0) ?? "", createdAtMS: database.integer(statement, 1),
                                  model: database.string(statement, 2) ?? "", preview: database.string(statement, 3) ?? ""))
            }
            return rows
        }
    }

    func legacyFragmentCount() throws -> Int64 {
        let database = try HistoryDatabase(url: databaseURL)
        return try database.statement("SELECT count(*) FROM legacy_fragments") { statement in
            try database.step(statement)
            return database.integer(statement, 0)
        }
    }

    func attachAudio(_ audio: TranscriptAudio) throws {
        let database = try HistoryDatabase(url: databaseURL)
        try database.statement("""
            INSERT INTO transcript_audio(transcript_id, audio_path, duration_ms, byte_size, created_at_ms)
            VALUES (?, ?, ?, ?, ?)
            ON CONFLICT(transcript_id) DO UPDATE SET
                audio_path = excluded.audio_path,
                duration_ms = excluded.duration_ms,
                byte_size = excluded.byte_size,
                created_at_ms = excluded.created_at_ms
            """) { statement in
            try database.bind(audio.transcriptID, to: 1, in: statement)
            try database.bind(audio.audioPath, to: 2, in: statement)
            try database.bind(audio.durationMS, to: 3, in: statement)
            try database.bind(audio.byteSize, to: 4, in: statement)
            try database.bind(audio.createdAtMS, to: 5, in: statement)
            try database.step(statement)
        }
    }

    func audio(for transcriptID: String) throws -> TranscriptAudio? {
        let database = try HistoryDatabase(url: databaseURL)
        return try database.statement("""
            SELECT transcript_id, audio_path, duration_ms, byte_size, created_at_ms
            FROM transcript_audio
            WHERE transcript_id = ?
            """) { statement in
            try database.bind(transcriptID, to: 1, in: statement)
            guard try database.step(statement) else { return nil }
            return TranscriptAudio(
                transcriptID: database.string(statement, 0) ?? "",
                audioPath: database.string(statement, 1) ?? "",
                durationMS: database.integer(statement, 2),
                byteSize: database.integer(statement, 3),
                createdAtMS: database.integer(statement, 4)
            )
        }
    }

    func pruneAudio(maxAgeMS: Int64, maxBytes: Int64, nowMS: Int64) throws -> [String] {
        let database = try HistoryDatabase(url: databaseURL)
        return try database.transaction {
            var rows: [TranscriptAudio] = []
            try database.statement("""
                SELECT transcript_id, audio_path, duration_ms, byte_size, created_at_ms
                FROM transcript_audio
                ORDER BY created_at_ms ASC, transcript_id ASC
                """) { statement in
                while try database.step(statement) {
                    rows.append(TranscriptAudio(
                        transcriptID: database.string(statement, 0) ?? "",
                        audioPath: database.string(statement, 1) ?? "",
                        durationMS: database.integer(statement, 2),
                        byteSize: database.integer(statement, 3),
                        createdAtMS: database.integer(statement, 4)
                    ))
                }
            }

            let cutoff: Int64 = maxAgeMS >= 0
                ? (nowMS >= Int64.min + maxAgeMS ? nowMS - maxAgeMS : Int64.min)
                : Int64.min
            let byteBudget = max(0, maxBytes)

            var evicted: [TranscriptAudio] = []
            var kept: [TranscriptAudio] = []
            for row in rows {
                if row.createdAtMS < cutoff {
                    evicted.append(row)
                } else {
                    kept.append(row)
                }
            }

            var totalBytes: Int64 = kept.reduce(0) { sum, row in
                sum + max(0, row.byteSize)
            }
            var keepStart = 0
            while totalBytes > byteBudget && keepStart < kept.count {
                let oldest = kept[keepStart]
                evicted.append(oldest)
                totalBytes -= max(0, oldest.byteSize)
                keepStart += 1
            }

            for row in evicted {
                try database.statement("DELETE FROM transcript_audio WHERE transcript_id = ?") { statement in
                    try database.bind(row.transcriptID, to: 1, in: statement)
                    try database.step(statement)
                }
            }
            return evicted.map(\.audioPath)
        }
    }

    func versions(for transcriptID: String) throws -> [TranscriptVersion] {
        let database = try HistoryDatabase(url: databaseURL)
        return try versions(for: transcriptID, in: database)
    }

    private func versions(for transcriptID: String, in database: HistoryDatabase) throws -> [TranscriptVersion] {
        try database.statement("""
            SELECT id, transcript_id, model, text, raw_text, asr_ms, created_at_ms
            FROM transcript_versions
            WHERE transcript_id = ?
            ORDER BY id DESC
            """) { statement in
            try database.bind(transcriptID, to: 1, in: statement)
            var rows: [TranscriptVersion] = []
            while try database.step(statement) {
                rows.append(TranscriptVersion(
                    id: database.integer(statement, 0),
                    transcriptID: database.string(statement, 1) ?? "",
                    model: database.string(statement, 2) ?? "",
                    text: database.string(statement, 3) ?? "",
                    rawText: database.string(statement, 4),
                    asrMS: database.integer(statement, 5),
                    createdAtMS: database.integer(statement, 6)
                ))
            }
            return rows
        }
    }

    @discardableResult
    func recordRetranscription(
        transcriptID: String,
        model: String,
        text: String,
        rawText: String?,
        asrMS: Int64,
        at date: Date = Date()
    ) throws -> TranscriptVersion {
        let database = try HistoryDatabase(url: databaseURL)
        let createdAtMS = Self.milliseconds(date)
        return try database.transaction {
            guard let original = try get(transcriptID, in: database) else {
                throw HistoryFailure(message: "Transcript is no longer available.")
            }
            let existingCount = try database.statement(
                "SELECT count(*) FROM transcript_versions WHERE transcript_id = ?"
            ) { statement in
                try database.bind(transcriptID, to: 1, in: statement)
                try database.step(statement)
                return database.integer(statement, 0)
            }
            if existingCount == 0 {
                try database.statement("""
                    INSERT INTO transcript_versions(transcript_id, model, text, raw_text, asr_ms, created_at_ms)
                    VALUES (?, ?, ?, ?, 0, ?)
                    """) { statement in
                    try database.bind(original.id, to: 1, in: statement)
                    try database.bind(original.model, to: 2, in: statement)
                    try database.bind(original.text, to: 3, in: statement)
                    try database.bind(original.rawText, to: 4, in: statement)
                    try database.bind(Self.milliseconds(original.date), to: 5, in: statement)
                    try database.step(statement)
                }
            }
            try database.statement("""
                INSERT INTO transcript_versions(transcript_id, model, text, raw_text, asr_ms, created_at_ms)
                VALUES (?, ?, ?, ?, ?, ?)
                """) { statement in
                try database.bind(transcriptID, to: 1, in: statement)
                try database.bind(model, to: 2, in: statement)
                try database.bind(text, to: 3, in: statement)
                try database.bind(rawText, to: 4, in: statement)
                try database.bind(asrMS, to: 5, in: statement)
                try database.bind(createdAtMS, to: 6, in: statement)
                try database.step(statement)
            }
            let versionID = try database.statement("SELECT last_insert_rowid()") { statement in
                try database.step(statement)
                return database.integer(statement, 0)
            }
            try database.statement("""
                UPDATE transcripts SET model = ?, text = ?, raw_text = ? WHERE id = ?
                """) { statement in
                try database.bind(model, to: 1, in: statement)
                try database.bind(text, to: 2, in: statement)
                try database.bind(rawText, to: 3, in: statement)
                try database.bind(transcriptID, to: 4, in: statement)
                try database.step(statement)
            }
            return TranscriptVersion(
                id: versionID,
                transcriptID: transcriptID,
                model: model,
                text: text,
                rawText: rawText,
                asrMS: asrMS,
                createdAtMS: createdAtMS
            )
        }
    }

    @discardableResult
    func restoreVersion(transcriptID: String, versionID: Int64? = nil) throws -> TranscriptRecord {
        let database = try HistoryDatabase(url: databaseURL)
        return try database.transaction {
            guard let current = try get(transcriptID, in: database) else {
                throw HistoryFailure(message: "Transcript is no longer available.")
            }
            let target: TranscriptVersion
            if let versionID {
                let loaded = try database.statement("""
                    SELECT id, transcript_id, model, text, raw_text, asr_ms, created_at_ms
                    FROM transcript_versions
                    WHERE transcript_id = ? AND id = ?
                    """) { statement -> TranscriptVersion? in
                    try database.bind(transcriptID, to: 1, in: statement)
                    try database.bind(versionID, to: 2, in: statement)
                    guard try database.step(statement) else { return nil }
                    return TranscriptVersion(
                        id: database.integer(statement, 0),
                        transcriptID: database.string(statement, 1) ?? "",
                        model: database.string(statement, 2) ?? "",
                        text: database.string(statement, 3) ?? "",
                        rawText: database.string(statement, 4),
                        asrMS: database.integer(statement, 5),
                        createdAtMS: database.integer(statement, 6)
                    )
                }
                guard let loaded else {
                    throw HistoryFailure(message: "Transcript version is no longer available.")
                }
                target = loaded
            } else {
                let allVersions = try versions(for: transcriptID, in: database)
                guard let previous = allVersions.first(where: {
                    $0.model != current.model || $0.text != current.text || $0.rawText != current.rawText
                }) else {
                    throw HistoryFailure(message: "No previous transcript version to restore.")
                }
                target = previous
            }
            try database.statement("""
                UPDATE transcripts SET model = ?, text = ?, raw_text = ? WHERE id = ?
                """) { statement in
                try database.bind(target.model, to: 1, in: statement)
                try database.bind(target.text, to: 2, in: statement)
                try database.bind(target.rawText, to: 3, in: statement)
                try database.bind(transcriptID, to: 4, in: statement)
                try database.step(statement)
            }
            return TranscriptRecord(
                id: current.id,
                text: target.text,
                model: target.model,
                rawText: target.rawText,
                date: current.date
            )
        }
    }

    static func milliseconds(_ date: Date) -> Int64 {
        Int64((date.timeIntervalSince1970 * 1000).rounded())
    }

    @discardableResult
    func saveLastTranscript(_ text: String) throws -> Bool {
        guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            return false
        }

        try FileManager.default.createDirectory(
            at: lastTranscriptURL.deletingLastPathComponent(),
            withIntermediateDirectories: true,
            attributes: [.posixPermissions: 0o700]
        )
        try Data(text.utf8).write(to: lastTranscriptURL, options: .atomic)
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: lastTranscriptURL.path)
        return true
    }

    func loadLastTranscript() throws -> String? {
        guard FileManager.default.fileExists(atPath: lastTranscriptURL.path) else {
            return nil
        }

        let data = try Data(contentsOf: lastTranscriptURL)
        guard let text = String(data: data, encoding: .utf8) else {
            throw CocoaError(
                .fileReadInapplicableStringEncoding,
                userInfo: [NSFilePathErrorKey: lastTranscriptURL.path]
            )
        }
        guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            return nil
        }
        return text
    }
}
