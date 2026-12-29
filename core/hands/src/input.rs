//! Synthetic keyboard, mouse and scroll events. Background input goes to one process
//! (`CGEventPostToPid`, the real cursor never moves); takeover input goes through the HID tap.
//! Every event carries [`MAGIC`] so the takeover watchdog can tell them from the user's input.

use std::time::Duration;

use crate::ffi::*;

/// `kCGEventSourceUserData` of every event this helper posts.
pub const MAGIC: i64 = 0x4C4C_4D44_534B; // "LLMDSK"

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Dest {
    /// One process: the user's cursor and focus are untouched.
    Pid(i32),
    /// The HID stream (takeover lease only): moves the real cursor.
    Hid,
}

pub struct Source(CGEventSourceRef);

impl Source {
    pub fn new() -> Source {
        let s = unsafe { CGEventSourceCreate(kCGEventSourceStatePrivate) };
        unsafe { CGEventSourceSetUserData(s, MAGIC) };
        Source(s)
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0 as CFTypeRef) }
        }
    }
}

struct Ev(CGEventRef);
impl Drop for Ev {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0 as CFTypeRef) }
        }
    }
}

fn post(ev: &Ev, dest: Dest) {
    unsafe {
        CGEventSetIntegerValueField(ev.0, kCGEventSourceUserData, MAGIC);
        match dest {
            Dest::Pid(pid) => CGEventPostToPid(pid, ev.0),
            Dest::Hid => CGEventPost(kCGHIDEventTap, ev.0),
        }
    }
}

pub fn keycode(name: &str) -> Option<u16> {
    let n = name.to_lowercase();
    let code = match n.as_str() {
        "a" => 0,
        "s" => 1,
        "d" => 2,
        "f" => 3,
        "h" => 4,
        "g" => 5,
        "z" => 6,
        "x" => 7,
        "c" => 8,
        "v" => 9,
        "b" => 11,
        "q" => 12,
        "w" => 13,
        "e" => 14,
        "r" => 15,
        "y" => 16,
        "t" => 17,
        "1" | "!" => 18,
        "2" | "@" => 19,
        "3" | "#" => 20,
        "4" | "$" => 21,
        "6" | "^" => 22,
        "5" | "%" => 23,
        "=" | "+" | "plus" | "equal" => 24,
        "9" | "(" => 25,
        "7" | "&" => 26,
        "-" | "_" | "minus" => 27,
        "8" | "*" => 28,
        "0" | ")" => 29,
        "]" | "}" => 30,
        "o" => 31,
        "u" => 32,
        "[" | "{" => 33,
        "i" => 34,
        "p" => 35,
        "return" | "enter" | "\n" => 36,
        "l" => 37,
        "j" => 38,
        "'" | "\"" => 39,
        "k" => 40,
        ";" | ":" => 41,
        "\\" | "|" => 42,
        "," | "<" | "comma" => 43,
        "/" | "?" | "slash" => 44,
        "n" => 45,
        "m" => 46,
        "." | ">" | "period" => 47,
        "tab" | "\t" => 48,
        "space" | " " => 49,
        "`" | "~" => 50,
        "backspace" | "delete" => 51,
        "escape" | "esc" => 53,
        "f17" => 64,
        "f5" => 96,
        "f6" => 97,
        "f7" => 98,
        "f3" => 99,
        "f8" => 100,
        "f9" => 101,
        "f11" => 103,
        "f13" => 105,
        "f14" => 107,
        "f10" => 109,
        "f12" => 111,
        "f15" => 113,
        "help" => 114,
        "home" => 115,
        "pageup" | "page_up" => 116,
        "forwarddelete" | "forward_delete" | "del" => 117,
        "f4" => 118,
        "end" => 119,
        "f2" => 120,
        "pagedown" | "page_down" => 121,
        "f1" => 122,
        "left" | "arrowleft" | "leftarrow" => 123,
        "right" | "arrowright" | "rightarrow" => 124,
        "down" | "arrowdown" | "downarrow" => 125,
        "up" | "arrowup" | "uparrow" => 126,
        _ => return None,
    };
    Some(code)
}

pub fn modifier(name: &str) -> Option<u64> {
    Some(match name.to_lowercase().as_str() {
        "cmd" | "command" | "meta" | "super" | "⌘" => kCGEventFlagMaskCommand,
        "shift" | "⇧" => kCGEventFlagMaskShift,
        "alt" | "option" | "opt" | "⌥" => kCGEventFlagMaskAlternate,
        "ctrl" | "control" | "⌃" => kCGEventFlagMaskControl,
        "fn" => kCGEventFlagMaskSecondaryFn,
        _ => return None,
    })
}

