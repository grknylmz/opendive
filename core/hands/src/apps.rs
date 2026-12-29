//! Running applications (AppKit) and windows (CoreGraphics window list).

use std::process::Command;
use std::time::{Duration, Instant};

use objc2_app_kit::{NSApplicationActivationPolicy, NSRunningApplication, NSWorkspace};
use serde::Serialize;

use crate::ax::El;
use crate::cf::*;
use crate::ffi::*;

#[derive(Debug, Clone, Serialize)]
pub struct AppInfo {
    pub pid: i32,
    pub name: String,
    pub bundle: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub frontmost: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    #[serde(skip)]
    pub path: String,
}

fn info(app: &NSRunningApplication) -> AppInfo {
    AppInfo {
        pid: app.processIdentifier(),
        name: app.localizedName().map(|s| s.to_string()).unwrap_or_default(),
        bundle: app.bundleIdentifier().map(|s| s.to_string()).unwrap_or_default(),
        frontmost: app.isActive(),
        hidden: app.isHidden(),
        path: app.bundleURL().and_then(|u| u.path()).map(|p| p.to_string()).unwrap_or_default(),
    }
}

/// Apps with a user interface (regular activation policy), excluding this helper.
pub fn running() -> Vec<AppInfo> {
    on_main(running_here)
}

