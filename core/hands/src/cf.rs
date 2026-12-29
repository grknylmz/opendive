//! Owned CoreFoundation references and conversions to Rust values.

use std::ffi::c_void;

use crate::ffi::*;

/// An owned (+1) CoreFoundation reference, released on drop.
pub struct Cf(CFTypeRef);

unsafe impl Send for Cf {}

impl Cf {
    /// Takes ownership of a +1 reference (Create / Copy rule); `None` for null.
    pub fn owned(p: CFTypeRef) -> Option<Cf> {
        (!p.is_null()).then_some(Cf(p))
    }

    /// Retains a +0 reference (Get rule).
    pub fn retained(p: CFTypeRef) -> Option<Cf> {
        if p.is_null() {
            None
        } else {
            unsafe { CFRetain(p) };
            Some(Cf(p))
        }
    }

    pub fn as_ptr(&self) -> CFTypeRef {
        self.0
    }

    pub fn type_id(&self) -> CFTypeID {
        unsafe { CFGetTypeID(self.0) }
    }
}

impl Clone for Cf {
    fn clone(&self) -> Cf {
        unsafe { CFRetain(self.0) };
        Cf(self.0)
    }
}

impl Drop for Cf {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}

pub fn cfstr(s: &str) -> Cf {
    let p = unsafe { CFStringCreateWithBytes(kCFAllocatorDefault, s.as_ptr(), s.len() as CFIndex, kCFStringEncodingUTF8, 0) };
    Cf::owned(p).expect("CFStringCreateWithBytes")
}

/// A CFString (or attributed string / URL) as a Rust string.
pub fn string_of(p: CFTypeRef) -> Option<String> {
    if p.is_null() {
        return None;
    }
    unsafe {
        let t = CFGetTypeID(p);
        if t == CFStringGetTypeID() {
            return Some(cfstring_to_string(p));
        }
        if t == CFAttributedStringGetTypeID() {
            return Some(cfstring_to_string(CFAttributedStringGetString(p)));
        }
        if t == CFURLGetTypeID() {
            return Some(cfstring_to_string(CFURLGetString(p)));
        }
    }
    None
}

pub unsafe fn cfstring_to_string(s: CFStringRef) -> String {
    if s.is_null() {
        return String::new();
    }
    let ptr = CFStringGetCStringPtr(s, kCFStringEncodingUTF8);
    if !ptr.is_null() {
        return std::ffi::CStr::from_ptr(ptr).to_string_lossy().into_owned();
    }
    let len = CFStringGetLength(s);
    let max = CFStringGetMaximumSizeForEncoding(len, kCFStringEncodingUTF8) + 1;
    let mut buf = vec![0i8; max as usize];
    if CFStringGetCString(s, buf.as_mut_ptr(), max, kCFStringEncodingUTF8) != 0 {
        std::ffi::CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned()
    } else {
        String::new()
    }
}

pub fn number_of(p: CFTypeRef) -> Option<f64> {
    if p.is_null() {
        return None;
    }
    unsafe {
        let t = CFGetTypeID(p);
        if t == CFNumberGetTypeID() {
            let mut v = 0f64;
            if CFNumberGetValue(p, kCFNumberFloat64Type, &mut v as *mut f64 as *mut c_void) != 0 {
                return Some(v);
            }
            return None;
        }
        if t == CFBooleanGetTypeID() {
            return Some(if CFBooleanGetValue(p) != 0 { 1.0 } else { 0.0 });
        }
    }
    None
}

pub fn bool_of(p: CFTypeRef) -> Option<bool> {
    if p.is_null() {
        return None;
    }
    unsafe {
        let t = CFGetTypeID(p);
        if t == CFBooleanGetTypeID() {
            return Some(CFBooleanGetValue(p) != 0);
        }
        if t == CFNumberGetTypeID() {
            return number_of(p).map(|v| v != 0.0);
        }
    }
    None
}

pub fn cf_bool(b: bool) -> CFTypeRef {
    unsafe {
        if b {
            kCFBooleanTrue
        } else {
            kCFBooleanFalse
        }
    }
}

pub fn cf_f64(v: f64) -> Cf {
    Cf::owned(unsafe { CFNumberCreate(kCFAllocatorDefault, kCFNumberFloat64Type, &v as *const f64 as *const c_void) }).expect("CFNumberCreate")
}

pub fn is_array(p: CFTypeRef) -> bool {
    !p.is_null() && unsafe { CFGetTypeID(p) == CFArrayGetTypeID() }
}

/// Elements of a CFArray, retained.
pub fn array_items(p: CFTypeRef) -> Vec<Cf> {
    if !is_array(p) {
        return Vec::new();
    }
    unsafe {
        let n = CFArrayGetCount(p);
        (0..n).filter_map(|i| Cf::retained(CFArrayGetValueAtIndex(p, i))).collect()
    }
}

pub fn make_array(items: &[CFTypeRef]) -> Cf {
    Cf::owned(unsafe { CFArrayCreate(kCFAllocatorDefault, items.as_ptr(), items.len() as CFIndex, &kCFTypeArrayCallBacks as *const c_void) })
        .expect("CFArrayCreate")
}

pub fn make_dict(pairs: &[(CFTypeRef, CFTypeRef)]) -> Cf {
    let keys: Vec<CFTypeRef> = pairs.iter().map(|p| p.0).collect();
    let values: Vec<CFTypeRef> = pairs.iter().map(|p| p.1).collect();
    Cf::owned(unsafe {
        CFDictionaryCreate(
            kCFAllocatorDefault,
            keys.as_ptr(),
            values.as_ptr(),
            pairs.len() as CFIndex,
            &kCFTypeDictionaryKeyCallBacks as *const c_void,
            &kCFTypeDictionaryValueCallBacks as *const c_void,
        )
    })
    .expect("CFDictionaryCreate")
}

/// Value for `key` in a CFDictionary (+0, not retained).
pub fn dict_get(d: CFTypeRef, key: CFStringRef) -> CFTypeRef {
    if d.is_null() || unsafe { CFGetTypeID(d) != CFDictionaryGetTypeID() } {
        return std::ptr::null();
    }
    unsafe { CFDictionaryGetValue(d, key) }
}

/// Runs the current thread's run loop once for up to `secs` (returns early after a source fired).
pub fn pump_run_loop(secs: f64) -> bool {
    unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, secs, 1) == kCFRunLoopRunHandledSource }
}
