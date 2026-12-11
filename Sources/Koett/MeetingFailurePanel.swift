import AppKit

/// A failed meeting, on screen until it is closed or a retry succeeds. It sits
/// past the pill's chip lane, so a dictation's pill and chips stay clear of it.
@MainActor
final class MeetingFailurePanel: NSObject {
    let view = MeetingFailureView()
    private let position: PillPosition
    private lazy var panel = makePanel()
    private var timer: Timer?
    var onRetry: (() -> Void)? {
        get { view.retryButton.action }
        set { view.retryButton.action = newValue }
    }
    var onClose: (() -> Void)? {
        get { view.closeButton.action }
        set { view.closeButton.action = newValue }
    }
    private(set) var isShown = false

    init(defaults: UserDefaults = .standard) {
        position = PillPosition(defaults: defaults)
        super.init()
        NotificationCenter.default.addObserver(self, selector: #selector(layout),
            name: NSApplication.didChangeScreenParametersNotification, object: nil)
    }

    func show(_ state: MeetingFailureState, snapshot: MeetingSnapshot) {
        guard state != .none else { return hide() }
        let changed = view.update(state, snapshot: snapshot)
        spin(state)
        guard changed || !isShown else { return }
        layout()
        guard !isShown else { return }
        isShown = true
        panel.orderFrontRegardless()
        NSAccessibility.post(element: NSApplication.shared, notification: .announcementRequested,
            userInfo: [.announcement: view.spoken, .priority: NSAccessibilityPriorityLevel.high.rawValue])
    }

    private func hide() {
        guard isShown else { return }
        isShown = false
        spin(.none)
        panel.orderOut(nil)
    }

    private func spin(_ state: MeetingFailureState) {
        guard case .retrying = state, !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion else {
            timer?.invalidate()
            timer = nil
            return
        }
        guard timer == nil else { return }
        let timer = Timer(timeInterval: RecordingOverlayFormat.sampleInterval, repeats: true) { [weak view] _ in
            MainActor.assumeIsolated {
                view?.spin = CGFloat(ProcessInfo.processInfo.systemUptime * 5).truncatingRemainder(dividingBy: 2 * .pi)
            }
        }
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
    }

    @objc func layout() {
        let size = NSSize(width: MeetingFailureView.width, height: view.fittingHeight)
        let displays = PillDisplay.current
        let pillSize = NSSize(width: PillView.width, height: PillView.rowHeight)
        guard let origin = position.origin(size: pillSize, displays: displays, preferredDisplayID: PillDisplay.mainID) else {
            panel.setContentSize(size)
            return
        }
        panel.setFrame(PillPosition.beyondLane(size, pill: NSRect(origin: origin, size: pillSize), displays: displays), display: true)
        panel.invalidateShadow()
    }

    private func makePanel() -> NSPanel {
        let panel = PillPanel(contentRect: NSRect(origin: .zero, size: NSSize(width: MeetingFailureView.width, height: 64)),
                              styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        panel.backgroundColor = .clear
        panel.isOpaque = false
        panel.hasShadow = true
        panel.isFloatingPanel = true
        panel.becomesKeyOnlyIfNeeded = true
        panel.hidesOnDeactivate = false
        panel.level = .screenSaver
        panel.collectionBehavior = [.canJoinAllSpaces, .canJoinAllApplications, .fullScreenAuxiliary, .stationary, .ignoresCycle]
        panel.animationBehavior = .none
        panel.isReleasedWhenClosed = false
        panel.contentView = view
        return panel
    }
}

@MainActor
final class MeetingFailureView: NSView {
    static let width: CGFloat = 420
    private static let textX: CGFloat = 44
    private static let padding: CGFloat = 14
    private static let lineGap: CGFloat = 3

    let retryButton = PillButton(title: "Retry", style: .primary)
    let closeButton = PillButton(title: "Close", style: .icon)
    private let statusElement = NSView()
    private var state = MeetingFailureState.none
    private var detail = ""
    var spin: CGFloat = 0 {
        didSet { needsDisplay = true }
    }
    var spoken: String { [state.current?.title, detail].compactMap { $0 }.joined(separator: ". ") }

