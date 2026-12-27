import Carbon.HIToolbox
import CoreGraphics
import Foundation

struct PasteEvents {
    let down: CGEvent
    let up: CGEvent

    @MainActor
    static func make(flags: CGEventFlags, keyCode: CGKeyCode = PasteKeyCode.shared.value) -> Self? {
        guard let source = CGEventSource(stateID: .privateState),
              let down = CGEvent(keyboardEventSource: source, virtualKey: keyCode, keyDown: true),
              let up = CGEvent(keyboardEventSource: source, virtualKey: keyCode, keyDown: false) else { return nil }
        down.flags = flags
        // Posting through the HID tap updates macOS modifier state even with a
        // private source. End the synthetic chord on key-up so the next paste
        // does not mistake our Command/Control flag for a held user key.
        up.flags = []
        return Self(down: down, up: up)
    }

    func post(bundleID: String?, send: (CGEvent) -> Void = { $0.post(tap: .cghidEventTap) },
              pause: (Duration) -> Void = { duration in
                  let parts = duration.components
                  Thread.sleep(forTimeInterval: Double(parts.seconds) + Double(parts.attoseconds) / 1e18)
              }) {
        send(down)
        // Keep the pair synchronous so cancellation can never strand a key down.
        pause(PastePacing.shortcutGap(bundleID: bundleID))
        send(up)
    }
}

/// Text Input Sources must be queried on the main thread.
@MainActor
final class PasteKeyCode: NSObject {
    static let shared = PasteKeyCode()
    private var cached: CGKeyCode?
    private let lookup: @MainActor (Bool) -> CGKeyCode?

    init(lookup: @escaping @MainActor (Bool) -> CGKeyCode? = PasteKeyCode.lookupV) {
        self.lookup = lookup
        super.init()
        let name = kTISNotifySelectedKeyboardInputSourceChanged as String
        DistributedNotificationCenter.default().addObserver(
            self, selector: #selector(invalidate(_:)), name: Notification.Name(name), object: nil,
            suspensionBehavior: .deliverImmediately
        )
    }

    @objc func invalidate(_ notification: Notification) { cached = nil }

    var value: CGKeyCode {
        if let cached { return cached }
        let key = lookup(false) ?? lookup(true) ?? CGKeyCode(kVK_ANSI_V)
        cached = key
        return key
    }

    private static func lookupV(ascii: Bool) -> CGKeyCode? {
        let source: Unmanaged<TISInputSource>? = ascii
            ? TISCopyCurrentASCIICapableKeyboardLayoutInputSource()
            : TISCopyCurrentKeyboardLayoutInputSource()
        guard let input = source?.takeRetainedValue(),
              let property = TISGetInputSourceProperty(input, kTISPropertyUnicodeKeyLayoutData) else { return nil }
        let data = Unmanaged<CFData>.fromOpaque(property).takeUnretainedValue()
        guard let bytes = CFDataGetBytePtr(data) else { return nil }
        let layout = UnsafeRawPointer(bytes).assumingMemoryBound(to: UCKeyboardLayout.self)
        let keyboard = UInt32(LMGetKbdType())
        return withExtendedLifetime(data) {
            for code: CGKeyCode in 0..<128 {
                var dead: UInt32 = 0
                var count = 0
                var chars = [UniChar](repeating: 0, count: 4)
                let status = UCKeyTranslate(layout, code, UInt16(kUCKeyActionDisplay), 0, keyboard,
                                            OptionBits(kUCKeyTranslateNoDeadKeysMask), &dead, 4, &count, &chars)
                if status == noErr, count == 1, chars[0] == 0x76 || chars[0] == 0x56 { return code }
            }
            return nil
        }
    }
}
