//! Raw bindings to the C frameworks the helper drives: CoreFoundation basics, the Accessibility
//! API (HIServices), CoreGraphics events / windows / bitmaps, ImageIO and CoreText.
#![allow(non_upper_case_globals, non_snake_case, dead_code)]

use std::ffi::c_void;

pub type CFTypeRef = *const c_void;
pub type CFStringRef = *const c_void;
pub type CFArrayRef = *const c_void;
pub type CFDictionaryRef = *const c_void;
pub type CFMutableDictionaryRef = *mut c_void;
pub type CFNumberRef = *const c_void;
pub type CFBooleanRef = *const c_void;
pub type CFDataRef = *const c_void;
pub type CFMutableDataRef = *mut c_void;
pub type CFRunLoopRef = *mut c_void;
pub type CFRunLoopSourceRef = *mut c_void;
pub type CFMachPortRef = *mut c_void;
pub type CFAllocatorRef = *const c_void;
pub type CFAttributedStringRef = *const c_void;
pub type CFIndex = isize;
pub type CFTypeID = usize;
pub type CFHashCode = usize;
pub type Boolean = u8;

pub type AXUIElementRef = *const c_void;
pub type AXObserverRef = *mut c_void;
pub type AXValueRef = *const c_void;
pub type AXError = i32;

