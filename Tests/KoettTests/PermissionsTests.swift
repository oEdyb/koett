import AppKit
import AVFoundation
@testable import Koett
import SwiftUI
import Synchronization
import XCTest

@MainActor
final class PermissionsTests: XCTestCase {
    func testMicrophoneRowFollowsTheSystemStatus() {
        XCTAssertEqual(PermissionRow.make(.microphone, microphone: .notDetermined).action, .allow)
        XCTAssertEqual(PermissionRow.make(.microphone, microphone: .denied).action, .openSettings)
        XCTAssertEqual(PermissionRow.make(.microphone, microphone: .restricted).action, .openSettings)
        let allowed = PermissionRow.make(.microphone, microphone: .authorized)
        XCTAssertTrue(allowed.allowed)
        XCTAssertNil(allowed.action)
    }

    func testFirstClickPromptsAndLaterClicksOpenTheExactPane() {
        XCTAssertEqual(PermissionRow.make(.accessibility, granted: false, asked: false).action, .allow)
        XCTAssertEqual(PermissionRow.make(.accessibility, granted: false, asked: true).action, .openSettings)
        XCTAssertNil(PermissionRow.make(.accessibility, granted: true, asked: true).action)
    }

    func testOnlyScreenRecordingOffersRelaunchAndOnlyAfterAsking() {
        XCTAssertFalse(PermissionRow.make(.screenRecording, granted: false, asked: false).offersRelaunch)
        XCTAssertTrue(PermissionRow.make(.screenRecording, granted: false, asked: true).offersRelaunch)
        XCTAssertFalse(PermissionRow.make(.screenRecording, granted: true, asked: true).offersRelaunch)
        XCTAssertFalse(PermissionRow.make(.accessibility, granted: false, asked: true).offersRelaunch)
    }

    func testSettingsLinksOpenTheExactPrivacyPanes() {
        XCTAssertEqual(
            PermissionKind.allCases.map(\.settingsURL.absoluteString),
            [
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone",
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
                "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
                "x-apple.systempreferences:com.apple.preference.security?Privacy_AudioCapture",
            ]
        )
        XCTAssertEqual(PermissionKind.allCases.filter(\.isRequired), [.microphone, .accessibility])
    }

    func testSetupNamesThePermissionItIsWaitingFor() {
        XCTAssertEqual(SetupStatus.waitingForPermission("Accessibility").menuTitle, "Waiting for Accessibility Access")
    }

    func testAskedStateIsRememberedPerPermission() throws {
        let name = "koett-permissions-\(UUID())"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        addTeardownBlock { UserDefaults(suiteName: name)?.removePersistentDomain(forName: name) }
        let center = PermissionCenter(defaults: defaults)
        XCTAssertFalse(center.asked(.screenRecording))
        defaults.set(true, forKey: PermissionKind.screenRecording.askedDefaultsKey)
        XCTAssertTrue(center.asked(.screenRecording))
        XCTAssertFalse(center.asked(.accessibility))
    }

    @MainActor private final class Grants {
        var values: Set<PermissionKind>
        init(_ values: Set<PermissionKind>) { self.values = values }
    }

    func testRefreshReportsOnlyNewlyGrantedPermissions() {
        let granted = Grants([.microphone])
        let center = PermissionCenter(granted: { granted.values.contains($0) })
        let model = PermissionsModel(center: center)
        XCTAssertFalse(model.refresh())
        granted.values.insert(.accessibility)
        XCTAssertTrue(model.refresh())
        XCTAssertFalse(model.refresh())
        granted.values.remove(.accessibility)
        XCTAssertFalse(model.refresh())
    }

    func testDoneRechecksRequiredGrantsAndIgnoresOptionalOnes() {
        let granted = Grants([.microphone, .accessibility])
        let model = PermissionsModel(center: PermissionCenter(granted: { granted.values.contains($0) }))
        var closed = false
        model.setupStatus = .downloading(model: "Example", percent: 73)
        model.finishSetup { closed = true }
        XCTAssertFalse(closed)
        model.setupStatus = .ready
        model.setupFailure = "Setup failed"
        model.finishSetup { closed = true }
        XCTAssertFalse(closed)
        model.setupFailure = nil
        // Access can change between the last timer tick and pressing Return.
        granted.values.remove(.accessibility)
        model.finishSetup { closed = true }
        XCTAssertFalse(closed)
        XCTAssertEqual(model.setupMessage, "Dictation needs Accessibility.")
        granted.values = [.accessibility]
        model.finishSetup { closed = true }
        XCTAssertFalse(closed)
        XCTAssertEqual(model.setupMessage, "Dictation needs Microphone.")
        granted.values.insert(.microphone)
        model.finishSetup { closed = true }
        XCTAssertTrue(closed)
        XCTAssertTrue(model.missingRequired.isEmpty)
    }

