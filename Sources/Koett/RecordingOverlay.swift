import AppKit
import AVFoundation
import Foundation

enum RecordingOverlayFormat {
    /// m:ss, and h:mm:ss from the first hour on.
    static func elapsedTime(_ duration: TimeInterval) -> String {
        let totalSeconds = duration.isFinite ? max(0, Int(duration)) : 0
        let (hours, minutes, seconds) = (totalSeconds / 3_600, totalSeconds / 60 % 60, totalSeconds % 60)
        return hours > 0
            ? String(format: "%d:%02d:%02d", hours, minutes, seconds)
            : String(format: "%d:%02d", minutes, seconds)
    }

    static func level(forDecibels decibels: Float) -> CGFloat {
        guard decibels.isFinite else { return 0 }
        let clamped = min(0, max(-50, decibels))
        let linear = CGFloat((clamped + 50) / 50)
        return pow(linear, 0.75)
    }

    static func transcriptPreview(_ text: String) -> String {
        let normalized = text
            .split(whereSeparator: \Character.isWhitespace)
            .joined(separator: " ")
        let limit = 96
        guard normalized.count > limit else { return normalized }
        return String(normalized.prefix(limit))
    }

    /// The meter is sampled at this rate so the timeline has no gaps.
    static let sampleInterval: TimeInterval = 1.0 / 30.0

    /// Reduced motion keeps a static strip that is redrawn once per second.
    static func redrawInterval(reduceMotion: Bool) -> TimeInterval {
        reduceMotion ? 1 : 0
    }
}

enum RecordingOverlayOutcome: Equatable {
    case result(String)
    case failure(String)

    var message: String {
        switch self {
        case .result(let message), .failure(let message):
            message
        }
    }

    var menuTitle: String {
        let prefix = switch self {
        case .result: "Last result: "
        case .failure: "Last error: "
        }
        let normalized = message
            .split(whereSeparator: \Character.isWhitespace)
            .joined(separator: " ")
        let limit = 72
        guard normalized.count > limit else { return prefix + normalized }
        return prefix + normalized.prefix(limit) + "…"
    }
}

/// A panel that shows above every app but never becomes key or main.
final class PillPanel: NSPanel {
    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }
}

@MainActor
final class RecordingOverlayController: NSObject {
    /// A pasted result stays this long unless hovered, then fades.
    static let doneDisplayDuration: TimeInterval = 1.75
    /// Media results take longer to arrive, so they stay longer.
    static let mediaDisplayDuration: TimeInterval = 10
    static let morphDuration: TimeInterval = 0.24
    static let fadeDuration: TimeInterval = 0.25

    /// A Saving meeting stays at least this long, and through sealing.
    static let savingHold: TimeInterval = 1.2
    static let glowDefaultsKey = "pillGlow"

    let pillView = PillView(
        frame: NSRect(x: 0, y: 0, width: PillView.width, height: PillView.rowHeight)
    )
    private(set) lazy var stage = PillStage(pill: pillView)
    private lazy var panel: NSPanel = makePanel()
    private let position: PillPosition
    private let defaults: UserDefaults
    var task = PillTask.dictation
    private var pointerMonitors: [Any] = []
    private var lastClock: String?
    private(set) var meetingState: MeetingPillState?
    private var meetingID: UUID?
    private var meetingShown: MeetingConfirmShown?
    private var meetingPress: MeetingPress?
    private var savingSince: TimeInterval?
    /// Sends a meeting command from the pill (Stop and the stop choices).
    var onMeetingCommand: ((MeetingCommand) -> Void)?
    /// Where the pointer is on screen; the panel takes clicks only over targets.
    var pointerLocation: () -> NSPoint = { NSEvent.mouseLocation }
    private var dragging = false
    private weak var recorder: MicrophoneRecorder?
    private var startedAt: TimeInterval?
    /// The dictation whose sketch bands the pill shows. Kept after Stop so late
    /// captures can still renumber; replaced by the next dictation.
    private(set) var sketchSession: UInt64?
    private var timer: Timer?
    private var lastRedraw: TimeInterval = 0
    private var recordingNoticeUntil: TimeInterval?
    private var dismissWorkItem: DispatchWorkItem?
    /// Set when a dismiss came due while hovered; the pill leaves once the pointer does.
    private var dismissOnExit = false
    private var morphTimer: Timer?
    private var morphStartedAt: TimeInterval = 0
    private var visibleGeneration = 0
    /// True from `show` until the pill is hidden or starts fading out.
    private(set) var isPresented = false {
        didSet { if isPresented != oldValue { onPresentationChange?() } }
    }
    var onPresentationChange: (() -> Void)?
    private var resultText: String?
    private var resultPNG: Data?
    private(set) var latestOutcome: RecordingOverlayOutcome?
    var isTrackingRecording: Bool { recorder?.isRecording == true }
    private(set) var isShowingTranscribing = false
    var onLatestOutcomeChange: (() -> Void)?
    var onPasteAgain: (() -> Void)?
    var onMove: (() -> Void)?

