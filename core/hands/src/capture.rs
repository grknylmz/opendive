//! Window pixels: ScreenCaptureKit captures a single window even when it is covered or in the
//! background (the legacy window-list capture is the fallback), then images are scaled, cropped,
//! marked up and encoded with CoreGraphics / ImageIO.

use std::ffi::c_void;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::AllocAnyThread;
use objc2_foundation::NSError;
use objc2_screen_capture_kit::{SCContentFilter, SCScreenshotManager, SCShareableContent, SCStreamConfiguration, SCWindow};

use crate::cf::*;
use crate::ffi::*;

/// An owned CGImage.
pub struct Img(pub CGImageRef);
unsafe impl Send for Img {}

impl Img {
    pub fn width(&self) -> usize {
        unsafe { CGImageGetWidth(self.0) }
    }
    pub fn height(&self) -> usize {
        unsafe { CGImageGetHeight(self.0) }
    }
}

impl Drop for Img {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) }
        }
    }
}

fn shareable_content(wait: Duration) -> Result<Retained<SCShareableContent>, String> {
    let (tx, rx) = mpsc::channel::<Result<usize, String>>();
    let block = RcBlock::new(move |content: *mut SCShareableContent, error: *mut NSError| {
        if !content.is_null() {
            // Keep it alive past the handler; ownership moves to the receiver.
            let r = unsafe { Retained::retain(content) }.map(|r| Retained::into_raw(r) as usize);
            let _ = tx.send(r.ok_or_else(|| "no content".to_string()));
        } else {
            let msg = if error.is_null() { "unknown error".to_string() } else { unsafe { (*error).localizedDescription().to_string() } };
            let _ = tx.send(Err(msg));
        }
    });
    unsafe { SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(true, false, &block) };
    match rx.recv_timeout(wait) {
        Ok(Ok(p)) => Ok(unsafe { Retained::from_raw(p as *mut SCShareableContent) }.expect("content")),
        Ok(Err(e)) => Err(format!("screen capture unavailable: {e} (grant Screen Recording to OpenDive Core in System Settings → Privacy & Security)")),
        Err(_) => Err("screen capture did not answer".into()),
    }
}

/// Captures one window by its CGWindowID; `max_px` caps the long edge of the result.
///
/// The system's capture service sometimes stalls (busy Mac, another app capturing). A request must
/// not freeze with it: waiting is limited, and for a while after a stall it is not asked again.
pub fn capture_window(window_id: u32, max_px: usize, wait: Duration) -> Result<Img, String> {
    static STALLED: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
    if STALLED.lock().unwrap().is_some_and(|t| t.elapsed() < Duration::from_secs(5)) {
        return capture_legacy(window_id).map(|i| scale(&i, max_px)).ok_or("screen capture is not answering".into());
    }
    let r = capture_sck(window_id, max_px, wait);
    *STALLED.lock().unwrap() = r.as_ref().is_err_and(|e| e.contains("did not answer")).then(Instant::now);
    match r {
        Ok(img) => Ok(img),
        Err(e) => capture_legacy(window_id).map(|i| scale(&i, max_px)).ok_or(e),
    }
}

/// What to capture of a window, and how large.
pub fn source(window_id: u32, max_px: usize, wait: Duration) -> Result<(Retained<SCContentFilter>, Retained<SCStreamConfiguration>), String> {
    let content = shareable_content(wait)?;
    let windows = unsafe { content.windows() };
    let mut found: Option<Retained<SCWindow>> = None;
    for w in windows.iter() {
        if unsafe { w.windowID() } == window_id {
            found = Some(w);
            break;
        }
    }
    let win = found.ok_or_else(|| format!("window {window_id} is not capturable (closed or minimized)"))?;
    let frame = unsafe { win.frame() };
    let filter = unsafe { SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &win) };
    let scale_factor = {
        let info = unsafe { SCShareableContent::infoForFilter(&filter) };
        let s = unsafe { info.pointPixelScale() } as f64;
        if s > 0.0 {
            s
        } else {
            2.0
        }
    };
    let (mut w, mut h) = ((frame.size.width * scale_factor).round().max(1.0), (frame.size.height * scale_factor).round().max(1.0));
    let long = w.max(h);
    if max_px > 0 && long > max_px as f64 {
        let k = max_px as f64 / long;
        w = (w * k).round().max(1.0);
        h = (h * k).round().max(1.0);
    }
    let config = unsafe { SCStreamConfiguration::new() };
    unsafe {
        config.setWidth(w as usize);
        config.setHeight(h as usize);
        config.setShowsCursor(false);
        config.setIgnoreShadowsSingleWindow(true);
        config.setScalesToFit(true);
    }
    Ok((filter, config))
}

