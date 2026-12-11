import Foundation

struct HistoryCursor: Sendable {
    let createdAtMS: Int64
    let id: String
}

struct HistorySummary: Identifiable, Sendable {
    let id: String
    let createdAtMS: Int64
    let model: String
    let preview: String

    var date: Date { Date(timeIntervalSince1970: Double(createdAtMS) / 1000) }
    var meetingID: UUID? { HistorySummary.meetingID(id) }

    /// The list line: a meeting starts with its first turn, without the note's
    /// heading, timestamps or decoder details.
    var listPreview: String { meetingID == nil ? preview : Self.meetingPreview(preview) }

    static func meetingPreview(_ note: String) -> String {
        let lines = note.split(separator: "\n").map(String.init).filter { !$0.isEmpty && !$0.hasPrefix("#") }
        guard var line = lines.first(where: { $0.hasPrefix("[") && !$0.contains("![") }) ?? lines.first else { return "" }
        if line.hasPrefix("["), let close = line.firstIndex(of: "]") { line = String(line[line.index(after: close)...]) }
        line = line.replacingOccurrences(of: "**", with: "")
        if let details = line.range(of: #" \([^)]*\):"#, options: .regularExpression) { line.replaceSubrange(details, with: ":") }
        return line.trimmingCharacters(in: .whitespaces)
    }

    /// The meeting behind a `meeting:<uuid>` History row.
    static func meetingID(_ id: String) -> UUID? {
        guard id.hasPrefix("meeting:") else { return nil }
        return UUID(uuidString: String(id.dropFirst("meeting:".count)))
    }
    var cursor: HistoryCursor { HistoryCursor(createdAtMS: createdAtMS, id: id) }
}
