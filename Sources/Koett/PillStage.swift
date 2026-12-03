import AppKit

/// The pill's surface: its drop shadow, the pill, the light around it, and one
/// lane of chips and a notice above it (below it when the pill hugs the top of
/// the screen). The surface is larger than the pill so the light fades out
/// inside it; only the pill and the chips on screen take the pointer.
@MainActor
final class PillStage: NSView {
    nonisolated static let marginX: CGFloat = 32
    nonisolated static let marginY: CGFloat = 48
    nonisolated static let laneGap: CGFloat = 8
    nonisolated static let laneHeight: CGFloat = 30
    private static let chipGap: CGFloat = 6

    let pill: PillView
    let cancelChip = PillButton(title: "Cancel", style: .icon)
    let stopChip = PillButton(title: "Stop", style: .chip, accessibilityLabel: "Stop meeting")
    let choiceChips: [MeetingChoice: PillButton] = Dictionary(uniqueKeysWithValues: MeetingChoice.allCases.map {
        ($0, PillButton(title: $0.chipTitle, style: $0 == .finish ? .primary : .chip))
    })
    private let glow = PillGlowView()
    private let lane = PillLaneView()

    var light = PillLight.calm {
        didSet { if light != oldValue { pill.light = light; glow.needsDisplay = true } }
    }
    var glowEnabled = true {
        didSet { if glowEnabled != oldValue { glow.needsDisplay = true } }
    }
    /// Glow opacity while audio is captured (1 when still).
    var breath: CGFloat = 1 {
        didSet { if breath != oldValue { glow.needsDisplay = true } }
    }
    private(set) var laneBelow = false
    private(set) var shownChips: [PillButton] = []
    private(set) var notice: String?
    private(set) var hovered = false
    var onHoverChange: (() -> Void)?
    /// The pointer moved over the surface while the panel takes mouse events.
    var onPointer: (() -> Void)?
    private var trackingArea: NSTrackingArea?

    var chips: [PillButton] { [cancelChip, stopChip] + MeetingChoice.allCases.compactMap { choiceChips[$0] } }

