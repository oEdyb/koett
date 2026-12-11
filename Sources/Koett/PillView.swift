import AppKit

enum PillContent: Equatable {
    case recording
    case transcribing(fraction: Double?)
    case done(preview: String)
    case notPasted
    case copied
    /// One half of a drawing result landed; the text says which and whether the other is copied.
    case partial(String)
    case cancelled
    case media(preview: String)
    case status(String)
    case error(String)
    case progress(text: String, fraction: Double)
    /// A meeting that records or waits for a stop choice: two lanes and the clock.
    case meeting
    /// A meeting saving its audio: frozen, dimmed lanes and the frozen clock.
    case meetingSaving
}

/// The recording pill. Every state is one 48 pt row, 300 pt wide unless its
/// clock needs more; controls sit in chips above it (`PillStage`).
@MainActor
final class PillView: NSView {
    static let width: CGFloat = 300
    static let rowHeight: CGFloat = 48
    private static let stripX: CGFloat = 44
    private static let step: CGFloat = 3
    /// The clock ends this far inside the pill, in a box that fits 10:00:05.
    private static let clockInset: CGFloat = 16
    private static let clockBox: CGFloat = 64
    private static let clockGrowth: CGFloat = 64
    /// Meeting lanes draw a side quieter than this as nothing.
    private static let laneFloor = 0.12
    private static let clockFont = NSFont.monospacedDigitSystemFont(ofSize: 13, weight: .medium)

    /// The pill's width for a clock: a longer clock widens the pill by the
    /// difference from 0:00, so the strip and the gap to the clock stay put.
    static func width(forClock text: String?) -> CGFloat {
        guard let text else { return width }
        func measure(_ value: String) -> CGFloat {
            ceil(NSAttributedString(string: value, attributes: [.font: clockFont]).size().width)
        }
        return width + min(clockGrowth, max(0, measure(text) - measure("0:00")))
    }

    var content = PillContent.status("") {
        didSet {
            guard content != oldValue else { return }
            refreshControls()
            refreshAccessibility()
            needsDisplay = true
        }
    }
    var timeline = PillTimeline()
    var recordingNotice: String? {
        didSet { refreshAccessibility(); needsDisplay = true }
    }
    var elapsed: TimeInterval = 0
    var spin: CGFloat = 0
    var hasRecordingControls = false {
        didSet { refreshControls() }
    }
    /// The mode's rim; the stage draws the matching light around the pill.
    var light = PillLight.calm {
        didSet { if light != oldValue { needsDisplay = true } }
    }
    /// The state being morphed away from, drawn underneath at `1 - morph`.
    var morphFrom: PillContent? {
        didSet { needsDisplay = true }
    }
    /// 0 shows `morphFrom`, 1 shows `content`.
    var morph: CGFloat = 1 {
        didSet {
            copyButton.opacity = morphFrom == nil ? 1 : morph
            needsDisplay = true
        }
    }
    private(set) var hovered = false
    var onHoverChange: (() -> Void)?
    /// A click on the pill body (not a button) of a result or error.
    var onDismiss: (() -> Void)?

    let pasteButton = PillButton(title: "Paste")
    let copyButton = PillButton(title: "Copy")
    let statusElement = NSView()
    var onDrag: ((NSPoint) -> Void)?
    var onDragEnd: (() -> Void)?
    private var dragStart: NSPoint?
    private var dragOrigin: NSPoint?
    private var dragged = false
    var buttons: [PillButton] { [pasteButton, copyButton] }

    override init(frame: NSRect) {
        super.init(frame: frame)
        statusElement.setAccessibilityElement(true)
        addSubview(statusElement)
        for button in buttons {
            button.isHidden = true
            addSubview(button)
        }
        refreshControls()
        refreshAccessibility()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    override var isOpaque: Bool { false }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    /// True while the Cancel chip shows above the pill.
    var showsActions: Bool {
        switch content {
        case .recording, .transcribing: hasRecordingControls && hovered
        default: false
        }
    }

    var acceptsMouse: Bool {
        switch content {
        case .recording, .transcribing: hasRecordingControls
        case .done, .copied, .partial, .notPasted, .media, .error: true
        case .cancelled, .meeting: true
        case .status, .progress, .meetingSaving: false
        }
    }

    /// The clock this row shows, if any; it sets the pill's width.
    var clockText: String? {
        switch content {
        case .recording, .meeting, .meetingSaving: RecordingOverlayFormat.elapsedTime(elapsed)
        default: nil
        }
    }

    var preferredHeight: CGFloat { Self.rowHeight }

    var copyTitle: String {
        get { copyButton.title }
        set {
            copyButton.title = newValue
            refreshControls()
        }
    }

    func setHovered(_ hovered: Bool) {
        guard self.hovered != hovered else { return }
        self.hovered = hovered
        refreshControls()
        onHoverChange?()
    }

    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        refreshControls()
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        refreshControls()
        needsDisplay = true
    }

