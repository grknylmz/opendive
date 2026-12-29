//! Accessibility (AX) elements: attribute reads (batched), writes, actions and change observers.
#![allow(non_upper_case_globals)]

use std::collections::HashMap;
use std::ffi::c_void;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

use crate::cf::*;
use crate::ffi::*;

/// One accessibility element (retained).
#[derive(Clone)]
pub struct El(pub Cf);

impl PartialEq for El {
    fn eq(&self, o: &El) -> bool {
        unsafe { CFEqual(self.0.as_ptr(), o.0.as_ptr()) != 0 }
    }
}
impl Eq for El {}
impl Hash for El {
    fn hash<H: Hasher>(&self, h: &mut H) {
        unsafe { CFHash(self.0.as_ptr()) }.hash(h)
    }
}

/// A value read from an element attribute.
#[derive(Debug, Clone, PartialEq)]
pub enum AxVal {
    Str(String),
    Num(f64),
    Bool(bool),
    Point(CGPoint),
    Size(CGSize),
    Rect(CGRect),
    Range(CFRange),
    El(ElHandle),
    List(usize),
    Other,
}

/// Elements inside values are kept out of `AxVal`'s PartialEq; see [`El`].
#[derive(Clone)]
pub struct ElHandle(pub El);
impl std::fmt::Debug for ElHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "<element>")
    }
}
impl PartialEq for ElHandle {
    fn eq(&self, o: &ElHandle) -> bool {
        self.0 == o.0
    }
}

impl PartialEq for CFRange {
    fn eq(&self, o: &CFRange) -> bool {
        self.location == o.location && self.length == o.length
    }
}

pub fn ax_error_name(e: AXError) -> &'static str {
    match e {
        kAXErrorSuccess => "ok",
        kAXErrorFailure => "the app reported a failure",
        kAXErrorIllegalArgument => "illegal argument",
        kAXErrorInvalidUIElement => "the element no longer exists",
        kAXErrorCannotComplete => "the app did not respond",
        kAXErrorAttributeUnsupported => "attribute not supported",
        kAXErrorActionUnsupported => "action not supported",
        kAXErrorNotImplemented => "not implemented by the app",
        kAXErrorAPIDisabled => "Accessibility permission is not granted to OpenDive Core",
        kAXErrorNoValue => "no value",
        _ => "accessibility error",
    }
}

thread_local! {
    static ATTR_CACHE: std::cell::RefCell<HashMap<&'static str, Cf>> = Default::default();
}

/// Interned CFString for an attribute / action / notification name.
pub fn name(s: &'static str) -> CFStringRef {
    ATTR_CACHE.with(|c| {
        let mut c = c.borrow_mut();
        c.entry(s).or_insert_with(|| cfstr(s)).as_ptr()
    })
}

/// Converts an attribute value (+0) to an [`AxVal`].
pub fn convert(p: CFTypeRef) -> AxVal {
    if p.is_null() {
        return AxVal::Other;
    }
    unsafe {
        let t = CFGetTypeID(p);
        if t == CFStringGetTypeID() || t == CFAttributedStringGetTypeID() || t == CFURLGetTypeID() {
            return AxVal::Str(string_of(p).unwrap_or_default());
        }
        if t == CFBooleanGetTypeID() {
            return AxVal::Bool(CFBooleanGetValue(p) != 0);
        }
        if t == CFNumberGetTypeID() {
            return AxVal::Num(number_of(p).unwrap_or(0.0));
        }
        if t == AXUIElementGetTypeID() {
            return AxVal::El(ElHandle(El(Cf::retained(p).unwrap())));
        }
        if t == CFArrayGetTypeID() {
            return AxVal::List(CFArrayGetCount(p) as usize);
        }
        if t == AXValueGetTypeID() {
            match AXValueGetType(p) {
                kAXValueTypeCGPoint => {
                    let mut v = CGPoint::default();
                    AXValueGetValue(p, kAXValueTypeCGPoint, &mut v as *mut _ as *mut c_void);
                    return AxVal::Point(v);
                }
                kAXValueTypeCGSize => {
                    let mut v = CGSize::default();
                    AXValueGetValue(p, kAXValueTypeCGSize, &mut v as *mut _ as *mut c_void);
                    return AxVal::Size(v);
                }
                kAXValueTypeCGRect => {
                    let mut v = CGRect::default();
                    AXValueGetValue(p, kAXValueTypeCGRect, &mut v as *mut _ as *mut c_void);
                    return AxVal::Rect(v);
                }
                kAXValueTypeCFRange => {
                    let mut v = CFRange::default();
                    AXValueGetValue(p, kAXValueTypeCFRange, &mut v as *mut _ as *mut c_void);
                    return AxVal::Range(v);
                }
                _ => return AxVal::Other,
            }
        }
    }
    AxVal::Other
}