pub type CGEventRef = *mut c_void;
pub type CGEventSourceRef = *mut c_void;
pub type CGImageRef = *const c_void;
pub type CGContextRef = *mut c_void;
pub type CGColorSpaceRef = *mut c_void;
pub type CGColorRef = *const c_void;
pub type CGImageDestinationRef = *mut c_void;
pub type CTFontRef = *const c_void;
pub type CTLineRef = *const c_void;
pub type CGWindowID = u32;
pub type CGFloat = f64;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CGPoint {
    pub x: CGFloat,
    pub y: CGFloat,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CGSize {
    pub width: CGFloat,
    pub height: CGFloat,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CGRect {
    pub origin: CGPoint,
    pub size: CGSize,
}

impl CGRect {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect { origin: CGPoint { x, y }, size: CGSize { width: w, height: h } }
    }
    pub fn center(&self) -> CGPoint {
        CGPoint { x: self.origin.x + self.size.width / 2.0, y: self.origin.y + self.size.height / 2.0 }
    }
    pub fn is_empty(&self) -> bool {
        self.size.width <= 0.0 || self.size.height <= 0.0
    }
    pub fn intersects(&self, o: &CGRect) -> bool {
        self.origin.x < o.origin.x + o.size.width
            && o.origin.x < self.origin.x + self.size.width
            && self.origin.y < o.origin.y + o.size.height
            && o.origin.y < self.origin.y + self.size.height
    }
    pub fn contains(&self, p: CGPoint) -> bool {
        p.x >= self.origin.x && p.y >= self.origin.y && p.x < self.origin.x + self.size.width && p.y < self.origin.y + self.size.height
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct CFRange {
    pub location: CFIndex,
    pub length: CFIndex,
}

pub type AXObserverCallback = unsafe extern "C" fn(observer: AXObserverRef, element: AXUIElementRef, notification: CFStringRef, refcon: *mut c_void);
pub type CGEventTapCallBack = unsafe extern "C" fn(proxy: *mut c_void, kind: u32, event: CGEventRef, user_info: *mut c_void) -> CGEventRef;

pub const kCFStringEncodingUTF8: u32 = 0x0800_0100;
pub const kCFNumberSInt64Type: i32 = 4;
pub const kCFNumberFloat64Type: i32 = 6;
pub const kCFRunLoopRunHandledSource: i32 = 4;

// AX
pub const kAXErrorSuccess: AXError = 0;
pub const kAXErrorFailure: AXError = -25200;
pub const kAXErrorIllegalArgument: AXError = -25201;
pub const kAXErrorInvalidUIElement: AXError = -25202;
pub const kAXErrorCannotComplete: AXError = -25204;
pub const kAXErrorAttributeUnsupported: AXError = -25205;
pub const kAXErrorActionUnsupported: AXError = -25206;
pub const kAXErrorNotImplemented: AXError = -25208;
pub const kAXErrorNotificationAlreadyRegistered: AXError = -25209;
pub const kAXErrorAPIDisabled: AXError = -25211;
pub const kAXErrorNoValue: AXError = -25212;
pub const kAXValueTypeCGPoint: u32 = 1;
pub const kAXValueTypeCGSize: u32 = 2;
pub const kAXValueTypeCGRect: u32 = 3;
pub const kAXValueTypeCFRange: u32 = 4;
pub const kAXValueTypeAXError: u32 = 5;

// CGEvent
pub const kCGEventSourceStatePrivate: i32 = -1;
pub const kCGEventSourceStateCombinedSessionState: i32 = 0;
pub const kCGEventSourceStateHIDSystemState: i32 = 1;
pub const kCGEventLeftMouseDown: u32 = 1;
pub const kCGEventLeftMouseUp: u32 = 2;
pub const kCGEventRightMouseDown: u32 = 3;
pub const kCGEventRightMouseUp: u32 = 4;
pub const kCGEventMouseMoved: u32 = 5;
pub const kCGEventLeftMouseDragged: u32 = 6;
pub const kCGEventRightMouseDragged: u32 = 7;
pub const kCGEventKeyDown: u32 = 10;
pub const kCGEventKeyUp: u32 = 11;
pub const kCGEventFlagsChanged: u32 = 12;
pub const kCGEventScrollWheel: u32 = 22;
pub const kCGEventOtherMouseDown: u32 = 25;
pub const kCGEventOtherMouseUp: u32 = 26;
pub const kCGEventTapDisabledByTimeout: u32 = 0xFFFF_FFFE;
pub const kCGEventTapDisabledByUserInput: u32 = 0xFFFF_FFFF;
pub const kCGAnyInputEventType: u32 = 0xFFFF_FFFF;
pub const kCGMouseButtonLeft: u32 = 0;
pub const kCGMouseButtonRight: u32 = 1;
pub const kCGMouseEventClickState: u32 = 1;
pub const kCGKeyboardEventKeycode: u32 = 9;
pub const kCGEventTargetUnixProcessID: u32 = 40;
pub const kCGEventSourceUnixProcessID: u32 = 41;
pub const kCGEventSourceUserData: u32 = 42;
pub const kCGEventSourceStateID: u32 = 45;
pub const kCGMouseEventWindowUnderMousePointer: u32 = 91;
pub const kCGMouseEventWindowUnderMousePointerThatCanHandleThisEvent: u32 = 92;
pub const kCGEventFlagMaskShift: u64 = 0x0002_0000;
pub const kCGEventFlagMaskControl: u64 = 0x0004_0000;
pub const kCGEventFlagMaskAlternate: u64 = 0x0008_0000;
pub const kCGEventFlagMaskCommand: u64 = 0x0010_0000;
pub const kCGEventFlagMaskSecondaryFn: u64 = 0x0080_0000;
pub const kCGHIDEventTap: u32 = 0;
pub const kCGSessionEventTap: u32 = 1;
pub const kCGHeadInsertEventTap: u32 = 0;
pub const kCGEventTapOptionListenOnly: u32 = 1;
pub const kCGEventTapOptionDefault: u32 = 0;
pub const kCGScrollEventUnitPixel: u32 = 0;
pub const kCGScrollEventUnitLine: u32 = 1;

// CGWindowList
pub const kCGWindowListOptionAll: u32 = 0;
pub const kCGWindowListOptionOnScreenOnly: u32 = 1;
pub const kCGWindowListOptionIncludingWindow: u32 = 8;
pub const kCGWindowListExcludeDesktopElements: u32 = 16;
pub const kCGNullWindowID: u32 = 0;
pub const kCGWindowImageBoundsIgnoreFraming: u32 = 1;
pub const kCGWindowImageBestResolution: u32 = 8;

// Bitmaps
pub const kCGImageAlphaPremultipliedLast: u32 = 1;
pub const kCGInterpolationHigh: i32 = 3;

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    pub static kCFAllocatorDefault: CFAllocatorRef;
    pub static kCFBooleanTrue: CFBooleanRef;
    pub static kCFBooleanFalse: CFBooleanRef;
    pub static kCFRunLoopDefaultMode: CFStringRef;
    pub static kCFTypeArrayCallBacks: c_void;
    pub static kCFTypeDictionaryKeyCallBacks: c_void;
    pub static kCFTypeDictionaryValueCallBacks: c_void;

    pub fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
    pub fn CFRelease(cf: CFTypeRef);
    pub fn CFGetTypeID(cf: CFTypeRef) -> CFTypeID;
    pub fn CFEqual(a: CFTypeRef, b: CFTypeRef) -> Boolean;
    pub fn CFHash(cf: CFTypeRef) -> CFHashCode;
    pub fn CFStringGetTypeID() -> CFTypeID;
    pub fn CFNumberGetTypeID() -> CFTypeID;
    pub fn CFBooleanGetTypeID() -> CFTypeID;
    pub fn CFArrayGetTypeID() -> CFTypeID;
    pub fn CFDictionaryGetTypeID() -> CFTypeID;
    pub fn CFURLGetTypeID() -> CFTypeID;
    pub fn CFAttributedStringGetTypeID() -> CFTypeID;
    pub fn CFStringCreateWithBytes(alloc: CFAllocatorRef, bytes: *const u8, len: CFIndex, encoding: u32, external: Boolean) -> CFStringRef;
    pub fn CFStringGetLength(s: CFStringRef) -> CFIndex;
    pub fn CFStringGetCString(s: CFStringRef, buf: *mut i8, size: CFIndex, encoding: u32) -> Boolean;
    pub fn CFStringGetCStringPtr(s: CFStringRef, encoding: u32) -> *const i8;
    pub fn CFStringGetMaximumSizeForEncoding(len: CFIndex, encoding: u32) -> CFIndex;
    pub fn CFAttributedStringGetString(s: CFAttributedStringRef) -> CFStringRef;
    pub fn CFAttributedStringCreate(alloc: CFAllocatorRef, s: CFStringRef, attrs: CFDictionaryRef) -> CFAttributedStringRef;
    pub fn CFURLGetString(url: CFTypeRef) -> CFStringRef;
    pub fn CFArrayCreate(alloc: CFAllocatorRef, values: *const CFTypeRef, n: CFIndex, callbacks: *const c_void) -> CFArrayRef;
    pub fn CFArrayGetCount(a: CFArrayRef) -> CFIndex;
    pub fn CFArrayGetValueAtIndex(a: CFArrayRef, i: CFIndex) -> CFTypeRef;
    pub fn CFDictionaryCreate(
        alloc: CFAllocatorRef,
        keys: *const CFTypeRef,
        values: *const CFTypeRef,
        n: CFIndex,
        key_cb: *const c_void,
        value_cb: *const c_void,
    ) -> CFDictionaryRef;
    pub fn CFDictionaryGetValue(d: CFDictionaryRef, key: CFTypeRef) -> CFTypeRef;
    pub fn CFNumberCreate(alloc: CFAllocatorRef, kind: i32, value: *const c_void) -> CFNumberRef;
    pub fn CFNumberGetValue(n: CFNumberRef, kind: i32, value: *mut c_void) -> Boolean;
    pub fn CFBooleanGetValue(b: CFBooleanRef) -> Boolean;
    pub fn CFDataCreateMutable(alloc: CFAllocatorRef, capacity: CFIndex) -> CFMutableDataRef;
    pub fn CFDataCreate(alloc: CFAllocatorRef, bytes: *const u8, len: CFIndex) -> CFDataRef;
    pub fn CFDataGetLength(d: CFDataRef) -> CFIndex;
    pub fn CFDataGetBytePtr(d: CFDataRef) -> *const u8;
    pub fn CFRunLoopGetCurrent() -> CFRunLoopRef;
    pub fn CFRunLoopGetMain() -> CFRunLoopRef;
    pub fn CFRunLoopRun();
    pub fn CFRunLoopStop(rl: CFRunLoopRef);
    pub fn CFRunLoopRunInMode(mode: CFStringRef, seconds: f64, return_after_source: Boolean) -> i32;
    pub fn CFRunLoopAddSource(rl: CFRunLoopRef, source: CFRunLoopSourceRef, mode: CFStringRef);
    pub fn CFRunLoopRemoveSource(rl: CFRunLoopRef, source: CFRunLoopSourceRef, mode: CFStringRef);
    pub fn CFMachPortCreateRunLoopSource(alloc: CFAllocatorRef, port: CFMachPortRef, order: CFIndex) -> CFRunLoopSourceRef;
    pub fn CFMachPortInvalidate(port: CFMachPortRef);
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    pub static kAXTrustedCheckOptionPrompt: CFStringRef;
    pub fn AXIsProcessTrusted() -> Boolean;
    pub fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> Boolean;
    pub fn AXUIElementGetTypeID() -> CFTypeID;
    pub fn AXValueGetTypeID() -> CFTypeID;
    pub fn AXUIElementCreateSystemWide() -> AXUIElementRef;
    pub fn AXUIElementCreateApplication(pid: libc::pid_t) -> AXUIElementRef;
    pub fn AXUIElementCopyAttributeValue(el: AXUIElementRef, attr: CFStringRef, value: *mut CFTypeRef) -> AXError;
    pub fn AXUIElementCopyAttributeValues(el: AXUIElementRef, attr: CFStringRef, index: CFIndex, max: CFIndex, values: *mut CFArrayRef) -> AXError;
    pub fn AXUIElementGetAttributeValueCount(el: AXUIElementRef, attr: CFStringRef, count: *mut CFIndex) -> AXError;
    pub fn AXUIElementCopyMultipleAttributeValues(el: AXUIElementRef, attrs: CFArrayRef, options: u32, values: *mut CFArrayRef) -> AXError;
    pub fn AXUIElementCopyAttributeNames(el: AXUIElementRef, names: *mut CFArrayRef) -> AXError;
    pub fn AXUIElementIsAttributeSettable(el: AXUIElementRef, attr: CFStringRef, settable: *mut Boolean) -> AXError;
    pub fn AXUIElementSetAttributeValue(el: AXUIElementRef, attr: CFStringRef, value: CFTypeRef) -> AXError;
    pub fn AXUIElementCopyActionNames(el: AXUIElementRef, names: *mut CFArrayRef) -> AXError;
    pub fn AXUIElementPerformAction(el: AXUIElementRef, action: CFStringRef) -> AXError;
    pub fn AXUIElementCopyElementAtPosition(app: AXUIElementRef, x: f32, y: f32, el: *mut AXUIElementRef) -> AXError;
    pub fn AXUIElementGetPid(el: AXUIElementRef, pid: *mut libc::pid_t) -> AXError;
    pub fn AXUIElementSetMessagingTimeout(el: AXUIElementRef, seconds: f32) -> AXError;
    pub fn AXValueCreate(kind: u32, value: *const c_void) -> AXValueRef;
    pub fn AXValueGetType(v: AXValueRef) -> u32;
    pub fn AXValueGetValue(v: AXValueRef, kind: u32, out: *mut c_void) -> Boolean;
    pub fn AXObserverCreate(pid: libc::pid_t, cb: AXObserverCallback, out: *mut AXObserverRef) -> AXError;
    pub fn AXObserverAddNotification(obs: AXObserverRef, el: AXUIElementRef, note: CFStringRef, refcon: *mut c_void) -> AXError;
    pub fn AXObserverRemoveNotification(obs: AXObserverRef, el: AXUIElementRef, note: CFStringRef) -> AXError;
    pub fn AXObserverGetRunLoopSource(obs: AXObserverRef) -> CFRunLoopSourceRef;
    /// Private but long-standing: the CGWindowID behind an AXWindow element.
    pub fn _AXUIElementGetWindow(el: AXUIElementRef, out: *mut CGWindowID) -> AXError;
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    pub static kCGWindowNumber: CFStringRef;
    pub static kCGWindowOwnerPID: CFStringRef;
    pub static kCGWindowOwnerName: CFStringRef;
    pub static kCGWindowName: CFStringRef;
    pub static kCGWindowBounds: CFStringRef;
    pub static kCGWindowLayer: CFStringRef;
    pub static kCGWindowIsOnscreen: CFStringRef;
    pub static kCGWindowAlpha: CFStringRef;

    pub fn CGEventSourceCreate(state: i32) -> CGEventSourceRef;
    pub fn CGEventSourceSetUserData(source: CGEventSourceRef, data: i64);
    pub fn CGEventSourceSecondsSinceLastEventType(state: i32, kind: u32) -> f64;
    pub fn CGEventCreate(source: CGEventSourceRef) -> CGEventRef;
    pub fn CGEventCreateCopy(ev: CGEventRef) -> CGEventRef;
    pub fn CGEventCreateKeyboardEvent(source: CGEventSourceRef, key: u16, down: bool) -> CGEventRef;
    pub fn CGEventCreateMouseEvent(source: CGEventSourceRef, kind: u32, at: CGPoint, button: u32) -> CGEventRef;
    pub fn CGEventCreateScrollWheelEvent2(source: CGEventSourceRef, units: u32, count: u32, w1: i32, w2: i32, w3: i32) -> CGEventRef;
    pub fn CGEventGetLocation(ev: CGEventRef) -> CGPoint;
    pub fn CGEventSetLocation(ev: CGEventRef, at: CGPoint);
    pub fn CGEventGetType(ev: CGEventRef) -> u32;
    pub fn CGEventSetType(ev: CGEventRef, kind: u32);
    pub fn CGEventGetFlags(ev: CGEventRef) -> u64;
    pub fn CGEventSetFlags(ev: CGEventRef, flags: u64);
    pub fn CGEventSetIntegerValueField(ev: CGEventRef, field: u32, value: i64);
    pub fn CGEventGetIntegerValueField(ev: CGEventRef, field: u32) -> i64;
    pub fn CGEventKeyboardSetUnicodeString(ev: CGEventRef, len: usize, chars: *const u16);
    pub fn CGEventPost(tap: u32, ev: CGEventRef);
    pub fn CGEventPostToPid(pid: libc::pid_t, ev: CGEventRef);
    pub fn CGEventTapCreate(tap: u32, place: u32, options: u32, mask: u64, cb: CGEventTapCallBack, info: *mut c_void) -> CFMachPortRef;
    pub fn CGEventTapEnable(tap: CFMachPortRef, enable: bool);
    pub fn CGWarpMouseCursorPosition(at: CGPoint) -> i32;
    pub fn CGAssociateMouseAndMouseCursorPosition(connected: u32) -> i32;
    pub fn CGWindowListCopyWindowInfo(option: u32, relative: CGWindowID) -> CFArrayRef;
    pub fn CGPreflightScreenCaptureAccess() -> bool;
    pub fn CGRequestScreenCaptureAccess() -> bool;
    pub fn CGPreflightListenEventAccess() -> bool;
    pub fn CGRequestListenEventAccess() -> bool;
    pub fn CGPreflightPostEventAccess() -> bool;
    pub fn CGRequestPostEventAccess() -> bool;
    pub fn CGMainDisplayID() -> u32;
    pub fn CGDisplayBounds(display: u32) -> CGRect;
    pub fn CGRectMakeWithDictionaryRepresentation(dict: CFDictionaryRef, rect: *mut CGRect) -> bool;

    pub fn CGImageGetWidth(img: CGImageRef) -> usize;
    pub fn CGImageGetHeight(img: CGImageRef) -> usize;
    pub fn CGImageCreateWithImageInRect(img: CGImageRef, rect: CGRect) -> CGImageRef;
    pub fn CGColorSpaceCreateDeviceRGB() -> CGColorSpaceRef;
    pub fn CGBitmapContextCreate(data: *mut c_void, w: usize, h: usize, bpc: usize, bpr: usize, space: CGColorSpaceRef, info: u32) -> CGContextRef;
    pub fn CGBitmapContextCreateImage(ctx: CGContextRef) -> CGImageRef;
    pub fn CGBitmapContextGetData(ctx: CGContextRef) -> *mut c_void;
    pub fn CGContextDrawImage(ctx: CGContextRef, rect: CGRect, img: CGImageRef);
    pub fn CGContextSetInterpolationQuality(ctx: CGContextRef, q: i32);
    pub fn CGContextSetRGBStrokeColor(ctx: CGContextRef, r: CGFloat, g: CGFloat, b: CGFloat, a: CGFloat);
    pub fn CGContextSetRGBFillColor(ctx: CGContextRef, r: CGFloat, g: CGFloat, b: CGFloat, a: CGFloat);
    pub fn CGContextStrokeRectWithWidth(ctx: CGContextRef, rect: CGRect, width: CGFloat);
    pub fn CGContextFillRect(ctx: CGContextRef, rect: CGRect);
    pub fn CGContextSetTextPosition(ctx: CGContextRef, x: CGFloat, y: CGFloat);
    pub fn CGColorCreateGenericRGB(r: CGFloat, g: CGFloat, b: CGFloat, a: CGFloat) -> CGColorRef;
}

#[link(name = "ImageIO", kind = "framework")]
extern "C" {
    pub static kCGImageDestinationLossyCompressionQuality: CFStringRef;
    pub fn CGImageDestinationCreateWithData(data: CFMutableDataRef, kind: CFStringRef, count: usize, options: CFDictionaryRef) -> CGImageDestinationRef;
    pub fn CGImageDestinationAddImage(dest: CGImageDestinationRef, img: CGImageRef, props: CFDictionaryRef);
    pub fn CGImageDestinationFinalize(dest: CGImageDestinationRef) -> bool;
}

#[link(name = "CoreText", kind = "framework")]
extern "C" {
    pub static kCTFontAttributeName: CFStringRef;
    pub static kCTForegroundColorAttributeName: CFStringRef;
    pub fn CTFontCreateWithName(name: CFStringRef, size: CGFloat, matrix: *const c_void) -> CTFontRef;
    pub fn CTLineCreateWithAttributedString(s: CFAttributedStringRef) -> CTLineRef;
    pub fn CTLineDraw(line: CTLineRef, ctx: CGContextRef);
    pub fn CTLineGetTypographicBounds(line: CTLineRef, ascent: *mut CGFloat, descent: *mut CGFloat, leading: *mut CGFloat) -> f64;
}

extern "C" {
    /// libSystem (private but stable, used by Chromium and terminals): the spawned process
    /// becomes responsible for itself, so TCC asks about it rather than its parent.
    pub fn responsibility_spawnattrs_setdisclaim(attrs: *mut libc::posix_spawnattr_t, disclaim: libc::c_int) -> libc::c_int;
}