    init(defaults: UserDefaults = .standard) {
        position = PillPosition(defaults: defaults)
        self.defaults = defaults
        super.init()
        stage.glowEnabled = glowEnabled
        NotificationCenter.default.addObserver(self, selector: #selector(screensChanged),
            name: NSApplication.didChangeScreenParametersNotification, object: nil)
        NSWorkspace.shared.notificationCenter.addObserver(
            self,
            selector: #selector(displayOptionsDidChange(_:)),
            name: NSWorkspace.accessibilityDisplayOptionsDidChangeNotification,
            object: NSWorkspace.shared
        )
        stage.onHoverChange = { [weak self] in self?.hoverChanged() }
        stage.onPointer = { [weak self] in self?.followPointer() }
        stage.stopChip.action = { [weak self] in
            guard let self, let meetingID, case .live = meetingState?.phase else { return }
            onMeetingCommand?(.stop(meetingID))
        }
        for (choice, chip) in stage.choiceChips {
            chip.onPressBegan = { [weak self] in
                guard let self else { return }
                meetingPress = MeetingPress(key: meetingShown?.key, at: ProcessInfo.processInfo.systemUptime)
            }
            chip.action = { [weak self] in
                guard let self, let press = meetingPress else { return }
                meetingPress = nil
                if let command = choice.command(press, shown: meetingShown) { onMeetingCommand?(command) }
            }
        }
        pillView.onDismiss = { [weak self] in self?.fadeOut() }
        pillView.onDrag = { [weak self] origin in
            guard let self else { return }
            dragging = true
            panel.setFrameOrigin(origin)
        }
        pillView.onDragEnd = { [weak self] in
            guard let self else { return }
            dragging = false
            let shift = (pillView.frame.width - PillView.width) / 2
            let origin = NSPoint(x: panel.frame.minX + PillStage.marginX + shift, y: panel.frame.minY + PillStage.marginY)
            _ = position.save(origin: origin, size: NSSize(width: PillView.width, height: PillView.rowHeight),
                              displays: PillDisplay.current)
            layoutPanel()
            hoverChanged()
            onMove?()
        }
        pillView.copyButton.action = { [weak self] in self?.copyResult(to: .general) }
        pillView.pasteButton.action = { [weak self] in
            self?.hide()
            self?.onPasteAgain?()
        }
    }

    /// Milliseconds since the current dictation started, or nil when idle.
    var sketchElapsedMs: UInt64? {
        guard isTrackingRecording, let startedAt else { return nil }
        return Self.milliseconds(ProcessInfo.processInfo.systemUptime - startedAt)
    }

    /// The pill clock's origin (`systemUptime`) for the current dictation.
    var recordingStartedAt: TimeInterval? { startedAt }

    func start(recorder: MicrophoneRecorder, onCancel: (() -> Void)? = nil, sketchSession: UInt64? = nil,
               task: PillTask = .dictation) {
        stop()
        self.task = task
        self.recorder = recorder
        self.sketchSession = sketchSession
        startedAt = ProcessInfo.processInfo.systemUptime
        pillView.recordingNotice = nil
        recordingNoticeUntil = nil
        pillView.timeline.reset()
        pillView.elapsed = 0
        pillView.hasRecordingControls = onCancel != nil
        stage.cancelChip.action = onCancel
        show(.recording)
        startTimer()
    }

