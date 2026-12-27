import AppKit
import ApplicationServices
import AVFoundation
import CoreGraphics
import Darwin
import FluidAudio
import Foundation

struct PreparedDictation {
    let text: String
    let model: String
    let rawText: String?
}

extension KoettController {
    func toggleRecording(eventTimestamp: TimeInterval) {
        switch state {
        case .ready:
            startRecordingIfReady()
        case .recording:
            stopRecording(releaseEventTimestamp: eventTimestamp)
        case .transcribing, .loading, .media, .assistantRecording, .assistantWorking:
            return
        }
    }

    func showUpdateReservationNoticeIfNeeded() {
        if appUpdater?.gate.takeReservationNotice() == true {
            recordingOverlay.showError("Installing update · Try again shortly")
        }
    }

    func startRecordingIfReady() {
        guard canStartDictation else {
            showUpdateReservationNoticeIfNeeded()
            return
        }
        if AssistantAvailability.isEnabled { assistantSpeech.stop() }
        do {
            try startRecording()
        } catch {
            meeting.endDictation()
            state = .ready
            recordingOverlay.showError(
                (error as NSError).domain == "Koett.Microphone"
                    ? "Microphone unavailable · See menu"
                    : DictationFailurePresentation.message(
                        error: error.localizedDescription,
                        transcriptionCompleted: false,
                        audioSaved: false
                    )
            )
            fputs("Error: \(error.localizedDescription)\n", stderr)
        }
    }

    func startRecording() throws {
        defer {
            if state == .ready && !meeting.state.reservesForeground { microphonePreview?.refresh() }
        }
        switch speechEngine {
        case .cohereTranscribe2Nano, .cohereTranscribe2, .parakeetV3, .parakeet110m:
            try startParakeetRecording()
        case .nemotron:
            try startNemotronRecording()
        }

        state = .recording
        meeting.beginDictation()
        if let recorder {
            let session = beginDictationSession()
            recordingOverlay.start(recorder: recorder,
                onCancel: { [weak self] in self?.cancelDictation(session) }, sketchSession: session)
            startSketching(session: session, recorder: recorder)
        }
        pauseSupportedMedia()
        play(startSound)
        print("RECORDING")
    }

    private func startParakeetRecording() throws {
        let (newRecorder, url) = try startFileRecording()
        recorder = newRecorder
        recordingURL = url
    }

    private func startNemotronRecording() throws {
        guard let nemotronAdapter else {
            throw Self.failure("Nemotron is not ready.")
        }

        let device = try selectedMicrophone()
        let nemotronRecorder = try NemotronLiveRecorder(adapter: nemotronAdapter, device: device,
            maximumDuration: RecordingLimit.load(from: microphoneDefaults).seconds + 1)
        try startNemotronRecording(live: nemotronRecorder) { try startFileRecording(device: device) }
    }

    func startNemotronRecording(
        live nemotronRecorder: NemotronLiveRecorder,
        startRecovery: () throws -> (MicrophoneRecorder, URL)
    ) throws {
        let (recoveryRecorder, recoveryURL) = try startRecovery()
        do {
            try nemotronRecorder.start()
        } catch {
            recoveryRecorder.stop()
            cleanup(recoveryURL)
            throw error
        }

        self.nemotronRecorder = nemotronRecorder
        recorder = recoveryRecorder
        recordingURL = recoveryURL
    }

    func startFileRecording(device: MicrophoneDevice? = nil) throws -> (MicrophoneRecorder, URL) {
        microphonePreview?.suspend()
        let device = try device ?? selectedMicrophone()
        let url = FileManager.default.temporaryDirectory
            .appendingPathComponent("koett-\(UUID().uuidString).wav")
        do {
            let recorder = try MicrophoneRecorder(url: url, device: device)
            watchMicrophone(deviceID: device.id)
            print("MICROPHONE \(device.name) [\(device.uid)]")
            return (recorder, url)
        } catch {
            cleanup(url)
            throw error
        }
    }

    func handleMicrophoneFailure(_ recorder: MicrophoneRecorder, url: URL) -> Bool {
        guard let error = recorder.recordingError else { return false }
        meeting.endDictation()
        if preserveFailedRecording(url) != nil {
            recordingOverlay.showError(error.localizedDescription, keepUntilClicked: true)
        }
        state = .ready
        fputs("Error: \(error.localizedDescription) [\((error as NSError).code)]\n", stderr)
        return true
    }

