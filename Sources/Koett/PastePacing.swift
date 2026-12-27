import Foundation

enum PastePacing {
    static let localGap: Duration = .milliseconds(3)
    static let remoteGap: Duration = .milliseconds(15)
    static let syncPrePasteDelay: Duration = .milliseconds(400)
    static let defaultRestoreDelay: Duration = .milliseconds(500)
    static let syncRestoreDelay: Duration = .seconds(3)

    private static let clients: Set<String> = [
        "com.microsoft.rdc.macos", "com.microsoft.windowsapp", "com.apple.screensharing",
        "com.philandro.anydesk", "com.amazon.workspaces",
    ]
    private static let families = [
        "com.vmware.", "com.omnissa.", "com.parallels.", "com.utmapp.", "org.virtualbox.",
        "com.citrix.", "com.p5sys.jump.", "com.edovia.screens", "com.realvnc.", "com.teamviewer.",
        "tv.parsec.", "com.lemonmojo.royaltsx", "com.devolutions.", "com.splashtop.", "com.moonlight-stream.",
    ]

    static func isRemoteControlClient(_ bundleID: String?) -> Bool {
        guard let id = bundleID?.lowercased() else { return false }
        return clients.contains(id) || families.contains(where: id.hasPrefix)
    }

    static func syncsClipboard(_ bundleID: String?) -> Bool {
        guard let id = bundleID?.lowercased() else { return false }
        return id.hasPrefix("com.omnissa.horizon") || id.hasPrefix("com.vmware.horizon")
    }

    static func shortcutGap(bundleID: String?) -> Duration {
        // An unknown client may forward keys to a VM. Give it the safer gap.
        bundleID == nil || isRemoteControlClient(bundleID) ? remoteGap : localGap
    }

    static func prePasteDelay(bundleID: String?) -> Duration {
        syncsClipboard(bundleID) ? syncPrePasteDelay : .zero
    }

    static func restoreDelay(bundleID: String?) -> Duration {
        syncsClipboard(bundleID) ? syncRestoreDelay : defaultRestoreDelay
    }

    @MainActor
    static func waitForSync(bundleID: String?) async {
        let delay = prePasteDelay(bundleID: bundleID)
        if delay > .zero { try? await Task.sleep(for: delay) }
    }
}