    init(pill: PillView) {
        self.pill = pill
        super.init(frame: NSRect(origin: .zero, size: Self.surface(for: pill.frame.size)))
        addSubview(pill)
        addSubview(glow)
        addSubview(lane)
        for chip in chips {
            chip.isHidden = true
            lane.addSubview(chip)
        }
        lane.wantsLayer = true
        lane.alphaValue = 0
        glow.stage = self
        lane.stage = self
        layoutPill(width: PillView.width, laneBelow: false)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    override var isOpaque: Bool { false }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    static func surface(for pill: NSSize) -> NSSize {
        NSSize(width: pill.width + 2 * marginX, height: pill.height + 2 * marginY)
    }

    var pillFrame: NSRect { pill.frame }
    var palette: PillPalette { PillPalette.resolve(effectiveAppearance) }

    /// Sizes the surface for a pill this wide and puts the lane on its side.
    func layoutPill(width: CGFloat, laneBelow: Bool) {
        let size = Self.surface(for: NSSize(width: width, height: PillView.rowHeight))
        if frame.size != size { setFrameSize(size) }
        pill.frame = NSRect(x: Self.marginX, y: Self.marginY, width: width, height: PillView.rowHeight)
        glow.frame = bounds
        self.laneBelow = laneBelow
        lane.frame = laneFrame
        layoutLane()
        needsDisplay = true
        glow.needsDisplay = true
    }

    /// The lane view reaches past its row so chip shadows are not cut.
    private var laneFrame: NSRect {
        let y = laneBelow ? pill.frame.minY - Self.laneGap - Self.laneHeight : pill.frame.maxY + Self.laneGap
        return NSRect(x: pill.frame.minX, y: y, width: pill.frame.width, height: Self.laneHeight)
            .insetBy(dx: -PillLaneView.pad, dy: -PillLaneView.pad)
    }

    /// Shows this notice and these chips, or fades the lane out.
    func showLane(notice: String?, chips: [PillButton], animated: Bool) {
        let wasShown = !shownChips.isEmpty || self.notice != nil
        self.notice = notice
        shownChips = chips
        for chip in self.chips { chip.isHidden = !chips.contains { $0 === chip } }
        layoutLane()
        lane.needsDisplay = true
        let shown = notice != nil || !chips.isEmpty
        guard shown != wasShown else {
            if shown { lane.alphaValue = 1 }
            return
        }
        lane.frame = laneFrame
        guard animated else {
            lane.alphaValue = shown ? 1 : 0
            return
        }
        if shown {
            lane.alphaValue = 0
            let slide = CABasicAnimation(keyPath: "transform.translation.y")
            slide.fromValue = laneBelow ? 4 : -4
            slide.toValue = 0
            slide.duration = 0.2
            slide.timingFunction = CAMediaTimingFunction(controlPoints: 0.23, 1, 0.32, 1)
            lane.layer?.add(slide, forKey: "slide")
        }
        NSAnimationContext.runAnimationGroup { context in
            context.duration = shown ? 0.2 : 0.14
            context.timingFunction = CAMediaTimingFunction(controlPoints: 0.23, 1, 0.32, 1)
            lane.animator().alphaValue = shown ? 1 : 0
        }
    }

    private func layoutLane() {
        let palette = palette
        let pad = PillLaneView.pad
        var right = lane.bounds.width - pad
        for chip in shownChips.reversed() {
            let width = chip.fittingWidth
            chip.frame = NSRect(x: right - width, y: pad, width: width, height: PillButton.chipHeight)
            chip.palette = palette
            right = chip.frame.minX - Self.chipGap
        }
        lane.noticeWidth = max(0, right - pad - (shownChips.isEmpty ? 0 : Self.laneGap - Self.chipGap))
    }

    // MARK: Pointer

    /// The pill, plus each chip on screen and the gap between it and the pill,
    /// so the pointer can travel from one to the other without leaving.
    var interactiveRects: [NSRect] {
        var rects: [NSRect] = []
        if pill.acceptsMouse { rects.append(pill.frame) }
        for chip in shownChips {
            let frame = chip.convert(chip.bounds, to: self)
            let column = laneBelow
                ? NSRect(x: frame.minX, y: frame.minY, width: frame.width, height: pill.frame.minY - frame.minY)
                : NSRect(x: frame.minX, y: pill.frame.maxY, width: frame.width, height: frame.maxY - pill.frame.maxY)
            rects.append(column)
        }
        return rects
    }

    /// Follows the pointer (in window coordinates). Returns true while it is over a target.
    @discardableResult
    func pointer(at windowPoint: NSPoint?) -> Bool {
        let point = windowPoint.map { convert($0, from: nil) }
        let inside = point.map { point in interactiveRects.contains { $0.contains(point) } } ?? false
        for button in pill.buttons + chips {
            button.hovered = inside && !button.isHidden && point.map {
                button.convert(button.bounds, to: self).contains($0)
            } == true
        }
        if inside != hovered {
            hovered = inside
            pill.setHovered(inside)
            onHoverChange?()
        }
        return inside
    }

    override func updateTrackingAreas() {
        if let trackingArea { removeTrackingArea(trackingArea) }
        let area = NSTrackingArea(rect: .zero, options: [.mouseMoved, .mouseEnteredAndExited, .activeAlways, .inVisibleRect],
                                  owner: self)
        addTrackingArea(area)
        trackingArea = area
        super.updateTrackingAreas()
    }

    override func mouseMoved(with event: NSEvent) { onPointer?() }
    override func mouseEntered(with event: NSEvent) { onPointer?() }
    override func mouseExited(with event: NSEvent) { onPointer?() }

    override func hitTest(_ point: NSPoint) -> NSView? {
        let local = convert(point, from: superview)
        guard interactiveRects.contains(where: { $0.contains(local) }) else { return nil }
        return super.hitTest(point)
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        layoutLane()
        needsDisplay = true
        glow.needsDisplay = true
        lane.needsDisplay = true
    }

    // MARK: Drawing

    /// The pill's outline in stage coordinates, as the pill fills it.
    var pillPath: CGPath {
        let rect = pill.frame.insetBy(dx: 1, dy: 1)
        return CGPath(roundedRect: rect, cornerWidth: 23, cornerHeight: 23, transform: nil)
    }

    /// Draws `shape`'s shadow only outside `outline`, so it never tints the face.
    static func shadow(
        of shape: CGPath, outside outline: CGPath, in bounds: NSRect,
        offset: CGSize, blur: CGFloat, color: NSColor, context: CGContext
    ) {
        context.saveGState()
        let clip = CGMutablePath()
        clip.addRect(bounds)
        clip.addPath(outline)
        context.addPath(clip)
        context.clip(using: .evenOdd)
        context.setShadow(offset: offset, blur: blur, color: color.cgColor)
        context.addPath(shape)
        context.setFillColor(NSColor.black.cgColor)
        context.fillPath()
        context.restoreGState()
    }

    /// The drop shadow under the pill (0 8 22 −6 on Linux), outside the face only.
    override func draw(_ dirtyRect: NSRect) {
        guard let context = NSGraphicsContext.current?.cgContext else { return }
        let rect = pill.frame.insetBy(dx: 7, dy: 7)
        let shape = CGPath(roundedRect: rect, cornerWidth: rect.height / 2, cornerHeight: rect.height / 2, transform: nil)
        Self.shadow(of: shape, outside: pillPath, in: bounds, offset: CGSize(width: 0, height: -8),
                    blur: 22, color: palette.shadow, context: context)
    }
}

/// The light around the pill, drawn over the drop shadow and only outside the face.
@MainActor
final class PillGlowView: NSView {
    weak var stage: PillStage?