    @discardableResult
    func beginDictationSession() -> UInt64 {
        recordingDeadline = RecordingDeadline(limit: RecordingLimit.load(from: microphoneDefaults))
        lastDictationID &+= 1
        activeDictationID = lastDictationID
        return lastDictationID
    }

    func refreshEscapeMonitor() {
        escapeMonitor.isActive = activeDictationID != nil
            && (state == .recording || state == .transcribing)
    }

    /// Discards a dictation while it records or transcribes: nothing is pasted or
    /// saved and its audio is deleted. `session` nil means the active one.
    func cancelDictation(_ session: UInt64? = nil) {
        guard let active = activeDictationID, session == nil || session == active else { return }
        switch state {
        case .recording:
            meeting.endDictation()
            activeDictationID = nil
            discardSketches(active)
            discardRecording()
        case .transcribing:
            meeting.endDictation()
            activeDictationID = nil
            discardSketches(active)
            recordingOverlay.stop()
            dictationTask?.cancel()
            print("CANCELLED")
        default:
            return
        }
        recordingOverlay.showCancelled()
    }

    /// The last point where Cancel applies. Returns false when the session was
    /// cancelled; otherwise the session can no longer be cancelled.
    func claimDelivery(_ session: UInt64) -> Bool {
        guard activeDictationID == session else {
            print("CANCELLED before delivery. Nothing pasted or saved.")
            return false
        }
        activeDictationID = nil
        recordingOverlay.endCancellation()
        return true
    }

    /// Keeps failed audio for recovery unless the user cancelled the dictation.
    private func retainFailedAudio(_ url: URL, session: UInt64) {
        if activeDictationID == session {
            preserveFailedRecording(url)
        } else {
            cleanup(url)
        }
    }

    private func discardRecording() {
        meeting.endDictation()
        mediaPauseTask?.cancel()
        recordingOverlay.stop()
        let live = nemotronRecorder
        nemotronRecorder = nil
        recorder?.stop()
        recorder = nil
        if let recordingURL { cleanup(recordingURL) }
        recordingURL = nil
        print("CANCELLED")
        guard let live else {
            state = .ready
            return
        }
        state = .transcribing
        let capture = try? live.stop()
        Task { @MainActor [weak self] in
            _ = try? await capture?.processingTask.value
            await self?.nemotronAdapter?.cancel()
            self?.state = .ready
        }
    }

    func stopRecording(releaseEventTimestamp: TimeInterval, captureTarget: @MainActor () -> PasteTarget? = PasteTarget.capture) {
        meeting.endDictation()
        automaticPasteTarget = captureTarget()
        mediaPauseTask?.cancel()
        recordingOverlay.stop()
        sketchOverlay.finish()
        refreshDrawingKeyTap()
        let session = activeDictationID ?? beginDictationSession()
        switch speechEngine {
        case .cohereTranscribe2Nano, .cohereTranscribe2, .parakeetV3, .parakeet110m:
            stopParakeetRecording(releaseEventTimestamp: releaseEventTimestamp, session: session)
        case .nemotron:
            stopNemotronRecording(releaseEventTimestamp: releaseEventTimestamp, session: session)
        }
    }

    private func stopParakeetRecording(releaseEventTimestamp: TimeInterval, session: UInt64) {
        guard let recorder, let url = recordingURL else { return }
        let duration = recorder.currentTime
        recorder.stop()
        self.recorder = nil
        recordingURL = nil
        guard !handleMicrophoneFailure(recorder, url: url) else { return }
        state = .transcribing
        play(stopSound)
        print("TRANSCRIBING")

        guard duration >= 0.25 else {
            discardSketches(session)
            cleanup(url)
            state = .ready
            if recorder.heardNothing { recordingOverlay.showError("No audio from microphone") }
            print("Ignored: recording was too short.")
            return
        }

        recordingOverlay.showTranscribing()
        dictationTask = Task { @MainActor [weak self] in
            await self?.transcribe(url, releaseEventTimestamp: releaseEventTimestamp, session: session)
        }
    }

