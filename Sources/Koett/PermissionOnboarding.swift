import AppKit

enum PermissionOnboarding {
    static let postponedKey = "permissionsSetupPostponed"
    static let onboardedKey = "permissionsOnboarded"
    static let reopenAfterRelaunchKey = "reopenPermissionsAfterRelaunch"

    enum ReopenTarget { case permissions, otherWindows, menu }

    static func reopenTarget(requiredGranted: Bool, permissionsVisible: Bool, otherWindowsVisible: Bool) -> ReopenTarget {
        if !requiredGranted || permissionsVisible { return .permissions }
        return otherWindowsVisible ? .otherWindows : .menu
    }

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
        return reopenAfterRelaunch || showOnFirstLaunch || !requiredGranted || defaults.bool(forKey: postponedKey)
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
        model.onRetry = { [weak self] in self?.retrySetup() }
        model.firstDictation = { [weak self] in
            guard let self else { return "Koett is ready." }
            return SetupStatus.firstDictation(
                shortcut: self.dictationShortcut.displayName, hold: self.recordingMode == .hold
            )
        }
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
        let restoring = UserDefaults.standard.bool(forKey: PermissionOnboarding.reopenAfterRelaunchKey)
            || permissionsWindow.postponed
        if PermissionOnboarding.shouldShowOnLaunch(
            defaults: UserDefaults.standard,
            allGranted: center.allGranted,
            requiredGranted: center.requiredGranted
        ) {
            permissionsWindow.show(activate: !restoring)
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
            screenRecordingAsked: permissionsWindow.model.pendingRequest == .screenRecording,
            screenRecordingGranted: center.isGranted(.screenRecording)
        ) {
            UserDefaults.standard.set(true, forKey: PermissionOnboarding.reopenAfterRelaunchKey)
        }
    }

    /// Explicit reopen always gives unfinished setup priority over History.
    func handleReopen() {
        let otherVisibleWindows: [NSWindow] = [
            historyWindow?.window,
            dictionaryWindow?.window,
            soundSettings?.window,
            (microphonePreview as? NSWindowController)?.window,
        ].compactMap { window in
            guard let window, window.isVisible else { return nil }
            return window
        }
        switch PermissionOnboarding.reopenTarget(
            requiredGranted: permissionsWindow.model.center.requiredGranted,
            permissionsVisible: permissionsWindow.isVisible || permissionsWindow.postponed || startupErrorMessage != nil,
            otherWindowsVisible: !otherVisibleWindows.isEmpty
        ) {
        case .permissions:
            showPermissions()
        case .otherWindows:
            NSApp.activate(ignoringOtherApps: true)
            for window in otherVisibleWindows {
                window.makeKeyAndOrderFront(nil)
            }
        case .menu:
            statusItem?.button?.performClick(nil)
        }
    }
}