    override func hitTest(_ point: NSPoint) -> NSView? {
        let hit = super.hitTest(point)
        return hit === statusElement ? self : hit
    }

    override func mouseDown(with event: NSEvent) {
        dragStart = window?.convertPoint(toScreen: event.locationInWindow)
        dragOrigin = window?.frame.origin
        dragged = false
    }

    override func mouseDragged(with event: NSEvent) {
        guard let dragStart, let dragOrigin,
              let point = window?.convertPoint(toScreen: event.locationInWindow) else { return }
        let delta = NSPoint(x: point.x - dragStart.x, y: point.y - dragStart.y)
        guard dragged || hypot(delta.x, delta.y) >= 4 else { return }
        dragged = true
        onDrag?(NSPoint(x: dragOrigin.x + delta.x, y: dragOrigin.y + delta.y))
    }

    override func mouseUp(with event: NSEvent) {
        dragStart = nil
        dragOrigin = nil
        if dragged {
            dragged = false
            onDragEnd?()
            return
        }
        switch content {
        case .done, .copied, .partial, .notPasted, .media, .error: onDismiss?()
        default: break
        }
    }

    private var palette: PillPalette { PillPalette.resolve(effectiveAppearance) }

    // MARK: Controls

    private func refreshControls() {
        let resultRow = switch content {
        case .done, .media: true
        default: false
        }
        pasteButton.isHidden = content != .notPasted
        copyButton.isHidden = !(resultRow || content == .notPasted)
        copyButton.opacity = morphFrom == nil ? 1 : morph

        let y = (Self.rowHeight - PillButton.height) / 2
        var right = bounds.width - 11
        for button in [copyButton, pasteButton] where !button.isHidden {
            let width = button.fittingWidth
            button.frame = NSRect(x: right - width, y: y, width: width, height: PillButton.height)
            right = button.frame.minX - 6
        }
        let palette = palette
        for button in buttons { button.palette = palette }
        statusElement.frame = NSRect(x: 0, y: 0, width: bounds.width, height: Self.rowHeight)
        needsDisplay = true
    }

    /// Right edge for row text, left of any right-hand buttons.
    private var textRight: CGFloat {
        let visible = [pasteButton, copyButton].filter { !$0.isHidden }
        return (visible.map(\.frame.minX).min() ?? bounds.width - 14) - 10
    }

    // MARK: Accessibility

    private func refreshAccessibility() {
        let element = statusElement
        element.setAccessibilityMinValue(nil)
        element.setAccessibilityMaxValue(nil)
        element.setAccessibilityValueDescription(nil)
        func staticText(_ value: String) {
            element.setAccessibilityRole(.staticText)
            element.setAccessibilityLabel("Koett status")
            element.setAccessibilityValue(value)
        }
        func progress(_ label: String, _ fraction: Double) {
            let clamped = min(1, max(0, fraction))
            element.setAccessibilityRole(.progressIndicator)
            element.setAccessibilityLabel(label)
            element.setAccessibilityValue(NSNumber(value: clamped))
            element.setAccessibilityMinValue(NSNumber(value: 0))
            element.setAccessibilityMaxValue(NSNumber(value: 1))
            element.setAccessibilityValueDescription("\(Int((clamped * 100).rounded())) percent")
        }
        switch content {
        case .recording: staticText(recordingNotice ?? "Recording")
        case .transcribing(let fraction?): progress("Transcribing", fraction)
        case .transcribing(nil): staticText("Transcribing…")
        case .done(let preview), .media(let preview): staticText(preview)
        case .copied: staticText("Copied to clipboard")
        case .partial(let text): staticText(text)
        case .cancelled: staticText("Cancelled")
        case .notPasted: staticText("Copy failed · Text saved")
        case .status(let text), .error(let text): staticText(text)
        case .progress(let text, let fraction): progress(text, fraction)
        case .meeting: staticText(["Meeting recording", recordingNotice].compactMap { $0 }.joined(separator: " · "))
        case .meetingSaving: staticText("Saving meeting")
        }
    }