    func endCancellation() {
        stage.cancelChip.action = nil
        pillView.hasRecordingControls = false
        updateLane()
    }

    func showCancelled() {
        sketchSession = nil
        let from = pillView.content
        show(.cancelled)
        startMorph(from: from)
        dismiss(after: Self.doneDisplayDuration, holdWhileHovered: false)
    }

    func showRecordingNotice(_ text: String) {
        guard case .recording = pillView.content else { return }
        pillView.recordingNotice = text
        recordingNoticeUntil = ProcessInfo.processInfo.systemUptime + 5
        NSAccessibility.post(element: NSApplication.shared, notification: .announcementRequested,
            userInfo: [.announcement: text, .priority: NSAccessibilityPriorityLevel.high.rawValue])
    }

    func raiseAboveDrawing() {
        if isPresented { panel.orderFrontRegardless() }
    }

    /// Hides the pill. The finished timeline stays for the transcribing and done states.
    func stop() {
        if isTrackingRecording, let startedAt {
            pillView.elapsed = ProcessInfo.processInfo.systemUptime - startedAt
        }
        hide()
    }

    func showStatus(_ text: String, task: PillTask? = nil) {
        sketchSession = nil
        pillView.timeline.reset()
        self.task = task ?? .dictation
        show(.status(text))
        if task != nil { updateLane() }
    }

    func showProgress(_ text: String, accessibilityLabel: String, fraction: Double) {
        sketchSession = nil
        pillView.timeline.reset()
        show(.progress(text: text, fraction: fraction))
        pillView.statusElement.setAccessibilityLabel(accessibilityLabel)
    }

    func showTransientStatus(_ text: String, duration: TimeInterval = 2) {
        showStatus(text)
        dismiss(after: duration)
    }

    /// Keeps the pill visible between the stop sound and the pasted text.
    func showTranscribing() {
        show(.transcribing(fraction: nil))
        isShowingTranscribing = true
        startTimer()
    }

    /// Moves the decode playhead. Fractions only come from the ASR engine.
    func setDecodeProgress(_ fraction: Double) {
        guard isShowingTranscribing, fraction.isFinite,
              case .transcribing(let current) = pillView.content else { return }
        let next = min(1, max(current ?? 0, fraction))
        pillView.content = .transcribing(fraction: next)
    }

    /// Hides the transcribing pill unless a result or error replaced it.
    func endTranscribing() {
        guard isShowingTranscribing else { return }
        stop()
    }

    /// Morphs the transcribing pill, in place and at the same size, into the
    /// pasted result with Copy, then fades it out shortly after.
    func showDone(text: String, png: Data? = nil, drawingFailed: Bool = false) {
        guard isShowingTranscribing else { return }
        let from = pillView.content
        resultText = text
        resultPNG = png
        if drawingFailed {
            showError("Text pasted · Drawing failed", keepUntilClicked: true)
            return
        }
        show(.done(preview: RecordingOverlayFormat.transcriptPreview(text)))
        startMorph(from: from)
        dismiss(after: Self.doneDisplayDuration)
    }

    /// Confirms verified clipboard recovery, or keeps Copy available on failure.
    @discardableResult
    func showNotPasted(
        text: String, png: Data? = nil, reason: String? = nil,
        pasteboard: NSPasteboard = .general
    ) -> Bool {
        guard isShowingTranscribing else { return false }
        resultText = text
        resultPNG = png
        let from = pillView.content
        let clipboard = SketchClipboard(text: text, png: png)
        let copied = clipboard.matches(pasteboard)
        show(copied ? .copied : .notPasted)
        startMorph(from: from)
        recordFailure(reason.map { "Not pasted · \($0) · Text saved" } ?? "Not pasted · text saved")
        if copied { dismiss(after: Self.doneDisplayDuration) }
        return true
    }

