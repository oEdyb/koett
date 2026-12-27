import AppKit
import AVFoundation

/// Environment problems that commonly cause macOS TCC permissions to fail or
/// silently break after updates.
enum PermissionEnvironmentIssue: Equatable, Sendable, Identifiable {
    case translocated(path: String)
    case duplicateApps(paths: [String])

    var id: String {
        switch self {
        case .translocated(let path): "translocated:\(path)"
        case .duplicateApps(let paths): "duplicateApps:\(paths.joined(separator: "|"))"
        }
    }

    var title: String {
        switch self {
        case .translocated: "Move Koett to Applications"
        case .duplicateApps: "Multiple copies of Koett found"
        }
    }

    var message: String {
        switch self {
        case .translocated(let path):
            return "Koett is running from \(path). Move Koett.app into /Applications so macOS permissions stick."
        case .duplicateApps(let paths):
            return "Other copies of Koett can conflict with macOS permissions: \(paths.joined(separator: ", ")). Remove older copies and relaunch."
        }
    }

    var revealURLs: [URL] {
        switch self {
        case .translocated(let path):
            return [URL(fileURLWithPath: path)]
        case .duplicateApps(let paths):
            return paths.map { URL(fileURLWithPath: $0) }
        }
    }
}

/// Preflight environment checks for macOS privacy permissions.
enum PermissionDiagnostics {
    static func detectBundleLocation(bundleURL: URL, homeURL: URL) -> PermissionEnvironmentIssue? {
        let rawPath = trimTrailingSlash(bundleURL.standardizedFileURL.path)
        let resolvedPath = normalizedPath(bundleURL)
        let rawDownloads = trimTrailingSlash(
            homeURL.appendingPathComponent("Downloads", isDirectory: true).standardizedFileURL.path
        )
        let resolvedDownloads = normalizedPath(
            homeURL.appendingPathComponent("Downloads", isDirectory: true)
        )

        let isTranslocated = rawPath.contains("/AppTranslocation/") || resolvedPath.contains("/AppTranslocation/")
        let isMountedVolume = rawPath.hasPrefix("/Volumes/") || resolvedPath.hasPrefix("/Volumes/")
        let isInDownloads = isPath(rawPath, inside: rawDownloads) || isPath(resolvedPath, inside: resolvedDownloads)

        guard isTranslocated || isMountedVolume || isInDownloads else { return nil }
        return .translocated(path: rawPath)
    }

    static func detectDuplicateApps(
        bundleURL: URL,
        bundleIdentifier: String?,
        installedAppURLs: (String) -> [URL],
        fileExists: (String) -> Bool = { FileManager.default.fileExists(atPath: $0) }
    ) -> PermissionEnvironmentIssue? {
        guard let bundleIdentifier, !bundleIdentifier.isEmpty else { return nil }
        let currentPath = normalizedPath(bundleURL)
        var duplicates = Set<String>()
        for url in installedAppURLs(bundleIdentifier) {
            let candidatePath = normalizedPath(url)
            guard candidatePath != currentPath else { continue }
            guard URL(fileURLWithPath: candidatePath).pathExtension.lowercased() == "app" else { continue }
            guard fileExists(candidatePath) else { continue }
            duplicates.insert(candidatePath)
        }
        guard !duplicates.isEmpty else { return nil }
        return .duplicateApps(paths: duplicates.sorted())
    }

    static func diagnose(
        bundleURL: URL,
        homeURL: URL,
        bundleIdentifier: String?,
        installedAppURLs: (String) -> [URL],
        fileExists: (String) -> Bool = { FileManager.default.fileExists(atPath: $0) }
    ) -> [PermissionEnvironmentIssue] {
        var issues: [PermissionEnvironmentIssue] = []
        if let locationIssue = detectBundleLocation(bundleURL: bundleURL, homeURL: homeURL) {
            issues.append(locationIssue)
        }
        if let duplicateIssue = detectDuplicateApps(
            bundleURL: bundleURL,
            bundleIdentifier: bundleIdentifier,
            installedAppURLs: installedAppURLs,
            fileExists: fileExists
        ) {
            issues.append(duplicateIssue)
        }
        return issues
    }

    static func normalizedPath(_ url: URL) -> String {
        trimTrailingSlash(url.standardizedFileURL.resolvingSymlinksInPath().path)
    }

    private static func trimTrailingSlash(_ path: String) -> String {
        guard path.count > 1, path.hasSuffix("/") else { return path }
        return String(path.dropLast())
    }