    // MARK: Drawing

    override func draw(_ dirtyRect: NSRect) {
        let palette = palette
        let pill = NSBezierPath(roundedRect: bounds.insetBy(dx: 1, dy: 1), xRadius: 23, yRadius: 23)
        palette.background.setFill()
        pill.fill()
        let drawing = timeline.isDrawing && content.records
        let rim = palette.rim(light)
        rim.color.setStroke()
        pill.lineWidth = rim.width
        pill.stroke()

        if let morphFrom, morph < 1 {
            drawBody(morphFrom, palette: palette, alpha: max(0, 1 - morph * 1.6), shift: -8 * morph, drawing: false)
            drawBody(content, palette: palette, alpha: morph, shift: 8 * (1 - morph), drawing: drawing)
        } else {
            drawBody(content, palette: palette, alpha: 1, shift: 0, drawing: drawing)
        }
    }

    private func drawBody(_ content: PillContent, palette: PillPalette, alpha: CGFloat, shift: CGFloat, drawing: Bool) {
        guard alpha > 0, let context = NSGraphicsContext.current?.cgContext else { return }
        context.saveGState()
        context.setAlpha(alpha)
        context.beginTransparencyLayer(auxiliaryInfo: nil)
        let cy = Self.rowHeight / 2
        drawGlyph(content, cy: cy, palette: palette, drawing: drawing)
        context.translateBy(x: shift, y: 0)
        let stripContent = switch content {
        case .recording, .transcribing, .meeting, .meetingSaving: !timeline.isEmpty
        default: false
        }
        if stripContent {
            drawStrip(content, cy: cy, palette: palette)
        }
        drawRowText(content, palette: palette, hasStrip: stripContent)
        context.endTransparencyLayer()
        context.restoreGState()
    }

    private func drawGlyph(_ content: PillContent, cy: CGFloat, palette: PillPalette, drawing: Bool) {
        palette.accent.set()
        let path = NSBezierPath()
        path.lineCapStyle = .round
        path.lineJoinStyle = .round
        switch content {
        case .recording where drawing, .meeting where drawing:
            path.lineWidth = 1.8
            path.move(to: NSPoint(x: 18, y: cy - 6))
            path.line(to: NSPoint(x: 19, y: cy - 2))
            path.line(to: NSPoint(x: 27, y: cy + 6))
            path.line(to: NSPoint(x: 29.5, y: cy + 3.5))
            path.line(to: NSPoint(x: 21.5, y: cy - 4.5))
            path.close()
            path.stroke()
        case .meeting:
            palette.meeting.setFill()
            NSBezierPath(ovalIn: NSRect(x: 19, y: cy - 4, width: 8, height: 8)).fill()
        case .recording, .cancelled, .status, .progress:
            NSBezierPath(ovalIn: NSRect(x: 19, y: cy - 4, width: 8, height: 8)).fill()
        case .transcribing, .meetingSaving:
            PillGlyph.spinner(at: cy, spin: spin, color: content == .meetingSaving ? palette.meeting : palette.accent,
                              palette: palette)
        case .notPasted, .error:
            PillGlyph.warning(at: cy, color: palette.accent)
        case .done, .copied, .partial, .media:
            for (index, height) in [7.0, 13.0, 19.0, 13.0, 7.0].enumerated() {
                NSBezierPath(
                    roundedRect: NSRect(x: 14 + CGFloat(index) * 4.5, y: cy - height / 2, width: 2.5, height: height),
                    xRadius: 1.25,
                    yRadius: 1.25
                ).fill()
            }
        }
    }