    init() {
        super.init(frame: NSRect(x: 0, y: 0, width: Self.width, height: 64))
        statusElement.setAccessibilityElement(true)
        statusElement.setAccessibilityRole(.staticText)
        statusElement.setAccessibilityLabel("Meeting")
        for subview in [statusElement, retryButton, closeButton] { addSubview(subview) }
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    override var isOpaque: Bool { false }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    @discardableResult
    func update(_ state: MeetingFailureState, snapshot: MeetingSnapshot) -> Bool {
        let detail: String
        switch state {
        case .none: detail = ""
        case let .failed(failure): detail = failure.reason
        case .retrying:
            let percent = snapshot.progress.map { " \(Int(($0 * 100).rounded()))%" } ?? ""
            detail = (snapshot.step == .downloading ? "Downloading the speech model…" : "Transcribing…") + percent
        }
        retryButton.waiting = snapshot.phase != .idle
        guard state != self.state || detail != self.detail else { return false }
        self.state = state
        self.detail = detail
        if case .failed = state { retryButton.isHidden = state.current?.kept == .nothing } else { retryButton.isHidden = true }
        statusElement.setAccessibilityValue(spoken)
        refresh()
        return true
    }

    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        refresh()
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        refresh()
    }

    private func refresh() {
        let y = (bounds.height - PillButton.chipHeight) / 2
        closeButton.frame = NSRect(x: bounds.width - 12 - closeButton.fittingWidth, y: y,
                                   width: closeButton.fittingWidth, height: PillButton.chipHeight)
        retryButton.frame = NSRect(x: closeButton.frame.minX - 8 - retryButton.fittingWidth, y: y,
                                   width: retryButton.fittingWidth, height: PillButton.chipHeight)
        statusElement.frame = bounds
        for button in [retryButton, closeButton] { button.palette = palette }
        needsDisplay = true
    }

    override func hitTest(_ point: NSPoint) -> NSView? {
        let hit = super.hitTest(point)
        return hit === statusElement ? self : hit
    }

    override func updateTrackingAreas() {
        trackingAreas.forEach(removeTrackingArea)
        addTrackingArea(NSTrackingArea(rect: .zero, options: [.mouseMoved, .mouseEnteredAndExited, .activeAlways, .inVisibleRect],
                                       owner: self))
        super.updateTrackingAreas()
    }

    override func mouseMoved(with event: NSEvent) { hover(convert(event.locationInWindow, from: nil)) }
    override func mouseEntered(with event: NSEvent) { hover(convert(event.locationInWindow, from: nil)) }
    override func mouseExited(with event: NSEvent) { hover(nil) }

    private func hover(_ point: NSPoint?) {
        for button in [retryButton, closeButton] { button.hovered = point.map(button.frame.contains) ?? false }
    }

    // MARK: Drawing

    private var palette: PillPalette { PillPalette.resolve(effectiveAppearance) }

    private var textWidth: CGFloat {
        (retryButton.isHidden ? closeButton.frame.minX : retryButton.frame.minX) - 12 - Self.textX
    }

    private func text(_ string: String, weight: NSFont.Weight, alpha: CGFloat) -> NSAttributedString {
        let style = NSMutableParagraphStyle()
        style.lineBreakMode = .byWordWrapping
        return NSAttributedString(string: string, attributes: [
            .font: NSFont.systemFont(ofSize: 13, weight: weight), .paragraphStyle: style,
            .foregroundColor: palette.text.withAlphaComponent(palette.text.alphaComponent * alpha),
        ])
    }

    private var title: NSAttributedString { text(state.current?.title ?? "", weight: .semibold, alpha: 1) }
    private var body: NSAttributedString { text(detail, weight: .regular, alpha: 0.8) }

    private func height(_ text: NSAttributedString) -> CGFloat {
        ceil(text.boundingRect(with: NSSize(width: textWidth, height: .greatestFiniteMagnitude),
                               options: [.usesLineFragmentOrigin]).height)
    }

    var fittingHeight: CGFloat {
        max(PillView.rowHeight, height(title) + Self.lineGap + height(body) + 2 * Self.padding)
    }

    override func draw(_ dirtyRect: NSRect) {
        let palette = palette
        let shape = NSBezierPath(roundedRect: bounds.insetBy(dx: 1, dy: 1), xRadius: 23, yRadius: 23)
        palette.background.setFill()
        shape.fill()
        var retrying = false
        if case .retrying = state { retrying = true }
        let rim = palette.rim(retrying ? .calm : .issue)
        rim.color.setStroke()
        shape.lineWidth = rim.width
        shape.stroke()

        let titleHeight = height(title), bodyHeight = height(body)
        let top = bounds.midY + (titleHeight + Self.lineGap + bodyHeight) / 2
        title.draw(with: NSRect(x: Self.textX, y: top - titleHeight, width: textWidth, height: titleHeight),
                   options: [.usesLineFragmentOrigin])
        body.draw(with: NSRect(x: Self.textX, y: top - titleHeight - Self.lineGap - bodyHeight, width: textWidth, height: bodyHeight),
                  options: [.usesLineFragmentOrigin])
        if retrying { PillGlyph.spinner(at: bounds.midY, spin: spin, color: palette.meeting, palette: palette) }
        else { PillGlyph.warning(at: bounds.midY, color: palette.amber) }
    }
}