fn capture_sck(window_id: u32, max_px: usize, wait: Duration) -> Result<Img, String> {
    let (filter, config) = source(window_id, max_px, wait)?;
    let (tx, rx) = mpsc::channel::<Result<usize, String>>();
    let block = RcBlock::new(move |image: *mut objc2_core_graphics::CGImage, error: *mut NSError| {
        if !image.is_null() {
            unsafe { CFRetain(image as CFTypeRef) };
            let _ = tx.send(Ok(image as usize));
        } else {
            let msg = if error.is_null() { "unknown error".to_string() } else { unsafe { (*error).localizedDescription().to_string() } };
            let _ = tx.send(Err(msg));
        }
    });
    unsafe { SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(&filter, &config, Some(&block)) };
    match rx.recv_timeout(wait) {
        Ok(Ok(p)) => Ok(Img(p as CGImageRef)),
        Ok(Err(e)) => Err(format!("capture failed: {e}")),
        Err(_) => Err("screen capture did not answer".into()),
    }
}

/// `CGWindowListCreateImage`, looked up at run time (deprecated, may be absent).
fn capture_legacy(window_id: u32) -> Option<Img> {
    type F = unsafe extern "C" fn(CGRect, u32, u32, u32) -> CGImageRef;
    let sym = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"CGWindowListCreateImage".as_ptr()) };
    if sym.is_null() {
        return None;
    }
    let f: F = unsafe { std::mem::transmute(sym) };
    let null = CGRect::new(f64::INFINITY, f64::INFINITY, 0.0, 0.0);
    let img = unsafe { f(null, kCGWindowListOptionIncludingWindow, window_id, kCGWindowImageBoundsIgnoreFraming | kCGWindowImageBestResolution) };
    (!img.is_null()).then_some(Img(img))
}

fn bitmap(w: usize, h: usize) -> CGContextRef {
    unsafe {
        let space = CGColorSpaceCreateDeviceRGB();
        let ctx = CGBitmapContextCreate(std::ptr::null_mut(), w, h, 8, w * 4, space, kCGImageAlphaPremultipliedLast);
        CFRelease(space as CFTypeRef);
        ctx
    }
}

/// Downscales so the long edge is at most `max_px` (returns a copy when already small enough).
pub fn scale(img: &Img, max_px: usize) -> Img {
    let (w, h) = (img.width(), img.height());
    let long = w.max(h);
    let k = if max_px > 0 && long > max_px { max_px as f64 / long as f64 } else { 1.0 };
    let (nw, nh) = (((w as f64) * k).round().max(1.0) as usize, ((h as f64) * k).round().max(1.0) as usize);
    unsafe {
        let ctx = bitmap(nw, nh);
        CGContextSetInterpolationQuality(ctx, kCGInterpolationHigh);
        CGContextDrawImage(ctx, CGRect::new(0.0, 0.0, nw as f64, nh as f64), img.0);
        let out = CGBitmapContextCreateImage(ctx);
        CFRelease(ctx as CFTypeRef);
        Img(out)
    }
}

/// A crop in pixel coordinates (top-left origin).
pub fn crop(img: &Img, r: CGRect) -> Option<Img> {
    let p = unsafe { CGImageCreateWithImageInRect(img.0, r) };
    (!p.is_null()).then_some(Img(p))
}

/// One labelled box drawn over a capture (pixel coordinates, top-left origin).
pub struct Mark {
    pub rect: CGRect,
    pub label: String,
    /// 0 = accessibility element, 1 = text found by OCR.
    pub kind: u8,
}

