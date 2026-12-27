import AppKit
import ApplicationServices
import AVFoundation
import CoreAudio
import CoreGraphics
import Darwin
import FluidAudio
import Foundation


@MainActor
final class KoettController: NSObject {
    enum State {
        case loading
        case ready
        case recording
        case transcribing
        case media
        case assistantRecording
        case assistantWorking
    }

    enum RecordingMode: String {
        case hold
        case toggle
    }

    let pasteDiagnostics: PasteDiagnostics
    lazy var pasteCoordinator = PasteCoordinator(
        snapshot: { [weak self] in self?.pasteSnapshot() ?? PasteSnapshot(targetFailure: .noTarget) },
        postEvent: { [weak self] in self?.postPasteEvent(flags: $0) ?? false },
        record: { [weak self] in self?.pasteDiagnostics.record($0) }
    )
    lazy var meeting = makeMeetingController()
    let meetingUI = MeetingUIState()
    let meetingModels = MeetingModels()
    let meetingFailurePanel = MeetingFailurePanel()
    var controlRequested = false
    var controlServer: LocalControlServer?
    var automaticPasteTarget: PasteTarget?
    var mediaPauseTask: Task<Void, Never>?
    let speechEngine: SpeechEngine
    var transcriptStore: TranscriptStore { transcriptPersistence.history }
    let historyAudioStore: HistoryAudioStore
    let mediaTranscriptStore = MediaTranscriptStore()
    let failedRecordingStore: FailedRecordingStore
    var failedTranscriptStore: FailedTranscriptStore { transcriptPersistence.recovery }
    let transcriptPersistence: TranscriptPersistence
    var historyWindow: HistoryWindowController?
    var dictionaryWindow: DictionaryWindowController?
    let dictionaryStore: DictionaryStore
    let replacementStore: ReplacementStore
    let vocabularyBooster = VocabularyBooster()
    let recordingOverlay = RecordingOverlayController()
    lazy var assistantPanel = AssistantPanelController()
    lazy var assistantClient = AssistantClient()
    lazy var assistantSpeech = CartesiaSpeechOutput()
    enum BatchTranscriber {
        case cohere(any CohereTranscribing)
        case cohereMetal(any CohereMetalTranscribing)
        case parakeet(AsrManager)
    }
    var batchTranscriber: BatchTranscriber?
    var loadFallback: () async throws -> any CohereTranscribing = { try await CohereTranscriber.load(.transcribe2Nano) }
    private var keepWarm: Task<Void, Never>?
    let nemotronAdapter: NemotronStreamingAdapter?
    private(set) var startSound: AVAudioPlayer?
    private(set) var stopSound: AVAudioPlayer?
    private(set) var recordingSoundError: String?
    var soundSettings: SoundSettingsWindow?
    var loginPreference = LoginPreference()
    var recordingMode: RecordingMode
    var dictationShortcut: ShortcutBinding
    var mediaShortcut: ShortcutBinding
    var assistantShortcut: ShortcutBinding
    private(set) lazy var meetingShortcut = Self.loadShortcut(key: "meetingShortcut", defaults: microphoneDefaults) ?? .defaultMeeting
    var assistantProvider: AssistantProvider
    var assistantVoice: AssistantVoice
    var assistantSpeechEnabled: Bool
    var s1MiniEnabled: Bool
    var drawWhileDictating: Bool
    var drawKey: DrawKey
    var pinSelectedText: Bool
    let sketchFrames = SketchFrames()
    let sketchOverlay = SketchOverlay()
    var appUpdater: AppUpdater?
    lazy var permissionsWindow = makePermissionsWindow()
    var s1MiniStyle: S1MiniStyle
    var s1MiniStructure: S1MiniStructure
    var s1MiniContext: S1MiniContext
    var s1MiniCleaner: S1MiniCleaner?
    var speechDetector: VadManager?
    var speechDetectorLoad: Task<Void, Never>?
    lazy var formattingPopover = FormattingPopoverController(controller: self)
    lazy var escapeMonitor = EscapeKeyMonitor { [weak self] in self?.handleDictationEscape() }
    private var dictationModifierState = ModifierShortcutState()
    private var mediaModifierState = ModifierShortcutState()
    private var assistantModifierState = ModifierShortcutState()
    var drawLockKeyDown = false
    var drawLockUndoKey = DrawLockUndoKey()
    var state = State.loading {
        didSet {
            if state != oldValue {
                if state != .recording {
                    drawLockKeyDown = false
                    drawLockUndoKey = DrawLockUndoKey()
                    if oldValue == .recording {
                        meeting.endDictation()
                    }
                }
                refreshDrawingKeyTap()
                rebuildMenu()
                refreshMicrophoneMonitorTarget()
                if state == .ready {
                    activeDictationID = nil
                    automaticPasteTarget = nil
                    if controlRequested { startLocalControl() }
                    if oldValue == .recording || oldValue == .transcribing {
                        restoreMeetingPillIfNeeded()
                    }
                }
                if !meeting.state.reservesForeground {
                    microphonePreview?.refresh()
                }
                soundSettings?.refresh()
                refreshEscapeMonitor()
                refreshCaptureWatch()
                refreshKeepWarm()
                appUpdater?.stateDidChange()
            }
        }
    }
    /// The dictation that Cancel and Esc still apply to. Cleared once its text
    /// is delivered or saved, when it is cancelled, and when Koett returns to ready.
    var activeDictationID: UInt64? {
        didSet { refreshEscapeMonitor() }
    }
    var lastDictationID: UInt64 = 0
    var dictationTask: Task<Void, Never>?
    var captureWatch: Timer?
    var recordingDeadline: RecordingDeadline?
    var microphoneSelection: MicrophoneSelection
    let microphoneDefaults: UserDefaults
    let availableMicrophones: @MainActor () throws -> [MicrophoneDevice]
    let defaultMicrophoneID: @MainActor () throws -> AudioDeviceID
    var microphonePreview: (any MicrophonePreviewing)?
    var microphoneMonitor: MicrophoneAvailabilityMonitor?
    var recorder: MicrophoneRecorder?
    var recordingURL: URL?
    let assistantWork = AssistantWorkLifecycle()
    var nemotronRecorder: NemotronLiveRecorder?
    private var modifierEventTap: CFMachPort?
    private var modifierEventSource: CFRunLoopSource?
    var drawingEventTap: CFMachPort?
    var drawingEventSource: CFRunLoopSource?
    var modifierTapAvailable: Bool { modifierEventTap != nil }
    private var keyMonitor: Any?
    var statusItem: NSStatusItem?
    var isPreparing = false
    var isRelaunching = false
    var isCapturingShortcut = false
    var startupErrorMessage: String?
    var startupErrorCode: StartupErrorCode?
    var setupStatus = SetupStatus.checkingMicrophone
    var startupNoticeMessage: String?
    var lastTranscript: String?
    var lastTranscriptImage: Data?
    var lastTranscriptMenuActions = LastTranscriptMenuActionQueue()