    private func drawStrip(_ content: PillContent, cy: CGFloat, palette: PillPalette) {
        let transcribing = switch content {
        case .transcribing, .meetingSaving: true
        default: false
        }
        let lanes = content == .meeting || content == .meetingSaving
        func x(_ unit: Double) -> CGFloat { Self.stripX + CGFloat(unit) * Self.step }
        let bands = timeline.sketches.compactMap { sketch in timeline.band(of: sketch).map { (sketch, $0) } }
        for (sketch, band) in bands {
            let rect = NSRect(x: x(band.lowerBound) - 1, y: cy - 15, width: CGFloat(band.upperBound - band.lowerBound) * Self.step + 1, height: 30)
            let shape = NSBezierPath(roundedRect: rect, xRadius: 3, yRadius: 3)
            palette.band.setFill()
            shape.fill()
            if sketch.live {
                palette.accent.setStroke()
                shape.lineWidth = 1.5
                shape.stroke()
            }
        }
        let fade = 6.0
        for bar in timeline.bars() {
            let alpha = CGFloat(min(1, max(0, (bar.x + 1) / fade)))
            let left = x(bar.x)
            if lanes {
                drawLanes(bar.column, left: left, cy: cy, alpha: alpha, dim: transcribing, palette: palette)
                continue
            }
            guard let level = bar.level, level >= PillTimeline.silentLevel else {
                palette.dim.withAlphaComponent(palette.dim.alphaComponent * alpha).setFill()
                NSBezierPath(roundedRect: NSRect(x: left, y: cy - 1, width: 2, height: 2), xRadius: 1, yRadius: 1).fill()
                continue
            }
            let color = transcribing ? palette.dim : palette.bar
            color.withAlphaComponent(color.alphaComponent * alpha).setFill()
            let height = 4 + CGFloat(level) * 22
            NSBezierPath(
                roundedRect: NSRect(x: left, y: cy - height / 2, width: 2, height: height),
                xRadius: 1,
                yRadius: 1
            ).fill()
        }
        let font = NSFont.systemFont(ofSize: 9, weight: .bold)
        for (sketch, band) in bands {
            let center = max(x(band.lowerBound) + 5, Self.stripX + 6.5)
            let y = cy + 15
            palette.accent.setFill()
            NSBezierPath(ovalIn: NSRect(x: center - 6.5, y: y - 6.5, width: 13, height: 13)).fill()
            let label = NSAttributedString(string: "\(sketch.index)", attributes: [
                .font: font,
                .foregroundColor: NSColor.white,
            ])
            let size = label.size()
            label.draw(at: NSPoint(x: center - size.width / 2, y: y - size.height / 2))
        }
    }

    /// You above the centre line, the other side below it in the meeting colour;
    /// a reconnecting side leaves an amber dot on its side of the line.
    private func drawLanes(
        _ column: PillTimeline.Column?, left: CGFloat, cy: CGFloat, alpha: CGFloat, dim: Bool, palette: PillPalette
    ) {
        func fill(_ color: NSColor, _ rect: NSRect) {
            color.withAlphaComponent(color.alphaComponent * alpha).setFill()
            NSBezierPath(roundedRect: rect, xRadius: 1, yRadius: 1).fill()
        }
        let silence = NSRect(x: left, y: cy - 1, width: 2, height: 2)
        guard let column else { return fill(palette.dim, silence) }
        let you = !column.lostYou && column.you >= Self.laneFloor ? column.you : nil
        let other = !column.lostOther && column.other >= Self.laneFloor ? column.other : nil
        if let you {
            let height = 2.5 + CGFloat(you) * 15
            fill(dim ? palette.dim : palette.bar, NSRect(x: left, y: cy + 0.75, width: 2, height: height))
        }
        if let other {
            let height = 2.5 + CGFloat(other) * 15
            fill(dim ? palette.dim : palette.meeting.withAlphaComponent(0.95),
                 NSRect(x: left, y: cy - 0.75 - height, width: 2, height: height))
        }
        if column.lostYou { fill(palette.amber.withAlphaComponent(0.75), NSRect(x: left, y: cy + 2.5, width: 2, height: 2)) }
        if column.lostOther { fill(palette.amber.withAlphaComponent(0.75), NSRect(x: left, y: cy - 4.5, width: 2, height: 2)) }
        if you == nil && other == nil && !column.lostYou && !column.lostOther { fill(palette.dim, silence) }
    }

