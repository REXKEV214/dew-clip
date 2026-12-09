import AppKit
import Carbon
import Foundation

func commandVKeyCode(in source: TISInputSource) -> UInt16? {
    guard let property = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData) else {
        return nil
    }
    let data = Unmanaged<CFData>.fromOpaque(property).takeUnretainedValue()
    guard let bytes = CFDataGetBytePtr(data) else { return nil }
    let layout = UnsafeRawPointer(bytes).assumingMemoryBound(to: UCKeyboardLayout.self)
    let keyboardType = UInt32(LMGetKbdType())
    for keyCode in UInt16(0)..<128 {
        var state: UInt32 = 0
        var length = 0
        var character: UniChar = 0
        // Dvorak-QWERTY⌘ uses a different character map while Command is held.
        let status = UCKeyTranslate(layout, keyCode, UInt16(kUCKeyActionDown),
                                    UInt32(cmdKey >> 8), keyboardType,
                                    OptionBits(kUCKeyTranslateNoDeadKeysMask),
                                    &state, 1, &length, &character)
        if status == noErr && length == 1 && character == 0x76 { return keyCode }
    }
    return nil
}

@_cdecl("dewclip_command_v_key_code")
func currentCommandVKeyCode() -> Int32 {
    let resolve = { () -> Int32 in
        // The user may have clicked the panel again while releasing the shortcut.
        if NSApp?.keyWindow?.isKeyWindow == true { return -1 }
        guard let source = TISCopyCurrentKeyboardLayoutInputSource()?.takeRetainedValue() else {
            return 9
        }
        return Int32(commandVKeyCode(in: source) ?? 9)
    }
    return Thread.isMainThread ? resolve() : DispatchQueue.main.sync(execute: resolve)
}