    init(
        defaults: UserDefaults,
        speechEngine: SpeechEngine,
        pasteDiagnostics: PasteDiagnostics = PasteDiagnostics(),
        transcriptPersistence: TranscriptPersistence = TranscriptPersistence(),
        historyAudioStore: HistoryAudioStore = HistoryAudioStore(),
        failedRecordingStore: FailedRecordingStore = FailedRecordingStore(),
        availableMicrophones: @escaping @MainActor () throws -> [MicrophoneDevice] = MicrophoneDevices.available,
        defaultMicrophoneID: @escaping @MainActor () throws -> AudioDeviceID = MicrophoneDevices.defaultInputID
    ) throws {
        self.pasteDiagnostics = pasteDiagnostics
        self.transcriptPersistence = transcriptPersistence
        self.historyAudioStore = historyAudioStore
        self.failedRecordingStore = failedRecordingStore
        self.microphoneDefaults = defaults
        self.availableMicrophones = availableMicrophones
        self.defaultMicrophoneID = defaultMicrophoneID
        self.speechEngine = speechEngine
        microphoneSelection = MicrophoneSelection(defaults: defaults)
        dictionaryStore = DictionaryStore(defaults: defaults)
        replacementStore = ReplacementStore(defaults: defaults)
        nemotronAdapter = speechEngine == .nemotron
            ? NemotronStreamingAdapter()
            : nil
        recordingMode = RecordingMode(
            rawValue: defaults.string(forKey: "recordingMode") ?? ""
        ) ?? .toggle
        dictationShortcut = Self.loadShortcut(
            key: "dictationShortcut",
            defaults: defaults
        ) ?? ShortcutBinding.migratedDictation(
            defaults.string(forKey: "shortcut")
        )
        mediaShortcut = Self.loadShortcut(
            key: "mediaShortcut",
            defaults: defaults
        ) ?? .defaultMedia
        assistantShortcut = Self.loadShortcut(
            key: "assistantShortcut",
            defaults: defaults
        ) ?? .defaultAssistant
        assistantProvider = AssistantProvider(
            rawValue: defaults.string(forKey: "assistantProvider") ?? ""
        ) ?? .groq
        assistantVoice = AssistantVoice(
            rawValue: defaults.string(forKey: "assistantVoice") ?? ""
        ) ?? .katie
        assistantSpeechEnabled = defaults.bool(forKey: "assistantSpeechEnabled")
        let savedS1MiniStyle = defaults.string(forKey: "s1MiniStyle")
            .flatMap(S1MiniStyle.init(rawValue:))
        s1MiniEnabled = defaults.object(forKey: "s1MiniEnabled") as? Bool
            ?? (savedS1MiniStyle != nil)
        s1MiniStyle = savedS1MiniStyle ?? .semiCasual
        s1MiniStructure = defaults.string(forKey: "s1MiniStructure")
            .flatMap(S1MiniStructure.init(rawValue:)) ?? .prose
        s1MiniContext = defaults.string(forKey: "s1MiniContext")
            .flatMap(S1MiniContext.init(rawValue:)) ?? .general
        drawWhileDictating = defaults.bool(forKey: DrawKey.enabledDefaultsKey)
        drawKey = defaults.string(forKey: DrawKey.defaultsKey).flatMap(DrawKey.init(rawValue:)) ?? .shift
        pinSelectedText = defaults.object(forKey: DrawKey.pinSelectedTextDefaultsKey) as? Bool ?? true
        super.init()
        transcriptPersistence.importHistoryInBackground()
        do {
            lastTranscript = try transcriptStore.loadLastTranscript()
        } catch {
            fputs(
                "Warning: last transcript could not be loaded: \(error.localizedDescription)\n",
                stderr
            )
        }
        recordingOverlay.onLatestOutcomeChange = { [weak self] in
            self?.rebuildMenu()
        }
        let booster = vocabularyBooster
        dictionaryStore.onChange = { entries in
            Task { await booster.update(entries) }
        }
        recordingOverlay.onPasteAgain = { [weak self] in self?.pasteLastTranscriptNow() }
    }

    func prepare() async throws {
        setSetupStatus(.checkingMicrophone, showOverlay: false)
        guard await Self.microphonePermission() else {
            throw Self.failure(
                "Microphone access is not allowed. Enable it in System Settings > Privacy & Security > Microphone.",
                code: StartupErrorCode.microphone.rawValue
            )
        }

        setSetupStatus(.checkingAccessibility, showOverlay: false)
        guard AXIsProcessTrusted() else {
            throw Self.failure(
                "Allow Accessibility access in System Settings > Privacy & Security > Accessibility, then choose Retry Setup from the Koett menu.",
                code: StartupErrorCode.accessibility.rawValue
            )
        }

        // Prepare recording sounds after permission onboarding, rather than
        // opening the playback device during controller construction.
        prepareRecordingSounds()

        try await prepareBatchTranscriber()

        if s1MiniEnabled {
            setSetupStatus(.checkingModel("S1-mini"))
            print("Loading S1-mini by Superwhisper...")
            let cleaner = S1MiniCleaner()
            do {
                try await cleaner.prepare { [weak self] fraction in
                    Task { @MainActor [weak self] in
                        self?.setSetupStatus(
                            .download(model: "S1-mini", fraction: fraction)
                        )
                    }
                }
                s1MiniCleaner = cleaner
            } catch {
                s1MiniEnabled = false
                startupNoticeMessage = "S1-mini unavailable · Raw text active"
                fputs(
                    "Warning: S1-mini is unavailable for this launch: \(error.localizedDescription)\n",
                    stderr
                )
            }
        }

        if let nemotronAdapter {
            setSetupStatus(.checkingModel("Nemotron 560 ms"))
            print("Loading Nemotron 560 ms...")
            try await nemotronAdapter.prepare(
                progressHandler: fluidAudioProgressHandler(model: "Nemotron 560 ms")
            )
        }
    }

