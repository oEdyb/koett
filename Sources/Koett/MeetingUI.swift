import AppKit
import Foundation

/// What the menu and pill remember between meeting snapshots.
@MainActor
final class MeetingUIState {
    var shown: MeetingConfirmShown?
    var menuKey: String?
    var recoverable: [MeetingDiskStatus] = []
    /// Bumped by each list query and each recovery; only the newest query may apply.
    var recoverGeneration: UInt64 = 0
    var lastPhase = MeetingState.Phase.idle
    var failure = MeetingFailureState.none
    /// The meeting whose drawings the sketch overlay takes now.
    var sketchMeeting: UUID?
    var sketchSession: UInt64 = 1 << 62
    var marks: [UUID: MeetingMarks] = [:]
}

extension KoettController {
    static let meetingExportKey = "meetingExportDirectory"

    static let closedMeetingFailuresKey = "closedMeetingFailures"

    func connectMeetingUI() {
        meeting.onOutcome = { [weak self] id, outcome in self?.meetingEnded(id, outcome) }
        meetingFailurePanel.onRetry = { [weak self] in
            guard let self, case let .failed(failure) = meetingUI.failure else { return }
            sendMeetingCommand(.recover(failure.id))
        }
        meetingFailurePanel.onClose = { [weak self] in self?.closeMeetingFailure() }
        recordingOverlay.onMove = { [weak self] in self?.meetingFailurePanel.layout() }
        recordingOverlay.onMeetingCommand = { [weak self] command in self?.sendMeetingCommand(command) }
        meeting.onSnapshot = { [weak self] snapshot in self?.meetingSnapshotChanged(snapshot) }
        meeting.sealMarks = { [weak self] id in
            guard let marks = self?.meetingUI.marks.removeValue(forKey: id) else { return [] }
            return await marks.close()
        }
        refreshRecoverableMeetings()
    }

    var dictationOwnsPill: Bool {
        state == .recording || state == .transcribing
    }

    var meetingExcludeDictations: Bool {
        get { MeetingBundle.excludeDictations(in: microphoneDefaults) }
        set { microphoneDefaults.set(newValue, forKey: MeetingBundle.excludeDictationsDefaultsKey) }
    }

    func restoreMeetingPillIfNeeded() {
        guard state == .ready, meeting.state.reservesForeground else { return }
        var pill = meeting.snapshot
        if pill.phase == .idle, meetingUI.failure.current != nil { pill.issue = nil }
        recordingOverlay.showMeeting(pill, shown: meetingUI.shown)
    }

    // MARK: Drawing

    /// Drawing and pins stay on while a meeting records or waits for a stop
    /// choice; Saving closes the open sketch and its captures drain into marks.
    func followMeetingSketches(_ snapshot: MeetingSnapshot) {
        switch snapshot.phase {
        case .recording, .confirmStop:
            guard !dictationOwnsPill, let id = snapshot.id, meetingUI.sketchMeeting != id, drawWhileDictating, !sketchOverlay.isActive else { return }
            startMeetingSketches(id, elapsedFrames: snapshot.elapsedFrames)
        case .starting:
            break
        case .saving, .processing, .idle:
            guard meetingUI.sketchMeeting != nil else { return }
            meetingUI.sketchMeeting = nil
            sketchOverlay.finish()
        }
    }

