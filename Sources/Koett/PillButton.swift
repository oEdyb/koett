import AppKit

/// Small drawn button for the pill and the chips above it. It acts on the first
/// click and never takes keyboard focus, so the app under the pill stays active.
/// The stage sets `hovered` from the pointer, so hover follows one region.
@MainActor
final class PillButton: NSView {
    enum Style { case text, chip, primary, icon }
    let style: Style
    var title: String {
        didSet {
            if accessibilityName == nil { setAccessibilityLabel(title) }
            needsDisplay = true
        }
    }
    var palette = PillPalette.dark {
        didSet { needsDisplay = true }
    }
    var action: (() -> Void)?
    /// Runs when a press begins, before `action`; confirmations read what was on screen then.
    var onPressBegan: (() -> Void)?
    /// Drawn opacity, used while the pill morphs into a result.
    var opacity: CGFloat = 1 {
        didSet { needsDisplay = true }
    }
    /// A chip that does nothing yet (an unarmed stop choice) draws faint.
    var waiting = false {
        didSet { if waiting != oldValue { needsDisplay = true } }
    }
    var hovered = false {
        didSet { if hovered != oldValue { needsDisplay = true } }
    }
    private let accessibilityName: String?

    static let height: CGFloat = 26
    static let chipHeight: CGFloat = 30
    private static let font = NSFont.systemFont(ofSize: 11.5, weight: .semibold)
    private static let chipFont = NSFont.systemFont(ofSize: 12.5, weight: .semibold)

    init(title: String, style: Style = .text, accessibilityLabel: String? = nil) {
        self.style = style
        self.title = title
        accessibilityName = accessibilityLabel
        super.init(frame: .zero)
        setAccessibilityElement(true)
        setAccessibilityRole(.button)
        setAccessibilityLabel(accessibilityLabel ?? title)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    override var isOpaque: Bool { false }
    override var acceptsFirstResponder: Bool { false }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    private var font: NSFont { style == .text ? Self.font : Self.chipFont }

    var fittingWidth: CGFloat {
        switch style {
        case .icon: Self.chipHeight
        case .text: ceil(NSAttributedString(string: title, attributes: [.font: font]).size().width) + 16
        case .chip, .primary: ceil(NSAttributedString(string: title, attributes: [.font: font]).size().width) + 24
        }
    }

    override func draw(_ dirtyRect: NSRect) {
        NSGraphicsContext.current?.cgContext.setAlpha(opacity * (waiting ? 0.35 : 1))
        let shape = NSBezierPath(roundedRect: bounds, xRadius: bounds.height / 2, yRadius: bounds.height / 2)
        let textColor: NSColor
        switch style {
        case .text:
            (hovered ? palette.buttonHover : palette.button).setFill()
            shape.fill()
            textColor = palette.text
        case .chip, .icon:
            (hovered && !waiting ? palette.chipHover : palette.chip).setFill()
            shape.fill()
            let ring = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5),
                                    xRadius: bounds.height / 2 - 0.5, yRadius: bounds.height / 2 - 0.5)
            palette.chipRing.setStroke()
            ring.lineWidth = 1
            ring.stroke()
            textColor = palette.chipText
        case .primary:
            (hovered && !waiting ? palette.primaryHover : palette.primary).setFill()
            shape.fill()
            textColor = palette.primaryText
        }
        if style == .icon {
            textColor.setStroke()
            let cross = NSBezierPath()
            cross.lineWidth = 1.5
            cross.lineCapStyle = .round
            for direction: CGFloat in [-1, 1] {
                cross.move(to: NSPoint(x: bounds.midX - 4, y: bounds.midY - 4 * direction))
                cross.line(to: NSPoint(x: bounds.midX + 4, y: bounds.midY + 4 * direction))
            }
            cross.stroke()
            return
        }
        let text = NSAttributedString(string: title, attributes: [
            .font: font,
            .foregroundColor: textColor,
        ])
        let size = text.size()
        text.draw(at: NSPoint(x: bounds.midX - size.width / 2, y: bounds.midY - size.height / 2))
    }

    override func mouseDown(with event: NSEvent) {
        onPressBegan?()
    }

    override func mouseUp(with event: NSEvent) {
        guard bounds.contains(convert(event.locationInWindow, from: nil)) else { return }
        action?()
    }

    override func resetCursorRects() {
        addCursorRect(bounds, cursor: .pointingHand)
    }

    override func accessibilityPerformPress() -> Bool {
        guard let action else { return false }
        onPressBegan?()
        action()
        return true
    }
}