    private func stopNemotronRecording(releaseEventTimestamp: TimeInterval, session: UInt64) {
        guard let nemotronRecorder,
              let recoveryRecorder = recorder,
              let recoveryURL = recordingURL else { return }

        self.nemotronRecorder = nil
        let duration = recoveryRecorder.currentTime
        recoveryRecorder.stop()
        recorder = nil
        recordingURL = nil

        do {
            let pendingCapture = try nemotronRecorder.stop()
            state = .transcribing
            play(stopSound)
            print("TRANSCRIBING")
            recordingOverlay.showTranscribing()

            dictationTask = Task { @MainActor [weak self] in
                await self?.finishNemotron(
                    pendingCapture,
                    recoveryURL: recoveryURL,
                    duration: max(duration, pendingCapture.store.duration),
                    recoveryError: recoveryRecorder.recordingError,
                    releaseEventTimestamp: releaseEventTimestamp,
                    session: session
                )
            }
        } catch {
            guard !handleMicrophoneFailure(recoveryRecorder, url: recoveryURL) else { return }
            state = .transcribing
            play(stopSound)
            print("TRANSCRIBING")
            recordingOverlay.showTranscribing()
            fputs(
                "Warning: Nemotron stop failed; using \(speechEngine.offlineEngine.displayName) recovery: \(error.localizedDescription)\n",
                stderr
            )
            dictationTask = Task { @MainActor [weak self] in
                guard let self else { return }
                let transcriptionCompleted = await self.transcribeRecoveryFile(
                    recoveryURL,
                    releaseEventTimestamp: releaseEventTimestamp,
                    session: session
                )
                if transcriptionCompleted {
                    self.cleanup(recoveryURL)
                } else {
                    self.retainFailedAudio(recoveryURL, session: session)
                }
                self.recordingOverlay.endTranscribing()
                self.state = .ready
            }
        }
    }

    private func transcribe(_ url: URL, releaseEventTimestamp: TimeInterval, session: UInt64) async {
        var transcriptionCompleted = false
        var deliveredText: String?
        defer {
            if transcriptionCompleted {
                cleanup(url)
            }
            recordingOverlay.endTranscribing()
            state = .ready
        }

        do {
            let transcriptionStartedAt = ProcessInfo.processInfo.systemUptime
            let result = try await transcribeAudio(url, for: .dictation, onProgress: decodeProgressHandler)
            transcriptionCompleted = true
            let asrReadyAt = ProcessInfo.processInfo.systemUptime
            let rawText = result.text.trimmingCharacters(in: .whitespacesAndNewlines)
            let completion = try await completeDictation(
                rawText,
                words: Self.timedWords(rawText, result),
                model: speechEngine.displayName,
                session: session,
                audioURL: url,
                durationMS: Int64((result.duration * 1_000).rounded()),
                deliveredText: &deliveredText
            )
            guard case .pasted(let text, let textReadyAt, let pastePostedAt) = completion else { return }
            print("PASTE POSTED (\(text.count) characters)")
            print(String(
                format: "LATENCY release-to-ASR-start %.1fms | ASR %.1fms | cleanup %.1fms | delivery %.1fms | release-to-paste-post %.1fms",
                (transcriptionStartedAt - releaseEventTimestamp) * 1_000,
                (asrReadyAt - transcriptionStartedAt) * 1_000,
                (textReadyAt - asrReadyAt) * 1_000,
                (pastePostedAt - textReadyAt) * 1_000,
                (pastePostedAt - releaseEventTimestamp) * 1_000
            ))
        } catch {
            if transcriptionCompleted {
                showDeliveryFailure(error, text: deliveredText)
            } else {
                retainFailedAudio(url, session: session)
            }
            fputs("Error: \(error.localizedDescription)\n", stderr)
        }
    }