/// "cmd+shift+s" → (flags, keycode).
pub fn parse_chord(spec: &str) -> Result<(u64, u16), String> {
    let s = spec.trim();
    if s.is_empty() {
        return Err("empty key".into());
    }
    // "+" alone or as the last key ("cmd++").
    let mut parts: Vec<String> = Vec::new();
    let mut cur = String::new();
    for (i, c) in s.chars().enumerate() {
        if c == '+' && !cur.is_empty() {
            parts.push(std::mem::take(&mut cur));
        } else if c == '+' && i == s.len() - 1 {
            cur.push('+');
        } else if c == '+' {
            cur.push('+');
        } else {
            cur.push(c);
        }
    }
    if !cur.is_empty() {
        parts.push(cur);
    }
    let mut flags = 0u64;
    let mut key: Option<u16> = None;
    for p in &parts {
        let t = p.trim();
        if let Some(m) = modifier(t) {
            flags |= m;
            continue;
        }
        if key.is_some() {
            return Err(format!("more than one key in \"{spec}\""));
        }
        key = Some(keycode(t).ok_or_else(|| format!("unknown key \"{t}\" in \"{spec}\""))?);
    }
    let key = key.ok_or_else(|| format!("no key in \"{spec}\" (modifiers alone)"))?;
    Ok((flags, key))
}

pub fn key_chord(src: &Source, dest: Dest, flags: u64, code: u16) {
    unsafe {
        let down = Ev(CGEventCreateKeyboardEvent(src.0, code, true));
        CGEventSetFlags(down.0, flags);
        post(&down, dest);
        std::thread::sleep(Duration::from_millis(8));
        let up = Ev(CGEventCreateKeyboardEvent(src.0, code, false));
        CGEventSetFlags(up.0, flags);
        post(&up, dest);
    }
}

/// Types text as Unicode key events (layout-independent); newlines and tabs are real keys.
pub fn type_text(src: &Source, dest: Dest, text: &str, delay_ms: u64) {
    let mut chunk: Vec<u16> = Vec::new();
    let flush = |chunk: &mut Vec<u16>| {
        if chunk.is_empty() {
            return;
        }
        unsafe {
            let down = Ev(CGEventCreateKeyboardEvent(src.0, 0, true));
            CGEventKeyboardSetUnicodeString(down.0, chunk.len(), chunk.as_ptr());
            CGEventSetFlags(down.0, 0);
            post(&down, dest);
            let up = Ev(CGEventCreateKeyboardEvent(src.0, 0, false));
            CGEventKeyboardSetUnicodeString(up.0, chunk.len(), chunk.as_ptr());
            CGEventSetFlags(up.0, 0);
            post(&up, dest);
        }
        chunk.clear();
        std::thread::sleep(Duration::from_millis(delay_ms));
    };
    for c in text.chars() {
        match c {
            '\n' | '\r' => {
                flush(&mut chunk);
                key_chord(src, dest, 0, 36);
                std::thread::sleep(Duration::from_millis(delay_ms));
            }
            '\t' => {
                flush(&mut chunk);
                key_chord(src, dest, 0, 48);
                std::thread::sleep(Duration::from_millis(delay_ms));
            }
            _ => {
                let mut buf = [0u16; 2];
                // One character per event: apps that read keyDown.characters see each one.
                flush(&mut chunk);
                chunk.extend_from_slice(c.encode_utf16(&mut buf));
            }
        }
    }
    flush(&mut chunk);
}

/// A window to route background mouse events to: its CGWindowID and top-left corner (screen
/// points). AppKit delivers a mouse event posted to a process only when the event names the
/// window (field 51) and carries the window-relative location.
#[derive(Clone, Copy, Debug)]
pub struct Win {
    pub id: u32,
    pub origin: CGPoint,
}

type SetWindowLocation = unsafe extern "C" fn(CGEventRef, CGPoint);

fn set_window_location() -> Option<SetWindowLocation> {
    static F: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let p = *F.get_or_init(|| unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"CGEventSetWindowLocation".as_ptr()) as usize });
    (p != 0).then(|| unsafe { std::mem::transmute::<usize, SetWindowLocation>(p) })
}