    func testCancelAndLateGrantDoNotCompleteAnotherRequest() {
        let granted = Grants([])
        let model = PermissionsModel(center: PermissionCenter(granted: { granted.values.contains($0) }))
        model.beginRequest(.microphone)
        model.beginRequest(.screenRecording)
        granted.values.insert(.microphone)
        model.returnedFromPrompt(for: .microphone)
        XCTAssertEqual(model.pendingRequest, .screenRecording)
        model.refresh()
        XCTAssertEqual(model.pendingRequest, .screenRecording)
        // The user returned without granting Screen Recording or quitting Settings.
        model.returnedFromPrompt()
        XCTAssertNil(model.pendingRequest)
        XCTAssertEqual(model.missingRequired, [.accessibility])
        granted.values.insert(.screenRecording)
        model.refresh()
        XCTAssertNil(model.pendingRequest)
    }

    func testAutomaticReturnRequiresAnOutstandingRequestAndKoettAlreadyActive() {
        let model = PermissionsModel(center: PermissionCenter(granted: { _ in false }))
        XCTAssertFalse(model.shouldRestoreFocus(appActive: true, hasKeyWindow: false))
        model.beginRequest(.accessibility)
        XCTAssertFalse(model.shouldRestoreFocus(appActive: false, hasKeyWindow: false))
        XCTAssertFalse(model.shouldRestoreFocus(appActive: true, hasKeyWindow: true))
        XCTAssertTrue(model.shouldRestoreFocus(appActive: true, hasKeyWindow: false))
        model.returnedFromPrompt()
        XCTAssertFalse(model.shouldRestoreFocus(appActive: true, hasKeyWindow: false))
    }

    func testReopenPrioritizesIncompleteOrVisibleSetupOverHistory() {
        for visible in [true, false] {
            XCTAssertEqual(PermissionOnboarding.reopenTarget(
                requiredGranted: false, permissionsVisible: visible, otherWindowsVisible: true
            ), .permissions)
        }
        XCTAssertEqual(PermissionOnboarding.reopenTarget(
            requiredGranted: true, permissionsVisible: true, otherWindowsVisible: true
        ), .permissions)
        XCTAssertEqual(PermissionOnboarding.reopenTarget(
            requiredGranted: true, permissionsVisible: false, otherWindowsVisible: true
        ), .otherWindows)
        XCTAssertEqual(PermissionOnboarding.reopenTarget(
            requiredGranted: true, permissionsVisible: false, otherWindowsVisible: false
        ), .menu)
    }

    func testOnboardingReopensOnceAfterPermissionsRelaunch() throws {
        let name = "koett-onboarding-\(UUID())"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        addTeardownBlock { UserDefaults(suiteName: name)?.removePersistentDomain(forName: name) }

        XCTAssertTrue(PermissionOnboarding.shouldShowOnLaunch(
            defaults: defaults,
            allGranted: false,
            requiredGranted: true
        ))
        XCTAssertFalse(PermissionOnboarding.shouldShowOnLaunch(
            defaults: defaults,
            allGranted: false,
            requiredGranted: true
        ))

        defaults.set(true, forKey: PermissionOnboarding.reopenAfterRelaunchKey)
        XCTAssertTrue(PermissionOnboarding.shouldShowOnLaunch(
            defaults: defaults,
            allGranted: true,
            requiredGranted: true
        ))
        XCTAssertFalse(PermissionOnboarding.shouldShowOnLaunch(
            defaults: defaults,
            allGranted: true,
            requiredGranted: true
        ))
    }

    func testPostponedDownloadResumesEvenWithAllGrants() throws {
        let name = "koett-postponed-\(UUID())"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        defaults.set(true, forKey: PermissionOnboarding.onboardedKey)
        defaults.set(true, forKey: PermissionOnboarding.postponedKey)
        for _ in 0..<2 {
            XCTAssertTrue(PermissionOnboarding.shouldShowOnLaunch(
                defaults: defaults, allGranted: true, requiredGranted: true
            ))
        }
        defaults.set(false, forKey: PermissionOnboarding.postponedKey)
        XCTAssertFalse(PermissionOnboarding.shouldShowOnLaunch(
            defaults: defaults, allGranted: true, requiredGranted: true
        ))
    }