    private static func isPath(_ path: String, inside directory: String) -> Bool {
        path == directory || path.hasPrefix(directory + "/")
    }
}

/// The macOS privacy permissions Koett uses. Input Monitoring is not listed:
/// the shortcut's event tap and the draw key's modifier monitors run on
/// Accessibility alone. macOS offers no status query for System Audio
/// Recording, so it counts as allowed once a live probe or meeting receives system sound.
enum PermissionKind: String, CaseIterable, Sendable {
    case microphone
    case accessibility
    case screenRecording
    case systemAudio

    static let systemAudioVerifiedKey = "systemAudioVerified"

    var title: String {
        switch self {
        case .microphone: "Microphone"
        case .accessibility: "Accessibility"
        case .screenRecording: "Screen Recording"
        case .systemAudio: "System Audio"
        }
    }

    var purpose: String {
        switch self {
        case .microphone: "To hear you"
        case .accessibility: "For shortcuts and pasting"
        case .screenRecording: "For drawing and pins"
        case .systemAudio: "For meetings"
        }
    }

    var symbol: String {
        switch self {
        case .microphone: "mic"
        case .accessibility: "keyboard"
        case .screenRecording: "rectangle.dashed"
        case .systemAudio: "speaker.wave.2"
        }
    }

    /// Dictation cannot start without these.
    var isRequired: Bool { self == .microphone || self == .accessibility }

    var settingsURL: URL {
        let pane = switch self {
        case .microphone: "Privacy_Microphone"
        case .accessibility: "Privacy_Accessibility"
        case .screenRecording: "Privacy_ScreenCapture"
        case .systemAudio: "Privacy_AudioCapture"
        }
        return URL(string: "x-apple.systempreferences:com.apple.preference.security?\(pane)")!
    }

    var tccService: String {
        switch self {
        case .microphone: "Microphone"
        case .accessibility: "Accessibility"
        case .screenRecording: "ScreenCapture"
        case .systemAudio: "AudioCapture"
        }
    }

    var askedDefaultsKey: String { "permissionAsked.\(rawValue)" }
    var askedAtDefaultsKey: String { "permissionAskedAt.\(rawValue)" }
}

/// What a row shows and what its primary action does.
struct PermissionRow: Equatable, Sendable {
    enum Action: Equatable, Sendable {
        /// Shows the system prompt (first time only).
        case allow
        /// Opens the exact System Settings pane.
        case openSettings
        /// Re-run an explicit capability check after a failed check.
        case check
        /// Reset a stale TCC entry for this permission and re-prompt.
        case resetAndPrompt
    }

    let kind: PermissionKind
    let allowed: Bool
    let action: Action?
    /// Screen Recording often applies only after Koett restarts.
    let offersRelaunch: Bool
    var capability: Bool? = nil
    var isStale: Bool = false

    /// Microphone status comes from AVFoundation; the others are a granted flag
    /// plus whether Koett has already shown the system prompt.
    static func make(
        _ kind: PermissionKind,
        microphone: AVAuthorizationStatus = .notDetermined,
        granted: Bool = false,
        asked: Bool = false,
        isStale: Bool = false
    ) -> PermissionRow {
        switch kind {
        case .microphone:
            switch microphone {
            case .authorized:
                return PermissionRow(kind: kind, allowed: true, action: nil, offersRelaunch: false, isStale: isStale)
            case .notDetermined:
                return PermissionRow(kind: kind, allowed: false, action: .allow, offersRelaunch: false, isStale: isStale)
            default:
                return PermissionRow(kind: kind, allowed: false, action: .openSettings, offersRelaunch: false, isStale: isStale)
            }
        case .accessibility, .screenRecording, .systemAudio:
            guard !granted else {
                return PermissionRow(kind: kind, allowed: true, action: nil, offersRelaunch: false, isStale: isStale)
            }
            return PermissionRow(
                kind: kind,
                allowed: false,
                action: asked ? .openSettings : .allow,
                offersRelaunch: kind == .screenRecording && asked,
                isStale: isStale
            )
        }
    }
}