/// Whether a value from `AXUIElementCopyMultipleAttributeValues` is an error marker.
fn is_error_value(p: CFTypeRef) -> bool {
    unsafe { !p.is_null() && CFGetTypeID(p) == AXValueGetTypeID() && AXValueGetType(p) == kAXValueTypeAXError }
}

impl AxVal {
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            AxVal::Bool(b) => Some(*b),
            AxVal::Num(n) => Some(*n != 0.0),
            _ => None,
        }
    }
    pub fn as_num(&self) -> Option<f64> {
        match self {
            AxVal::Num(n) => Some(*n),
            AxVal::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
            _ => None,
        }
    }
    /// Human-readable value for snapshots.
    pub fn display(&self) -> Option<String> {
        match self {
            AxVal::Str(s) => Some(s.clone()),
            AxVal::Num(n) => Some(if n.fract() == 0.0 && n.abs() < 1e15 { format!("{}", *n as i64) } else { format!("{n:.3}") }),
            AxVal::Bool(b) => Some(if *b { "1".into() } else { "0".into() }),
            _ => None,
        }
    }
}

impl El {
    pub fn app(pid: i32) -> El {
        El(Cf::owned(unsafe { AXUIElementCreateApplication(pid) }).expect("application element"))
    }

    pub fn ptr(&self) -> AXUIElementRef {
        self.0.as_ptr()
    }

    /// Raw attribute read (+1 result).
    pub fn raw(&self, attr: &'static str) -> Result<Cf, AXError> {
        let mut out: CFTypeRef = std::ptr::null();
        let e = unsafe { AXUIElementCopyAttributeValue(self.ptr(), name(attr), &mut out) };
        if e != kAXErrorSuccess {
            return Err(e);
        }
        Cf::owned(out).ok_or(kAXErrorNoValue)
    }

    pub fn get(&self, attr: &'static str) -> Result<AxVal, AXError> {
        self.raw(attr).map(|v| convert(v.as_ptr()))
    }

    pub fn string(&self, attr: &'static str) -> Option<String> {
        self.raw(attr).ok().and_then(|v| string_of(v.as_ptr()))
    }

    pub fn bool(&self, attr: &'static str) -> Option<bool> {
        self.get(attr).ok().and_then(|v| v.as_bool())
    }

    pub fn element(&self, attr: &'static str) -> Option<El> {
        match self.get(attr).ok()? {
            AxVal::El(h) => Some(h.0),
            _ => None,
        }
    }

    pub fn elements(&self, attr: &'static str) -> Vec<El> {
        match self.raw(attr) {
            Ok(v) => array_items(v.as_ptr()).into_iter().filter(|c| c.type_id() == unsafe { AXUIElementGetTypeID() }).map(El).collect(),
            Err(_) => Vec::new(),
        }
    }

    /// An app's windows on the Space being shown (`AXWindows`).
    pub fn windows(&self) -> Vec<El> {
        self.ax_windows()
    }

    /// An app's windows including those on other Spaces: `AXWindows` lists only the Space being
    /// shown (the user may be in a full-screen app elsewhere), so windows the window server knows
    /// but `AXWindows` lacks are reached through their accessibility tokens. Slower: use it when
    /// `windows` does not have what is needed.
    pub fn windows_all_spaces(&self) -> Vec<El> {
        let Some(pid) = self.pid() else { return self.ax_windows() };
        let mut list = self.ax_windows();
        let known: Vec<u32> = list.iter().filter_map(|w| w.window_id()).collect();
        let missing: Vec<u32> = crate::apps::window_list(false)
            .into_iter()
            .filter(|w| w.pid == pid && w.layer == 0 && w.frame[2] >= 50.0 && w.frame[3] >= 50.0 && !known.contains(&w.id))
            .map(|w| w.id)
            .collect();
        if !missing.is_empty() {
            list.extend(windows_by_token(pid, &missing));
        }
        list
    }

