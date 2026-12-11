import Foundation

/// The three ways out of a stop confirmation, shared by the pill and the menu.
/// A choice answers only the confirmation that was on screen when its press
/// began. The two ending choices also need that confirmation to have shown for
/// `armDelay` first, so a double-click on Stop never ends the meeting.
enum MeetingChoice: CaseIterable, Sendable {
    case finish, noTranscript, continueMeeting

    static let armDelay: TimeInterval = 0.5

    var chipTitle: String {
        switch self {
        case .finish: "Finish"
        case .noTranscript: "No transcript"
        case .continueMeeting: "Continue"
        }
    }

    var menuTitle: String {
        switch self {
        case .finish: "Finish Meeting"
        case .noTranscript: "Finish Without Transcript"
        case .continueMeeting: "Continue Meeting"
        }
    }

    /// What a press sends, given the confirmation on screen now.
    func command(_ press: MeetingPress, shown: MeetingConfirmShown?) -> MeetingCommand? {
        guard let shown, press.key == shown.key else { return nil }
        let armed = shown.armed(at: press.at)
        return switch self {
        case .finish where armed: .finish(shown.key)
        case .noTranscript where armed: .cancel(shown.key)
        case .continueMeeting: .resume(shown.key)
        case .finish, .noTranscript: nil
        }
    }
}

/// The confirmation on screen and when its key first showed.
struct MeetingConfirmShown: Equatable, Sendable {
    let key: MeetingStopKey
    let since: TimeInterval

    /// Its clock restarts only for a new key.
    static func follow(_ previous: Self?, key: MeetingStopKey?, now: TimeInterval) -> Self? {
        guard let key else { return nil }
        if let previous, previous.key == key { return previous }
        return Self(key: key, since: now)
    }

    func armed(at now: TimeInterval) -> Bool { now - since >= MeetingChoice.armDelay }
}

/// A press on a choice: the stop key on screen as it began, and when.
struct MeetingPress: Sendable {
    let key: MeetingStopKey?
    let at: TimeInterval
}

/// What the pill shows for a meeting snapshot. Processing and idle meetings
/// leave the pill to dictation.
struct MeetingPillState: Equatable {
    enum Phase: Equatable { case live, confirm(MeetingStopKey), saving }

    var phase: Phase
    var elapsed: TimeInterval
    /// Peak levels mapped to 0...1 for the strip; nil is a reconnecting side.
    var you: Double?
    var other: Double?
    var notice: String?

    init?(_ snapshot: MeetingSnapshot) {
        switch snapshot.phase {
        case .starting, .recording: phase = .live
        case .confirmStop:
            guard let key = snapshot.confirmation else { return nil }
            phase = .confirm(key)
        case .saving: phase = .saving
        case .idle, .processing: return nil
        }
        elapsed = TimeInterval(snapshot.elapsedFrames) / 16_000
        let you = snapshot.tracks["you"] ?? MeetingTrackStatus()
        let other = snapshot.tracks["other"] ?? MeetingTrackStatus()
        self.you = you.health == .reconnecting ? nil : Self.level(you.level)
        self.other = other.health == .reconnecting ? nil : Self.level(other.level)
        notice = phase == .saving ? nil : Self.notice(you: you, other: other, issue: snapshot.issue)
    }

    /// Speech peaks sit about this far above its average power, which the dictation meter shows.
    static let crestFactorDecibels: Float = 10

    /// A track's linear peak on the dictation meter's average-power curve.
    static func level(_ peak: Float) -> Double {
        guard peak.isFinite, peak > 0 else { return 0 }
        return Double(RecordingOverlayFormat.level(forDecibels: 20 * log10(peak) - crestFactorDecibels))
    }

    /// The one line above the pill when audio or saving needs attention.
    static func notice(you: MeetingTrackStatus, other: MeetingTrackStatus, issue: String?) -> String? {
        switch (you.health, other.health) {
        case (.reconnecting, .reconnecting): return "Audio reconnecting"
        case (.reconnecting, _): return "Microphone reconnecting"
        case (_, .reconnecting): return "System audio reconnecting"
        default: break
        }
        if other.issue != nil { return "System audio silent" }
        return issue.map(firstSentence)
    }

    /// The first sentence of a controller message, without its full stop.
    static func firstSentence(_ text: String) -> String {
        let sentence = text.split(separator: ".", maxSplits: 1).first.map(String.init) ?? text
        return sentence.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    var light: PillLight {
        if notice != nil { return .issue }
        return switch phase {
        case .live: .meeting
        case .confirm: .confirm
        case .saving: .calm
        }
    }
}

/// One row of the meeting section in the status menu.
struct MeetingMenuEntry: Equatable {
    enum Action: Equatable { case start, stop(UUID), choose(MeetingChoice, MeetingStopKey) }
    let title: String
    let action: Action?
}

enum MeetingMenu {
    static func entries(_ snapshot: MeetingSnapshot) -> [MeetingMenuEntry] {
        switch snapshot.phase {
        case .idle: [.init(title: "Start Meeting", action: .start)]
        case .starting: [.init(title: "Starting Meeting…", action: nil)]
        case .recording:
            [.init(title: "Stop Meeting…", action: snapshot.id.map(MeetingMenuEntry.Action.stop))]
        case .confirmStop:
            snapshot.confirmation.map { key in
                MeetingChoice.allCases.map { .init(title: $0.menuTitle, action: .choose($0, key)) }
            } ?? []
        case .saving: [.init(title: "Saving Meeting…", action: nil)]
        case .processing:
            [.init(title: [snapshot.step == .downloading ? "Downloading Speech Model…" : "Transcribing Meeting…",
                           snapshot.progress.map { "\(Int(($0 * 100).rounded()))%" }].compactMap { $0 }.joined(separator: " "),
                   action: nil)]
        }
    }

    /// A recoverable meeting's menu title: when it started and what happened.
    static func recoverTitle(_ status: MeetingDiskStatus) -> String {
        let reason = switch status.phase {
        case "held": "No transcript"
        case "failed": "Failed"
        case "complete" where status.fallback == true: "Fallback transcript"
        case "complete" where status.historyIndexed == false: "Not in History"
        case "complete": "Not exported"
        default: "Interrupted"
        }
        return status.startedAt.formatted(date: .abbreviated, time: .shortened) + " · " + reason
    }
}
