import AppKit
import AVFoundation
@testable import Koett
import SwiftUI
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
