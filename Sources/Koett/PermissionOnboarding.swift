import AppKit

enum PermissionOnboarding {
    static let onboardedKey = "permissionsOnboarded"
    static let reopenAfterRelaunchKey = "reopenPermissionsAfterRelaunch"

    /// First launch lists every permission once; a relaunch triggered while
    /// granting permissions reopens the window once; any later launch opens
    /// the window only while a required permission is missing.
    static func shouldShowOnLaunch(
        defaults: UserDefaults,
        allGranted: Bool,
        requiredGranted: Bool
    ) -> Bool {
        let reopenAfterRelaunch = defaults.bool(forKey: reopenAfterRelaunchKey)
        if reopenAfterRelaunch {
            defaults.removeObject(forKey: reopenAfterRelaunchKey)
        }
        var showOnFirstLaunch = false
        if !defaults.bool(forKey: onboardedKey) {
            defaults.set(true, forKey: onboardedKey)
            showOnFirstLaunch = !allGranted
        }
        return reopenAfterRelaunch || showOnFirstLaunch || !requiredGranted
    }

    /// Reopen the permissions window after macOS terminates and relaunches
    /// Koett (for example via System Settings' "Quit & Reopen" for Screen
    /// Recording) while the permissions window was still open.
    static func shouldReopenAfterTermination(
        windowVisible: Bool,
        screenRecordingAsked: Bool,
        screenRecordingGranted: Bool
    ) -> Bool {
        windowVisible && screenRecordingAsked && !screenRecordingGranted
    }
}

extension KoettController {
    static let permissionsOnboardedKey = PermissionOnboarding.onboardedKey

    func makePermissionsWindow() -> PermissionsWindowController {
        let model = PermissionsModel(center: PermissionCenter())
        model.onRelaunch = { [weak self] in self?.relaunchForPermissions() }
        return PermissionsWindowController(model: model)
    }

    @objc func showPermissions() {
        permissionsWindow.show()
    }

    /// First launch lists every permission once; any later launch opens the
    /// window only while a required one is missing (or after a permissions
    /// relaunch), and setup continues by itself as soon as both are allowed.
    func waitForPermissions() async {
        let center = permissionsWindow.model.center
        if PermissionOnboarding.shouldShowOnLaunch(
            defaults: UserDefaults.standard,
            allGranted: center.allGranted,
            requiredGranted: center.requiredGranted
        ) {
            showPermissions()
        }
        guard !center.requiredGranted else { return }
        while let missing = PermissionKind.allCases.first(where: { $0.isRequired && !center.isGranted($0) }) {
            setSetupStatus(.waitingForPermission(missing.title), showOverlay: false)
            try? await Task.sleep(for: .milliseconds(500))
        }
        permissionsWindow.model.refresh()
    }

    /// Screen Recording usually applies only to a new process.
    func relaunchForPermissions() {
        guard !isRelaunching, state == .ready || state == .loading,
              prepareTermination() == .terminateNow else { return }
        UserDefaults.standard.set(true, forKey: PermissionOnboarding.reopenAfterRelaunchKey)
        isRelaunching = true
        rebuildMenu()
        relaunch(with: speechEngine)
    }

    func notePermissionsBeforeTermination() {
        let center = permissionsWindow.model.center
        if PermissionOnboarding.shouldReopenAfterTermination(
            windowVisible: permissionsWindow.isVisible,
            screenRecordingAsked: center.asked(.screenRecording),
            screenRecordingGranted: center.isGranted(.screenRecording)
        ) {
            UserDefaults.standard.set(true, forKey: PermissionOnboarding.reopenAfterRelaunchKey)
        }
    }

    /// Reopening Koett from Applications or Spotlight brings any visible
    /// window back to the front, or opens the menu bar menu when none is open.
    func handleReopen() {
        var surfacedWindow = false
        if permissionsWindow.isVisible {
            permissionsWindow.bringToFrontIfVisible()
            surfacedWindow = true
        }
        let otherVisibleWindows: [NSWindow] = [
            historyWindow?.window,
            dictionaryWindow?.window,
            soundSettings?.window,
            (microphonePreview as? NSWindowController)?.window,
        ].compactMap { window in
            guard let window, window.isVisible else { return nil }
            return window
        }
        if !otherVisibleWindows.isEmpty {
            NSApp.activate(ignoringOtherApps: true)
            for window in otherVisibleWindows {
                window.makeKeyAndOrderFront(nil)
            }
            surfacedWindow = true
        }
        if surfacedWindow { return }
        if !permissionsWindow.model.center.requiredGranted {
            showPermissions()
            return
        }
        statusItem?.button?.performClick(nil)
    }
}
