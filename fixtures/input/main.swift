// Posts input the way a person's keyboard and mouse would (no OpenDive marker), for tests:
//   input esc 2 | input click <x> <y> | input key <code> | input front <pid>
import AppKit
let a = CommandLine.arguments
func key(_ c: CGKeyCode) {
    for down in [true, false] { CGEvent(keyboardEventSource: nil, virtualKey: c, keyDown: down)?.post(tap: .cghidEventTap); usleep(20_000) }
}
switch a[1] {
case "front": print(NSWorkspace.shared.frontmostApplication?.processIdentifier ?? 0)
case "esc": for _ in 0..<Int(a[2])! { key(53); usleep(120_000) }
case "key": key(CGKeyCode(a[2])!)
case "click":
    let p = CGPoint(x: Double(a[2])!, y: Double(a[3])!), was = CGEvent(source: nil)!.location
    for t in [CGEventType.leftMouseDown, .leftMouseUp] { CGEvent(mouseEventSource: nil, mouseType: t, mouseCursorPosition: p, mouseButton: .left)?.post(tap: .cghidEventTap); usleep(40_000) }
    CGWarpMouseCursorPosition(was)
default: break
}