    private func finishNemotron(
        _ pendingCapture: NemotronLiveRecorder.PendingCapture,
        recoveryURL: URL,
        duration: TimeInterval,
        recoveryError: Error?,
        releaseEventTimestamp: TimeInterval,
        session: UInt64
    ) async {
        defer {
            recordingOverlay.endTranscribing()
            state = .ready
        }
        guard let nemotronAdapter else {
            retainFailedAudio(recoveryURL, session: session)
            return
        }

        if duration < 0.3 {
            discardSketches(session)
            var captureError = pendingCapture.error ?? recoveryError
            do {
                try await pendingCapture.processingTask.value
            } catch {
                captureError = captureError ?? error
                fputs("Warning: Nemotron stopped with: \(error.localizedDescription)\n", stderr)
            }
            await nemotronAdapter.cancel()
            if captureError != nil || pendingCapture.store.droppedFrames > 0 {
                retainFailedAudio(recoveryURL, session: session)
                return
            }
            cleanup(recoveryURL)
            print("Ignored: recording was too short.")
            return
        }

        let finalizationStartedAt = ProcessInfo.processInfo.systemUptime
        let rawText: String
        do {
            try await pendingCapture.processingTask.value
            if let error = pendingCapture.error { throw error }
            guard pendingCapture.store.droppedFrames == 0 else {
                throw Self.failure(
                    "Nemotron dropped \(pendingCapture.store.droppedFrames) microphone frames."
                )
            }

            rawText = try await nemotronAdapter.finish()
                .trimmingCharacters(in: .whitespacesAndNewlines)
        } catch {
            fputs(
                "Warning: Nemotron failed; using \(speechEngine.offlineEngine.displayName) recovery: \(error.localizedDescription)\n",
                stderr
            )
            await nemotronAdapter.cancel()
            if let recoveryError {
                fputs("Warning: Backup recording failed: \(recoveryError.localizedDescription)\n", stderr)
                retainFailedAudio(recoveryURL, session: session)
                return
            }
            let transcriptionCompleted = await transcribeRecoveryFile(
                recoveryURL,
                releaseEventTimestamp: releaseEventTimestamp,
                session: session
            )
            if transcriptionCompleted {
                cleanup(recoveryURL)
            } else {
                retainFailedAudio(recoveryURL, session: session)
            }
            return
        }

        let asrReadyAt = ProcessInfo.processInfo.systemUptime
        defer { cleanup(recoveryURL) }

        var deliveredText: String?
        do {
            let completion = try await completeDictation(
                rawText,
                words: SketchLinking.estimateWords(rawText, start: 0, end: Float(duration)),
                model: speechEngine.displayName,
                session: session,
                audioURL: recoveryError == nil ? recoveryURL : nil,
                durationMS: Int64((duration * 1_000).rounded()),
                deliveredText: &deliveredText
            )
            guard case .pasted(let text, let textReadyAt, let pastePostedAt) = completion else { return }
            print("PASTE POSTED (\(text.count) characters)")
            print(String(
                format: "LATENCY Nemotron release-to-finish-start %.1fms | finish %.1fms | cleanup %.1fms | delivery %.1fms | release-to-paste-post %.1fms",
                (finalizationStartedAt - releaseEventTimestamp) * 1_000,
                (asrReadyAt - finalizationStartedAt) * 1_000,
                (textReadyAt - asrReadyAt) * 1_000,
                (pastePostedAt - textReadyAt) * 1_000,
                (pastePostedAt - releaseEventTimestamp) * 1_000
            ))
        } catch {
            showDeliveryFailure(error, text: deliveredText)
            fputs("Error: \(error.localizedDescription)\n", stderr)
        }
    }

    private func transcribeRecoveryFile(
        _ url: URL,
        releaseEventTimestamp: TimeInterval,
        session: UInt64
    ) async -> Bool {
        var transcriptionCompleted = false
        var deliveredText: String?
        guard activeDictationID == session else { return false }
        do {
            let fallbackStartedAt = ProcessInfo.processInfo.systemUptime
            let result = try await transcribeAudio(url, for: .dictation, onProgress: decodeProgressHandler)
            transcriptionCompleted = true
            let asrReadyAt = ProcessInfo.processInfo.systemUptime
            let rawText = result.text.trimmingCharacters(in: .whitespacesAndNewlines)
            let completion = try await completeDictation(
                rawText,
                words: Self.timedWords(rawText, result),
                model: "\(speechEngine.offlineEngine.displayName) (Nemotron recovery)",
                session: session,
                audioURL: url,
                durationMS: Int64((result.duration * 1_000).rounded()),
                deliveredText: &deliveredText
            )
            guard case .pasted(let text, let textReadyAt, let pastePostedAt) = completion else { return true }
            print("PASTE POSTED by \(speechEngine.offlineEngine.displayName) recovery (\(text.count) characters)")
            print(String(
                format: "LATENCY recovery-start %.1fms | recovery-ASR %.1fms | cleanup %.1fms | delivery %.1fms | release-to-paste-post %.1fms",
                (fallbackStartedAt - releaseEventTimestamp) * 1_000,
                (asrReadyAt - fallbackStartedAt) * 1_000,
                (textReadyAt - asrReadyAt) * 1_000,
                (pastePostedAt - textReadyAt) * 1_000,
                (pastePostedAt - releaseEventTimestamp) * 1_000
            ))
            return true
        } catch {
            if transcriptionCompleted {
                showDeliveryFailure(error, text: deliveredText)
            }
            fputs("Error: \(speechEngine.offlineEngine.displayName) recovery failed: \(error.localizedDescription)\n", stderr)
            return transcriptionCompleted
        }
    }

