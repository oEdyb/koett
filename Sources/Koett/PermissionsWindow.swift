import AppKit
import Combine
import SwiftUI

@MainActor
final class PermissionsModel: ObservableObject {
    @Published var rows: [PermissionRow] = []
    @Published private(set) var isChecking = false
    let center: PermissionCenter
    @Published var setupStatus: SetupStatus = .checkingMicrophone
    @Published var setupFailure: String?
    var onRetry: () -> Void = {}
    var firstDictation: () -> String = { "Koett is ready." }
    var onRelaunch: () -> Void = {}
    private(set) var pendingRequest: PermissionKind?

    var missingRequired: [PermissionKind] {
        rows.filter { $0.kind.isRequired && !$0.allowed }.map(\.kind)
    }

    var setupMessage: String {
        let missing = missingRequired.map(\.title)
        return missing.isEmpty ? "Required permissions granted." :
            "Dictation needs " + missing.joined(separator: " and ") + "."
    }

    var canFinish: Bool {
        missingRequired.isEmpty && setupStatus == .ready && setupFailure == nil
    }

    func finishSetup(close: () -> Void) {
        refresh()
        if canFinish { close() }
    }

    func beginRequest(_ kind: PermissionKind) {
        pendingRequest = kind
    }

    func shouldRestoreFocus(appActive: Bool, hasKeyWindow: Bool) -> Bool {
        pendingRequest != nil && appActive && !hasKeyWindow
    }

    func returnedFromPrompt(for kind: PermissionKind? = nil) {
        if let kind, pendingRequest != kind { return }
        pendingRequest = nil
        refresh()
    }

    init(center: PermissionCenter) {
        self.center = center
        refresh()
    }

    @discardableResult
    func refresh() -> Bool {
        let previous = rows
        let next = PermissionKind.allCases.map(center.row)
        let newlyGranted = zip(previous, next).contains { !$0.allowed && $1.allowed }
        if next != rows { rows = next }
        return newlyGranted
    }

    func perform(_ action: PermissionRow.Action, for kind: PermissionKind) {
        if action == .check {
            Task { await checkCapabilities([kind]) }
        } else {
            beginRequest(kind)
            center.perform(action, for: kind) { [weak self] in
                self?.returnedFromPrompt(for: kind)
            }
            refresh()
        }
    }

    func checkCapabilities(_ kinds: [PermissionKind] = PermissionKind.allCases) async {
        guard !isChecking else { return }
        isChecking = true
        defer { isChecking = false }
        await center.checkCapabilities(kinds)
        refresh()
    }

}

/// A small window listing each permission with a live status. System Settings
/// and its authentication/relaunch dialogs must be able to appear above it.
@MainActor
final class PermissionsWindowController: NSObject, NSWindowDelegate {
    let model: PermissionsModel
    private let window: NSWindow
    private var timer: Timer?
    var postponed: Bool { UserDefaults.standard.bool(forKey: PermissionOnboarding.postponedKey) }

    init(model: PermissionsModel) {
        self.model = model
        window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 510, height: 260),
            styleMask: [.titled, .closable],
            backing: .buffered,
            defer: false
        )
        super.init()
        window.title = "Koett Permissions"
        window.level = .normal
        window.isReleasedWhenClosed = false
        let content = NSHostingView(rootView: PermissionsView(model: model) { [weak self] in
            self?.window.close()
        })
        window.contentView = content
        window.setContentSize(content.fittingSize)
        window.delegate = self
        window.center()
    }

    var isVisible: Bool { window.isVisible }

    func show(activate: Bool = true) {
        model.refresh()
        if activate {
            NSApp.activate(ignoringOtherApps: true)
            window.makeKeyAndOrderFront(nil)
        } else if !window.isVisible {
            window.orderFront(nil)
        }
        startTimer()
    }

    func applicationDidBecomeActive() {
        guard window.isVisible,
              model.shouldRestoreFocus(appActive: NSApp.isActive, hasKeyWindow: NSApp.keyWindow != nil)
        else { return }
        window.makeKeyAndOrderFront(nil)
    }

    // Settings can close its window without quitting. Let macOS return focus
    // naturally, including on cancellation. Never activate over a system sheet
    // or an app the user switched to while a request was outstanding.
    func windowDidBecomeKey(_ notification: Notification) {
        model.returnedFromPrompt()
    }

    func windowWillClose(_ notification: Notification) {
        UserDefaults.standard.set(!model.canFinish, forKey: PermissionOnboarding.postponedKey)
        timer?.invalidate()
        timer = nil
        model.returnedFromPrompt()
    }

    private func startTimer() {
        guard timer == nil else { return }
        let timer = Timer(timeInterval: 1, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated {
                _ = self?.model.refresh()
            }
        }
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
    }
}

struct PermissionsView: View {
    @ObservedObject var model: PermissionsModel
    let close: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(model.setupMessage).font(.headline)
            ForEach(model.rows, id: \.kind) { row in
                PermissionRowView(row: row, perform: { model.perform($0, for: row.kind) }, relaunch: model.onRelaunch)
            }
            HStack {
                if let failure = model.setupFailure {
                    Text(failure).foregroundStyle(.red)
                    Spacer()
                    Button("Retry Setup", action: model.onRetry)
                } else if model.setupStatus == .ready {
                    Text(model.firstDictation())
                } else {
                    Text(model.setupStatus.setupHint)
                }
            }
            .font(.callout)
            .frame(height: 36, alignment: .leading)
            Text("Reopen Koett or choose Permissions… from the Koett menu bar icon.")
                .font(.caption)
                .foregroundStyle(.secondary)
            HStack {
                Button(model.isChecking ? "Checking…" : "Check Permissions") {
                    Task { await model.checkCapabilities() }
                }
                .disabled(model.isChecking)
                Spacer()
                if !model.canFinish {
                    Button("Finish Later", action: close)
                }
                Button("Done") { model.finishSetup(close: close) }
                    .disabled(!model.canFinish)
                    .keyboardShortcut(.defaultAction)
            }
        }
        .padding(20)
        .frame(width: 550)
    }
}

private struct PermissionRowView: View {
    let row: PermissionRow
    let perform: (PermissionRow.Action) -> Void
    let relaunch: () -> Void

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: row.kind.symbol)
                .font(.title3)
                .frame(width: 26)
                .foregroundStyle(.secondary)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(row.kind.isRequired ? row.kind.title : "\(row.kind.title) (optional)").font(.headline)
                Text(row.capability == false ? "Check failed" : row.kind.purpose)
                    .font(.callout).foregroundStyle(row.capability == false ? Color.red : Color.secondary)
            }
            .fixedSize()
            Spacer()
            if row.allowed {
                if row.capability == false {
                    if row.kind == .screenRecording {
                        Button("Relaunch", action: relaunch)
                            .accessibilityLabel("Relaunch Koett")
                    }
                    Button("Retry", action: { perform(.check) })
                        .accessibilityLabel("Retry \(row.kind.title) check")
                } else {
                    Label(row.capability == true ? "Ready" : "Allowed", systemImage: "checkmark.circle.fill")
                        .foregroundStyle(.green)
                }
            } else {
                if row.offersRelaunch {
                    Button("Relaunch", action: relaunch)
                        .accessibilityLabel("Relaunch Koett")
                }
                if let action = row.action {
                    Button(action == .allow ? "Allow" : "Open Settings") { perform(action) }
                        .accessibilityLabel(action == .allow ? "Allow \(row.kind.title)" : "Open \(row.kind.title) Settings")
                }
            }
        }
        .accessibilityElement(children: .contain)
    }
}
