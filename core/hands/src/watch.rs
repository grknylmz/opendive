//! Watches the user's own keyboard and mouse while a request runs: Escape twice stops it, and a
//! click or key in the app being controlled pauses it. Events only pass through (listen-only).

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use crate::ffi::*;
use crate::{apps, input};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UserEvent {
    /// Escape pressed twice within a second.
    DoubleEscape,
    /// A key went to the frontmost app.
    Key { front: Option<i32> },
    /// A click landed on a window of this process.
    Click { pid: Option<i32> },
}

enum Raw {
    Key(i64),
    Click(CGPoint),
}

struct Ctx {
    tx: Mutex<mpsc::Sender<Raw>>,
    on: Arc<AtomicBool>,
    tap: Mutex<usize>,
}

unsafe extern "C" fn cb(_p: *mut c_void, kind: u32, event: CGEventRef, info: *mut c_void) -> CGEventRef {
    let ctx = &*(info as *const Ctx);
    if kind == kCGEventTapDisabledByTimeout || kind == kCGEventTapDisabledByUserInput {
        let tap = *ctx.tap.lock().unwrap();
        if tap != 0 {
            CGEventTapEnable(tap as CFMachPortRef, true);
        }
        return event;
    }
    if !ctx.on.load(Ordering::Relaxed) || CGEventGetIntegerValueField(event, kCGEventSourceUserData) == input::MAGIC {
        return event;
    }
    let raw = if kind == kCGEventKeyDown { Raw::Key(CGEventGetIntegerValueField(event, 9)) } else { Raw::Click(CGEventGetLocation(event)) };
    let _ = ctx.tx.lock().unwrap().send(raw);
    event
}

/// The watcher; events are reported only between `set(true)` and `set(false)`.
#[derive(Clone)]
pub struct Watcher {
    on: Arc<AtomicBool>,
    pub active: Arc<AtomicBool>,
}

impl Watcher {
    pub fn start(handler: impl Fn(UserEvent) + Send + 'static) -> Watcher {
        let on = Arc::new(AtomicBool::new(false));
        let active = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel::<Raw>();
        std::thread::spawn(move || {
            let mut last_esc: Option<Instant> = None;
            for raw in rx {
                match raw {
                    Raw::Key(53) => {
                        if last_esc.take().is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
                            handler(UserEvent::DoubleEscape);
                        } else {
                            last_esc = Some(Instant::now());
                        }
                    }
                    Raw::Key(_) => handler(UserEvent::Key { front: apps::frontmost_pid() }),
                    Raw::Click(p) => handler(UserEvent::Click { pid: apps::window_at(p).map(|w| w.0) }),
                }
            }
        });
        let ctx = Box::new(Ctx { tx: Mutex::new(tx), on: on.clone(), tap: Mutex::new(0) });
        let act = active.clone();
        std::thread::spawn(move || {
            let info = Box::into_raw(ctx) as *mut c_void;
            let mask: u64 = (1 << kCGEventKeyDown) | (1 << kCGEventLeftMouseDown) | (1 << kCGEventRightMouseDown);
            // The permission may be granted while we run: keep trying.
            loop {
                let tap = unsafe { CGEventTapCreate(kCGSessionEventTap, kCGHeadInsertEventTap, kCGEventTapOptionListenOnly, mask, cb, info) };
                if tap.is_null() {
                    std::thread::sleep(Duration::from_secs(2));
                    continue;
                }
                unsafe {
                    *(*(info as *const Ctx)).tap.lock().unwrap() = tap as usize;
                    let src = CFMachPortCreateRunLoopSource(kCFAllocatorDefault, tap, 0);
                    CFRunLoopAddSource(CFRunLoopGetCurrent(), src, kCFRunLoopDefaultMode);
                    CGEventTapEnable(tap, true);
                    act.store(true, Ordering::SeqCst);
                    CFRunLoopRun();
                }
            }
        });
        Watcher { on, active }
    }

    pub fn set(&self, on: bool) {
        self.on.store(on, Ordering::SeqCst);
    }
}