    private func startMeetingSketches(_ id: UUID, elapsedFrames: UInt64) {
        meetingUI.sketchMeeting = id
        meetingUI.sketchSession += 1
        let session = meetingUI.sketchSession
        let marks = MeetingMarks(bundle: MeetingBundle.directory(in: meeting.root, id: id))
        meetingUI.marks[id] = marks
        let frames = SketchFrames()
        frames.begin(session)
        let overlay = recordingOverlay
        overlay.beginMeetingSketches(session: session)
        let meeting = meeting
        sketchOverlay.start(SketchOverlay.Session(
            id: session,
            key: effectiveDrawKey,
            frames: frames,
            audioClock: { [weak meeting] in
                Double(meeting?.offset(atHostTime: mach_absolute_time()) ?? 0) / 16_000
            },
            includeSelection: pinSelectedText,
            onUpdate: { update in overlay.applySketch(update, session: session) },
            includeContext: microphoneDefaults.object(forKey: "pinContext") as? Bool ?? true,
            onMark: { mark in
                switch mark {
                case let .began(group): marks.begin(group)
                case let .captured(group, start, image):
                    marks.submit(group, frame: UInt64(max(0, Double(start) * 16_000)), image: image)
                case let .failed(group, issue): marks.miss(group, issue: "A drawing could not be captured. \(issue)")
                case let .undone(group): marks.undo(group)
                }
            }
        ), startedAt: ProcessInfo.processInfo.systemUptime - Double(elapsedFrames) / 16_000)
    }

    func meetingSnapshotChanged(_ snapshot: MeetingSnapshot) {
        let now = ProcessInfo.processInfo.systemUptime
        meetingUI.shown = MeetingConfirmShown.follow(meetingUI.shown, key: snapshot.confirmation, now: now)
        if !dictationOwnsPill {
            var pill = snapshot
            if snapshot.phase == .idle, meetingUI.failure.current != nil { pill.issue = nil }
            recordingOverlay.showMeeting(pill, shown: meetingUI.shown)
        }
        if snapshot.phase == .starting, meetingUI.lastPhase != .starting {
            let models = meetingModels, mode = meetingMode
            Task(priority: .utility) { try? await models.prepare(mode) }
        }
        changeMeetingFailure(.processing(snapshot.phase == .processing ? snapshot.id : nil))
        noteSystemAudio(snapshot)
        followMeetingSketches(snapshot)
        let previous = meetingUI.lastPhase
        meetingUI.lastPhase = snapshot.phase
        if snapshot.phase == .idle && previous != .idle { refreshRecoverableMeetings() }
        let key = [snapshot.phase.rawValue, snapshot.id?.uuidString ?? "", snapshot.confirmation.map { "\($0.token)" } ?? "",
                   snapshot.progress.map { "\(Int(($0 * 100).rounded()))" } ?? ""].joined(separator: "|")
        if key != meetingUI.menuKey {
            meetingUI.menuKey = key
            rebuildMenu()
            appUpdater?.stateDidChange()
        }
    }

    /// A meeting that hears system sound proves System Audio Recording is allowed;
    /// one whose system audio never connects clears that proof. Silence proves
    /// nothing: a quiet call sounds the same as a denied tap.
    private func noteSystemAudio(_ snapshot: MeetingSnapshot) {
        guard let other = snapshot.tracks["other"] else { return }
        let key = PermissionKind.systemAudioVerifiedKey
        if snapshot.phase == .saving && other.health == .waiting {
            UserDefaults.standard.set(false, forKey: key)
        } else if other.health == .receiving, other.level > 0, !UserDefaults.standard.bool(forKey: key) {
            UserDefaults.standard.set(true, forKey: key)
        }
    }

    func sendMeetingCommand(_ command: MeetingCommand) {
        // A dictation owns the pill; a menu Start that slipped past validation must not replace it.
        if case .start = command, !canStartMeeting { return }
        do {
            try meeting.send(command)
            if case let .recover(id) = command {
                // The list refreshes when this recovery goes idle; a query now would race it.
                meetingUI.recoverGeneration += 1
                meetingUI.recoverable.removeAll { $0.id == id }
                rebuildMenu()
            }
        } catch let error as MeetingCommandError where error.code == MeetingCommandError.stale.code {
            return
        } catch {
            if case .start = command {
                recordingOverlay.showError("Meeting could not start")
            }
            recordingOverlay.recordFailure(error.localizedDescription)
        }
    }