    /// `AXWindows`; an app busy for a moment can fail the read (an error, not "no windows"), so
    /// it is asked again a few times.
    fn ax_windows(&self) -> Vec<El> {
        for attempt in 0..4 {
            match self.raw("AXWindows") {
                Ok(v) => {
                    let list: Vec<El> = array_items(v.as_ptr()).into_iter().filter(|c| c.type_id() == unsafe { AXUIElementGetTypeID() }).map(El).collect();
                    if !list.is_empty() || attempt == 3 {
                        return list;
                    }
                }
                Err(kAXErrorAPIDisabled) => return Vec::new(),
                Err(_) if attempt == 3 => return Vec::new(),
                Err(_) => {}
            }
            std::thread::sleep(std::time::Duration::from_millis(120));
        }
        Vec::new()
    }

    pub fn pid(&self) -> Option<i32> {
        let mut pid = 0;
        (unsafe { AXUIElementGetPid(self.ptr(), &mut pid) } == kAXErrorSuccess).then_some(pid)
    }

    pub fn count(&self, attr: &'static str) -> Option<usize> {
        let mut n: CFIndex = 0;
        (unsafe { AXUIElementGetAttributeValueCount(self.ptr(), name(attr), &mut n) } == kAXErrorSuccess).then_some(n.max(0) as usize)
    }