fn running_here() -> Vec<AppInfo> {
    let me = std::process::id() as i32;
    let ws = NSWorkspace::sharedWorkspace();
    let front = frontmost_pid();
    let mut out: Vec<AppInfo> = ws
        .runningApplications()
        .iter()
        .filter(|a| a.activationPolicy() == NSApplicationActivationPolicy::Regular && a.processIdentifier() != me && !a.isTerminated())
        .map(|a| {
            let mut i = info(&a);
            i.frontmost = Some(i.pid) == front;
            i
        })
        .collect();
    out.sort_by(|a, b| b.frontmost.cmp(&a.frontmost).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    out
}

pub fn by_pid(pid: i32) -> Option<AppInfo> {
    on_main(|| NSRunningApplication::runningApplicationWithProcessIdentifier(pid).filter(|a| !a.isTerminated()).map(|a| info(&a)))
}

extern "C" {
    static _dispatch_main_q: std::ffi::c_void;
    fn dispatch_sync_f(queue: *const std::ffi::c_void, ctx: *mut std::ffi::c_void, work: extern "C" fn(*mut std::ffi::c_void));
    fn pthread_main_np() -> i32;
}

/// Runs `f` on the main thread and returns its result. AppKit refreshes its view of running and
/// active apps only for main-thread reads (the helper's main thread runs its run loop).
pub fn on_main<T, F: FnOnce() -> T>(f: F) -> T {
    struct Ctx<F, T> {
        f: Option<F>,
        out: Option<T>,
    }
    extern "C" fn tramp<F: FnOnce() -> T, T>(ctx: *mut std::ffi::c_void) {
        let c = unsafe { &mut *(ctx as *mut Ctx<F, T>) };
        c.out = Some((c.f.take().expect("called once"))());
    }
    if unsafe { pthread_main_np() } != 0 {
        return f();
    }
    let mut c = Ctx { f: Some(f), out: None };
    unsafe { dispatch_sync_f(&_dispatch_main_q, &mut c as *mut Ctx<F, T> as *mut std::ffi::c_void, tramp::<F, T>) };
    c.out.expect("main thread ran it")
}

/// The app in front.
pub fn frontmost_pid() -> Option<i32> {
    on_main(|| NSWorkspace::sharedWorkspace().frontmostApplication().map(|a| a.processIdentifier()))
}

/// Splits "Name (inner)" into ("Name", "inner").
pub fn split_label(q: &str) -> Option<(&str, &str)> {
    let (name, inner) = q.strip_suffix(')')?.rsplit_once(" (")?;
    let (name, inner) = (name.trim(), inner.trim());
    (!name.is_empty() && !inner.is_empty()).then_some((name, inner))
}

/// Finds a running app by name, bundle id or pid (case-insensitive; a unique prefix or substring
/// of the name also matches).
pub fn find(query: &str) -> Option<AppInfo> {
    let q = query.trim();
    // "Name (bundle.id)", as attached apps are listed: the bundle id first, then the name.
    if let Some((name, inner)) = split_label(q) {
        return find(inner).or_else(|| find(name));
    }
    if let Ok(pid) = q.parse::<i32>() {
        return running().into_iter().find(|a| a.pid == pid).or_else(|| by_pid(pid));
    }
    // Live processes only, newest first (a relaunched app beats its exiting predecessor).
    let mut apps: Vec<AppInfo> = running().into_iter().filter(|a| unsafe { libc::kill(a.pid, 0) } == 0).collect();
    apps.sort_by(|a, b| b.pid.cmp(&a.pid));
    let ql = q.to_lowercase().trim_end_matches(".app").to_string();
    if let Some(a) = apps.iter().find(|a| a.bundle.eq_ignore_ascii_case(q) || a.name.to_lowercase() == ql) {
        return Some(a.clone());
    }
    let prefix: Vec<&AppInfo> = apps.iter().filter(|a| a.name.to_lowercase().starts_with(&ql)).collect();
    if prefix.len() == 1 {
        return Some(prefix[0].clone());
    }
    let sub: Vec<&AppInfo> = apps.iter().filter(|a| a.name.to_lowercase().contains(&ql)).collect();
    if sub.len() == 1 {
        return Some(sub[0].clone());
    }
    None
}

/// Launches (or reuses) an app without bringing it to the front; `file` / `url` open in it.
pub fn launch(app: Option<&str>, file: Option<&str>, url: Option<&str>, new_instance: bool, args: &[String]) -> anyhow::Result<AppInfo> {
    let before: Vec<i32> = running().iter().map(|a| a.pid).collect();
    let mut cmd = Command::new("/usr/bin/open");
    cmd.arg("-g");
    if new_instance {
        cmd.arg("-n");
    }
    let mut wanted_bundle: Option<String> = None;
    let mut wanted_name: Option<String> = None;
    if let Some(a) = app {
        let a = a.trim();
        if a.contains('/') {
            cmd.arg(a);
            wanted_name = std::path::Path::new(a).file_stem().map(|s| s.to_string_lossy().to_string());
        } else if a.contains('.') && !a.contains(' ') && !a.to_lowercase().ends_with(".app") {
            cmd.args(["-b", a]);
            wanted_bundle = Some(a.to_string());
        } else {
            cmd.args(["-a", a]);
            wanted_name = Some(a.trim_end_matches(".app").to_string());
        }
    }
    if let Some(f) = file {
        cmd.arg(f);
    }
    if let Some(u) = url {
        cmd.arg(u);
    }
    if !args.is_empty() {
        cmd.arg("--args");
        cmd.args(args);
    }
    let out = cmd.output()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        anyhow::bail!("could not open: {}", if err.is_empty() { "open failed".into() } else { err });
    }
    // Wait for the app to show up as running (and finish launching).
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(20) {
        let apps = running();
        let hit = apps.iter().find(|a| {
            let matches = wanted_bundle.as_ref().map(|b| a.bundle.eq_ignore_ascii_case(b)).unwrap_or(false)
                || wanted_name.as_ref().map(|n| a.name.eq_ignore_ascii_case(n) || a.path.ends_with(&format!("/{n}.app"))).unwrap_or(false);
            matches && (!new_instance || !before.contains(&a.pid))
        });
        if let Some(a) = hit {
            return Ok(a.clone());
        }
        if app.is_none() {
            // A file or URL in its default app: whichever app launched or came up.
            if let Some(a) = apps.iter().find(|a| !before.contains(&a.pid)) {
                return Ok(a.clone());
            }
            if t0.elapsed() > Duration::from_millis(1500) {
                anyhow::bail!("opened, but could not tell which app shows it; use {{\"do\":\"apps\"}}");
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    anyhow::bail!("the app did not start within 20 s")
}

/// Brings an app to the front (takeover leases only): AX first, AppKit as fallback.
pub fn activate(pid: i32) -> bool {
    let app = El::app(pid);
    if app.set_bool("AXFrontmost", true).is_ok() {
        return true;
    }
    on_main(|| {
        NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
            .map(|a| {
                #[allow(deprecated)]
                a.activateWithOptions(objc2_app_kit::NSApplicationActivationOptions::ActivateAllWindows)
            })
            .unwrap_or(false)
    })
}

/// Brings an app and all its windows to the front (takeover leases).
pub fn activate_all(pid: i32) -> bool {
    let ax = El::app(pid).set_bool("AXFrontmost", true).is_ok();
    let ns = on_main(|| {
        NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
            .map(|a| {
                #[allow(deprecated)]
                a.activateWithOptions(objc2_app_kit::NSApplicationActivationOptions::ActivateAllWindows)
            })
            .unwrap_or(false)
    });
    ax || ns
}

/// The topmost on-screen window at a point: (owner pid, window id, owner name). Overlays above
/// the normal window level that cover a whole display (screen-recording frames, the activity HUD
/// level and above) do not take clicks and are looked through.
pub fn window_at(p: CGPoint) -> Option<(i32, u32, String)> {
    let display = unsafe { CGDisplayBounds(CGMainDisplayID()) };
    let full = |w: &WinInfo| w.frame[2] * w.frame[3] >= 0.9 * display.size.width * display.size.height;
    window_list(true)
        .into_iter()
        .filter(|w| w.layer >= 0 && w.layer < 1000 && w.frame[2] > 1.0 && w.frame[3] > 1.0)
        .filter(|w| w.layer == 0 || !full(w))
        .find(|w| p.x >= w.frame[0] && p.x < w.frame[0] + w.frame[2] && p.y >= w.frame[1] && p.y < w.frame[1] + w.frame[3])
        .map(|w| (w.pid, w.id, w.owner))
}

pub fn quit(pid: i32, force: bool) -> bool {
    on_main(|| NSRunningApplication::runningApplicationWithProcessIdentifier(pid).map(|a| if force { a.forceTerminate() } else { a.terminate() }).unwrap_or(false))
}

pub fn hide(pid: i32, hidden: bool) -> bool {
    on_main(|| NSRunningApplication::runningApplicationWithProcessIdentifier(pid).map(|a| if hidden { a.hide() } else { a.unhide() }).unwrap_or(false))
}

/// A window from the window server.
#[derive(Debug, Clone, Serialize)]
pub struct WinInfo {
    pub id: u32,
    pub pid: i32,
    pub owner: String,
    pub title: String,
    pub frame: [f64; 4],
    pub layer: i64,
    pub onscreen: bool,
}

pub fn window_list(on_screen_only: bool) -> Vec<WinInfo> {
    let opt = if on_screen_only { kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements } else { kCGWindowListOptionAll };
    let Some(arr) = Cf::owned(unsafe { CGWindowListCopyWindowInfo(opt, kCGNullWindowID) }) else { return Vec::new() };
    let mut out = Vec::new();
    for d in array_items(arr.as_ptr()) {
        let p = d.as_ptr();
        unsafe {
            let id = number_of(dict_get(p, kCGWindowNumber)).unwrap_or(0.0) as u32;
            let pid = number_of(dict_get(p, kCGWindowOwnerPID)).unwrap_or(0.0) as i32;
            let owner = string_of(dict_get(p, kCGWindowOwnerName)).unwrap_or_default();
            let title = string_of(dict_get(p, kCGWindowName)).unwrap_or_default();
            let layer = number_of(dict_get(p, kCGWindowLayer)).unwrap_or(0.0) as i64;
            let onscreen = bool_of(dict_get(p, kCGWindowIsOnscreen)).unwrap_or(false);
            let mut r = CGRect::default();
            let b = dict_get(p, kCGWindowBounds);
            if !b.is_null() {
                CGRectMakeWithDictionaryRepresentation(b, &mut r);
            }
            out.push(WinInfo { id, pid, owner, title, frame: [r.origin.x, r.origin.y, r.size.width, r.size.height], layer, onscreen });
        }
    }
    out
}