    private func prepareBatchTranscriber() async throws {
        let modelName = speechEngine.offlineEngine.displayName
        setSetupStatus(.checkingModel(modelName))
        print("Loading \(modelName)...")
        let progress = fluidAudioProgressHandler(model: modelName)
        switch speechEngine.offlineModel {
        case let .cohere(model):
            if model == .transcribe2Nano, CohereMetalTranscriber.isAvailable() {
                setSetupStatus(.loadingModel(modelName))
                do {
                    batchTranscriber = .cohereMetal(try await CohereMetalTranscriber.load())
                    return
                } catch {
                    fputs("Warning: Cohere on Metal is unavailable: \(error.localizedDescription)\n", stderr)
                }
            }
            let cohere = try await CohereTranscriber.load(model, progressHandler: progress) { [weak self] in
                await self?.setSetupStatus(.loadingModel(modelName))
            }
            setSetupStatus(.warmingModel(modelName))
            try await cohere.warmUp()
            batchTranscriber = .cohere(cohere)
        case let .parakeet(version):
            let manager = AsrManager(config: .default)
            let models = try await AsrModels.downloadAndLoad(version: version, progressHandler: progress)
            setSetupStatus(.loadingModel(modelName))
            try await manager.loadModels(models)
            setSetupStatus(.warmingModel(modelName))
            let layers = await manager.decoderLayerCount
            var decoder = TdtDecoderState.make(decoderLayers: layers)
            let silence = [Float](repeating: 0, count: 4_800)
            _ = try await manager.transcribe(silence, decoderState: &decoder)
            batchTranscriber = .parakeet(manager)
            startLoadingSpeechDetector()
            let booster = vocabularyBooster
            let dictionary = dictionaryStore.entries
            Task { await booster.update(dictionary) }
        }
    }

    enum TranscriptionPurpose {
        case dictation
        case ask
        case media
    }

    func transcribeAudio(
        _ url: URL,
        for purpose: TranscriptionPurpose,
        onProgress: (@Sendable (Double) -> Void)? = nil
    ) async throws -> ASRResult {
        switch batchTranscriber {
        case let .cohere(cohere):
            return try await cohere.transcribe(url, mode: purpose == .media ? .verbatim : .clean)
        case let .cohereMetal(metal):
            let mode: CohereAsrConfig.TranscriptMode = purpose == .media ? .verbatim : .clean
            do {
                return try await metal.transcribe(url, mode: mode)
            } catch {
                try Task.checkCancellation()
                fputs("Warning: Cohere on Metal failed; using Core ML: \(error.localizedDescription)\n", stderr)
                let fallback = try await loadFallback()
                batchTranscriber = .cohere(fallback)
                return try await fallback.transcribe(url, mode: mode)
            }
        case let .parakeet(manager):
            if purpose == .media {
                let layers = await manager.decoderLayerCount
                var decoder = TdtDecoderState.make(decoderLayers: layers)
                return try await manager.transcribe(url, decoderState: &decoder)
            }
            return try await DictationTranscriber.transcribe(
                url, using: manager, detector: speechDetector,
                boost: purpose == .dictation ? vocabularyBooster.boost : nil,
                onProgress: onProgress
            )
        case nil:
            throw Self.failure("The speech model is not ready.")
        }
    }

    func applyCohereSpelling(to text: String) -> String {
        switch batchTranscriber {
        case .cohere, .cohereMetal: DictionarySpelling.apply(text, entries: dictionaryStore.entries)
        case .parakeet, nil: text
        }
    }

    private func refreshKeepWarm() {
        keepWarm?.cancel()
        keepWarm = nil
        guard state == .recording || state == .assistantRecording, speechEngine != .nemotron,
              case let .cohereMetal(metal) = batchTranscriber else { return }
        keepWarm = Task {
            while !Task.isCancelled {
                try? await metal.keepWarm()
                try? await Task.sleep(for: .milliseconds(200))
            }
        }
    }

    func startLoadingSpeechDetector() {
        guard speechDetector == nil, speechDetectorLoad == nil else { return }
        speechDetectorLoad = Task { @MainActor [weak self] in
            let detector = await Self.loadSpeechDetector()
            self?.speechDetector = detector
            self?.speechDetectorLoad = nil
        }
    }

    nonisolated static func loadSpeechDetector() async -> VadManager? {
        do {
            let detector = try await VadManager(config: SpeechTrimmer.detectorConfig)
            _ = try await detector.process([Float](repeating: 0, count: VadManager.chunkSize))
            return detector
        } catch {
            fputs("Warning: silence trimming is off for this launch: \(error.localizedDescription)\n", stderr)
            return nil
        }
    }

    func start() async {
        guard state == .loading, !isPreparing else { return }
        isPreparing = true
        permissionsWindow.model.setupFailure = nil
        startupErrorMessage = nil
        startupErrorCode = nil
        startupNoticeMessage = nil
        startMicrophoneMonitoring()
        rebuildMenu()

        do {
            await waitForPermissions()
            try await prepare()
            try installHotkey()
            state = .ready
            print("Ready with \(speechEngine.displayName). Use the menu-bar icon to change the mode or shortcut.")
        } catch {
            startupErrorMessage = error.localizedDescription
            let nsError = error as NSError
            startupErrorCode = nsError.domain == "Koett"
                ? StartupErrorCode(rawValue: nsError.code)
                : nil
            fputs("Error: \(error.localizedDescription)\n", stderr)
        }

        isPreparing = false
        if startupErrorMessage == nil {
            setSetupStatus(.ready, showOverlay: startupNoticeMessage == nil)
            if let startupNoticeMessage {
                recordingOverlay.showError(startupNoticeMessage)
            }
            recoverTranscripts()
        } else {
            let message = SetupStatus.shortError(
                code: startupErrorCode,
                message: startupErrorMessage ?? ""
            )
            recordingOverlay.showError(message)
            permissionsWindow.model.setupFailure = message
            permissionsWindow.show(activate: false)
            rebuildMenu()
        }
    }

