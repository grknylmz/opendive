//! Reads and operates Mac apps through Accessibility, in the background.
//!
//! [`Hands`] owns the engine on one worker thread (Accessibility observers need a run loop) and
//! takes step lists as JSON. The process's main thread must run [`run_main_loop`].

mod act;
pub mod apps;
mod ax;
mod capture;
mod cf;
mod engine;
mod extra;
mod ffi;
mod guard;
mod input;
mod live;
mod look;
mod ocr;
pub mod tree;
mod view;
pub mod watch;

use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

pub use engine::{describe_step, is_action_step, Out};
use engine::{Engine, Shared};

struct Job {
    chat: String,
    args: Value,
    reply: mpsc::Sender<Value>,
}

/// A handle to the engine. Calls run one at a time; [`Hands::stop`] works from any thread.
#[derive(Clone)]
pub struct Hands {
    tx: mpsc::Sender<Job>,
    shared: Arc<Shared>,
    rl: Arc<Mutex<usize>>,
}

impl Hands {
    pub fn start(data: PathBuf, out: Out) -> Hands {
        let shared = Arc::new(Shared::default());
        let rl: Arc<Mutex<usize>> = Arc::new(Mutex::new(0));
        let (tx, rx) = mpsc::channel::<Job>();
        let h = Hands { tx, shared: shared.clone(), rl: rl.clone() };
        std::thread::Builder::new()
            .name("hands".into())
            .spawn(move || worker(rx, out, shared, rl, data))
            .expect("hands thread");
        h
    }

    /// Runs steps and waits for the reply.
    pub fn call(&self, session: &str, steps: Value) -> Value {
        let (reply, rx) = mpsc::channel();
        let args = if steps.is_array() { json!({ "steps": steps }) } else { json!({ "steps": [steps] }) };
        if self.tx.send(Job { chat: session.to_string(), args, reply }).is_err() {
            return json!({ "ok": false, "results": [], "error": { "step": 0, "message": "the engine stopped" } });
        }
        let rl = *self.rl.lock().unwrap();
        if rl != 0 {
            unsafe { ffi::CFRunLoopStop(rl as ffi::CFRunLoopRef) };
        }
        rx.recv().unwrap_or_else(|_| json!({ "ok": false, "results": [], "error": { "step": 0, "message": "the engine stopped" } }))
    }

    /// Runs one step; `Err` carries the message.
    pub fn one(&self, session: &str, step: Value) -> Result<Value, String> {
        let r = self.call(session, step);
        if r["ok"] == json!(true) {
            Ok(r["results"][0].clone())
        } else {
            Err(r["error"]["message"].as_str().unwrap_or("the step failed").to_string())
        }
    }

    /// Ends the running call at its next step, and a takeover at once.
    pub fn stop(&self) {
        self.shared.stop(None);
    }
}

fn worker(rx: mpsc::Receiver<Job>, out: Out, shared: Arc<Shared>, rl: Arc<Mutex<usize>>, data: PathBuf) {
    *rl.lock().unwrap() = unsafe { ffi::CFRunLoopGetCurrent() } as usize;
    let mut eng = Engine::new(data, out, shared);
    let mut next: Option<Job> = None;
    loop {
        match next.take().map(Ok).unwrap_or_else(|| rx.try_recv()) {
            Ok(job) => {
                let reply = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| eng.call(&job.chat, &job.args)))
                    .unwrap_or_else(|_| json!({ "ok": false, "results": [], "error": { "step": 0, "message": "internal error (the step was not finished)" } }));
                eng.restore_clipboard_if_needed();
                let _ = job.reply.send(reply);
                // Watch for a late activation, but never hold up the next step for it.
                eng.linger_guard(|| {
                    next = rx.try_recv().ok();
                    next.is_some()
                });
            }
            Err(mpsc::TryRecvError::Disconnected) => return,
            // Wait for work while servicing accessibility notifications.
            Err(mpsc::TryRecvError::Empty) => unsafe {
                ffi::CFRunLoopRunInMode(ffi::kCFRunLoopDefaultMode, 0.25, 1);
            },
        }
    }
}

fn responsible_pid() -> Option<i32> {
    type F = unsafe extern "C" fn(libc::pid_t) -> libc::pid_t;
    let sym = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"responsibility_get_pid_responsible_for_pid".as_ptr()) };
    if sym.is_null() {
        return None;
    }
    let f: F = unsafe { std::mem::transmute(sym) };
    Some(unsafe { f(libc::getpid()) })
}

/// Whether macOS attributes this process's permissions to itself (not to whoever started it).
pub fn owns_permissions() -> bool {
    responsible_pid() == Some(std::process::id() as i32)
}

/// The windows on screen of ordinary apps other than `pid`: id, app and title.
pub fn other_windows(pid: i32) -> Vec<(u32, String, String)> {
    let running = apps::running();
    let name = |p: i32| running.iter().find(|a| a.pid == p).map(|a| a.name.clone());
    apps::window_list(true).into_iter().filter(|w| w.layer == 0 && w.pid != pid).filter_map(|w| Some((w.id, name(w.pid)?, w.title))).collect()
}

/// Seconds since the user last pressed a key.
pub fn idle_keyboard_secs() -> f64 {
    input::idle_keyboard_secs()
}

pub fn permissions() -> Value {
    json!({
        "accessibility": ax::trusted(),
        "screen_recording": unsafe { ffi::CGPreflightScreenCaptureAccess() },
        "input_monitoring": unsafe { ffi::CGPreflightListenEventAccess() },
        "own": owns_permissions(),
    })
}

pub fn request_permission(kind: &str) {
    unsafe {
        match kind {
            "screen_recording" => {
                ffi::CGRequestScreenCaptureAccess();
            }
            "input_monitoring" => {
                ffi::CGRequestListenEventAccess();
            }
            _ => {
                ax::trusted_prompt();
            }
        }
    }
}

/// Opens this process's window-server connection. Call on the main thread before anything else:
/// ScreenCaptureKit asserts when it was never made. (No NSApplication: macOS ignores a windowed
/// app's requests to bring another app forward.)
pub fn init() {
    unsafe {
        let _ = ffi::CGMainDisplayID();
        let list = ffi::CGWindowListCopyWindowInfo(ffi::kCGWindowListOptionOnScreenOnly, ffi::kCGNullWindowID);
        if !list.is_null() {
            ffi::CFRelease(list);
        }
    }
}

/// Runs the main run loop forever (AppKit keeps its running-app list current through it).
pub fn run_main_loop() -> ! {
    loop {
        unsafe { ffi::CFRunLoopRun() };
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}