    func refreshRecoverableMeetings() {
        let root = meeting.root
        let history = transcriptStore
        meetingUI.recoverGeneration += 1
        let generation = meetingUI.recoverGeneration
        Task { [weak self] in
            let items = await Task.detached(priority: .utility) {
                (try? MeetingControl.query(.list(recoverable: true), root: root, history: history))?.meetingList ?? []
            }.value
            guard let self, meetingUI.recoverGeneration == generation else { return }
            let changed = items.map(\.id) != meetingUI.recoverable.map(\.id)
            meetingUI.recoverable = items
            if changed { rebuildMenu() }
            if meetingUI.failure == .none,
               let failed = items.first(where: { $0.phase == "failed" && !self.closedMeetingFailures.contains($0.id.uuidString) }) {
                changeMeetingFailure(.failed(MeetingFailure(failed.id, in: root)))
            }
        }
    }

    // MARK: Failure

    private var closedMeetingFailures: [String] {
        get { microphoneDefaults.stringArray(forKey: Self.closedMeetingFailuresKey) ?? [] }
        set { microphoneDefaults.set(newValue, forKey: Self.closedMeetingFailuresKey) }
    }

    func meetingEnded(_ id: UUID, _ outcome: MeetingOutcome) {
        closedMeetingFailures.removeAll { $0 == id.uuidString }
        switch outcome {
        case .transcribed: changeMeetingFailure(.transcribed(id))
        case let .failed(reason): changeMeetingFailure(.failed(MeetingFailure(id, in: meeting.root, reason: reason)))
        }
    }

    func closeMeetingFailure() {
        guard let id = meetingUI.failure.current?.id else { return }
        closedMeetingFailures.append(id.uuidString)
        changeMeetingFailure(.closed)
    }

    private func changeMeetingFailure(_ event: MeetingFailureState.Event) {
        meetingUI.failure.transition(event)
        meetingFailurePanel.show(meetingUI.failure, snapshot: meeting.snapshot)
    }

    // MARK: Menu