    func setSetupStatus(_ status: SetupStatus, showOverlay: Bool = true) {
        guard status != setupStatus else { return }
        setupStatus = status
        permissionsWindow.model.setupStatus = status
        statusItem?.button?.toolTip = status.menuTitle
        rebuildMenu()
        guard showOverlay else { return }
        if let fraction = status.progressFraction {
            recordingOverlay.showProgress(
                status.overlayTitle,
                accessibilityLabel: status.progressAccessibilityLabel
                    ?? status.overlayTitle,
                fraction: fraction
            )
        } else if status == .ready {
            recordingOverlay.showTransientStatus(status.overlayTitle)
        } else {
            recordingOverlay.showStatus(status.overlayTitle)
        }
    }

    private func fluidAudioProgressHandler(model: String) -> ProgressHandler {
        { [weak self] progress in
            Task { @MainActor [weak self] in
                guard let self else { return }
                switch progress.phase {
                case .listing:
                    self.setSetupStatus(.checkingModel(model))
                case .downloading(_, let totalFiles):
                    if totalFiles == 0 {
                        self.setSetupStatus(.loadingModel(model))
                    } else {
                        self.setSetupStatus(
                            .fluidAudioDownload(
                                model: model,
                                fraction: progress.fractionCompleted
                            )
                        )
                    }
                case .compiling:
                    self.setSetupStatus(.loadingModel(model))
                }
            }
        }
    }

    func installHotkey() throws {
        guard modifierEventTap == nil, keyMonitor == nil else { return }

        let eventMask = Self.shortcutEventMask
        guard let eventTap = CGEvent.tapCreate(
            tap: .cgSessionEventTap,
            place: .headInsertEventTap,
            options: .defaultTap,
            eventsOfInterest: eventMask,
            callback: { _, type, event, userInfo in
                guard let userInfo else {
                    return Unmanaged.passUnretained(event)
                }
                let controller = Unmanaged<KoettController>
                    .fromOpaque(userInfo)
                    .takeUnretainedValue()

                if type == .tapDisabledByTimeout || type == .tapDisabledByUserInput {
                    DispatchQueue.main.async {
                        controller.recoverModifierEventTap()
                    }
                    return Unmanaged.passUnretained(event)
                }

                guard let eventType = NSEvent.EventType(rawValue: UInt(type.rawValue)) else {
                    return Unmanaged.passUnretained(event)
                }
                let keyCode = UInt16(
                    event.getIntegerValueField(.keyboardEventKeycode)
                )
                let modifierKeyIsDown = CGEventSource.keyState(
                    .combinedSessionState,
                    key: CGKeyCode(keyCode)
                )
                let modifierFlags = UInt(event.flags.rawValue)
                let eventTimestamp = TimeInterval(event.timestamp) / 1_000_000_000
                DispatchQueue.main.async {
                    controller.handleShortcutEvent(
                        type: eventType,
                        keyCode: keyCode,
                        modifierFlags: modifierFlags,
                        eventTimestamp: eventTimestamp,
                        isRepeat: false,
                        modifierKeyIsDown: modifierKeyIsDown
                    )
                }
                return Unmanaged.passUnretained(event)
            },
            userInfo: Unmanaged.passUnretained(self).toOpaque()
        ) else {
            throw Self.failure("macOS could not install the modifier shortcut monitor.")
        }
        guard let eventSource = CFMachPortCreateRunLoopSource(
            kCFAllocatorDefault,
            eventTap,
            0
        ) else {
            throw Self.failure("macOS could not start the modifier shortcut monitor.")
        }

        let newKeyMonitor = NSEvent.addGlobalMonitorForEvents(
            matching: [.keyDown, .keyUp]
        ) { [weak self] event in
            let type = event.type
            let keyCode = event.keyCode
            let modifierFlags = event.modifierFlags.rawValue
            let eventTimestamp = event.timestamp
            let isRepeat = event.isARepeat
            DispatchQueue.main.async { [weak self] in
                self?.handleShortcutEvent(
                    type: type,
                    keyCode: keyCode,
                    modifierFlags: modifierFlags,
                    eventTimestamp: eventTimestamp,
                    isRepeat: isRepeat
                )
            }
        }

        guard let newKeyMonitor else {
            throw Self.failure("macOS could not install the key shortcut monitor.")
        }

        CFRunLoopAddSource(CFRunLoopGetMain(), eventSource, .commonModes)
        modifierEventTap = eventTap
        modifierEventSource = eventSource
        keyMonitor = newKeyMonitor
        enableModifierEventTap()
    }

    private func enableModifierEventTap() {
        if let modifierEventTap {
            CGEvent.tapEnable(tap: modifierEventTap, enable: true)
        }
    }

    private func recoverModifierEventTap() {
        enableModifierEventTap()
        resyncModifierState(
            modifierFlags: UInt(CGEventSource.flagsState(.combinedSessionState).rawValue),
            isKeyDown: { CGEventSource.keyState(.combinedSessionState, key: CGKeyCode($0)) }
        )
    }