    private enum Completion {
        case finished
        case pasted(text: String, textReadyAt: TimeInterval, pastePostedAt: TimeInterval)
    }

    private static func timedWords(_ text: String, _ result: ASRResult) -> [TimedWord] {
        SketchLinking.timedWords(
            text: text,
            tokens: result.tokenTimings?.map { ($0.token, $0.startTime) },
            duration: result.duration
        )
    }

    /// Cleanup, sketches, the last Cancel check, then the sheet and the text.
    private func completeDictation(
        _ rawText: String,
        words: [TimedWord],
        model: String,
        session: UInt64,
        audioURL: URL? = nil,
        durationMS: Int64 = 0,
        deliveredText: inout String?
    ) async throws -> Completion {
        defer { showPermissionsIfSketchesNeededScreen() }
        let prepared = rawText.isEmpty
            ? PreparedDictation(text: "", model: model, rawText: nil)
            : await prepareDictation(rawText, model: model)
        let sketched = await sketchedDictation(
            text: prepared.text,
            rawText: prepared.rawText,
            words: words,
            session: session
        )
        let textReadyAt = ProcessInfo.processInfo.systemUptime
        guard !sketched.text.isEmpty else {
            guard !rawText.isEmpty else {
                if sketched.drawingFailed, claimDelivery(session) {
                    recordingOverlay.showError("Drawing failed · No speech", keepUntilClicked: true)
                }
                print("No speech detected. Clipboard unchanged.")
                return .finished
            }
            guard claimDelivery(session) else { return .finished }
            try saveTranscript(prepared, audioURL: audioURL, durationMS: durationMS)
            if sketched.drawingFailed {
                recordingOverlay.showError("Text saved · Drawing failed", keepUntilClicked: true)
            }
            print("S1-mini removed filler-only text. Clipboard unchanged.")
            return .finished
        }
        let readyToPaste = await pasteCoordinator.prepare(stage: sketched.sheet == nil ? .dictation : .sketchImage)
        guard claimDelivery(session) else { return .finished }
        let final = PreparedDictation(text: sketched.text, model: prepared.model, rawText: sketched.rawText)
        deliveredText = final.text
        let pastePostedAt: TimeInterval
        var drawingLanded = true
        if let sheet = sketched.sheet {
            let delivery = try await deliverSketch(text: final.text, png: sheet, prepared: readyToPaste) {
                self.persistDictationTranscript(
                    final.text,
                    model: final.model,
                    rawText: final.rawText,
                    keepAsLast: true,
                    image: sheet,
                    audioURL: audioURL,
                    durationMS: durationMS
                )
            }
            pastePostedAt = delivery.postedAt
            drawingLanded = delivery.drawingLanded
        } else {
            pastePostedAt = try deliver(final, readyToPaste: readyToPaste, audioURL: audioURL, durationMS: durationMS)
        }
        if let sheet = sketched.sheet, !drawingLanded {
            recordingOverlay.showPartial(textLanded: true, text: final.text, png: sheet)
        } else {
            recordingOverlay.showDone(text: final.text, png: sketched.sheet, drawingFailed: sketched.drawingFailed)
        }
        return .pasted(text: final.text, textReadyAt: textReadyAt, pastePostedAt: pastePostedAt)
    }

