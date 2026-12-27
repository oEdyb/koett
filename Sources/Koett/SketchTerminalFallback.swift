import Foundation

/// A terminal that ignored the image shortcut can still pass a local path to its agent.
struct SketchTerminalFallback: Sendable {
    static let defaultDirectory = URL.applicationSupportDirectory.appending(path: "Koett/Sketch Pastes", directoryHint: .isDirectory)
    static let defaultMaxBytes = 100 * 1024 * 1024
    static let maxAge: TimeInterval = 7 * 24 * 60 * 60

    let directory: URL
    let maxBytes: Int

    init(directory: URL = Self.defaultDirectory, maxBytes: Int = Self.defaultMaxBytes) {
        self.directory = directory
        self.maxBytes = maxBytes
    }

    @concurrent
    func save(_ png: Data, now: Date = Date()) async throws -> URL {
        guard png.count <= maxBytes else { throw CocoaError(.fileWriteOutOfSpace) }
        let files = FileManager.default
        try files.createDirectory(at: directory, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        let attributes = try files.attributesOfItem(atPath: directory.path)
        guard attributes[.type] as? FileAttributeType == .typeDirectory else { throw CocoaError(.fileWriteNoPermission) }
        try files.setAttributes([.posixPermissions: 0o700], ofItemAtPath: directory.path)

        let keys: Set<URLResourceKey> = [.isRegularFileKey, .isSymbolicLinkKey, .contentModificationDateKey, .fileSizeKey]
        var prior: [(url: URL, modified: Date, size: Int)] = []
        var total = png.count
        for url in try files.contentsOfDirectory(at: directory, includingPropertiesForKeys: Array(keys)) {
            guard url.pathExtension == "png" else { continue }
            let values = try url.resourceValues(forKeys: keys)
            guard values.isRegularFile == true, values.isSymbolicLink != true,
                  let modified = values.contentModificationDate, let size = values.fileSize else { continue }
            prior.append((url, modified, size))
            total += size
        }
        for file in prior.sorted(by: { $0.modified < $1.modified }) {
            guard now.timeIntervalSince(file.modified) > Self.maxAge || total > maxBytes else { break }
            try files.removeItem(at: file.url)
            total -= file.size
        }

        let name = "\(Int64(now.timeIntervalSince1970 * 1_000))-\(UUID().uuidString).png"
        let url = directory.appendingPathComponent(name)
        guard files.createFile(atPath: url.path, contents: png, attributes: [.posixPermissions: 0o600]) else {
            throw CocoaError(.fileWriteUnknown)
        }
        return url
    }
}
