import Combine
import Foundation

extension Notification.Name {
    static let transcriptHistoryChanged = Notification.Name("KoettTranscriptHistoryChanged")
}

enum RetranscribeOption: Equatable, Sendable {
    case engine(SpeechEngine)
    case reapplyDictionary
}

struct RetranscribeResult: Equatable, Sendable {
    let model: String
    let text: String
    let rawText: String?
    let asrMS: Int64
}

@MainActor
final class HistoryModel: ObservableObject {
    @Published var query = ""
    @Published private(set) var rows: [HistorySummary] = []
    @Published private(set) var selected: TranscriptRecord?
    @Published private(set) var selectedID: String?
    @Published private(set) var selectedAudio: TranscriptAudio?
    @Published private(set) var selectedVersions: [TranscriptVersion] = []
    @Published private(set) var isRetranscribing = false
    @Published var showDiff = false
    @Published private(set) var isLoading = false
    @Published private(set) var error: String?
    @Published private(set) var hasLegacyArchive = false
    @Published private(set) var hasPreviousPage = false
    @Published private(set) var hasNextPage = false
    @Published private(set) var availableEngines: [SpeechEngine]
    var retranscribe: (@MainActor (TranscriptRecord, TranscriptAudio?, RetranscribeOption) async throws -> RetranscribeResult)?
    private let store: TranscriptStore
    private var pageTask: Task<Void, Never>?
    private var detailTask: Task<Void, Never>?
    private var generation = 0
    private var detailGeneration = 0
    private var cursors: [HistoryCursor?] = [nil]

    /// Where meeting bundles live; a meeting row opens its note from there.
    let meetingRoot: URL?

    init(
        store: TranscriptStore,
        meetingRoot: URL? = nil,
        availableEngines: [SpeechEngine] = [],
        retranscribe: (@MainActor (TranscriptRecord, TranscriptAudio?, RetranscribeOption) async throws -> RetranscribeResult)? = nil
    ) {
        self.store = store
        self.meetingRoot = meetingRoot
        self.availableEngines = availableEngines
        self.retranscribe = retranscribe
    }

    func updateAvailableEngines(_ engines: [SpeechEngine]) {
        availableEngines = engines
    }

    func comparisonBaseline(for current: TranscriptRecord) -> TranscriptVersion? {
        selectedVersions.first {
            $0.model != current.model || $0.text != current.text || $0.rawText != current.rawText
        }
    }

    /// The meeting's exported note, else its transcript in the bundle.
    func meetingNote(_ id: UUID) async throws -> URL {
        guard let root = meetingRoot else { throw HistoryFailure(message: "Meeting files are unavailable.") }
        let status = try await Task.detached(priority: .userInitiated) { try MeetingControl.inspect(id: id, root: root) }.value
        guard let path = status.vaultPath ?? status.transcriptPath else {
            throw HistoryFailure(message: "This meeting has no saved note.")
        }
        return URL(fileURLWithPath: path)
    }

    var legacyDirectoryURL: URL { store.fileURL.deletingLastPathComponent() }

    func refresh(debounce: Bool = false) {
        cursors = [nil]
        load(debounce: debounce)
        if let selectedID, selected == nil { select(selectedID) }
    }

    func nextPage() {
        guard !isLoading, hasNextPage, let cursor = rows.last?.cursor else { return }
        cursors.append(cursor)
        load()
    }

    func previousPage() {
        guard !isLoading, cursors.count > 1 else { return }
        cursors.removeLast()
        load()
    }

    func clearSelection() {
        detailTask?.cancel()
        detailGeneration += 1
        selectedID = nil
        selected = nil
        selectedAudio = nil
        selectedVersions = []
        showDiff = false
    }

    func select(_ id: String?) {
        guard let id else { clearSelection(); return }
        detailTask?.cancel()
        detailGeneration += 1
        let version = detailGeneration
        selectedID = id
        selected = nil
        selectedAudio = nil
        selectedVersions = []
        showDiff = false
        error = nil
        let store = store
        detailTask = Task {
            do {
                let loaded = try await Task.detached(priority: .userInitiated) {
                    (try store.get(id), try store.audio(for: id), try store.versions(for: id))
                }.value
                guard !Task.isCancelled, version == detailGeneration else { return }
                guard let record = loaded.0 else { throw HistoryFailure(message: "Transcript is no longer available.") }
                selectedAudio = loaded.1
                selectedVersions = loaded.2
                selected = record
            } catch {
                guard !Task.isCancelled, version == detailGeneration else { return }
                self.error = "Could not load transcript: \(error.localizedDescription)"
            }
        }
    }

    @discardableResult
    func retranscribeSelected(with option: RetranscribeOption) -> Task<Void, Never>? {
        guard !isRetranscribing, let record = selected, let retranscribe else { return nil }
        if case .engine = option, selectedAudio == nil {
            error = "Original audio is no longer available for this transcript."
            return nil
        }
        isRetranscribing = true
        error = nil
        let recordID = record.id
        let audio = selectedAudio
        let store = store
        return Task {
            do {
                let result = try await retranscribe(record, audio, option)
                let updated = try await Task.detached(priority: .userInitiated) {
                    _ = try store.recordRetranscription(
                        transcriptID: recordID,
                        model: result.model,
                        text: result.text,
                        rawText: result.rawText,
                        asrMS: result.asrMS
                    )
                    return (try store.get(recordID), try store.versions(for: recordID))
                }.value
                if selectedID == recordID {
                    selected = updated.0
                    selectedVersions = updated.1
                }
                isRetranscribing = false
                NotificationCenter.default.post(name: .transcriptHistoryChanged, object: nil)
            } catch {
                self.error = "Could not retranscribe: \(error.localizedDescription)"
                isRetranscribing = false
            }
        }
    }

    @discardableResult
    func restoreVersion(_ versionID: Int64? = nil) -> Task<Void, Never>? {
        guard !isRetranscribing, let record = selected else { return nil }
        let recordID = record.id
        let store = store
        error = nil
        return Task {
            do {
                let updated = try await Task.detached(priority: .userInitiated) {
                    let restored = try store.restoreVersion(transcriptID: recordID, versionID: versionID)
                    let versions = try store.versions(for: recordID)
                    return (restored, versions)
                }.value
                if selectedID == recordID {
                    selected = updated.0
                    selectedVersions = updated.1
                }
                NotificationCenter.default.post(name: .transcriptHistoryChanged, object: nil)
            } catch {
                self.error = "Could not restore version: \(error.localizedDescription)"
            }
        }
    }

    private func load(debounce: Bool = false) {
        pageTask?.cancel()
        generation += 1
        let version = generation
        let query = query
        let cursor = cursors.last ?? nil
        let store = store
        isLoading = true
        error = nil
        pageTask = Task {
            do {
                if debounce { try await Task.sleep(for: .milliseconds(180)) }
                let result = try await Task.detached(priority: .userInitiated) {
                    return (try store.page(query: query, before: cursor), try store.legacyFragmentCount())
                }.value
                guard !Task.isCancelled, version == generation else { return }
                rows = result.0
                hasPreviousPage = cursors.count > 1
                hasNextPage = rows.count == 50
                hasLegacyArchive = result.1 > 0
                isLoading = false
            } catch is CancellationError {
                // A newer query owns loading state.
            } catch {
                guard !Task.isCancelled, version == generation else { return }
                self.error = "Could not load history: \(error.localizedDescription)"
                isLoading = false
            }
        }
    }
}
