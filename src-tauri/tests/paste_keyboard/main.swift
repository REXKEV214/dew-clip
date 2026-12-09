import Carbon
import Foundation

// Read the installed layouts without switching the user's input source.
for (identifier, expected): (String, UInt16) in [
    ("com.apple.keylayout.US", 9),
    ("com.apple.keylayout.Dvorak", 47),
    ("com.apple.keylayout.DVORAK-QWERTYCMD", 9)
] {
    let filter = [kTISPropertyInputSourceID as String: identifier] as CFDictionary
    let layouts = TISCreateInputSourceList(filter, true).takeRetainedValue() as! [TISInputSource]
    precondition(layouts.count == 1, identifier)
    precondition(commandVKeyCode(in: layouts[0]) == expected, identifier)
    print("\(identifier) = \(expected)")
}