    func resyncModifierState(modifierFlags flags: UInt, isKeyDown: (UInt16) -> Bool) {
        // keyState alone can read false for a held Right Option; flags report the device key.
        let keyState: (UInt16) -> Bool = { keyCode in
            isKeyDown(keyCode) || ModifierShortcutState.flagsReportKeyDown(keyCode: keyCode, modifierFlags: flags)
        }
        let dictationIsHeld = dictationModifierState.resync(
            binding: dictationShortcut,
            isKeyDown: keyState
        )
        mediaModifierState.resync(binding: mediaShortcut, isKeyDown: keyState)
        assistantModifierState.resync(binding: assistantShortcut, isKeyDown: keyState)

        if recordingMode == .hold,
           dictationShortcut.modifierOnly,
           state == .recording,
           !dictationIsHeld {
            stopRecording(releaseEventTimestamp: ProcessInfo.processInfo.systemUptime)
        }
    }

    func installMenu() {
        let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
        item.button?.image = NSImage(
            systemSymbolName: "waveform",
            accessibilityDescription: "Koett"
        )
        item.button?.toolTip = "Koett"
        statusItem = item
        rebuildMenu()
    }

    static let shortcutEventMask: CGEventMask = [CGEventType.flagsChanged, .leftMouseDown, .rightMouseDown, .otherMouseDown]
        .reduce(0) { $0 | (CGEventMask(1) << $1.rawValue) }

    func noteModifierInterruption() {
        dictationModifierState.noteKeyDown()
        mediaModifierState.noteKeyDown()
        assistantModifierState.noteKeyDown()
    }

    func handleShortcutEvent(
        type: NSEvent.EventType,
        keyCode: UInt16,
        modifierFlags: UInt,
        eventTimestamp: TimeInterval,
        isRepeat: Bool,
        modifierKeyIsDown: Bool? = nil
    ) {
        guard !isCapturingShortcut else { return }
        if type == .leftMouseDown || type == .rightMouseDown || type == .otherMouseDown {
            noteModifierInterruption()
            return
        }

        // A press or release during a drag is part of that drag, not a tap.
        if (type == .keyDown && !isRepeat) || (type == .flagsChanged && NSEvent.pressedMouseButtons != 0) {
            noteModifierInterruption()
        }

        let assistantModifierTransition = assistantModifierState.update(
            binding: assistantShortcut,
            type: type,
            keyCode: keyCode,
            modifierFlags: modifierFlags,
            keyIsDown: modifierKeyIsDown
        )
        let mediaModifierTransition = mediaModifierState.update(
            binding: mediaShortcut,
            type: type,
            keyCode: keyCode,
            modifierFlags: modifierFlags,
            keyIsDown: modifierKeyIsDown
        )
        let dictationModifierTransition = dictationModifierState.update(
            binding: dictationShortcut,
            type: type,
            keyCode: keyCode,
            modifierFlags: modifierFlags,
            keyIsDown: modifierKeyIsDown
        )
        if MeetingController.shortcutEnabled(in: microphoneDefaults),
           meetingShortcut.isAvailableForMeeting(
               dictation: dictationShortcut, media: mediaShortcut,
               assistant: AssistantAvailability.isEnabled ? assistantShortcut : nil,
               dictationUsesToggle: recordingMode == .toggle
           ),
           meetingShortcut.matchesDown(type: type, keyCode: keyCode, modifierFlags: modifierFlags, isRepeat: isRepeat) {
            meeting.sendShortcut()
            return
        }

        let assistantIsDown = AssistantAvailability.isEnabled && (assistantShortcut.modifierOnly
            ? assistantModifierTransition.releasedWithoutChord
            : assistantShortcut.matchesDown(
                type: type,
                keyCode: keyCode,
                modifierFlags: modifierFlags,
                isRepeat: isRepeat
            )
        )
        if assistantIsDown {
            toggleAssistant()
            return
        }

        let mediaIsDown = mediaShortcut.modifierOnly
            ? mediaModifierTransition.down
            : mediaShortcut.matchesDown(
                type: type,
                keyCode: keyCode,
                modifierFlags: modifierFlags,
                isRepeat: isRepeat
            )
        if mediaIsDown {
            startMediaTranscription()
            return
        }

        let isDown = dictationShortcut.modifierOnly
            ? dictationModifierTransition.down
            : dictationShortcut.matchesDown(
                type: type,
                keyCode: keyCode,
                modifierFlags: modifierFlags,
                isRepeat: isRepeat
            )
        let isUp = dictationShortcut.modifierOnly
            ? dictationModifierTransition.up
            : dictationShortcut.matchesUp(
                type: type,
                keyCode: keyCode,
                modifierFlags: modifierFlags
            )

        switch recordingMode {
        case .hold:
            if isDown {
                startRecordingIfReady()
            } else if isUp, state == .recording {
                stopRecording(releaseEventTimestamp: eventTimestamp)
            }
        case .toggle:
            let shouldToggle = dictationShortcut.modifierOnly
                ? dictationModifierTransition.releasedWithoutChord
                : isDown
            if shouldToggle {
                toggleRecording(eventTimestamp: eventTimestamp)
            }
        }
    }

    @objc func useToggleMode() {
        setRecordingMode(.toggle)
    }

    @objc func useCohereTranscribe2NanoModel() {
        setSpeechEngine(.cohereTranscribe2Nano)
    }

    @objc func useCohereTranscribe2Model() {
        setSpeechEngine(.cohereTranscribe2)
    }

    @objc func useParakeetV3Model() {
        setSpeechEngine(.parakeetV3)
    }

    @objc func useParakeet110MModel() {
        setSpeechEngine(.parakeet110m)
    }

    @objc func useNemotronModel() {
        setSpeechEngine(.nemotron)
    }

    @objc func useHoldMode() {
        setRecordingMode(.hold)
    }

    @objc func openAccessibilitySettings() {
        guard let url = URL(
            string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
        ), NSWorkspace.shared.open(url) else {
            fputs("Error: Accessibility settings could not open.\n", stderr)
            return
        }
    }

    @objc func openMicrophoneSettings() {
        guard let url = URL(
            string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
        ), NSWorkspace.shared.open(url) else {
            fputs("Error: Microphone settings could not open.\n", stderr)
            return
        }
    }

    @objc func showSetupError() {
        guard let startupErrorMessage else { return }
        let alert = NSAlert()
        alert.messageText = "Koett setup failed"
        alert.informativeText = startupErrorMessage
        alert.addButton(withTitle: "OK")
        _ = NSRunningApplication.current.activate(options: [.activateAllWindows])
        NSApp.activate(ignoringOtherApps: true)
        _ = alert.runModal()
    }