    override var isOpaque: Bool { false }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override func draw(_ dirtyRect: NSRect) {
        guard let stage, stage.glowEnabled, let context = NSGraphicsContext.current?.cgContext else { return }
        let outline = stage.pillPath
        for layer in stage.palette.glow(stage.light).reversed() {
            let color = layer.color.withAlphaComponent(layer.color.alphaComponent * stage.breath)
            PillStage.shadow(of: outline, outside: outline, in: bounds, offset: .zero,
                             blur: layer.blur, color: color, context: context)
        }
    }
}

/// The lane's notice (amber dot and text) and the shadows under its chips.
@MainActor
final class PillLaneView: NSView {
    weak var stage: PillStage?
    static let pad: CGFloat = 20
    var noticeWidth: CGFloat = 0 {
        didSet { needsDisplay = true }
    }
    private static let font = NSFont.systemFont(ofSize: 12.5, weight: .medium)

    override var isOpaque: Bool { false }

    override func draw(_ dirtyRect: NSRect) {
        guard let stage, let context = NSGraphicsContext.current?.cgContext else { return }
        let palette = stage.palette
        let pad = Self.pad
        for chip in stage.shownChips {
            let rect = chip.frame.insetBy(dx: 5, dy: 5)
            let shape = CGPath(roundedRect: rect, cornerWidth: rect.height / 2, cornerHeight: rect.height / 2, transform: nil)
            let outline = CGPath(roundedRect: chip.frame, cornerWidth: chip.frame.height / 2,
                                 cornerHeight: chip.frame.height / 2, transform: nil)
            PillStage.shadow(of: shape, outside: outline, in: bounds, offset: CGSize(width: 0, height: -6),
                             blur: 16, color: palette.shadow.withAlphaComponent(palette.shadow.alphaComponent * 0.6),
                             context: context)
        }
        guard let notice = stage.notice, noticeWidth > 60 else { return }
        let paragraph = NSMutableParagraphStyle()
        paragraph.lineBreakMode = .byTruncatingTail
        let text = NSAttributedString(string: notice, attributes: [
            .font: Self.font, .foregroundColor: palette.chipText, .paragraphStyle: paragraph,
        ])
        let width = min(noticeWidth, ceil(text.size().width) + 11 + 7 + 8 + 12)
        let rect = NSRect(x: pad, y: pad, width: width, height: PillStage.laneHeight)
        let shape = NSBezierPath(roundedRect: rect, xRadius: rect.height / 2, yRadius: rect.height / 2)
        palette.chip.setFill()
        shape.fill()
        palette.amber.withAlphaComponent(palette.isDark ? 0.35 : 0.45).setStroke()
        let ring = NSBezierPath(roundedRect: rect.insetBy(dx: 0.5, dy: 0.5), xRadius: rect.height / 2 - 0.5,
                                yRadius: rect.height / 2 - 0.5)
        ring.lineWidth = 1
        ring.stroke()
        palette.amber.setFill()
        NSBezierPath(ovalIn: NSRect(x: rect.minX + 11, y: rect.midY - 3.5, width: 7, height: 7)).fill()
        let textHeight = text.size().height
        text.draw(in: NSRect(x: rect.minX + 26, y: rect.midY - textHeight / 2, width: width - 26 - 12, height: textHeight))
    }
}
