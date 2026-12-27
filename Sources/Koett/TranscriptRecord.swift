import Foundation

struct TranscriptRecord: Codable, Equatable, Sendable {
    let id: String
    let text: String
    let model: String
    let rawText: String?
    let date: Date

    init(
        id: String = UUID().uuidString,
        text: String,
        model: String,
        rawText: String? = nil,
        date: Date = Date()
    ) {
        self.id = id
        self.text = text
        self.model = model
        self.rawText = rawText
        self.date = date
    }

    var hasText: Bool {
        !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            || !(rawText ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var marker: String {
        "<!-- koett-transcript:\(Data(id.utf8).base64EncodedString()) -->"
    }

    var markdown: String {
        let timestamp = ISO8601DateFormatter().string(from: date)
        let transcript: String
        if let rawText {
            transcript = """

            Raw transcript:

            \(rawText)

            Cleaned transcript:

            \(text.isEmpty ? "(empty)" : text)
            """
        } else {
            transcript = "\n\n\(text)"
        }
        return """

        \(marker)
        ## \(timestamp)

        Model: \(model)
        \(transcript)

        """
    }
}

struct TranscriptAudio: Equatable, Sendable {
    let transcriptID: String
    let audioPath: String
    let durationMS: Int64
    let byteSize: Int64
    let createdAtMS: Int64
}

struct TranscriptVersion: Identifiable, Equatable, Sendable {
    let id: Int64
    let transcriptID: String
    let model: String
    let text: String
    let rawText: String?
    let asrMS: Int64
    let createdAtMS: Int64

    var date: Date { Date(timeIntervalSince1970: Double(createdAtMS) / 1000) }
}

struct TranscriptDiffSegment: Identifiable, Equatable, Sendable {
    enum Kind: Equatable, Sendable {
        case unchanged
        case added
        case removed
    }

    let id: Int
    let kind: Kind
    let text: String

    static func wordDiff(from old: String, to new: String) -> [TranscriptDiffSegment] {
        let oldWords = old.split(whereSeparator: \.isWhitespace).map(String.init)
        let newWords = new.split(whereSeparator: \.isWhitespace).map(String.init)
        if oldWords.isEmpty && newWords.isEmpty { return [] }

        var prefixCount = 0
        let minCount = min(oldWords.count, newWords.count)
        while prefixCount < minCount && oldWords[prefixCount] == newWords[prefixCount] {
            prefixCount += 1
        }

        var suffixCount = 0
        while suffixCount < (minCount - prefixCount)
            && oldWords[oldWords.count - 1 - suffixCount] == newWords[newWords.count - 1 - suffixCount] {
            suffixCount += 1
        }

        var raw: [(Kind, String)] = []
        if prefixCount > 0 {
            for word in oldWords[0..<prefixCount] {
                raw.append((.unchanged, word))
            }
        }

        let oldMid = Array(oldWords[prefixCount..<(oldWords.count - suffixCount)])
        let newMid = Array(newWords[prefixCount..<(newWords.count - suffixCount)])

        if !oldMid.isEmpty || !newMid.isEmpty {
            let m = oldMid.count
            let n = newMid.count
            if m == 0 {
                for word in newMid { raw.append((.added, word)) }
            } else if n == 0 {
                for word in oldMid { raw.append((.removed, word)) }
            } else if m * n > 2_500_000 {
                for word in oldMid { raw.append((.removed, word)) }
                for word in newMid { raw.append((.added, word)) }
            } else {
                var table = Array(repeating: Array(repeating: 0, count: n + 1), count: m + 1)
                for i in stride(from: m - 1, through: 0, by: -1) {
                    for j in stride(from: n - 1, through: 0, by: -1) {
                        if oldMid[i] == newMid[j] {
                            table[i][j] = table[i + 1][j + 1] + 1
                        } else {
                            table[i][j] = max(table[i + 1][j], table[i][j + 1])
                        }
                    }
                }
                var i = 0
                var j = 0
                while i < m && j < n {
                    if oldMid[i] == newMid[j] {
                        raw.append((.unchanged, oldMid[i]))
                        i += 1
                        j += 1
                    } else if table[i + 1][j] >= table[i][j + 1] {
                        raw.append((.removed, oldMid[i]))
                        i += 1
                    } else {
                        raw.append((.added, newMid[j]))
                        j += 1
                    }
                }
                while i < m {
                    raw.append((.removed, oldMid[i]))
                    i += 1
                }
                while j < n {
                    raw.append((.added, newMid[j]))
                    j += 1
                }
            }
        }

        if suffixCount > 0 {
            for word in oldWords[(oldWords.count - suffixCount)..<oldWords.count] {
                raw.append((.unchanged, word))
            }
        }

        var segments: [TranscriptDiffSegment] = []
        var currentKind: Kind?
        var currentWords: [String] = []
        for (kind, word) in raw {
            if kind == currentKind {
                currentWords.append(word)
            } else {
                if let existingKind = currentKind {
                    segments.append(TranscriptDiffSegment(
                        id: segments.count,
                        kind: existingKind,
                        text: currentWords.joined(separator: " ")
                    ))
                }
                currentKind = kind
                currentWords = [word]
            }
        }
        if let existingKind = currentKind {
            segments.append(TranscriptDiffSegment(
                id: segments.count,
                kind: existingKind,
                text: currentWords.joined(separator: " ")
            ))
        }
        return segments
    }
}