    private func drawRowText(_ content: PillContent, palette: PillPalette, hasStrip: Bool) {
        let height = Self.rowHeight
        let clockRect = NSRect(x: bounds.width - Self.clockInset - Self.clockBox, y: 0, width: Self.clockBox, height: height)
        let textRect = NSRect(x: 40, y: 0, width: bounds.width - 54, height: height)
        let resultRect = NSRect(x: 44, y: 0, width: max(0, textRight - 44), height: height)
        switch content {
        case .recording, .meeting, .meetingSaving:
            drawText(RecordingOverlayFormat.elapsedTime(elapsed), in: clockRect, alignment: .right, monospaced: true,
                     color: content == .meetingSaving ? palette.text.withAlphaComponent(0.62) : palette.text)
        case .transcribing(let fraction?) where hasStrip:
            drawText("\(Int((fraction * 100).rounded()))%", in: clockRect, alignment: .right, monospaced: true, color: palette.text.withAlphaComponent(0.62))
        case .transcribing where !hasStrip:
            drawText("Transcribing…", in: textRect, alignment: .left, color: palette.text)
        case .transcribing:
            break
        case .cancelled:
            drawText("Cancelled", in: textRect, alignment: .left, color: palette.text)
        case .copied:
            drawText("Copied to clipboard", in: textRect, alignment: .left, color: palette.text)
        case .partial(let text):
            drawText(text, in: textRect, alignment: .left, color: palette.text)
        case .notPasted:
            drawText("Copy failed", in: resultRect, alignment: .left, color: palette.text)
        case .done(let preview), .media(let preview):
            drawText(preview, in: resultRect, alignment: .left, color: palette.text)
        case .status(let text), .error(let text):
            drawText(text, in: textRect, alignment: .left, color: palette.text)
        case .progress(let text, let fraction):
            let track = NSRect(x: 40, y: 10, width: 244, height: 3)
            palette.dim.setFill()
            NSBezierPath(roundedRect: track, xRadius: 1.5, yRadius: 1.5).fill()
            let clamped = CGFloat(min(1, max(0, fraction)))
            if clamped > 0 {
                palette.accent.setFill()
                NSBezierPath(
                    roundedRect: NSRect(x: track.minX, y: track.minY, width: track.width * clamped, height: track.height),
                    xRadius: 1.5,
                    yRadius: 1.5
                ).fill()
            }
            drawText(text, in: NSRect(x: 40, y: 12, width: 244, height: 32), alignment: .left, color: palette.text)
        }
    }

    private func drawText(
        _ text: String,
        in rect: NSRect,
        alignment: NSTextAlignment,
        size: CGFloat = 13,
        monospaced: Bool = false,
        color: NSColor,
        weight: NSFont.Weight = .medium
    ) {
        let paragraph = NSMutableParagraphStyle()
        paragraph.alignment = alignment
        paragraph.lineBreakMode = .byTruncatingTail
        let font = monospaced
            ? NSFont.monospacedDigitSystemFont(ofSize: size, weight: weight)
            : NSFont.systemFont(ofSize: size, weight: weight)
        let string = NSAttributedString(string: text, attributes: [
            .font: font,
            .foregroundColor: color,
            .paragraphStyle: paragraph,
        ])
        let height = string.size().height
        string.draw(in: NSRect(x: rect.minX, y: rect.midY - height / 2, width: rect.width, height: height))
    }
}

extension PillContent {
    /// Audio is being captured in this row.
    var records: Bool { self == .recording || self == .meeting }
}

/// Glyphs at the left end of a pill row centred on `cy`.
@MainActor
enum PillGlyph {
    static func spinner(at cy: CGFloat, spin: CGFloat, color: NSColor, palette: PillPalette) {
        let ring = NSBezierPath(ovalIn: NSRect(x: 17, y: cy - 6, width: 12, height: 12))
        ring.lineWidth = 2
        palette.dim.setStroke()
        ring.stroke()
        let arc = NSBezierPath()
        arc.lineWidth = 2
        arc.lineCapStyle = .round
        let start = -spin * 180 / .pi
        arc.appendArc(withCenter: NSPoint(x: 23, y: cy), radius: 6, startAngle: start, endAngle: start - 92, clockwise: true)
        color.setStroke()
        arc.stroke()
    }

    static func warning(at cy: CGFloat, color: NSColor) {
        color.set()
        let path = NSBezierPath()
        path.lineCapStyle = .round
        path.lineJoinStyle = .round
        path.lineWidth = 1.8
        path.move(to: NSPoint(x: 23, y: cy + 7))
        path.line(to: NSPoint(x: 30, y: cy - 6))
        path.line(to: NSPoint(x: 16, y: cy - 6))
        path.close()
        path.move(to: NSPoint(x: 23, y: cy + 2))
        path.line(to: NSPoint(x: 23, y: cy - 1.5))
        path.stroke()
        NSBezierPath(ovalIn: NSRect(x: 22, y: cy - 4.8, width: 2, height: 2)).fill()
    }
}