    func addMeetingMenu(to menu: NSMenu) {
        let snapshot = meeting.snapshot
        for entry in MeetingMenu.entries(snapshot) {
            let item = NSMenuItem(title: entry.title, action: entry.action == nil ? nil : #selector(meetingMenuAction(_:)),
                                  keyEquivalent: "")
            item.target = self
            item.representedObject = MeetingMenuItemAction(entry.action)
            item.isEnabled = entry.action != nil && (entry.action != .start || canStartMeeting)
            if entry.action == .start, MeetingController.shortcutEnabled(in: microphoneDefaults) {
                item.toolTip = meetingShortcut.displayName
            }
            menu.addItem(item)
        }
        let excludeDictations = menuItem(
            title: "Exclude Dictations from Meeting",
            action: #selector(toggleMeetingExcludeDictations),
            selected: meetingExcludeDictations
        )
        excludeDictations.toolTip = "Hides your spoken dictations from the meeting transcript while keeping the other side and raw meeting audio intact."
        menu.addItem(excludeDictations)
        guard !meetingUI.recoverable.isEmpty else { return }
        let submenu = NSMenu(title: "Recover Meeting")
        for status in meetingUI.recoverable {
            let item = NSMenuItem(title: MeetingMenu.recoverTitle(status), action: #selector(recoverMeeting(_:)), keyEquivalent: "")
            item.target = self
            item.representedObject = status.id
            item.isEnabled = snapshot.phase == .idle
            item.toolTip = status.issue
            submenu.addItem(item)
        }
        let root = NSMenuItem(title: "Recover Meeting", action: nil, keyEquivalent: "")
        root.submenu = submenu
        menu.addItem(root)
    }

    @objc func meetingMenuAction(_ sender: NSMenuItem) {
        guard let action = (sender.representedObject as? MeetingMenuItemAction)?.action else { return }
        switch action {
        case .start: sendMeetingCommand(.start(UUID()))
        case let .stop(id): sendMeetingCommand(.stop(id))
        case let .choose(choice, key):
            let press = MeetingPress(key: key, at: ProcessInfo.processInfo.systemUptime)
            if let command = choice.command(press, shown: meetingUI.shown) { sendMeetingCommand(command) }
        }
    }

    @objc func toggleMeetingExcludeDictations() {
        meetingExcludeDictations.toggle()
        rebuildMenu()
    }

    @objc func recoverMeeting(_ sender: NSMenuItem) {
        guard let id = sender.representedObject as? UUID else { return }
        sendMeetingCommand(.recover(id))
    }

    func meetingShortcutMenuItem() -> NSMenuItem {
        let enabled = MeetingController.shortcutEnabled(in: microphoneDefaults)
        let item = menuItem(title: "Meeting Shortcut: \(enabled ? meetingShortcut.displayName : "Off")",
                            action: #selector(bindMeetingShortcut), selected: false)
        item.isEnabled = state == .ready && !meeting.state.reservesForeground
        return item
    }

    /// Records a chord and turns the shortcut on; Reset Shortcuts turns it off.
    @objc func bindMeetingShortcut() {
        guard state == .ready else { return }
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            isCapturingShortcut = true
            defer { DispatchQueue.main.async { [weak self] in self?.isCapturingShortcut = false } }
            guard let binding = ShortcutCapture.run(title: "Set Meeting Shortcut") else { return }
            do {
                try configureMeetingShortcut(binding)
                microphoneDefaults.set(true, forKey: "meetingShortcutEnabled")
            } catch {
                recordingOverlay.showError(binding.hasChordModifier || binding.modifierOnly
                                           ? "Shortcut already in use" : "Add ⌘, ⌥ or ⌃ to the shortcut")
            }
            rebuildMenu()
        }
    }

    func meetingNotesMenuItem() -> NSMenuItem {
        let path = microphoneDefaults.string(forKey: Self.meetingExportKey)
        let item = menuItem(title: "Meeting Notes Folder…", action: #selector(chooseMeetingNotesFolder), selected: path != nil)
        item.toolTip = path
        return item
    }

    @objc func chooseMeetingNotesFolder() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.canCreateDirectories = true
        panel.prompt = "Choose"
        if let path = microphoneDefaults.string(forKey: Self.meetingExportKey) {
            panel.directoryURL = URL(fileURLWithPath: path, isDirectory: true)
        }
        NSApp.activate(ignoringOtherApps: true)
        guard panel.runModal() == .OK, let url = panel.url else { return }
        microphoneDefaults.set(url.standardizedFileURL.path, forKey: Self.meetingExportKey)
        rebuildMenu()
    }

    func pillGlowMenuItem() -> NSMenuItem {
        menuItem(title: "Pill Glow", action: #selector(togglePillGlow), selected: recordingOverlay.glowEnabled)
    }

    @objc func togglePillGlow() {
        recordingOverlay.glowEnabled.toggle()
        rebuildMenu()
    }
}

extension KoettController: NSMenuItemValidation {
    /// The status menu rebuilds on meeting phase changes, not when a dictation
    /// starts or a stop choice arms, so meeting items are checked as the menu opens.
    /// Finish and No Transcript stay off until armed, as on the pill.
    func validateMenuItem(_ item: NSMenuItem) -> Bool {
        switch item.action {
        case #selector(meetingMenuAction(_:)):
            switch (item.representedObject as? MeetingMenuItemAction)?.action {
            case .start: return canStartMeeting
            case .stop: return true
            case let .choose(choice, key):
                let press = MeetingPress(key: key, at: ProcessInfo.processInfo.systemUptime)
                return choice.command(press, shown: meetingUI.shown) != nil
            case nil: return false
            }
        case #selector(recoverMeeting(_:)): return meeting.state.phase == .idle
        default: return true
        }
    }
}

/// Boxes a menu action for `representedObject`.
final class MeetingMenuItemAction: NSObject {
    let action: MeetingMenuEntry.Action?
    init(_ action: MeetingMenuEntry.Action?) { self.action = action }
}
