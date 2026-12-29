import AppKit
import Carbon.HIToolbox

/// The global shortcut that opens the bar (Option + Space unless changed).
final class Hotkey {
    static let shared = Hotkey()
    var action: (() -> Void)?
    private var ref: EventHotKeyRef?
    private var installed = false

    var code: UInt32 { get { UInt32(UserDefaults.standard.object(forKey: "hotkeyCode") as? Int ?? kVK_Space) } }
    var mods: UInt32 { get { UInt32(UserDefaults.standard.object(forKey: "hotkeyMods") as? Int ?? optionKey) } }

    @discardableResult func register() -> Bool {
        if !installed {
            installed = true
            var spec = EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed))
            InstallEventHandler(GetApplicationEventTarget(), { _, _, _ in
                DispatchQueue.main.async { Hotkey.shared.action?() }
                return noErr
            }, 1, &spec, nil, nil)
        }
        if let r = ref { UnregisterEventHotKey(r); ref = nil }
        return RegisterEventHotKey(code, mods, EventHotKeyID(signature: 0x4F_44_49_56, id: 1), GetApplicationEventTarget(), 0, &ref) == noErr
    }

    /// Takes a new combination; needs Command, Option or Control so typing never triggers it.
    func change(_ e: NSEvent) -> Bool {
        var m = 0
        if e.modifierFlags.contains(.command) { m |= cmdKey }
        if e.modifierFlags.contains(.option) { m |= optionKey }
        if e.modifierFlags.contains(.control) { m |= controlKey }
        guard m != 0 else { return false }
        if e.modifierFlags.contains(.shift) { m |= shiftKey }
        let old = (code, mods)
        UserDefaults.standard.set(Int(e.keyCode), forKey: "hotkeyCode")
        UserDefaults.standard.set(m, forKey: "hotkeyMods")
        let name = e.charactersIgnoringModifiers?.uppercased() ?? ""
        if register() {
            UserDefaults.standard.set(e.keyCode == UInt16(kVK_Space) ? "Space" : name, forKey: "hotkeyName")
            return true
        }
        UserDefaults.standard.set(Int(old.0), forKey: "hotkeyCode")
        UserDefaults.standard.set(Int(old.1), forKey: "hotkeyMods")
        register()
        return false
    }

    var label: String {
        var s = ""
        if mods & UInt32(controlKey) != 0 { s += "⌃" }
        if mods & UInt32(optionKey) != 0 { s += "⌥" }
        if mods & UInt32(shiftKey) != 0 { s += "⇧" }
        if mods & UInt32(cmdKey) != 0 { s += "⌘" }
        return s + " " + (UserDefaults.standard.string(forKey: "hotkeyName") ?? "Space")
    }
}