/// System grants remain live. Actual capabilities are checked only after an
/// explicit user action; listing displays is not proof that capture works.
@MainActor
final class PermissionCenter {
    private let defaults: UserDefaults
    private var capabilities: [PermissionKind: Bool] = [:]
    private var askedAt: [PermissionKind: Date] = [:]
    private var returnedWithoutGrant: Set<PermissionKind> = []
    private let capabilityProbe: @MainActor (PermissionKind) async -> Bool
    private let grantOverride: (@MainActor (PermissionKind) -> Bool)?
    private let bundleURL: URL
    private let homeURL: URL
    private let bundleIdentifier: String?
    private let installedAppURLs: @MainActor (String) -> [URL]
    private let now: @MainActor () -> Date
    private let staleThreshold: TimeInterval
    private let resetTCC: @MainActor (PermissionKind, String) -> Bool
    private let openURL: @MainActor (URL) -> Void
    private let requestSystemPrompt: (@MainActor (PermissionKind, (@MainActor @Sendable () -> Void)?) -> Void)?

    init(
        defaults: UserDefaults = .standard,
        capabilityProbe: @escaping @MainActor (PermissionKind) async -> Bool = PermissionCapabilities.check,
        granted: (@MainActor (PermissionKind) -> Bool)? = nil,
        bundleURL: URL = Bundle.main.bundleURL,
        homeURL: URL = FileManager.default.homeDirectoryForCurrentUser,
        bundleIdentifier: String? = Bundle.main.bundleIdentifier,
        installedAppURLs: @escaping @MainActor (String) -> [URL] = {
            NSWorkspace.shared.urlsForApplications(withBundleIdentifier: $0)
        },
        now: @escaping @MainActor () -> Date = { Date() },
        staleThreshold: TimeInterval = 4.0,
        resetTCC: @escaping @MainActor (PermissionKind, String) -> Bool = PermissionCenter.defaultResetTCC,
        openURL: @escaping @MainActor (URL) -> Void = { _ = NSWorkspace.shared.open($0) },
        requestSystemPrompt: (@MainActor (PermissionKind, (@MainActor @Sendable () -> Void)?) -> Void)? = nil
    ) {
        self.defaults = defaults
        self.capabilityProbe = capabilityProbe
        self.grantOverride = granted
        self.bundleURL = bundleURL
        self.homeURL = homeURL
        self.bundleIdentifier = bundleIdentifier
        self.installedAppURLs = installedAppURLs
        self.now = now
        self.staleThreshold = staleThreshold
        self.resetTCC = resetTCC
        self.openURL = openURL
        self.requestSystemPrompt = requestSystemPrompt
    }

    static func defaultResetTCC(kind: PermissionKind, bundleIdentifier: String) -> Bool {
        guard !bundleIdentifier.isEmpty else { return false }
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/tccutil")
        process.arguments = ["reset", kind.tccService, bundleIdentifier]
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        do {
            try process.run()
            process.waitUntilExit()
            return process.terminationStatus == 0
        } catch {
            return false
        }
    }

    var environmentIssues: [PermissionEnvironmentIssue] {
        let candidates: [URL] = if let bundleIdentifier, !bundleIdentifier.isEmpty {
            installedAppURLs(bundleIdentifier)
        } else {
            []
        }
        return PermissionDiagnostics.diagnose(
            bundleURL: bundleURL,
            homeURL: homeURL,
            bundleIdentifier: bundleIdentifier,
            installedAppURLs: { _ in candidates }
        )
    }

    func asked(_ kind: PermissionKind) -> Bool {
        defaults.bool(forKey: kind.askedDefaultsKey)
    }

    func isGranted(_ kind: PermissionKind) -> Bool {
        if let grantOverride { return grantOverride(kind) }
        return switch kind {
        case .microphone: AVCaptureDevice.authorizationStatus(for: .audio) == .authorized
        case .accessibility: AXIsProcessTrusted()
        case .screenRecording: CGPreflightScreenCaptureAccess()
        case .systemAudio: defaults.bool(forKey: PermissionKind.systemAudioVerifiedKey)
        }
    }

    var requiredGranted: Bool {
        PermissionKind.allCases.filter(\.isRequired).allSatisfy(isGranted)
    }

    var allGranted: Bool { PermissionKind.allCases.allSatisfy(isGranted) }

    func markReturnedWithoutGrant(for kind: PermissionKind) {
        guard !isGranted(kind) else {
            returnedWithoutGrant.remove(kind)
            return
        }
        returnedWithoutGrant.insert(kind)
    }

    func isStale(_ kind: PermissionKind) -> Bool {
        if isGranted(kind) {
            return capabilities[kind] == false
        }
        guard asked(kind) else { return false }
        if returnedWithoutGrant.contains(kind) { return true }
        guard let askedDate = askedDate(for: kind) else { return false }
        return now().timeIntervalSince(askedDate) >= staleThreshold
    }

