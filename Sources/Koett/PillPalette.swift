import AppKit

/// Pill colors for the system appearance. Matches the Linux `DARK`/`LIGHT` palettes and `theme.css`.
struct PillPalette {
    let isDark: Bool
    let background: NSColor
    let stroke: NSColor
    let text: NSColor
    let bar: NSColor
    let dim: NSColor
    let accent: NSColor
    let band: NSColor
    let button: NSColor
    let buttonHover: NSColor
    let meeting: NSColor
    let amber: NSColor
    let shadow: NSColor
    let chip: NSColor
    let chipHover: NSColor
    let chipText: NSColor
    let chipRing: NSColor
    let primary: NSColor
    let primaryHover: NSColor
    let primaryText: NSColor
    fileprivate let lights: [PillLight: (NSColor, NSColor)]

    static let dark = PillPalette(
        isDark: true,
        background: NSColor(srgbRed: 0.075, green: 0.075, blue: 0.08, alpha: 0.97),
        stroke: .white.withAlphaComponent(0.10),
        text: .white.withAlphaComponent(0.90),
        bar: .white.withAlphaComponent(0.82),
        dim: .white.withAlphaComponent(0.28),
        accent: rgb(255, 79, 66),
        band: rgb(255, 79, 66, 0.24),
        button: .white.withAlphaComponent(0.10),
        buttonHover: .white.withAlphaComponent(0.20),
        meeting: rgb(132, 140, 255),
        amber: rgb(255, 178, 56),
        shadow: .black.withAlphaComponent(0.6),
        chip: rgb(19, 19, 20, 0.97),
        chipHover: rgb(42, 42, 45),
        chipText: .white.withAlphaComponent(0.94),
        chipRing: .white.withAlphaComponent(0.12),
        primary: .white.withAlphaComponent(0.92),
        primaryHover: .white,
        primaryText: rgb(19, 19, 20),
        lights: [
            .dictation: (rgb(92, 200, 245, 0.3), rgb(92, 200, 245, 0.18)),
            .ask: (rgb(200, 120, 255, 0.3), rgb(200, 120, 255, 0.18)),
            .media: (rgb(86, 214, 150, 0.3), rgb(86, 214, 150, 0.18)),
            .drawing: (rgb(255, 79, 66, 0.3), rgb(255, 79, 66, 0.18)),
            .meeting: (rgb(132, 140, 255, 0.3), rgb(132, 140, 255, 0.18)),
            .meetingDrawing: (rgb(255, 79, 66, 0.3), rgb(132, 140, 255, 0.18)),
            .confirm: (rgb(132, 140, 255, 0.16), rgb(132, 140, 255, 0.10)),
            .issue: (rgb(255, 178, 56, 0.3), rgb(255, 178, 56, 0.18)),
        ]
    )

    static let light = PillPalette(
        isDark: false,
        background: NSColor(srgbRed: 1, green: 1, blue: 1, alpha: 0.97),
        stroke: rgb(28, 25, 23, 0.12),
        text: rgb(28, 25, 23, 0.90),
        bar: rgb(28, 25, 23, 0.72),
        dim: rgb(28, 25, 23, 0.22),
        accent: rgb(217, 68, 58),
        band: rgb(217, 68, 58, 0.16),
        button: rgb(28, 25, 23, 0.07),
        buttonHover: rgb(28, 25, 23, 0.14),
        meeting: rgb(88, 96, 230),
        amber: rgb(217, 139, 17),
        shadow: .black.withAlphaComponent(0.22),
        chip: rgb(255, 255, 255, 0.97),
        chipHover: rgb(242, 241, 240),
        chipText: rgb(28, 25, 23),
        chipRing: rgb(28, 25, 23, 0.12),
        primary: rgb(28, 25, 23),
        primaryHover: rgb(51, 48, 45),
        primaryText: .white,
        lights: [
            .dictation: (rgb(14, 150, 205, 0.24), rgb(14, 150, 205, 0.16)),
            .ask: (rgb(150, 72, 225, 0.24), rgb(150, 72, 225, 0.16)),
            .media: (rgb(22, 160, 100, 0.24), rgb(22, 160, 100, 0.16)),
            .drawing: (rgb(217, 68, 58, 0.24), rgb(217, 68, 58, 0.16)),
            .meeting: (rgb(88, 96, 230, 0.24), rgb(88, 96, 230, 0.16)),
            .meetingDrawing: (rgb(217, 68, 58, 0.24), rgb(88, 96, 230, 0.16)),
            .confirm: (rgb(88, 96, 230, 0.13), rgb(88, 96, 230, 0.09)),
            .issue: (rgb(217, 139, 17, 0.24), rgb(217, 139, 17, 0.16)),
        ]
    )

    static func resolve(_ appearance: NSAppearance) -> PillPalette {
        appearance.bestMatch(from: [.darkAqua, .aqua]) == .aqua ? light : dark
    }

    /// The light around the pill: a tight inner layer and a wider outer one, or none.
    func glow(_ light: PillLight) -> [(color: NSColor, blur: CGFloat)] {
        guard let (inner, outer) = lights[light] else { return [] }
        return [(inner, 6), (outer, 14)]
    }

    /// The pill's rim for a light. It shows the mode even with the glow off.
    func rim(_ light: PillLight) -> (color: NSColor, width: CGFloat) {
        switch light {
        case .drawing, .meetingDrawing: (accent, 2)
        case .meeting: (meeting.withAlphaComponent(isDark ? 0.4 : 0.45), 1)
        case .confirm: (meeting.withAlphaComponent(isDark ? 0.26 : 0.3), 1)
        case .issue: (amber.withAlphaComponent(isDark ? 0.6 : 0.7), 1)
        case .calm, .dictation, .ask, .media: (stroke, 1)
        }
    }

    private static func rgb(_ red: CGFloat, _ green: CGFloat, _ blue: CGFloat, _ alpha: CGFloat = 1) -> NSColor {
        NSColor(srgbRed: red / 255, green: green / 255, blue: blue / 255, alpha: alpha)
    }
}

/// What the pill is doing, as its light shows it. Results and status rows are calm.
enum PillLight: Hashable, Sendable {
    case calm, dictation, ask, media, drawing, meeting, meetingDrawing, confirm, issue

    /// Lights that breathe while audio is captured, and their period in seconds.
    var breathPeriod: TimeInterval? {
        switch self {
        case .calm, .confirm: nil
        case .drawing, .meetingDrawing: 4
        case .issue: 2.4
        case .dictation, .ask, .media, .meeting: 7
        }
    }
}

/// The task a dictation-style pill shows: its light while it captures or transcribes.
enum PillTask: Sendable { case dictation, ask, media }
