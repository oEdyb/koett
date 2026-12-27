import Foundation

struct HistoryAudioStore: Sendable {
    static let defaultMaxAgeMS: Int64 = 7 * 24 * 60 * 60 * 1_000
    static let defaultMaxBytes: Int64 = 500 * 1024 * 1024

    let directoryURL: URL
    let maxAgeMS: Int64
    let maxBytes: Int64

    init(
        directoryURL: URL = URL.applicationSupportDirectory
            .appendingPathComponent("Koett", isDirectory: true)
            .appendingPathComponent("Audio History", isDirectory: true),
        maxAgeMS: Int64 = defaultMaxAgeMS,
        maxBytes: Int64 = defaultMaxBytes
    ) {
        self.directoryURL = directoryURL
        self.maxAgeMS = maxAgeMS
        self.maxBytes = maxBytes
    }

    @discardableResult
    func archive(
        audioURL: URL,
        transcriptID: String,
        durationMS: Int64,
        store: TranscriptStore,
        now: Date = Date()
    ) throws -> TranscriptAudio {
        let fileManager = FileManager.default
        try fileManager.createDirectory(
            at: directoryURL,
            withIntermediateDirectories: true,
            attributes: [.posixPermissions: 0o700]
        )
        try fileManager.setAttributes([.posixPermissions: 0o700], ofItemAtPath: directoryURL.path)

        let destinationURL = directoryURL.appendingPathComponent("\(Self.safeFileStem(transcriptID)).wav")
        let temporaryURL = directoryURL.appendingPathComponent(".\(UUID().uuidString).wav.tmp")
        defer { try? fileManager.removeItem(at: temporaryURL) }

        try fileManager.copyItem(at: audioURL, to: temporaryURL)
        try fileManager.setAttributes([.posixPermissions: 0o600], ofItemAtPath: temporaryURL.path)
        if fileManager.fileExists(atPath: destinationURL.path) {
            try fileManager.removeItem(at: destinationURL)
        }
        try fileManager.moveItem(at: temporaryURL, to: destinationURL)
        try fileManager.setAttributes([.posixPermissions: 0o600], ofItemAtPath: destinationURL.path)

        let attributes = try fileManager.attributesOfItem(atPath: destinationURL.path)
        let byteSize = (attributes[.size] as? NSNumber)?.int64Value ?? 0
        let nowMS = TranscriptStore.milliseconds(now)

        let audio = TranscriptAudio(
            transcriptID: transcriptID,
            audioPath: destinationURL.path,
            durationMS: max(0, durationMS),
            byteSize: max(0, byteSize),
            createdAtMS: nowMS
        )
        try store.attachAudio(audio)

        let evicted = try store.pruneAudio(
            maxAgeMS: maxAgeMS,
            maxBytes: maxBytes,
            nowMS: nowMS
        )
        for path in evicted {
            try? fileManager.removeItem(atPath: path)
        }
        return audio
    }

    static func safeFileStem(_ transcriptID: String) -> String {
        let filtered = transcriptID.unicodeScalars.map { scalar -> Character in
            let isSafe = (scalar >= "A" && scalar <= "Z")
                || (scalar >= "a" && scalar <= "z")
                || (scalar >= "0" && scalar <= "9")
                || scalar == "-" || scalar == "_"
            return isSafe ? Character(scalar) : "_"
        }
        let stem = String(filtered).trimmingCharacters(in: CharacterSet(charactersIn: "."))
        return stem.isEmpty ? UUID().uuidString : stem
    }
}