    /// One half of a drawing result landed. Says which, and whether the other half is on
    /// the clipboard, then fades; it never offers Paste, which would repeat the half that landed.
    func showPartial(textLanded: Bool, text: String, png: Data, pasteboard: NSPasteboard = .general) {
        guard isShowingTranscribing else { return }
        resultText = text
        resultPNG = png
        let from = pillView.content
        let copied = SketchClipboard(text: text, png: png).matches(pasteboard)
        let message = switch (textLanded, copied) {
        case (true, true): "Text pasted · drawing copied"
        case (true, false): "Text pasted · drawing failed"
        case (false, true): "Drawing pasted · text copied"
        case (false, false): "Drawing pasted · text failed"
        }
        show(.partial(message))
        startMorph(from: from)
        recordFailure(message)
        dismiss(after: Self.doneDisplayDuration)
    }

    func showResult(_ text: String, message: String) {
        sketchSession = nil
        pillView.timeline.reset()
        resultText = text
        resultPNG = nil
        show(.media(preview: message))
        latestOutcome = .result(message)
        onLatestOutcomeChange?()
        dismiss(after: Self.mediaDisplayDuration)
    }

    /// Shows an error in the same 48 px row. One that holds text or audio to
    /// rescue stays until clicked or replaced; others leave after five seconds.
    func showError(_ text: String, keepUntilClicked: Bool = false) {
        sketchSession = nil
        pillView.timeline.reset()
        show(.error(text))
        recordFailure(text)
        if !keepUntilClicked { dismiss(after: 5, holdWhileHovered: false) }
    }

    func recordFailure(_ text: String) {
        latestOutcome = .failure(text)
        onLatestOutcomeChange?()
    }

    /// Adds or replaces a sketch band. Returns false when no dictation is active
    /// or the event is malformed.
    @discardableResult
    func publishSketch(_ event: SketchEvent) -> Bool {
        guard event.isValid, isTrackingRecording, pillView.timeline.apply(event) else { return false }
        pillView.needsDisplay = true
        return true
    }

    /// Applies a sketch change for `session`, also after Stop (captures can
    /// finish or fail while transcribing) until another dictation starts.
    @discardableResult
    func applySketch(_ update: SketchUpdate, session: UInt64) -> Bool {
        guard session == sketchSession else { return false }
        let applied: Bool
        switch update {
        case .upsert(let event):
            applied = event.isValid && pillView.timeline.apply(event)
        case .removed(let index):
            applied = pillView.timeline.remove(index: index)
        }
        if applied { pillView.needsDisplay = true }
        return applied
    }

    // MARK: Private

    private func show(_ content: PillContent) {
        dismissWorkItem?.cancel()
        dismissWorkItem = nil
        dismissOnExit = false
        stopMorph()
        visibleGeneration += 1
        isPresented = true
        panel.alphaValue = 1
        isShowingTranscribing = false
        if case .recording = content {} else {
            timer?.invalidate()
            timer = nil
            recorder = nil
        }
        lastClock = nil
        pillView.copyTitle = "Copy"
        pillView.content = content
        if content != .meeting && content != .meetingSaving {
            meetingState = nil
            savingSince = nil
        }
        layoutPanel()
        updateLane(animated: false)
        panel.orderFrontRegardless()
        installPointerMonitors()
        followPointer()
    }

    private func hide() {
        dragging = false
        dismissWorkItem?.cancel()
        dismissWorkItem = nil
        dismissOnExit = false
        stopMorph()
        visibleGeneration += 1
        isPresented = false
        timer?.invalidate()
        timer = nil
        recorder = nil
        isShowingTranscribing = false
        resultText = nil
        resultPNG = nil
        meetingState = nil
        savingSince = nil
        removePointerMonitors()
        stage.pointer(at: nil)
        stage.showLane(notice: nil, chips: [], animated: false)
        panel.ignoresMouseEvents = true
        panel.orderOut(nil)
        panel.alphaValue = 1
    }

    /// Hides like `hide()`, but the panel fades out instead of vanishing.
    private func fadeOut() {
        guard !reduceMotion, panel.isVisible else {
            stop()
            return
        }
        let generation = visibleGeneration + 1
        let panel = panel
        hide()
        panel.orderFrontRegardless()
        NSAnimationContext.runAnimationGroup { context in
            context.duration = Self.fadeDuration
            panel.animator().alphaValue = 0
        } completionHandler: { [weak self] in
            MainActor.assumeIsolated {
                guard let self, self.visibleGeneration == generation else { return }
                panel.orderOut(nil)
                panel.alphaValue = 1
            }
        }
    }