    func row(_ kind: PermissionKind) -> PermissionRow {
        let granted = isGranted(kind)
        if granted {
            returnedWithoutGrant.remove(kind)
        }
        var row = PermissionRow.make(
            kind,
            microphone: grantOverride == nil ? AVCaptureDevice.authorizationStatus(for: .audio)
                : (granted ? .authorized : .denied),
            granted: granted,
            asked: asked(kind)
        )
        row.capability = granted ? capabilities[kind] : nil
        row.isStale = isStale(kind)
        return row
    }

    func perform(
        _ action: PermissionRow.Action,
        for kind: PermissionKind,
        onPromptFinished: (@MainActor @Sendable () -> Void)? = nil
    ) {
        switch action {
        case .allow:
            recordAsked(for: kind)
            triggerSystemPrompt(for: kind, onPromptFinished: onPromptFinished)
        case .openSettings:
            recordAsked(for: kind)
            openURL(kind.settingsURL)
        case .check:
            break // PermissionsModel owns the async check.
        case .resetAndPrompt:
            _ = resetTCC(kind, bundleIdentifier ?? "")
            defaults.removeObject(forKey: kind.askedDefaultsKey)
            defaults.removeObject(forKey: kind.askedAtDefaultsKey)
            askedAt.removeValue(forKey: kind)
            returnedWithoutGrant.remove(kind)
            capabilities[kind] = nil
            if kind == .systemAudio {
                defaults.removeObject(forKey: PermissionKind.systemAudioVerifiedKey)
            }
            perform(.allow, for: kind, onPromptFinished: onPromptFinished)
            if kind != .microphone {
                openURL(kind.settingsURL)
            }
        }
    }

    private func recordAsked(for kind: PermissionKind) {
        let timestamp = now()
        defaults.set(true, forKey: kind.askedDefaultsKey)
        defaults.set(timestamp.timeIntervalSinceReferenceDate, forKey: kind.askedAtDefaultsKey)
        askedAt[kind] = timestamp
        returnedWithoutGrant.remove(kind)
    }

    private func askedDate(for kind: PermissionKind) -> Date? {
        if let date = askedAt[kind] { return date }
        guard let timestamp = defaults.object(forKey: kind.askedAtDefaultsKey) as? TimeInterval else {
            return nil
        }
        return Date(timeIntervalSinceReferenceDate: timestamp)
    }

    private func triggerSystemPrompt(
        for kind: PermissionKind,
        onPromptFinished: (@MainActor @Sendable () -> Void)?
    ) {
        if let requestSystemPrompt {
            requestSystemPrompt(kind, onPromptFinished)
            return
        }
        switch kind {
        case .microphone:
            AVCaptureDevice.requestAccess(for: .audio) { _ in
                Task { @MainActor in onPromptFinished?() }
            }
        case .accessibility:
            let options = ["AXTrustedCheckOptionPrompt": true] as CFDictionary
            _ = AXIsProcessTrustedWithOptions(options)
        case .screenRecording:
            // The system prompt offers Settings itself. Respect Cancel.
            _ = CGRequestScreenCaptureAccess()
        case .systemAudio:
            requestSystemAudio()
        }
    }

    /// macOS asks for System Audio Recording the first time a tap records, so
    /// a one-second silent tap shows the prompt; nothing it hears is kept.
    private func requestSystemAudio() {
        guard let source = try? MeetingSystemAudio() else {
            openURL(PermissionKind.systemAudio.settingsURL)
            return
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 1) { source.stop() }
    }

    /// Flags authorize attempting a check, but only the real API result marks it ready.
    /// Never request access from here: unavailable permissions retain their Allow/Settings action,
    /// except when explicitly probing `.systemAudio` (macOS has no preflight status API for it).
    func checkCapabilities(_ kinds: [PermissionKind] = PermissionKind.allCases) async {
        let explicitSystemAudio = kinds == [.systemAudio]
        for kind in kinds {
            let canProbe = isGranted(kind) || (kind == .systemAudio && explicitSystemAudio)
            guard canProbe else { capabilities[kind] = nil; continue }
            let result = await capabilityProbe(kind)
            if kind == .systemAudio && result {
                defaults.set(true, forKey: PermissionKind.systemAudioVerifiedKey)
            }
            capabilities[kind] = isGranted(kind) ? result : nil
        }
    }
}