    func testTerminationMarksReopenOnlyWhenWaitingForScreenRecording() {
        XCTAssertTrue(PermissionOnboarding.shouldReopenAfterTermination(
            windowVisible: true,
            screenRecordingAsked: true,
            screenRecordingGranted: false
        ))
        XCTAssertFalse(PermissionOnboarding.shouldReopenAfterTermination(
            windowVisible: false,
            screenRecordingAsked: true,
            screenRecordingGranted: false
        ))
        XCTAssertFalse(PermissionOnboarding.shouldReopenAfterTermination(
            windowVisible: true,
            screenRecordingAsked: false,
            screenRecordingGranted: false
        ))
        XCTAssertFalse(PermissionOnboarding.shouldReopenAfterTermination(
            windowVisible: true,
            screenRecordingAsked: true,
            screenRecordingGranted: true
        ))
    }

    func testDetectsTranslocatedVolumeAndDownloadsBundleLocations() {
        let home = URL(fileURLWithPath: "/Users/tester", isDirectory: true)

        let translocatedPath = "/private/var/folders/ab/cd/T/AppTranslocation/1234-5678/d/Koett.app"
        let translocated = PermissionDiagnostics.detectBundleLocation(
            bundleURL: URL(fileURLWithPath: translocatedPath),
            homeURL: home
        )
        XCTAssertEqual(translocated, .translocated(path: translocatedPath))
        XCTAssertTrue(translocated?.message.contains("/Applications") == true)
        XCTAssertEqual(translocated?.revealURLs, [URL(fileURLWithPath: translocatedPath)])

        let volumePath = "/Volumes/Koett 0.4/Koett.app"
        XCTAssertEqual(
            PermissionDiagnostics.detectBundleLocation(
                bundleURL: URL(fileURLWithPath: volumePath),
                homeURL: home
            ),
            .translocated(path: volumePath)
        )

        let downloadsPath = "/Users/tester/Downloads/Koett.app"
        XCTAssertEqual(
            PermissionDiagnostics.detectBundleLocation(
                bundleURL: URL(fileURLWithPath: downloadsPath),
                homeURL: home
            ),
            .translocated(path: downloadsPath)
        )

        let nestedDownloadsPath = "/Users/tester/Downloads/Releases/Koett.app"
        XCTAssertEqual(
            PermissionDiagnostics.detectBundleLocation(
                bundleURL: URL(fileURLWithPath: nestedDownloadsPath),
                homeURL: home
            ),
            .translocated(path: nestedDownloadsPath)
        )

        XCTAssertNil(PermissionDiagnostics.detectBundleLocation(
            bundleURL: URL(fileURLWithPath: "/Applications/Koett.app"),
            homeURL: home
        ))
        XCTAssertNil(PermissionDiagnostics.detectBundleLocation(
            bundleURL: URL(fileURLWithPath: "/Users/tester/Downloads2/Koett.app"),
            homeURL: home
        ))
    }