    /// Several attributes in one round trip; missing ones are `None`. Children (if asked for) come
    /// back as elements in the second value.
    pub fn many(&self, attrs: &[&'static str]) -> Result<(Vec<Option<AxVal>>, Vec<El>), AXError> {
        let names: Vec<CFTypeRef> = attrs.iter().map(|a| name(a)).collect();
        let arr = make_array(&names);
        let mut out: CFArrayRef = std::ptr::null();
        let e = unsafe { AXUIElementCopyMultipleAttributeValues(self.ptr(), arr.as_ptr(), 0, &mut out) };
        if e != kAXErrorSuccess {
            return Err(e);
        }
        let Some(values) = Cf::owned(out) else { return Err(kAXErrorNoValue) };
        let items = unsafe { CFArrayGetCount(values.as_ptr()) } as usize;
        let mut vals = Vec::with_capacity(attrs.len());
        let mut children = Vec::new();
        for (i, a) in attrs.iter().enumerate() {
            if i >= items {
                vals.push(None);
                continue;
            }
            let p = unsafe { CFArrayGetValueAtIndex(values.as_ptr(), i as CFIndex) };
            if p.is_null() || is_error_value(p) {
                vals.push(None);
                continue;
            }
            if (*a == "AXChildren" || *a == "AXVisibleChildren" || *a == "AXVisibleRows" || *a == "AXRows") && is_array(p) {
                children = array_items(p).into_iter().filter(|c| c.type_id() == unsafe { AXUIElementGetTypeID() }).map(El).collect();
                vals.push(Some(AxVal::List(children.len())));
                continue;
            }
            vals.push(Some(convert(p)));
        }
        Ok((vals, children))
    }

    pub fn settable(&self, attr: &'static str) -> bool {
        let mut b: Boolean = 0;
        (unsafe { AXUIElementIsAttributeSettable(self.ptr(), name(attr), &mut b) } == kAXErrorSuccess) && b != 0
    }

    pub fn set_raw(&self, attr: &'static str, value: CFTypeRef) -> Result<(), AXError> {
        let e = unsafe { AXUIElementSetAttributeValue(self.ptr(), name(attr), value) };
        if e == kAXErrorSuccess {
            Ok(())
        } else {
            Err(e)
        }
    }

    pub fn set_str(&self, attr: &'static str, s: &str) -> Result<(), AXError> {
        let v = cfstr(s);
        self.set_raw(attr, v.as_ptr())
    }

    pub fn set_bool(&self, attr: &'static str, b: bool) -> Result<(), AXError> {
        self.set_raw(attr, cf_bool(b))
    }

    pub fn set_num(&self, attr: &'static str, n: f64) -> Result<(), AXError> {
        let v = cf_f64(n);
        self.set_raw(attr, v.as_ptr())
    }

    pub fn set_range(&self, attr: &'static str, r: CFRange) -> Result<(), AXError> {
        let v = Cf::owned(unsafe { AXValueCreate(kAXValueTypeCFRange, &r as *const CFRange as *const c_void) }).ok_or(kAXErrorFailure)?;
        self.set_raw(attr, v.as_ptr())
    }

    pub fn set_point(&self, attr: &'static str, p: CGPoint) -> Result<(), AXError> {
        let v = Cf::owned(unsafe { AXValueCreate(kAXValueTypeCGPoint, &p as *const CGPoint as *const c_void) }).ok_or(kAXErrorFailure)?;
        self.set_raw(attr, v.as_ptr())
    }

    pub fn set_size(&self, attr: &'static str, s: CGSize) -> Result<(), AXError> {
        let v = Cf::owned(unsafe { AXValueCreate(kAXValueTypeCGSize, &s as *const CGSize as *const c_void) }).ok_or(kAXErrorFailure)?;
        self.set_raw(attr, v.as_ptr())
    }

    pub fn actions(&self) -> Vec<String> {
        let mut out: CFArrayRef = std::ptr::null();
        if unsafe { AXUIElementCopyActionNames(self.ptr(), &mut out) } != kAXErrorSuccess {
            return Vec::new();
        }
        let Some(arr) = Cf::owned(out) else { return Vec::new() };
        array_items(arr.as_ptr()).iter().filter_map(|c| string_of(c.as_ptr())).collect()
    }

    pub fn perform(&self, action: &'static str) -> Result<(), AXError> {
        let e = unsafe { AXUIElementPerformAction(self.ptr(), name(action)) };
        if e == kAXErrorSuccess {
            Ok(())
        } else {
            Err(e)
        }
    }

    pub fn attribute_names(&self) -> Vec<String> {
        let mut out: CFArrayRef = std::ptr::null();
        if unsafe { AXUIElementCopyAttributeNames(self.ptr(), &mut out) } != kAXErrorSuccess {
            return Vec::new();
        }
        let Some(arr) = Cf::owned(out) else { return Vec::new() };
        array_items(arr.as_ptr()).iter().filter_map(|c| string_of(c.as_ptr())).collect()
    }

    pub fn frame(&self) -> Option<CGRect> {
        let (vals, _) = self.many(&["AXPosition", "AXSize"]).ok()?;
        match (vals.first().cloned().flatten(), vals.get(1).cloned().flatten()) {
            (Some(AxVal::Point(p)), Some(AxVal::Size(s))) => Some(CGRect { origin: p, size: s }),
            _ => None,
        }
    }

    pub fn role(&self) -> Option<String> {
        self.string("AXRole")
    }

    pub fn window_id(&self) -> Option<u32> {
        let mut id: CGWindowID = 0;
        (unsafe { _AXUIElementGetWindow(self.ptr(), &mut id) } == kAXErrorSuccess && id != 0).then_some(id)
    }

    /// The element of this application at a screen point (app element only).
    pub fn element_at(&self, x: f64, y: f64) -> Option<El> {
        let mut out: AXUIElementRef = std::ptr::null();
        (unsafe { AXUIElementCopyElementAtPosition(self.ptr(), x as f32, y as f32, &mut out) } == kAXErrorSuccess)
            .then(|| Cf::owned(out).map(El))
            .flatten()
    }

    pub fn set_timeout(&self, secs: f32) {
        unsafe { AXUIElementSetMessagingTimeout(self.ptr(), secs) };
    }

    /// The window that contains this element.
    pub fn window(&self) -> Option<El> {
        self.element("AXWindow")
    }

    pub fn parent(&self) -> Option<El> {
        self.element("AXParent")
    }

    /// Still backed by a live UI object.
    pub fn alive(&self) -> bool {
        !matches!(self.get("AXRole"), Err(kAXErrorInvalidUIElement))
    }
}

/// Window elements by CGWindowID through accessibility remote tokens (pid, "coco", element id):
/// the way to reach windows on Spaces other than the one shown. Found ones are cached.
fn windows_by_token(pid: i32, wids: &[u32]) -> Vec<El> {
    type Create = unsafe extern "C" fn(CFDataRef) -> AXUIElementRef;
    static CACHE: std::sync::OnceLock<Mutex<HashMap<(i32, u32), El>>> = std::sync::OnceLock::new();
    // Window ids with no window element (ordered-out panels), skipped for a while.
    static NONE: std::sync::OnceLock<Mutex<HashMap<(i32, u32), std::time::Instant>>> = std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let none = NONE.get_or_init(Default::default);
    let mut out = Vec::new();
    let mut wanted: Vec<u32> = Vec::new();
    {
        let mut c = cache.lock().unwrap();
        let n = none.lock().unwrap();
        for w in wids {
            if n.get(&(pid, *w)).map(|t| t.elapsed() < std::time::Duration::from_secs(120)).unwrap_or(false) {
                continue;
            }
            match c.get(&(pid, *w)) {
                Some(el) if el.alive() => out.push(el.clone()),
                _ => {
                    c.remove(&(pid, *w));
                    wanted.push(*w);
                }
            }
        }
    }
    if wanted.is_empty() {
        return out;
    }
    let sym = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"_AXUIElementCreateWithRemoteToken".as_ptr()) };
    if sym.is_null() {
        return out;
    }
    let create: Create = unsafe { std::mem::transmute(sym) };
    let t0 = std::time::Instant::now();
    for id in 0u64..8192 {
        if wanted.is_empty() || t0.elapsed() > std::time::Duration::from_millis(800) {
            break;
        }
        let mut tok = [0u8; 20];
        tok[0..4].copy_from_slice(&pid.to_ne_bytes());
        tok[8..12].copy_from_slice(&0x636f_636fu32.to_ne_bytes());
        tok[12..20].copy_from_slice(&id.to_ne_bytes());
        let data = unsafe { CFDataCreate(kCFAllocatorDefault, tok.as_ptr(), tok.len() as CFIndex) };
        if data.is_null() {
            continue;
        }
        let raw = unsafe { create(data) };
        unsafe { CFRelease(data) };
        let Some(c) = Cf::owned(raw) else { continue };
        let el = El(c);
        if el.role().as_deref() != Some("AXWindow") {
            continue;
        }
        if let Some(w) = el.window_id() {
            if let Some(i) = wanted.iter().position(|x| *x == w) {
                wanted.remove(i);
                cache.lock().unwrap().insert((pid, w), el.clone());
                out.push(el);
            }
        }
    }
    let mut n = none.lock().unwrap();
    for w in wanted {
        n.insert((pid, w), std::time::Instant::now());
    }
    out
}