/// Routes a mouse event to `win` (background delivery).
unsafe fn route(ev: CGEventRef, at: CGPoint, win: Option<Win>) {
    if let Some(w) = win {
        CGEventSetIntegerValueField(ev, kCGMouseEventWindowUnderMousePointer, w.id as i64);
        CGEventSetIntegerValueField(ev, kCGMouseEventWindowUnderMousePointerThatCanHandleThisEvent, w.id as i64);
        CGEventSetIntegerValueField(ev, 51, w.id as i64);
        if let Some(f) = set_window_location() {
            f(ev, CGPoint { x: at.x - w.origin.x, y: at.y - w.origin.y });
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Button {
    Left,
    Right,
}

/// A click at a global point; `window` routes background clicks to that window.
pub fn click(src: &Source, dest: Dest, at: CGPoint, button: Button, count: u32, window: Option<Win>, flags: u64) {
    let (down_t, up_t, b) = match button {
        Button::Left => (kCGEventLeftMouseDown, kCGEventLeftMouseUp, kCGMouseButtonLeft),
        Button::Right => (kCGEventRightMouseDown, kCGEventRightMouseUp, kCGMouseButtonRight),
    };
    for i in 1..=count.max(1) {
        unsafe {
            for t in [down_t, up_t] {
                let ev = Ev(CGEventCreateMouseEvent(src.0, t, at, b));
                CGEventSetIntegerValueField(ev.0, kCGMouseEventClickState, i as i64);
                if flags != 0 {
                    CGEventSetFlags(ev.0, flags);
                }
                route(ev.0, at, window);
                post(&ev, dest);
                std::thread::sleep(Duration::from_millis(12));
            }
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

pub fn move_to(src: &Source, dest: Dest, at: CGPoint) {
    unsafe {
        let ev = Ev(CGEventCreateMouseEvent(src.0, kCGEventMouseMoved, at, kCGMouseButtonLeft));
        post(&ev, dest);
    }
}

/// Press at `from`, move in steps, release at `to` (left button).
pub fn drag(src: &Source, dest: Dest, from: CGPoint, to: CGPoint, steps: u32, window: Option<Win>) {
    unsafe {
        move_to(src, dest, from);
        std::thread::sleep(Duration::from_millis(30));
        let down = Ev(CGEventCreateMouseEvent(src.0, kCGEventLeftMouseDown, from, kCGMouseButtonLeft));
        CGEventSetIntegerValueField(down.0, kCGMouseEventClickState, 1);
        route(down.0, from, window);
        post(&down, dest);
        std::thread::sleep(Duration::from_millis(60));
        let n = steps.max(4);
        for i in 1..=n {
            let t = i as f64 / n as f64;
            let p = CGPoint { x: from.x + (to.x - from.x) * t, y: from.y + (to.y - from.y) * t };
            let ev = Ev(CGEventCreateMouseEvent(src.0, kCGEventLeftMouseDragged, p, kCGMouseButtonLeft));
            route(ev.0, p, window);
            post(&ev, dest);
            std::thread::sleep(Duration::from_millis(16));
        }
        std::thread::sleep(Duration::from_millis(60));
        let up = Ev(CGEventCreateMouseEvent(src.0, kCGEventLeftMouseUp, to, kCGMouseButtonLeft));
        CGEventSetIntegerValueField(up.0, kCGMouseEventClickState, 1);
        route(up.0, to, window);
        post(&up, dest);
    }
}

/// Scroll by lines at a point (positive dy scrolls content down, i.e. towards the end).
pub fn scroll(src: &Source, dest: Dest, at: CGPoint, dy: i32, dx: i32, window: Option<Win>) {
    unsafe {
        // Wheel deltas are inverted relative to "towards the end".
        let ev = Ev(CGEventCreateScrollWheelEvent2(src.0, kCGScrollEventUnitLine, 2, -dy, -dx, 0));
        CGEventSetLocation(ev.0, at);
        route(ev.0, at, window);
        post(&ev, dest);
    }
}

pub fn cursor() -> CGPoint {
    unsafe {
        let ev = Ev(CGEventCreate(std::ptr::null_mut()));
        CGEventGetLocation(ev.0)
    }
}

pub fn warp(to: CGPoint) {
    unsafe {
        CGWarpMouseCursorPosition(to);
        CGAssociateMouseAndMouseCursorPosition(1);
    }
}

/// Seconds since the user last pressed a key, clicked or moved the mouse (HID state: events this
/// helper posts to a process do not count).
pub fn idle_secs() -> f64 {
    unsafe { CGEventSourceSecondsSinceLastEventType(kCGEventSourceStateHIDSystemState, kCGAnyInputEventType) }
}

pub fn idle_keyboard_secs() -> f64 {
    unsafe { CGEventSourceSecondsSinceLastEventType(kCGEventSourceStateHIDSystemState, kCGEventKeyDown) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chords_parse() {
        assert_eq!(parse_chord("cmd+s").unwrap(), (kCGEventFlagMaskCommand, 1));
        assert_eq!(parse_chord("Command+Shift+N").unwrap(), (kCGEventFlagMaskCommand | kCGEventFlagMaskShift, 45));
        assert_eq!(parse_chord("enter").unwrap(), (0, 36));
        assert_eq!(parse_chord("cmd++").unwrap(), (kCGEventFlagMaskCommand, 24));
        assert_eq!(parse_chord("ctrl+alt+left").unwrap(), (kCGEventFlagMaskControl | kCGEventFlagMaskAlternate, 123));
        assert!(parse_chord("cmd+shift").is_err());
        assert!(parse_chord("cmd+nope").is_err());
    }
}
