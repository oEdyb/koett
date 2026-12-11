import AppKit
import CoreGraphics

/// Text and optional contact sheet for one dictation.
struct SketchedDictation {
    let text: String
    let rawText: String?
    let sheet: Data?
    let frameCount: Int
    let drawingFailed: Bool
}

extension KoettController {
    static let sketchCaptureWait: Duration = .seconds(8)

    var effectiveDrawKey: DrawKey { DrawKey.effective(drawKey, dictation: dictationShortcut) }
    var drawLockShortcut: ShortcutBinding? {
        DrawLock.shortcut(dictation: dictationShortcut, media: mediaShortcut, mode: recordingMode,
                          voiceOverEnabled: NSWorkspace.shared.isVoiceOverEnabled)
    }

    func drawMenuItem() -> NSMenuItem {
        let menu = NSMenu(title: "Draw on Screen")
        let toggle = menuItem(
            title: "Draw & Pin While Dictating",
            action: #selector(toggleDrawWhileDictating),
            selected: drawWhileDictating
        )
        toggle.isEnabled = state == .ready
        menu.addItem(toggle)
        let lock = menuItem(title: drawLockMenuTitle, action: #selector(toggleDrawLock), selected: sketchOverlay.isLocked)
        lock.tag = Self.drawLockTag
        lock.isEnabled = state == .recording && sketchOverlay.isActive
        menu.addItem(lock)
        let undo = menuItem(title: "Undo Last Drawing", action: #selector(undoLastDrawing), selected: false)
        undo.tag = Self.sketchUndoTag
        undo.isEnabled = sketchesLive && sketchOverlay.canUndo
        menu.addItem(undo)
        let context = menuItem(title: "Include Page Details in Pins", action: #selector(togglePinContext),
                               selected: microphoneDefaults.object(forKey: "pinContext") as? Bool ?? true)
        context.isEnabled = state == .ready
        menu.addItem(context)
        let selection = menuItem(
            title: "Include Selected Text in Pins",
            action: #selector(togglePinSelectedText),
            selected: pinSelectedText
        )
        selection.isEnabled = state == .ready
        menu.addItem(selection)
        menu.addItem(.separator())
        for key in DrawKey.allCases {
            let item = menuItem(
                title: "Draw Key: \(key.displayName)",
                action: #selector(selectDrawKey(_:)),
                selected: effectiveDrawKey == key
            )
            item.representedObject = key.rawValue
            item.isEnabled = state == .ready && !key.conflicts(with: dictationShortcut)
            menu.addItem(item)
        }
        menu.addItem(.separator())
        let chordItem = menuItem(title: "", action: #selector(toggleSketchPasteChord(_:)), selected: false)
        chordItem.tag = Self.sketchPasteChordTag
        menu.addItem(chordItem)
        refreshSketchPasteChordItem(chordItem)
        let root = NSMenuItem(title: "Draw on Screen", action: nil, keyEquivalent: "")
        root.submenu = menu
        root.state = drawWhileDictating ? .on : .off
        return root
    }

    /// A dictation or a meeting owns the sketch overlay now.
    var sketchesLive: Bool { state == .recording || meetingUI.sketchMeeting != nil }

    @objc func undoLastDrawing() {
        guard sketchesLive else { return }
        sketchOverlay.undoLast()
    }

    private var drawLockMenuTitle: String {
        let title = sketchOverlay.isLocked ? "Finish Draw Lock" : "Draw Lock"
        return drawLockShortcut.map { "\(title) (\($0.displayName))" } ?? title
    }

    @objc func toggleDrawLock() {
        guard state == .recording, drawWhileDictating else { return }
        sketchOverlay.toggleLock()
    }

    func consumeDrawLockKey(type: NSEvent.EventType, keyCode: UInt16, modifierFlags: UInt, isRepeat: Bool) -> Bool {
        if let action = drawLockUndoKey.action(type: type, keyCode: keyCode, modifierFlags: modifierFlags,
                                              isRepeat: isRepeat, locked: state == .recording && sketchOverlay.isLocked) {
            noteModifierInterruption()
            if action == .undo { sketchOverlay.undoStroke() }
            return true
        }
        guard keyCode == 2 else { return false }
        if type == .keyUp, drawLockKeyDown {
            drawLockKeyDown = false
            return true
        }
        guard type == .keyDown else { return false }
        if drawLockKeyDown { return true }
        guard state == .recording, sketchOverlay.isActive,
              drawLockShortcut?.matchesDown(type: type, keyCode: keyCode,
                                           modifierFlags: modifierFlags, isRepeat: false) == true else { return false }
        drawLockKeyDown = true
        noteModifierInterruption()
        if !isRepeat { toggleDrawLock() }
        return true
    }

    /// Esc only leaves draw lock; it never cancels a dictation.
    func handleDictationEscape() {
        if state == .recording, sketchOverlay.isLocked {
            sketchOverlay.toggleLock()
        }
    }

    static let sketchUndoTag = 0x5344
    static let drawLockTag = 0x534C
    static let sketchPasteChordTag = 0x5343

    /// Names the app the sheet would paste into now and its chord. The status
    /// menu does not activate Koett, so the frontmost app is the paste target.
    func refreshSketchPasteChordItem(_ item: NSMenuItem) {
        let app = NSWorkspace.shared.frontmostApplication
        guard let bundleID = app?.bundleIdentifier, bundleID != Bundle.main.bundleIdentifier else {
            item.title = "Sketch Image Paste: Control-V in Terminals"
            item.representedObject = nil
            item.isEnabled = false
            item.state = .off
            return
        }
        let chord = SketchPasteChord.forApp(bundleID, overrides: SketchPasteChord.overrides(in: .standard))
        item.title = "Paste Sketch Image with Control-V in \(app?.localizedName ?? bundleID)"
        item.representedObject = bundleID
        item.isEnabled = true
        item.state = chord == .control ? .on : .off
    }

    func refreshSketchPasteChordItem(in menu: NSMenu) {
        let draw = menu.items.first { $0.submenu?.title == "Draw on Screen" }?.submenu
        draw?.item(withTag: Self.sketchUndoTag)?.isEnabled = sketchesLive && sketchOverlay.canUndo
        if let lock = draw?.item(withTag: Self.drawLockTag) {
            lock.title = drawLockMenuTitle
            lock.state = sketchOverlay.isLocked ? .on : .off
            lock.isEnabled = state == .recording && sketchOverlay.isActive
        }
        if let item = draw?.item(withTag: Self.sketchPasteChordTag) {
            refreshSketchPasteChordItem(item)
        }
    }

    @objc func toggleSketchPasteChord(_ sender: NSMenuItem) {
        guard let bundleID = sender.representedObject as? String else { return }
        SketchPasteChord.toggle(bundleID, in: .standard)
        refreshSketchPasteChordItem(sender)
    }

    @objc func toggleDrawWhileDictating() {
        guard state == .ready else { return }
        drawWhileDictating.toggle()
        UserDefaults.standard.set(drawWhileDictating, forKey: DrawKey.enabledDefaultsKey)
        if drawWhileDictating && !permissionsWindow.model.center.isGranted(.screenRecording) {
            showPermissions()
        }
        rebuildMenu()
    }

    @objc func togglePinContext() {
        guard state == .ready else { return }
        let current = microphoneDefaults.object(forKey: "pinContext") as? Bool ?? true
        microphoneDefaults.set(!current, forKey: "pinContext")
        rebuildMenu()
    }

    @objc func togglePinSelectedText() {
        guard state == .ready else { return }
        pinSelectedText.toggle()
        UserDefaults.standard.set(pinSelectedText, forKey: DrawKey.pinSelectedTextDefaultsKey)
        rebuildMenu()
    }

    @objc func selectDrawKey(_ sender: NSMenuItem) {
        guard state == .ready,
              let raw = sender.representedObject as? String,
              let key = DrawKey(rawValue: raw) else { return }
        drawKey = key
        UserDefaults.standard.set(key.rawValue, forKey: DrawKey.defaultsKey)
        rebuildMenu()
    }

    /// Every dictation opens a new sketch scope, with drawing on or off.
    func startSketching(session: UInt64, recorder: MicrophoneRecorder) {
        sketchFrames.begin(session)
        guard drawWhileDictating, let startedAt = recordingOverlay.recordingStartedAt else {
            sketchOverlay.discard()
            refreshDrawingKeyTap()
            return
        }
        let overlay = recordingOverlay
        sketchOverlay.start(SketchOverlay.Session(
            id: session,
            key: effectiveDrawKey,
            frames: sketchFrames,
            audioClock: { [weak recorder] in recorder?.currentTime ?? 0 },
            includeSelection: pinSelectedText,
            onUpdate: { update in overlay.applySketch(update, session: session) },
            includeContext: microphoneDefaults.object(forKey: "pinContext") as? Bool ?? true,
            onLockChange: { locked in
                overlay.showRecordingNotice(locked ? "Draw lock" : "Draw lock off")
                overlay.raiseAboveDrawing()
            }
        ), startedAt: startedAt)
        if !refreshDrawingKeyTap() {
            sketchOverlay.finish()
            recordingOverlay.recordFailure("Drawing shortcuts unavailable · Dictation continues")
        }
    }

    func discardSketches(_ session: UInt64) {
        sketchOverlay.discard()
        refreshDrawingKeyTap()
        sketchFrames.discard(session)
    }

    /// Waits for the dictation's captures and builds the bullets and sheet.
    /// Without sketches the text is unchanged.
    func sketchedDictation(
        text: String,
        rawText: String?,
        words: [TimedWord],
        session: UInt64
    ) async -> SketchedDictation {
        if await !sketchFrames.wait(session, timeout: Self.sketchCaptureWait) {
            sketchFrames.markCaptureFailed(session)
            fputs("Warning: sketch captures timed out; pasting the finished ones\n", stderr)
            sketchOverlay.abandonPendingCaptures(session)
        }
        let frames = sketchFrames.take(session)
        guard !frames.isEmpty else {
            return SketchedDictation(text: text, rawText: rawText, sheet: nil, frameCount: 0,
                                     drawingFailed: sketchFrames.hasFailedCaptures(session))
        }
        let summary = PinContext.annotate(
            SketchLinking.keyframeSummary(finalText: text, words: words, anchors: frames.map(\.start)),
            contexts: frames.map(\.context)
        )
        let sheet = SketchSheet.contactSheet(frames.map(\.image)).flatMap(SketchSheet.png)
        if sheet == nil { fputs("Warning: contact sheet could not be drawn\n", stderr) }
        return SketchedDictation(text: summary, rawText: text, sheet: sheet, frameCount: frames.count,
                                 drawingFailed: sheet == nil || sketchFrames.hasFailedCaptures(session))
    }

    /// Called after delivery, so the window never takes focus before Command-V.
    func showPermissionsIfSketchesNeededScreen() {
        guard sketchOverlay.takeFailedCaptures() > 0,
              !permissionsWindow.model.center.isGranted(.screenRecording) else { return }
        showPermissions()
    }

    func deliverSketch(
        text: String,
        png: Data,
        prepared: Bool? = nil,
        pasteboard: NSPasteboard = .general,
        persist: () -> TranscriptPersistence.Outcome = {
            TranscriptPersistence.Outcome(historySaved: false, recoveryURL: nil, lastTranscriptSaved: false, warning: nil)
        }
    ) async throws -> SketchDelivery {
        let target = automaticPasteTarget?.identity.bundleID ?? NSWorkspace.shared.frontmostApplication?.bundleIdentifier
        let chord = SketchPasteChord.forApp(target, overrides: SketchPasteChord.overrides(in: .standard))
        return try await SketchPaste.deliver(
            png: png, text: text, pasteboard: pasteboard,
            postImage: { self.postPasteKey(flags: chord.flags) },
            postText: pasteAtCursor,
            prepareImage: {
                if let prepared { return prepared }
                return await self.pasteCoordinator.prepare(stage: .sketchImage)
            },
            prepareText: { await self.pasteCoordinator.prepare(stage: .sketchText) },
            clipboardFailure: { self.pasteCoordinator.externalFailure($0) },
            persist: persist
        )
    }
}