    /// Recover failed paste delivery to a verified clipboard before dismissing.
    private func showDeliveryFailure(_ error: Error, text: String?) {
        if error is SketchPartialPaste, let text, let png = lastTranscript == text ? lastTranscriptImage : nil {
            recordingOverlay.showPartial(textLanded: false, text: text, png: png)
            return
        }
        if let text, recordingOverlay.showNotPasted(text: text, png: lastTranscript == text ? lastTranscriptImage : nil,
            reason: pasteCoordinator.lastFailure?.message) { return }
        recordingOverlay.showError(
            DictationFailurePresentation.message(
                error: error.localizedDescription,
                transcriptionCompleted: true,
                audioSaved: false
            ),
            keepUntilClicked: true
        )
    }

    private func prepareDictation(
        _ heardText: String,
        model: String
    ) async -> PreparedDictation {
        let rawText = DictionarySpelling.apply(heardText, entries: dictionaryStore.entries)
        guard s1MiniEnabled,
              let cleaner = s1MiniCleaner else {
            return PreparedDictation(text: replacementStore.apply(rawText), model: model, rawText: nil)
        }

        do {
            let cleaned = try await cleaner.clean(
                rawText,
                style: s1MiniStyle,
                structure: s1MiniStructure,
                context: s1MiniContext
            )
            return PreparedDictation(
                text: replacementStore.apply(DictionarySpelling.apply(cleaned, entries: dictionaryStore.entries)),
                model: "\(model) + S1-mini by Superwhisper "
                    + "(\(s1MiniStyle.displayName), "
                    + "\(s1MiniStructure.displayName), "
                    + "\(s1MiniContext.displayName))",
                rawText: rawText
            )
        } catch {
            fputs(
                "Warning: S1-mini cleanup failed; pasting raw text: \(error.localizedDescription)\n",
                stderr
            )
            return PreparedDictation(text: replacementStore.apply(rawText), model: model, rawText: nil)
        }
    }

    private func deliver(
        _ transcript: PreparedDictation,
        readyToPaste: Bool,
        audioURL: URL? = nil,
        durationMS: Int64 = 0
    ) throws -> TimeInterval {
        try DictationDelivery.deliver(
            transcript.text,
            writeToClipboard: { text in
                let pasteboard = NSPasteboard.general
                pasteboard.clearContents()
                let written = pasteboard.setString(text, forType: .string)
                if !written { self.pasteCoordinator.externalFailure(.clipboardUnavailable) }
                return written
            },
            postPaste: { readyToPaste && self.pasteAtCursor() },
            persist: {
                persistDictationTranscript(
                    transcript.text,
                    model: transcript.model,
                    rawText: transcript.rawText,
                    keepAsLast: true,
                    audioURL: audioURL,
                    durationMS: durationMS
                )
            }
        )
    }

    private func saveTranscript(
        _ transcript: PreparedDictation,
        audioURL: URL? = nil,
        durationMS: Int64 = 0
    ) throws {
        persistDictationTranscript(
            transcript.text,
            model: transcript.model,
            rawText: transcript.rawText,
            keepAsLast: true,
            audioURL: audioURL,
            durationMS: durationMS
        )
    }