/// Draws boxes with their ref labels ("set of marks"), so a vision model can answer with refs.
pub fn draw_marks(img: &Img, marks: &[Mark]) -> Img {
    let (w, h) = (img.width(), img.height());
    unsafe {
        let ctx = bitmap(w, h);
        CGContextDrawImage(ctx, CGRect::new(0.0, 0.0, w as f64, h as f64), img.0);
        let font_size = ((w.max(h) as f64) / 90.0).clamp(10.0, 18.0);
        let font_name = cfstr("Menlo-Bold");
        let font = CTFontCreateWithName(font_name.as_ptr(), font_size, std::ptr::null());
        let white = CGColorCreateGenericRGB(1.0, 1.0, 1.0, 1.0);
        for m in marks {
            let (r, g, b) = if m.kind == 0 { (0.95, 0.15, 0.55) } else { (0.10, 0.55, 0.95) };
            // Flip to CoreGraphics' bottom-left origin.
            let rect = CGRect::new(m.rect.origin.x, h as f64 - m.rect.origin.y - m.rect.size.height, m.rect.size.width, m.rect.size.height);
            CGContextSetRGBStrokeColor(ctx, r, g, b, 0.95);
            CGContextStrokeRectWithWidth(ctx, rect, 2.0);
            let text = cfstr(&m.label);
            let attrs = make_dict(&[(kCTFontAttributeName, font), (kCTForegroundColorAttributeName, white)]);
            let astr = CFAttributedStringCreate(kCFAllocatorDefault, text.as_ptr(), attrs.as_ptr());
            let line = CTLineCreateWithAttributedString(astr);
            let mut ascent = 0.0;
            let mut descent = 0.0;
            let tw = CTLineGetTypographicBounds(line, &mut ascent, &mut descent, std::ptr::null_mut());
            let pad = 2.0;
            let tag_h = ascent + descent + pad * 2.0;
            let tag_y = (rect.origin.y + rect.size.height).min(h as f64 - tag_h);
            CGContextSetRGBFillColor(ctx, r, g, b, 0.92);
            CGContextFillRect(ctx, CGRect::new(rect.origin.x, tag_y, tw + pad * 2.0, tag_h));
            CGContextSetTextPosition(ctx, rect.origin.x + pad, tag_y + pad + descent);
            CTLineDraw(line, ctx);
            CFRelease(line);
            CFRelease(astr);
        }
        CFRelease(white);
        CFRelease(font);
        let out = CGBitmapContextCreateImage(ctx);
        CFRelease(ctx as CFTypeRef);
        Img(out)
    }
}

/// JPEG (quality 0..1) or PNG bytes.
pub fn encode(img: &Img, jpeg: bool, quality: f64) -> Option<Vec<u8>> {
    unsafe {
        let data = CFDataCreateMutable(kCFAllocatorDefault, 0);
        let kind = cfstr(if jpeg { "public.jpeg" } else { "public.png" });
        let dest = CGImageDestinationCreateWithData(data, kind.as_ptr(), 1, std::ptr::null());
        if dest.is_null() {
            CFRelease(data as CFTypeRef);
            return None;
        }
        let q = cf_f64(quality);
        let props = make_dict(&[(kCGImageDestinationLossyCompressionQuality, q.as_ptr())]);
        CGImageDestinationAddImage(dest, img.0, if jpeg { props.as_ptr() } else { std::ptr::null() });
        let ok = CGImageDestinationFinalize(dest);
        CFRelease(dest as CFTypeRef);
        let out = ok.then(|| std::slice::from_raw_parts(CFDataGetBytePtr(data), CFDataGetLength(data) as usize).to_vec());
        CFRelease(data as CFTypeRef);
        out
    }
}

/// RGBA pixels (for checks such as "is this capture blank").
pub fn pixels(img: &Img) -> (usize, usize, Vec<u8>) {
    let (w, h) = (img.width(), img.height());
    unsafe {
        let ctx = bitmap(w, h);
        CGContextDrawImage(ctx, CGRect::new(0.0, 0.0, w as f64, h as f64), img.0);
        let p = CGBitmapContextGetData(ctx) as *const u8;
        let v = std::slice::from_raw_parts(p, w * h * 4).to_vec();
        CFRelease(ctx as CFTypeRef);
        (w, h, v)
    }
}

/// Distinct colours on a coarse grid: 1 means a flat (likely blank) image.
pub fn color_variety(img: &Img) -> usize {
    let small = scale(img, 64);
    let (_, _, px) = pixels(&small);
    let mut set = std::collections::HashSet::new();
    for c in px.chunks(4) {
        set.insert((c[0] / 16, c[1] / 16, c[2] / 16));
    }
    set.len()
}

pub fn as_cg(img: &Img) -> &objc2_core_graphics::CGImage {
    unsafe { &*(img.0 as *const objc2_core_graphics::CGImage) }
}

#[allow(dead_code)]
fn _unused(_: *const c_void) {}