    private func hoverChanged() {
        updateLane()
        if !pillView.hovered && dismissOnExit {
            dismissOnExit = false
            dismiss(after: 0.8)
        }
    }

    private func startMorph(from: PillContent) {
        guard !reduceMotion else { return }
        switch from {
        case .recording, .transcribing: break
        default: return
        }
        pillView.morphFrom = from
        pillView.morph = 0
        morphStartedAt = ProcessInfo.processInfo.systemUptime
        let timer = Timer(timeInterval: 1.0 / 60.0, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.advanceMorph() }
        }
        RunLoop.main.add(timer, forMode: .common)
        morphTimer = timer
    }

    private func advanceMorph() {
        let t = min(1, (ProcessInfo.processInfo.systemUptime - morphStartedAt) / Self.morphDuration)
        pillView.morph = CGFloat(Self.easeOut(t))
        if t >= 1 { stopMorph() }
    }

    private func stopMorph() {
        morphTimer?.invalidate()
        morphTimer = nil
        pillView.morphFrom = nil
        pillView.morph = 1
    }

    static func easeOut(_ t: Double) -> Double {
        let t = min(1, max(0, t))
        return 1 - pow(1 - t, 3)
    }

    func copyResult(to pasteboard: NSPasteboard = .general) {
        guard let resultText else { return }
        if SketchClipboard(text: resultText, png: resultPNG).write(to: pasteboard) {
            if pillView.content == .notPasted {
                show(.copied)
                dismiss(after: Self.doneDisplayDuration)
            } else {
                pillView.copyTitle = "Copied"
                dismissOnExit = false
                dismiss(after: 1, holdWhileHovered: false)
            }
        } else {
            pillView.copyTitle = "Copy failed"
        }
    }

    private func dismiss(after delay: TimeInterval, holdWhileHovered: Bool = true) {
        dismissWorkItem?.cancel()
        let workItem = DispatchWorkItem { [weak self] in
            guard let self else { return }
            if dragging || (holdWhileHovered && pillView.hovered && pillView.acceptsMouse) {
                dismissOnExit = true
            } else {
                fadeOut()
            }
        }
        dismissWorkItem = workItem
        DispatchQueue.main.asyncAfter(deadline: .now() + delay, execute: workItem)
    }

    @objc private func tick(_ timer: Timer) {
        let now = ProcessInfo.processInfo.systemUptime
        if let until = recordingNoticeUntil, now >= until {
            pillView.recordingNotice = nil
            recordingNoticeUntil = nil
        }
        switch pillView.content {
        case .recording:
            guard let recorder, recorder.isRecording, let startedAt else {
                stop()
                return
            }
            let level = recorder.isPaused ? 0 : RecordingOverlayFormat.level(forDecibels: recorder.averagePower)
            pillView.timeline.push(elapsedMs: Self.milliseconds(now - startedAt), level: Double(level))
            pillView.elapsed = now - startedAt
            refreshClockWidth()
            breathe(now)
        case .transcribing, .meetingSaving:
            guard !reduceMotion else { return }
            pillView.spin = CGFloat(now * 5).truncatingRemainder(dividingBy: 2 * .pi)
        default:
            timer.invalidate()
            return
        }
        if now - lastRedraw >= RecordingOverlayFormat.redrawInterval(reduceMotion: reduceMotion) {
            lastRedraw = now
            pillView.needsDisplay = true
        }
    }

    // MARK: Lane, light and pointer

    var glowEnabled: Bool {
        get { defaults.object(forKey: Self.glowDefaultsKey) as? Bool ?? true }
        set {
            defaults.set(newValue, forKey: Self.glowDefaultsKey)
            stage.glowEnabled = newValue
        }
    }

    /// The light for what the pill shows now.
    var light: PillLight {
        let drawing = pillView.timeline.isDrawing
        switch pillView.content {
        case .recording where drawing: return .drawing
        case .meeting where drawing: return .meetingDrawing
        case .meeting: return meetingState?.light ?? .meeting
        case .recording, .transcribing:
            return switch task {
            case .dictation: .dictation
            case .ask: .ask
            case .media: .media
            }
        case .status where task == .media: return .media
        default: return .calm
        }
    }

    /// Chips and notice above the pill: ✕ for a dictation on hover, Stop for a
    /// meeting on hover, the stop choices while a stop waits for an answer.
    func updateLane(animated: Bool = true) {
        var chips: [PillButton] = []
        var notice: String?
        switch pillView.content {
        case .meeting:
            if case .confirm = meetingState?.phase {
                chips = MeetingChoice.allCases.compactMap { stage.choiceChips[$0] }
            } else if pillView.hovered {
                chips = [stage.stopChip]
            }
            notice = meetingState?.notice
        case .recording, .transcribing:
            if pillView.showsActions, stage.cancelChip.action != nil { chips = [stage.cancelChip] }
            if case .recording = pillView.content { notice = pillView.recordingNotice }
        default: break
        }
        let armed = meetingShown?.armed(at: ProcessInfo.processInfo.systemUptime) ?? false
        stage.choiceChips[.finish]?.waiting = !armed
        stage.choiceChips[.noTranscript]?.waiting = !armed
        stage.showLane(notice: notice, chips: chips, animated: animated && !reduceMotion && panel.isVisible)
        stage.light = light
        if !pillView.content.records { stage.breath = 1 }
        followPointer()
    }

    private func breathe(_ now: TimeInterval) {
        guard !reduceMotion, let period = stage.light.breathPeriod else {
            stage.breath = 1
            return
        }
        stage.breath = CGFloat(0.85 - 0.15 * cos(2 * .pi * now / period))
    }

    /// Widens the pill when its clock text needs more room (10:00, 1:00:00).
    private func refreshClockWidth() {
        let clock = pillView.clockText
        guard clock != lastClock else { return }
        lastClock = clock
        if PillView.width(forClock: clock) != pillView.frame.width { layoutPanel() }
    }

    /// The panel takes the pointer only over the pill and its chips; the glow
    /// margin and the rest of the surface pass clicks through.
    private func followPointer() {
        guard isPresented, !dragging else { return }
        let inside = stage.pointer(at: panel.convertPoint(fromScreen: pointerLocation()))
        panel.ignoresMouseEvents = !inside
    }

    private func installPointerMonitors() {
        guard pointerMonitors.isEmpty else { return }
        let events: NSEvent.EventTypeMask = [.mouseMoved, .leftMouseDragged]
        if let global = NSEvent.addGlobalMonitorForEvents(matching: events, handler: { [weak self] _ in
            MainActor.assumeIsolated { self?.followPointer() }
        }) { pointerMonitors.append(global) }
        if let local = NSEvent.addLocalMonitorForEvents(matching: events, handler: { [weak self] event in
            MainActor.assumeIsolated { self?.followPointer() }
            return event
        }) { pointerMonitors.append(local) }
    }

    private func removePointerMonitors() {
        pointerMonitors.forEach(NSEvent.removeMonitor)
        pointerMonitors = []
    }

    // MARK: Meeting

    /// Shows a live meeting, its stop choices and Saving. Processing and idle
    /// leave the pill: Saving holds for `savingHold`, then fades unless a
    /// dictation claimed the pill; an interrupted meeting leaves its issue.
    func showMeeting(_ snapshot: MeetingSnapshot, shown: MeetingConfirmShown?) {
        meetingShown = shown
        meetingID = snapshot.id
        let now = ProcessInfo.processInfo.systemUptime
        let ours = pillView.content == .meeting || pillView.content == .meetingSaving
        guard let state = MeetingPillState(snapshot) else {
            if ours { endMeeting(issue: snapshot.phase == .idle ? snapshot.issue : nil, now: now) }
            return
        }
        if state.phase == .saving {
            if pillView.content != .meetingSaving {
                if !ours { pillView.timeline.reset() }
                show(.meetingSaving)
                savingSince = now
                startTimer()
            }
        } else if pillView.content != .meeting {
            sketchSession = nil
            pillView.timeline.reset()
            show(.meeting)
        }
        meetingState = state
        pillView.elapsed = state.elapsed
        if state.phase != .saving {
            pillView.timeline.push(elapsedMs: Self.milliseconds(state.elapsed), you: state.you, other: state.other)
            pillView.recordingNotice = state.notice
        }
        refreshClockWidth()
        updateLane()
        breathe(now)
        if now - lastRedraw >= RecordingOverlayFormat.redrawInterval(reduceMotion: reduceMotion) {
            lastRedraw = now
            pillView.needsDisplay = true
        }
    }

    private func endMeeting(issue: String?, now: TimeInterval) {
        let remaining = max(0, (savingSince ?? now) + Self.savingHold - now)
        meetingState = nil
        guard let issue else {
            dismiss(after: remaining, holdWhileHovered: false)
            return
        }
        dismissWorkItem?.cancel()
        let workItem = DispatchWorkItem { [weak self] in
            guard let self, pillView.content == .meetingSaving || pillView.content == .meeting else { return }
            showError(MeetingPillState.firstSentence(issue), keepUntilClicked: true)
        }
        dismissWorkItem = workItem
        DispatchQueue.main.asyncAfter(deadline: .now() + remaining, execute: workItem)
    }

    /// Drawings during a meeting band its strip until another session takes the pill.
    func beginMeetingSketches(session: UInt64) {
        sketchSession = session
    }

    @objc private func displayOptionsDidChange(_ notification: Notification) {
        lastRedraw = 0
        pillView.needsDisplay = true
    }

    private var reduceMotion: Bool {
        NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
    }

    private func startTimer() {
        timer?.invalidate()
        lastRedraw = 0
        let interval = RecordingOverlayFormat.sampleInterval
        let timer = Timer(
            timeInterval: interval,
            target: self,
            selector: #selector(tick(_:)),
            userInfo: nil,
            repeats: true
        )
        timer.tolerance = interval / 10
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
        timer.fire()
    }

    private static func milliseconds(_ seconds: TimeInterval) -> UInt64 {
        UInt64(max(0, seconds * 1_000))
    }

    private func makePanel() -> NSPanel {
        let panel = PillPanel(
            contentRect: NSRect(origin: .zero, size: pillView.frame.size),
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: false
        )
        panel.backgroundColor = .clear
        panel.isOpaque = false
        panel.hasShadow = false
        panel.isFloatingPanel = true
        panel.becomesKeyOnlyIfNeeded = true
        panel.hidesOnDeactivate = false
        panel.ignoresMouseEvents = true
        panel.acceptsMouseMovedEvents = true
        panel.level = .screenSaver
        panel.collectionBehavior = [
            .canJoinAllSpaces,
            .canJoinAllApplications,
            .fullScreenAuxiliary,
            .stationary,
            .ignoresCycle,
        ]
        panel.animationBehavior = .none
        panel.isReleasedWhenClosed = false
        panel.contentView = stage
        return panel
    }

    /// Sizes the panel for the current content. The bottom edge stays put,
    /// so the strip never moves under the pointer when the action row appears.
    @objc private func screensChanged() {
        if isPresented { layoutPanel() }
    }

    private func layoutPanel() {
        guard !dragging else { return }
        let base = NSSize(width: PillView.width, height: PillView.rowHeight)
        let width = PillView.width(forClock: pillView.clockText)
        let displays = PillDisplay.current
        guard var origin = position.origin(size: base, displays: displays, preferredDisplayID: PillDisplay.mainID) else {
            stage.layoutPill(width: width, laneBelow: false)
            panel.setContentSize(stage.frame.size)
            return
        }
        origin.x -= (width - base.width) / 2
        let pill = NSRect(origin: origin, size: NSSize(width: width, height: base.height))
        stage.layoutPill(width: width, laneBelow: PillPosition.laneBelow(pill, displays: displays))
        panel.setFrame(NSRect(origin: NSPoint(x: origin.x - PillStage.marginX, y: origin.y - PillStage.marginY),
                              size: stage.frame.size), display: true)
        followPointer()
    }
}