    @discardableResult
    private func persistDictationTranscript(
        _ text: String,
        model: String,
        rawText: String? = nil,
        keepAsLast: Bool = false,
        image: Data? = nil,
        audioURL: URL? = nil,
        durationMS: Int64 = 0
    ) -> TranscriptPersistence.Outcome {
        let record = TranscriptRecord(text: text, model: model, rawText: rawText)
        if keepAsLast && !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            lastTranscript = text
            lastTranscriptImage = image
        }
        let archiveRequest: TranscriptPersistence.AudioArchiveRequest? = audioURL.flatMap { sourceURL in
            guard record.hasText, let stagedURL = stageDictationAudioForArchive(sourceURL) else { return nil }
            return TranscriptPersistence.AudioArchiveRequest(
                url: stagedURL,
                durationMS: max(0, durationMS),
                store: historyAudioStore,
                removeSource: true
            )
        }
        let outcome = transcriptPersistence.enqueue(
            record,
            keepAsLast: keepAsLast,
            audioArchive: archiveRequest
        ) { [weak self] outcome in
            if let warning = outcome.warning {
                self?.recordingOverlay.showError(warning, keepUntilClicked: true)
            }
            self?.rebuildMenu()
            if AssistantAvailability.isEnabled { self?.assistantPanel.showStorageWarning(outcome.warning) }
        }
        presentTranscriptRecovery(record, outcome: outcome, image: image)
        return outcome
    }

    private func stageDictationAudioForArchive(_ sourceURL: URL) -> URL? {
        let fileManager = FileManager.default
        guard fileManager.fileExists(atPath: sourceURL.path) else { return nil }
        let stagedURL = fileManager.temporaryDirectory
            .appendingPathComponent("koett-archive-\(UUID().uuidString).wav")
        do {
            try fileManager.linkItem(at: sourceURL, to: stagedURL)
            return stagedURL
        } catch {
            do {
                try fileManager.copyItem(at: sourceURL, to: stagedURL)
                return stagedURL
            } catch {
                fputs("Warning: dictation audio could not be staged for history: \(error.localizedDescription)\n", stderr)
                return nil
            }
        }
    }

    private var decodeProgressHandler: @Sendable (Double) -> Void {
        let overlay = recordingOverlay
        return { fraction in
            Task { @MainActor in overlay.setDecodeProgress(fraction) }
        }
    }

    func play(_ player: AVAudioPlayer?) {
        guard let volume = RecordingSoundPreferences(defaults: microphoneDefaults).playbackVolume,
              let player else { return }
        player.volume = volume
        player.stop()
        player.currentTime = 0
        _ = player.play()
    }

    func pasteAtCursor() -> Bool {
        postPasteKey(flags: .maskCommand)
    }

    var pasteAccessGranted: Bool { AXIsProcessTrusted() && CGPreflightPostEventAccess() }

    func pasteSnapshot() -> PasteSnapshot {
        let access = pasteAccessGranted
        let foreground = NSWorkspace.shared.frontmostApplication
        return PasteSnapshot(access: access,
            targetFailure: access ? (automaticPasteTarget?.failure ?? (automaticPasteTarget == nil ? .noTarget : nil)) : nil,
            physicalFlags: CGEventSource.flagsState(.hidSystemState).rawValue,
            combinedFlags: CGEventSource.flagsState(.combinedSessionState).rawValue,
            expectedPID: automaticPasteTarget?.identity.pid, foregroundPID: foreground?.processIdentifier,
            expectedApp: automaticPasteTarget?.identity.bundleID, foregroundApp: foreground?.bundleIdentifier)
    }

    func postPasteKey(flags: CGEventFlags) -> Bool {
        pasteCoordinator.post(flags: flags)
    }

    func postPasteEvent(flags: CGEventFlags) -> Bool {
        guard let events = PasteEvents.make(flags: flags) else { return false }
        events.down.post(tap: .cghidEventTap)
        events.up.post(tap: .cghidEventTap)
        return true
    }

    func cleanup(_ url: URL) {
        do {
            try FileManager.default.removeItem(at: url)
        } catch {
            fputs("Warning: temporary audio remains at \(url.path)\n", stderr)
        }
    }

    @discardableResult
    private func preserveFailedRecording(_ url: URL) -> URL? {
        do {
            let savedURL = try failedRecordingStore.preserve(url)
            recordingOverlay.showError("Dictation failed · Audio saved", keepUntilClicked: true)
            rebuildMenu()
            fputs("Failed dictation audio saved at \(savedURL.path)\n", stderr)
            return savedURL
        } catch {
            NSWorkspace.shared.activateFileViewerSelecting([url])
            recordingOverlay.showError("Dictation failed · Audio shown in Finder", keepUntilClicked: true)
            fputs(
                "Error: failed dictation audio remains at \(url.path): "
                    + "\(error.localizedDescription)\n",
                stderr
            )
            return nil
        }
    }

    @objc func openFailedRecordings() {
        do {
            try failedRecordingStore.prepare()
            guard NSWorkspace.shared.open(failedRecordingStore.directoryURL) else {
                throw Self.failure("The failed-recording folder could not open.")
            }
        } catch {
            recordingOverlay.showError("Failed recordings couldn't open")
            fputs("Error: \(error.localizedDescription)\n", stderr)
        }
    }

    @objc func openFailedTranscripts() {
        do {
            try failedTranscriptStore.prepare()
            guard NSWorkspace.shared.open(failedTranscriptStore.directoryURL) else {
                throw Self.failure("The failed-transcript folder could not open.")
            }
        } catch {
            recordingOverlay.showError("Failed transcripts couldn't open")
            fputs("Error: \(error.localizedDescription)\n", stderr)
        }
    }
}