    func testDetectsDuplicateAppBundlesIgnoringSelfSymlinkAndMissingCopies() throws {
        let root = FileManager.default.temporaryDirectory
            .appendingPathComponent("koett-perm-dups-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: root) }

        let appsDir = root.appendingPathComponent("Applications", isDirectory: true)
        let downloadsDir = root.appendingPathComponent("Downloads", isDirectory: true)
        let archiveDir = root.appendingPathComponent("Archive", isDirectory: true)
        let homeDir = root.appendingPathComponent("OtherHome", isDirectory: true)
        for dir in [appsDir, downloadsDir, archiveDir, homeDir] {
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        }

        let runningApp = appsDir.appendingPathComponent("Koett.app", isDirectory: true)
        let downloadsCopy = downloadsDir.appendingPathComponent("Koett.app", isDirectory: true)
        let archiveCopy = archiveDir.appendingPathComponent("Koett-old.app", isDirectory: true)
        let missingCopy = root.appendingPathComponent("Missing/Koett.app", isDirectory: true)
        let nonAppFile = downloadsDir.appendingPathComponent("Koett.txt")
        let symlinkToSelf = root.appendingPathComponent("Koett-link.app")

        try FileManager.default.createDirectory(at: runningApp, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: downloadsCopy, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: archiveCopy, withIntermediateDirectories: true)
        try Data("note".utf8).write(to: nonAppFile)
        try FileManager.default.createSymbolicLink(at: symlinkToSelf, withDestinationURL: runningApp)

        let candidates = [runningApp, symlinkToSelf, downloadsCopy, archiveCopy, missingCopy, nonAppFile]
        let center = PermissionCenter(
            granted: { _ in false },
            bundleURL: runningApp,
            homeURL: homeDir,
            bundleIdentifier: "com.koett.test",
            installedAppURLs: { _ in candidates }
        )
        let expectedPaths = [
            PermissionDiagnostics.normalizedPath(archiveCopy),
            PermissionDiagnostics.normalizedPath(downloadsCopy),
        ].sorted()

        XCTAssertEqual(center.environmentIssues, [.duplicateApps(paths: expectedPaths)])

        let model = PermissionsModel(center: center)
        XCTAssertEqual(model.environmentIssues, [.duplicateApps(paths: expectedPaths)])

        try FileManager.default.removeItem(at: downloadsCopy)
        try FileManager.default.removeItem(at: archiveCopy)
        model.refresh()
        XCTAssertTrue(model.environmentIssues.isEmpty)
    }

    func testStaleDetectionOnReturnWithoutGrantAndAfterGraceWindow() throws {
        let name = "koett-stale-\(UUID())"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        addTeardownBlock { UserDefaults(suiteName: name)?.removePersistentDomain(forName: name) }

        let granted = Grants([])
        var currentTime = Date(timeIntervalSinceReferenceDate: 1_000)
        let center = PermissionCenter(
            defaults: defaults,
            granted: { granted.values.contains($0) },
            bundleIdentifier: "com.koett.test",
            installedAppURLs: { _ in [] },
            now: { currentTime },
            staleThreshold: 4.0,
            openURL: { _ in },
            requestSystemPrompt: { _, _ in }
        )
        let model = PermissionsModel(center: center)

        XCTAssertFalse(center.row(.accessibility).isStale)
        model.perform(.allow, for: .accessibility)
        XCTAssertFalse(center.row(.accessibility).isStale)

        currentTime = Date(timeIntervalSinceReferenceDate: 1_003.9)
        model.refresh()
        XCTAssertFalse(center.row(.accessibility).isStale)

        currentTime = Date(timeIntervalSinceReferenceDate: 1_004.0)
        model.refresh()
        XCTAssertTrue(center.row(.accessibility).isStale)

        // Returning from a prompt/Settings without granting marks stale immediately.
        model.perform(.allow, for: .screenRecording)
        XCTAssertFalse(center.row(.screenRecording).isStale)
        currentTime = Date(timeIntervalSinceReferenceDate: 1_004.5)
        model.returnedFromPrompt()
        XCTAssertTrue(center.row(.screenRecording).isStale)

        // Granting clears stale state.
        granted.values.insert(.screenRecording)
        model.refresh()
        XCTAssertTrue(center.row(.screenRecording).allowed)
        XCTAssertFalse(center.row(.screenRecording).isStale)
    }

    func testStaleDetectionWhenAllowedButCapabilityFails() async {
        var works = false
        let center = PermissionCenter(
            capabilityProbe: { _ in works },
            granted: { _ in true },
            installedAppURLs: { _ in [] }
        )
        XCTAssertFalse(center.row(.accessibility).isStale)

        await center.checkCapabilities([.accessibility])
        XCTAssertTrue(center.row(.accessibility).allowed)
        XCTAssertEqual(center.row(.accessibility).capability, false)
        XCTAssertTrue(center.row(.accessibility).isStale)

        works = true
        await center.checkCapabilities([.accessibility])
        XCTAssertEqual(center.row(.accessibility).capability, true)
        XCTAssertFalse(center.row(.accessibility).isStale)
    }

    func testResetAndPromptInvokesTCCResetClearsDefaultsAndRepromptsAllKinds() async throws {
        XCTAssertEqual(
            PermissionKind.allCases.map(\.tccService),
            ["Microphone", "Accessibility", "ScreenCapture", "AudioCapture"]
        )
        XCTAssertFalse(PermissionCenter.defaultResetTCC(kind: .accessibility, bundleIdentifier: ""))

        let name = "koett-reset-\(UUID())"
        let defaults = try XCTUnwrap(RecordingDefaults(suiteName: name))
        addTeardownBlock { UserDefaults(suiteName: name)?.removePersistentDomain(forName: name) }

        var currentTime = Date(timeIntervalSinceReferenceDate: 2_000)
        var resetCalls: [(PermissionKind, String, String)] = []
        var promptedKinds: [PermissionKind] = []
        var openedURLs: [URL] = []
        let granted = Grants([.microphone, .accessibility, .screenRecording, .systemAudio])

        let center = PermissionCenter(
            defaults: defaults,
            capabilityProbe: { _ in false },
            granted: { granted.values.contains($0) },
            bundleIdentifier: "com.koett.test",
            installedAppURLs: { _ in [] },
            now: { currentTime },
            staleThreshold: 4.0,
            resetTCC: { kind, bundleID in
                resetCalls.append((kind, kind.tccService, bundleID))
                return true
            },
            openURL: { openedURLs.append($0) },
            requestSystemPrompt: { kind, _ in promptedKinds.append(kind) }
        )

        for kind in PermissionKind.allCases {
            // Seed asked + failed capability + verified key (for systemAudio).
            defaults.set(true, forKey: kind.askedDefaultsKey)
            if kind == .systemAudio {
                defaults.set(true, forKey: PermissionKind.systemAudioVerifiedKey)
            }
            await center.checkCapabilities([kind])
            XCTAssertEqual(center.row(kind).capability, false)
            XCTAssertTrue(center.row(kind).isStale)

            // Simulate revoked/missing grant right before reset.
            granted.values.remove(kind)
            center.markReturnedWithoutGrant(for: kind)
            XCTAssertTrue(center.row(kind).isStale)

            defaults.removedKeys.withLock { $0.removeAll() }
            resetCalls.removeAll()
            promptedKinds.removeAll()
            openedURLs.removeAll()
            currentTime = currentTime.addingTimeInterval(10)

            center.perform(.resetAndPrompt, for: kind)

            XCTAssertEqual(resetCalls.count, 1)
            XCTAssertEqual(resetCalls.first?.0, kind)
            XCTAssertEqual(resetCalls.first?.1, kind.tccService)
            XCTAssertEqual(resetCalls.first?.2, "com.koett.test")

            let removed = defaults.removedKeys.withLock { $0 }
            XCTAssertTrue(removed.contains(kind.askedDefaultsKey))
            if kind == .systemAudio {
                XCTAssertTrue(removed.contains(PermissionKind.systemAudioVerifiedKey))
                XCTAssertFalse(defaults.bool(forKey: PermissionKind.systemAudioVerifiedKey))
            }

            XCTAssertEqual(promptedKinds, [kind])
            if kind == .microphone {
                XCTAssertTrue(openedURLs.isEmpty)
            } else {
                XCTAssertEqual(openedURLs, [kind.settingsURL])
            }
            XCTAssertNil(center.row(kind).capability)
            XCTAssertFalse(center.row(kind).isStale)
        }
    }

    /// Writes the window in each state when KOETT_PERMISSIONS_SNAPSHOT_DIR is set.
    func testRenderPermissionStates() throws {
        guard let directory = ProcessInfo.processInfo.environment["KOETT_PERMISSIONS_SNAPSHOT_DIR"] else {
            throw XCTSkip("Set KOETT_PERMISSIONS_SNAPSHOT_DIR to render the permissions window.")
        }
        let folder = URL(fileURLWithPath: directory, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let states: [(String, [PermissionRow])] = [
            ("first-launch", [
                .make(.microphone, microphone: .notDetermined),
                .make(.accessibility),
                .make(.screenRecording),
                .make(.systemAudio),
            ]),
            ("screen-needs-relaunch", [
                .make(.microphone, microphone: .authorized),
                .make(.accessibility, granted: true),
                .make(.screenRecording, granted: false, asked: true),
                .make(.systemAudio),
            ]),
            ("all-allowed", [
                .make(.microphone, microphone: .authorized),
                .make(.accessibility, granted: true),
                .make(.screenRecording, granted: true),
                .make(.systemAudio, granted: true),
            ]),
        ]
        for (appearanceName, appearance) in [("dark", NSAppearance.Name.darkAqua), ("light", .aqua)] {
            for (name, rows) in states {
                let model = PermissionsModel(center: PermissionCenter())
                model.rows = rows
                if name == "screen-needs-relaunch" { model.setupFailure = "Model setup failed" }
                if name == "all-allowed" {
                    model.setupStatus = .ready
                    model.firstDictation = { SetupStatus.firstDictation(shortcut: "Either Option", hold: false) }
                }
                let view = NSHostingView(rootView: PermissionsView(model: model, close: {}).background(Color(nsColor: .windowBackgroundColor)))
                view.appearance = NSAppearance(named: appearance)
                view.frame = NSRect(origin: .zero, size: view.fittingSize)
                view.layoutSubtreeIfNeeded()
                let rep = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
                view.cacheDisplay(in: view.bounds, to: rep)
                let png = try XCTUnwrap(rep.representation(using: .png, properties: [:]))
                try png.write(to: folder.appendingPathComponent("\(name)-\(appearanceName).png"))
            }
        }
    }
}

private final class RecordingDefaults: UserDefaults {
    let removedKeys = Mutex<[String]>([])

    override func removeObject(forKey defaultName: String) {
        removedKeys.withLock { $0.append(defaultName) }
        super.removeObject(forKey: defaultName)
    }
}