    @objc func openTranscripts() {
        // Wait for status-menu tracking to finish before activating a window.
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            let engines = installedRetranscribeEngines()
            if historyWindow == nil {
                historyWindow = HistoryWindowController(
                    store: transcriptStore,
                    dictionary: dictionaryStore,
                    meetingRoot: meeting.root,
                    availableEngines: engines,
                    retranscribe: { [weak self] record, audio, option in
                        guard let self else { throw HistoryFailure(message: "Koett is no longer available.") }
                        return try await self.retranscribeHistoryRecord(record, audio: audio, option: option)
                    }
                ) { [weak self] in
                    guard let self, canStartDictation else { return }
                    NSApp.hide(nil)
                    startRecordingIfReady()
                }
            } else {
                historyWindow?.model.updateAvailableEngines(engines)
            }
            historyWindow?.show()
        }
    }

    static let offlineRetranscribeEngines: [SpeechEngine] = [
        .cohereTranscribe2Nano,
        .cohereTranscribe2,
        .parakeetV3,
        .parakeet110m,
    ]

    func isSpeechEngineLocallyAvailable(_ engine: SpeechEngine) -> Bool {
        let target = engine.offlineEngine
        if target == speechEngine.offlineEngine && batchTranscriber != nil {
            return true
        }
        let fileManager = FileManager.default
        let root = MLModelConfigurationUtils.defaultModelsDirectory()
        switch target.offlineModel {
        case let .cohere(model):
            if model == .transcribe2Nano && CohereMetalTranscriber.isAvailable() {
                return true
            }
            let directory = root.appendingPathComponent(model.repo.folderName, isDirectory: true)
            return ModelNames.CohereTranscribe.requiredModels.allSatisfy {
                fileManager.fileExists(atPath: directory.appendingPathComponent($0).path)
            }
        case let .parakeet(version):
            let candidates: [String] = switch version {
            case .v3: ["parakeet-tdt-0.6b-v3-coreml", "parakeet-tdt-0.6b-v3"]
            case .tdtCtc110m: ["parakeet-tdt-ctc-110m-coreml", "parakeet-tdt-ctc-110m"]
            default: ["parakeet-tdt-0.6b-v2-coreml", "parakeet-tdt-0.6b-v2"]
            }
            return candidates.contains { folder in
                let encoder = root
                    .appendingPathComponent(folder, isDirectory: true)
                    .appendingPathComponent("Encoder.mlmodelc")
                return fileManager.fileExists(atPath: encoder.path)
            }
        }
    }

    func installedRetranscribeEngines() -> [SpeechEngine] {
        Self.offlineRetranscribeEngines.filter { isSpeechEngineLocallyAvailable($0) }
    }

    func retranscribeHistoryRecord(
        _ record: TranscriptRecord,
        audio: TranscriptAudio?,
        option: RetranscribeOption
    ) async throws -> RetranscribeResult {
        switch option {
        case .reapplyDictionary:
            let baseText = record.rawText ?? record.text
            let spelled = DictionarySpelling.apply(baseText, entries: dictionaryStore.entries)
            let updatedText = replacementStore.apply(spelled)
            let modelName = record.model.hasSuffix(" + Custom Words")
                ? record.model
                : "\(record.model) + Custom Words"
            return RetranscribeResult(
                model: modelName,
                text: updatedText,
                rawText: record.rawText ?? baseText,
                asrMS: 0
            )
        case let .engine(engine):
            let target = engine.offlineEngine
            guard let audio else {
                throw HistoryFailure(message: "Original audio is no longer available.")
            }
            let audioURL = URL(fileURLWithPath: audio.audioPath)
            guard FileManager.default.fileExists(atPath: audioURL.path) else {
                throw HistoryFailure(message: "Original audio file is no longer available.")
            }
            guard isSpeechEngineLocallyAvailable(target) else {
                throw HistoryFailure(message: "\(target.displayName) is not installed locally.")
            }
            let startedAt = ProcessInfo.processInfo.systemUptime
            let result: ASRResult
            if target == speechEngine.offlineEngine && batchTranscriber != nil {
                result = try await transcribeAudio(audioURL, for: .dictation)
            } else {
                switch target.offlineModel {
                case let .cohere(model):
                    if model == .transcribe2Nano && CohereMetalTranscriber.isAvailable() {
                        let metal = try await CohereMetalTranscriber.load()
                        result = try await metal.transcribe(audioURL, mode: .clean)
                    } else {
                        let cohere = try await CohereTranscriber.load(model)
                        result = try await cohere.transcribe(audioURL, mode: .clean)
                    }
                case let .parakeet(version):
                    let manager = AsrManager(config: .default)
                    let models = try await AsrModels.downloadAndLoad(version: version)
                    try await manager.loadModels(models)
                    result = try await DictationTranscriber.transcribe(
                        audioURL,
                        using: manager,
                        detector: speechDetector,
                        boost: vocabularyBooster.boost
                    )
                }
            }
            let asrMS = Int64(((ProcessInfo.processInfo.systemUptime - startedAt) * 1_000).rounded())
            let rawHeard = result.text.trimmingCharacters(in: .whitespacesAndNewlines)
            let spelled = DictionarySpelling.apply(rawHeard, entries: dictionaryStore.entries)
            let finalText = replacementStore.apply(spelled)
            return RetranscribeResult(
                model: target.displayName,
                text: finalText,
                rawText: finalText == rawHeard ? nil : rawHeard,
                asrMS: max(0, asrMS)
            )
        }
    }

    @objc func openDictionary() {
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            if dictionaryWindow == nil {
                dictionaryWindow = DictionaryWindowController(
                    store: dictionaryStore, replacements: replacementStore, booster: vocabularyBooster
                )
            }
            dictionaryWindow?.show()
        }
    }

    @objc func bindDictationShortcut() {
        guard state == .ready else { return }
        DispatchQueue.main.async { [weak self] in
            self?.captureDictationShortcut()
        }
    }

    private func captureDictationShortcut() {
        guard state == .ready else { return }
        isCapturingShortcut = true
        defer {
            DispatchQueue.main.async { [weak self] in
                self?.isCapturingShortcut = false
            }
        }
        guard let binding = ShortcutCapture.run(title: "Set Dictation Shortcut") else {
            return
        }
        guard !ShortcutBinding.shortcutsConflict(
            dictation: binding,
            media: mediaShortcut,
            dictationUsesToggle: recordingMode == .toggle
        ) else {
            showShortcutConflict(
                with: "Media Shortcut",
                binding: mediaShortcut
            )
            return
        }
        guard !AssistantAvailability.isEnabled || !ShortcutBinding.shortcutsConflict(
            dictation: binding,
            media: assistantShortcut,
            dictationUsesToggle: recordingMode == .toggle
        ) else {
            showShortcutConflict(
                with: "Ask Shortcut",
                binding: assistantShortcut
            )
            return
        }
        dictationShortcut = binding
        dictationModifierState.reset()
        saveShortcut(binding, key: "dictationShortcut")
        rebuildMenu()
    }

    @objc func bindMediaShortcut() {
        guard state == .ready else { return }
        DispatchQueue.main.async { [weak self] in
            self?.captureMediaShortcut()
        }
    }

    @objc func bindAssistantShortcut() {
        guard AssistantAvailability.isEnabled, state == .ready else { return }
        DispatchQueue.main.async { [weak self] in
            self?.captureAssistantShortcut()
        }
    }

    private func captureMediaShortcut() {
        guard state == .ready else { return }
        isCapturingShortcut = true
        defer {
            DispatchQueue.main.async { [weak self] in
                self?.isCapturingShortcut = false
            }
        }
        guard let binding = ShortcutCapture.run(title: "Set Media Shortcut") else {
            return
        }
        guard !ShortcutBinding.shortcutsConflict(
            dictation: dictationShortcut,
            media: binding,
            dictationUsesToggle: recordingMode == .toggle
        ) else {
            showShortcutConflict(
                with: "Dictation Shortcut",
                binding: dictationShortcut
            )
            return
        }
        guard !AssistantAvailability.isEnabled || !binding.conflicts(with: assistantShortcut) else {
            showShortcutConflict(
                with: "Ask Shortcut",
                binding: assistantShortcut
            )
            return
        }
        mediaShortcut = binding
        mediaModifierState.reset()
        saveShortcut(binding, key: "mediaShortcut")
        rebuildMenu()
    }

    private func captureAssistantShortcut() {
        guard AssistantAvailability.isEnabled, state == .ready else { return }
        isCapturingShortcut = true
        defer {
            DispatchQueue.main.async { [weak self] in
                self?.isCapturingShortcut = false
            }
        }
        guard let binding = ShortcutCapture.run(title: "Set Ask Shortcut") else {
            return
        }
        guard !ShortcutBinding.shortcutsConflict(
            dictation: dictationShortcut,
            media: binding,
            dictationUsesToggle: recordingMode == .toggle
        ) else {
            showShortcutConflict(
                with: "Dictation Shortcut",
                binding: dictationShortcut
            )
            return
        }
        guard !binding.conflicts(with: mediaShortcut) else {
            showShortcutConflict(
                with: "Media Shortcut",
                binding: mediaShortcut
            )
            return
        }
        assistantShortcut = binding
        assistantModifierState.reset()
        saveShortcut(binding, key: "assistantShortcut")
        rebuildMenu()
    }

    @objc func resetShortcuts() {
        guard state == .ready else { return }
        dictationShortcut = .defaultDictation
        mediaShortcut = .defaultMedia
        if AssistantAvailability.isEnabled { assistantShortcut = .defaultAssistant }
        dictationModifierState.reset()
        mediaModifierState.reset()
        assistantModifierState.reset()
        saveShortcut(dictationShortcut, key: "dictationShortcut")
        saveShortcut(mediaShortcut, key: "mediaShortcut")
        if AssistantAvailability.isEnabled { saveShortcut(assistantShortcut, key: "assistantShortcut") }
        microphoneDefaults.set(false, forKey: "meetingShortcutEnabled")
        try? configureMeetingShortcut(.defaultMeeting)
        rebuildMenu()
    }

    @objc func retrySetup() {
        Task { @MainActor [weak self] in
            await self?.start()
        }
    }

    private func setRecordingMode(_ mode: RecordingMode) {
        guard state == .ready else { return }
        if mode == .hold {
            if ShortcutBinding.shortcutsConflict(
                dictation: dictationShortcut,
                media: mediaShortcut,
                dictationUsesToggle: false
            ) {
                showShortcutConflict(
                    with: "Media Shortcut",
                    binding: mediaShortcut
                )
                return
            }
            if AssistantAvailability.isEnabled && ShortcutBinding.shortcutsConflict(
                dictation: dictationShortcut,
                media: assistantShortcut,
                dictationUsesToggle: false
            ) {
                showShortcutConflict(
                    with: "Ask Shortcut",
                    binding: assistantShortcut
                )
                return
            }
        }
        recordingMode = mode
        UserDefaults.standard.set(mode.rawValue, forKey: "recordingMode")
        rebuildMenu()
    }

    private func setSpeechEngine(_ newEngine: SpeechEngine) {
        guard beginRelaunch(to: newEngine) else { return }
        relaunch(with: newEngine)
    }

    var canStartMeeting: Bool {
        state == .ready && !meeting.state.reservesForeground && !isRelaunching && appUpdater?.gate.isInstalling != true
    }

    var canStartDictation: Bool {
        state == .ready && meeting.state.allowsConcurrentDictation && !isRelaunching && appUpdater?.gate.isInstalling != true
    }

    var canStartSession: Bool { canStartMeeting }

    var isIdleForUpdates: Bool {
        state == .ready && !meeting.state.reservesForeground && !isRelaunching && activeDictationID == nil
            && (!recordingOverlay.isPresented || appUpdater?.gate.hasReservationNotice == true) && !transcriptPersistence.hasVolatileTranscripts
    }

    func configureUpdates() {
        appUpdater = AppUpdater(isIdle: { [weak self] in self?.isIdleForUpdates == true },
                                changed: { [weak self] in self?.rebuildMenu() })
        recordingOverlay.onPresentationChange = { [weak self] in self?.appUpdater?.stateDidChange() }
        appUpdater?.stateDidChange()
    }

    @objc func checkForUpdates() { appUpdater?.checkForUpdates() }

    func beginRelaunch(to newEngine: SpeechEngine) -> Bool {
        guard newEngine != speechEngine,
              !isPreparing,
              !isRelaunching,
              appUpdater?.gate.isInstalling != true,
              prepareTermination() == .terminateNow else { return false }

        isRelaunching = true
        rebuildMenu()
        return true
    }

    func relaunch(with engine: SpeechEngine) {
        let argument = engine.launchArgument
        let bundleURL = Bundle.main.bundleURL
        if bundleURL.pathExtension == "app" {
            let configuration = NSWorkspace.OpenConfiguration()
            configuration.activates = false
            configuration.arguments = [argument]
            configuration.createsNewApplicationInstance = true
            NSWorkspace.shared.openApplication(
                at: bundleURL,
                configuration: configuration
            ) { [weak self] _, error in
                Task { @MainActor in
                    guard let self else { return }
                    if let error {
                        self.isRelaunching = false
                        self.rebuildMenu()
                        fputs(
                            "Error: Koett could not restart: \(error.localizedDescription)\n",
                            stderr
                        )
                        return
                    }
                    UserDefaults.standard.set(engine.rawValue, forKey: "speechEngine")
                    NSApplication.shared.terminate(nil)
                }
            }
            return
        }

        do {
            let process = Process()
            process.executableURL = URL(
                fileURLWithPath: CommandLine.arguments[0]
            ).standardizedFileURL
            process.arguments = [argument]
            try process.run()
            UserDefaults.standard.set(engine.rawValue, forKey: "speechEngine")
            NSApplication.shared.terminate(nil)
        } catch {
            isRelaunching = false
            rebuildMenu()
            fputs("Error: Koett could not restart: \(error.localizedDescription)\n", stderr)
        }
    }

    private static func microphonePermission() async -> Bool {
        switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .authorized:
            return true
        case .notDetermined:
            return await AVCaptureDevice.requestAccess(for: .audio)
        default:
            return false
        }
    }

    func prepareRecordingSounds() {
        guard RecordingSoundPreferences(defaults: microphoneDefaults).enabled else {
            startSound?.stop()
            stopSound?.stop()
            return
        }
        do {
            if startSound == nil { startSound = try AVAudioPlayer(data: RecordingStartCue.waveData()) }
            if stopSound == nil {
                stopSound = try AVAudioPlayer(contentsOf: URL(fileURLWithPath: "/System/Library/Sounds/Basso.aiff"))
            }
            guard startSound?.prepareToPlay() == true, stopSound?.prepareToPlay() == true else {
                throw Self.failure("Recording sounds could not prepare.")
            }
            recordingSoundError = nil
        } catch {
            recordingSoundError = "Sound unavailable"
            fputs("Recording sounds unavailable: \(error.localizedDescription)\n", stderr)
        }
    }

    static func failure(_ message: String, code: Int = 1) -> NSError {
        NSError(domain: "Koett", code: code, userInfo: [NSLocalizedDescriptionKey: message])
    }

    func configureMeetingShortcut(_ binding: ShortcutBinding) throws {
        guard binding.isAvailableForMeeting(
            dictation: dictationShortcut, media: mediaShortcut,
            assistant: AssistantAvailability.isEnabled ? assistantShortcut : nil,
            dictationUsesToggle: recordingMode == .toggle
        ) else {
            throw MeetingCommandError(code: "shortcut_conflict", message: "Choose a key chord that Koett does not already use.")
        }
        let encoded = try JSONEncoder().encode(binding)
        microphoneDefaults.set(encoded, forKey: "meetingShortcut")
        meetingShortcut = binding
    }

    private static func loadShortcut(
        key: String,
        defaults: UserDefaults
    ) -> ShortcutBinding? {
        guard let data = defaults.data(forKey: key) else { return nil }
        guard let binding = try? JSONDecoder().decode(ShortcutBinding.self, from: data),
              binding.isValid else {
            return nil
        }
        return binding
    }

    private func saveShortcut(_ binding: ShortcutBinding, key: String) {
        do {
            UserDefaults.standard.set(try JSONEncoder().encode(binding), forKey: key)
        } catch {
            fputs("Error: The shortcut could not be saved.\n", stderr)
        }
    }

    private func showShortcutConflict(
        with name: String,
        binding: ShortcutBinding
    ) {
        let alert = NSAlert()
        alert.messageText = "That conflicts with \(name)."
        alert.informativeText = "Current shortcut: \(binding.displayName)"
        alert.addButton(withTitle: "OK")
        _ = alert.runModal()
    }

    func promptForText(
        title: String,
        message: String,
        current: String,
        secure: Bool
    ) -> String? {
        let previousApplication = NSWorkspace.shared.frontmostApplication
        isCapturingShortcut = true
        defer {
            previousApplication?.activate(options: [])
            DispatchQueue.main.async { [weak self] in
                self?.isCapturingShortcut = false
            }
        }

        let alert = NSAlert()
        alert.messageText = title
        alert.informativeText = message
        alert.addButton(withTitle: "Save")
        alert.addButton(withTitle: "Cancel")

        let field: NSTextField = secure
            ? NSSecureTextField(frame: .zero)
            : NSTextField(frame: .zero)
        field.stringValue = current
        field.placeholderString = secure ? "API key" : nil
        field.frame = NSRect(x: 0, y: 0, width: 420, height: 24)
        alert.accessoryView = field

        _ = NSRunningApplication.current.activate(options: [.activateAllWindows])
        NSApp.activate(ignoringOtherApps: true)
        alert.window.initialFirstResponder = field
        return alert.runModal() == .alertFirstButtonReturn
            ? field.stringValue
            : nil
    }

}