pub fn trusted() -> bool {
    unsafe { AXIsProcessTrusted() != 0 }
}

pub fn trusted_prompt() -> bool {
    let key = unsafe { kAXTrustedCheckOptionPrompt };
    let dict = make_dict(&[(key, cf_bool(true))]);
    unsafe { AXIsProcessTrustedWithOptions(dict.as_ptr()) != 0 }
}

/// Notifications an [`Observer`] collected since the last drain.
#[derive(Default)]
pub struct Notes {
    pub count: u64,
    pub names: Vec<String>,
}

/// AX change notifications of one app, delivered on the run loop of the thread that created it.
pub struct Observer {
    obs: AXObserverRef,
    source: CFRunLoopSourceRef,
    runloop: CFRunLoopRef,
    pub notes: Arc<Mutex<Notes>>,
    _refcon: Box<Arc<Mutex<Notes>>>,
}

unsafe extern "C" fn observer_cb(_o: AXObserverRef, _el: AXUIElementRef, note: CFStringRef, refcon: *mut c_void) {
    if refcon.is_null() {
        return;
    }
    let notes = &*(refcon as *const Arc<Mutex<Notes>>);
    if let Ok(mut n) = notes.lock() {
        n.count += 1;
        if n.names.len() < 64 {
            n.names.push(cfstring_to_string(note));
        }
    }
}

pub const WATCHED: [&str; 9] = [
    "AXValueChanged",
    "AXUIElementDestroyed",
    "AXCreated",
    "AXFocusedUIElementChanged",
    "AXWindowCreated",
    "AXTitleChanged",
    "AXSelectedChildrenChanged",
    "AXSelectedRowsChanged",
    "AXLayoutChanged",
];

impl Observer {
    pub fn new(pid: i32) -> Option<Observer> {
        let mut obs: AXObserverRef = std::ptr::null_mut();
        if unsafe { AXObserverCreate(pid, observer_cb, &mut obs) } != kAXErrorSuccess || obs.is_null() {
            return None;
        }
        let notes = Arc::new(Mutex::new(Notes::default()));
        let refcon = Box::new(notes.clone());
        let app = El::app(pid);
        let rp = &*refcon as *const Arc<Mutex<Notes>> as *mut c_void;
        for n in WATCHED {
            unsafe { AXObserverAddNotification(obs, app.ptr(), name(n), rp) };
        }
        let source = unsafe { AXObserverGetRunLoopSource(obs) };
        let runloop = unsafe { CFRunLoopGetCurrent() };
        unsafe { CFRunLoopAddSource(runloop, source, kCFRunLoopDefaultMode) };
        Some(Observer { obs, source, runloop, notes, _refcon: refcon })
    }

    pub fn pending(&self) -> u64 {
        self.notes.lock().unwrap().count
    }
}

impl Drop for Observer {
    fn drop(&mut self) {
        unsafe {
            CFRunLoopRemoveSource(self.runloop, self.source, kCFRunLoopDefaultMode);
            CFRelease(self.obs as CFTypeRef);
        }
    }
}
