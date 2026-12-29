//! Clipboard, takeover leases (real mouse/keyboard, aborted by any user input), saved skills
//! (replayable step lists) and conditional steps.
#![allow(non_upper_case_globals)]

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2_app_kit::{NSPasteboard, NSPasteboardItem, NSPasteboardTypeString};
use objc2_foundation::{NSArray, NSData, NSString};
use serde_json::{json, Map, Value};

use crate::apps;
use crate::ax::El;

use crate::engine::{Engine, Session, StepResult};
use crate::ffi::*;
use crate::guard::Guard;
use crate::input;

fn s<'a>(step: &'a Value, k: &str) -> Option<&'a str> {
    step.get(k).and_then(Value::as_str).filter(|v| !v.trim().is_empty())
}

// ---------- clipboard ----------

/// The user's pasteboard contents, put back when the call ends.
pub struct SavedClipboard {
    items: Vec<Vec<(String, Vec<u8>)>>,
}

pub fn save_clipboard() -> SavedClipboard {
    let pb = NSPasteboard::generalPasteboard();
    let mut items = Vec::new();
    if let Some(list) = pb.pasteboardItems() {
        for it in list.iter() {
            let mut parts = Vec::new();
            for t in it.types().iter() {
                if let Some(d) = it.dataForType(&t) {
                    parts.push((t.to_string(), d.to_vec()));
                }
            }
            items.push(parts);
        }
    }
    SavedClipboard { items }
}

pub fn restore_clipboard(saved: &SavedClipboard) {
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    let mut objs: Vec<Retained<NSPasteboardItem>> = Vec::new();
    for parts in &saved.items {
        let item = NSPasteboardItem::new();
        for (t, d) in parts {
            let data = NSData::with_bytes(d);
            item.setData_forType(&data, &NSString::from_str(t));
        }
        objs.push(item);
    }
    if !objs.is_empty() {
        let arr: Retained<NSArray<NSPasteboardItem>> = NSArray::from_retained_slice(&objs);
        let protos: &NSArray<objc2::runtime::ProtocolObject<dyn objc2_app_kit::NSPasteboardWriting>> = unsafe { &*(Retained::as_ptr(&arr) as *const _) };
        pb.writeObjects(protos);
    }
}

pub fn clipboard_text() -> Option<String> {
    let pb = NSPasteboard::generalPasteboard();
    pb.stringForType(unsafe { NSPasteboardTypeString }).map(|s| s.to_string())
}

pub fn set_clipboard_text(text: &str) -> bool {
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    pb.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString })
}

// ---------- takeover ----------

/// A running takeover lease.
pub struct Lease {
    pub until: Instant,
}

impl Lease {
    pub fn left_ms(&self) -> u64 {
        self.until.saturating_duration_since(Instant::now()).as_millis() as u64
    }
}

/// What the user did during a lease (events without this helper's MAGIC).
#[derive(Default)]
pub struct UserInput {
    pub moves: AtomicU32,
    pub clicks: AtomicU32,
    pub keys: AtomicU32,
    pub scrolls: AtomicU32,
    /// Our own events seen by the tap (shows the tap works).
    pub own: AtomicU32,
    /// Set while our own pointer step runs: the window server also emits motion events for our
    /// moves (without our marker), so motion is not attributed to the user meanwhile.
    pub busy: AtomicBool,
    /// The user's keystrokes held back during the lease (copies), replayed into their own app
    /// afterwards instead of landing in the app we drive.
    pub held: std::sync::Mutex<Vec<usize>>,
}

impl Drop for UserInput {
    fn drop(&mut self) {
        for e in self.held.lock().unwrap().drain(..) {
            unsafe { CFRelease(e as CFTypeRef) };
        }
    }
}

struct TapCtx {
    abort: Arc<AtomicBool>,
    /// Mouse movement alone ends the lease only when its steps use the pointer.
    moves_abort: bool,
    seen: Arc<UserInput>,
    tap: std::sync::Mutex<CFMachPortRef>,
}

unsafe extern "C" fn tap_cb(_proxy: *mut c_void, kind: u32, event: CGEventRef, info: *mut c_void) -> CGEventRef {
    let ctx = &*(info as *const TapCtx);
    if kind == kCGEventTapDisabledByTimeout || kind == kCGEventTapDisabledByUserInput {
        let tap = *ctx.tap.lock().unwrap();
        if !tap.is_null() {
            CGEventTapEnable(tap, true);
        }
        return event;
    }
    // Events this helper posted carry MAGIC; anything else is the user.
    if CGEventGetIntegerValueField(event, kCGEventSourceUserData) == input::MAGIC {
        ctx.seen.own.fetch_add(1, Ordering::SeqCst);
        return event;
    }
    // The user's keyboard: held back (not delivered to the driven app), replayed later.
    if matches!(kind, kCGEventKeyDown | kCGEventKeyUp | kCGEventFlagsChanged) {
        let copy = CGEventCreateCopy(event);
        if !copy.is_null() {
            ctx.seen.held.lock().unwrap().push(copy as usize);
        }
        if kind == kCGEventKeyDown {
            ctx.seen.keys.fetch_add(1, Ordering::SeqCst);
            ctx.abort.store(true, Ordering::SeqCst);
        }
        return std::ptr::null_mut();
    }
    let abort = match kind {
        kCGEventMouseMoved | kCGEventLeftMouseDragged if ctx.seen.busy.load(Ordering::SeqCst) => false,
        kCGEventMouseMoved | kCGEventLeftMouseDragged => {
            ctx.seen.moves.fetch_add(1, Ordering::SeqCst);
            ctx.moves_abort
        }
        kCGEventScrollWheel => {
            ctx.seen.scrolls.fetch_add(1, Ordering::SeqCst);
            true
        }
        _ => {
            ctx.seen.clicks.fetch_add(1, Ordering::SeqCst);
            true
        }
    };
    if abort {
        ctx.abort.store(true, Ordering::SeqCst);
    }
    event
}

/// Watches the user's keyboard and mouse on its own thread; any real input sets `abort`.
struct Watchdog {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<bool>>,
}

impl Watchdog {
    fn start(abort: Arc<AtomicBool>, moves_abort: bool, seen: Arc<UserInput>) -> Watchdog {
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        let (tx, rx) = std::sync::mpsc::channel::<bool>();
        let thread = std::thread::spawn(move || {
            let ctx = Box::new(TapCtx { abort, moves_abort, seen, tap: std::sync::Mutex::new(std::ptr::null_mut()) });
            let mask: u64 = (1 << kCGEventLeftMouseDown)
                | (1 << kCGEventRightMouseDown)
                | (1 << kCGEventMouseMoved)
                | (1 << kCGEventLeftMouseDragged)
                | (1 << kCGEventKeyDown)
                | (1 << kCGEventKeyUp)
                | (1 << kCGEventFlagsChanged)
                | (1 << kCGEventScrollWheel)
                | (1 << kCGEventOtherMouseDown);
            let info = &*ctx as *const TapCtx as *mut c_void;
            // Active tap: the user's keystrokes are held back during the lease.
            let tap = unsafe { CGEventTapCreate(kCGSessionEventTap, kCGHeadInsertEventTap, kCGEventTapOptionDefault, mask, tap_cb, info) };
            if tap.is_null() {
                let _ = tx.send(false);
                return false;
            }
            *ctx.tap.lock().unwrap() = tap;
            unsafe {
                let src = CFMachPortCreateRunLoopSource(kCFAllocatorDefault, tap, 0);
                CFRunLoopAddSource(CFRunLoopGetCurrent(), src, kCFRunLoopDefaultMode);
                CGEventTapEnable(tap, true);
                let _ = tx.send(true);
                while !stop2.load(Ordering::SeqCst) {
                    CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.05, 1);
                }
                CGEventTapEnable(tap, false);
                CFRunLoopRemoveSource(CFRunLoopGetCurrent(), src, kCFRunLoopDefaultMode);
                CFRelease(src as CFTypeRef);
                CFMachPortInvalidate(tap);
                CFRelease(tap as CFTypeRef);
            }
            drop(ctx);
            true
        });
        let ok = rx.recv_timeout(Duration::from_secs(2)).unwrap_or(false);
        if !ok {
            let _ = thread.join();
            return Watchdog { stop, thread: None };
        }
        Watchdog { stop, thread: Some(thread) }
    }

    fn active(&self) -> bool {
        self.thread.is_some()
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Engine {
    pub fn step_clipboard(&mut self, step: &Value) -> StepResult {
        if let Some(text) = step.get("set").and_then(Value::as_str) {
            let saved = self.clip_saved.take().map(|(s, _)| s).unwrap_or_else(save_clipboard);
            if !set_clipboard_text(text) {
                self.clip_saved = Some((saved, -1));
                return Err("could not write the clipboard".into());
            }
            self.clip_saved = Some((saved, NSPasteboard::generalPasteboard().changeCount()));
            return Ok(json!({ "set": text.chars().count(), "note": "the user's clipboard is restored when this call ends" }));
        }
        let text = clipboard_text();
        Ok(json!({ "text": text.unwrap_or_default() }))
    }

    /// `{"do":"takeover","seconds":8,"reason":"...","steps":[...]}`: brings the app to the front and
    /// runs the steps with the real mouse and keyboard; any input from the user ends it at once.
    /// Afterwards the user's app, window and cursor position are put back.
    pub fn step_takeover(&mut self, sess: &mut Session, step: &Value, guard: &Guard) -> StepResult {
        if self.lease.is_some() {
            return Err("already in a takeover".into());
        }
        let t = self.require_target(sess)?;
        let steps: Vec<Value> = step.get("steps").and_then(Value::as_array).cloned().unwrap_or_default();
        if steps.is_empty() {
            return Err("takeover needs \"steps\" to run with the real mouse and keyboard".into());
        }
        let secs = step.get("seconds").and_then(Value::as_f64).unwrap_or(8.0).clamp(1.0, 15.0);
        let reason = s(step, "reason").unwrap_or("needs the real mouse").to_string();
        let user_front = apps::frontmost_pid();
        let cursor = input::cursor();
        self.shared.lease_abort.store(false, Ordering::SeqCst);
        let abort = Arc::new(AtomicBool::new(false));
        let pointer = steps.iter().any(|st| matches!(st.get("do").and_then(Value::as_str), Some("click") | Some("drag") | Some("scroll")));
        let seen = Arc::new(UserInput::default());
        let dog = Watchdog::start(abort.clone(), pointer, seen.clone());
        self.lease = Some(Lease { until: Instant::now() + Duration::from_secs_f64(secs) });
        self.out.event("activity", json!({ "chat": self.chat, "state": "lease", "app": t.name, "reason": reason, "lease_ms": (secs * 1000.0) as u64 }));
        // Front: the app, all its windows, and the window the steps act on.
        // Activation may put another window of the app first: the steps are meant for this one.
        let used = self.current_window(sess).ok();
        apps::activate_all(t.pid);
        if let Some(w) = &used {
            let _ = w.set_bool("AXMain", true);
            let _ = w.perform("AXRaise");
        }
        let t0 = Instant::now();
        while apps::frontmost_pid() != Some(t.pid) && t0.elapsed() < Duration::from_millis(1500) {
            std::thread::sleep(Duration::from_millis(30));
        }
        if apps::frontmost_pid() != Some(t.pid) {
            drop(dog);
            self.lease = None;
            self.out.event("activity", json!({ "chat": self.chat, "state": "running", "app": t.name, "step": "takeover refused" }));
            return Err(format!("{} could not be brought to the front, so the takeover did not start (no real input was sent)", t.name));
        }
        std::thread::sleep(Duration::from_millis(120));
        if let Some(w) = &used {
            if El::app(t.pid).element("AXFocusedWindow").is_some_and(|f| f != *w && f.role().as_deref() == Some("AXWindow")) {
                let _ = w.set_bool("AXMain", true);
                let _ = w.perform("AXRaise");
                std::thread::sleep(Duration::from_millis(80));
            }
        }
        // Real input from now on is the user's: start counting after our own activation.
        abort.store(false, Ordering::SeqCst);
        for c in [&seen.moves, &seen.clicks, &seen.keys, &seen.scrolls] {
            c.store(0, Ordering::SeqCst);
        }
        let mut results = Vec::new();
        let mut failure: Option<Value> = None;
        let mut aborted = None;
        for (i, st) in steps.iter().enumerate() {
            if abort.load(Ordering::SeqCst) || self.shared.lease_abort.load(Ordering::SeqCst) {
                aborted = Some(if self.shared.lease_abort.load(Ordering::SeqCst) { "stopped" } else { "user input" });
                break;
            }
            if self.lease.as_ref().map(|l| l.left_ms() == 0).unwrap_or(true) {
                aborted = Some("time limit");
                break;
            }
            // The user switched apps: their window must not get our input.
            if apps::frontmost_pid() != Some(t.pid) {
                aborted = Some("the app is no longer in front");
                break;
            }
            let uses_pointer = matches!(st.get("do").and_then(Value::as_str), Some("click") | Some("drag") | Some("scroll"));
            seen.busy.store(uses_pointer, Ordering::SeqCst);
            let r = self.run_steps(sess, std::slice::from_ref(st), guard, false);
            if uses_pointer {
                // Trailing motion events of our own move.
                std::thread::sleep(Duration::from_millis(60));
                seen.busy.store(false, Ordering::SeqCst);
            }
            if r["ok"] != json!(true) {
                let mut e = r["error"].clone();
                e["step"] = json!(i);
                failure = Some(e);
                break;
            }
            if let Some(x) = r["results"].as_array().and_then(|a| a.first()) {
                results.push(x.clone());
            }
            // Without the event tap: a cursor that moved on its own means the user took over.
            if !dog.active() {
                let now = input::cursor();
                let expected_still = st.get("do").and_then(Value::as_str).map(|d| !matches!(d, "click" | "drag")).unwrap_or(true);
                if expected_still && ((now.x - cursor.x).abs() > 40.0 || (now.y - cursor.y).abs() > 40.0) && input::idle_secs() < 0.3 {
                    aborted = Some("user input");
                    break;
                }
            }
        }
        if abort.load(Ordering::SeqCst) && aborted.is_none() && results.len() < steps.len() {
            aborted = Some("user input");
        }
        let tap_ok = dog.active();
        drop(dog);
        self.lease = None;
        // Put the user back where they were, unless they clicked or scrolled (then they are in
        // charge): their app returns if ours is still in front, the cursor if they left it alone.
        // Their keystrokes were held back and go to their app now.
        let engaged = seen.clicks.load(Ordering::SeqCst) + seen.scrolls.load(Ordering::SeqCst) > 0;
        let moved = seen.moves.load(Ordering::SeqCst) > 0;
        let mut restored_app = false;
        if !engaged {
            if !moved {
                input::warp(cursor);
            }
            if let Some(p) = user_front.filter(|p| *p != t.pid) {
                if apps::frontmost_pid() == Some(t.pid) {
                    apps::activate(p);
                    let t1 = Instant::now();
                    while apps::frontmost_pid() != Some(p) && t1.elapsed() < Duration::from_millis(800) {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                }
                restored_app = apps::frontmost_pid() == Some(p);
            }
        }
        let user_moved = engaged || moved;
        let held: Vec<usize> = std::mem::take(&mut *seen.held.lock().unwrap());
        let replayed = held.len();
        for e in held {
            unsafe {
                CGEventSetIntegerValueField(e as CGEventRef, kCGEventSourceUserData, input::MAGIC);
                CGEventPost(kCGHIDEventTap, e as CGEventRef);
                CFRelease(e as CFTypeRef);
            }
            std::thread::sleep(Duration::from_millis(4));
        }
        self.out.event("activity", json!({ "chat": self.chat, "state": "running", "app": t.name, "step": "takeover ended" }));
        if let Some(e) = failure {
            return Err(format!("takeover step {} ({}) failed: {}", e["step"], e["do"].as_str().unwrap_or(""), e["message"].as_str().unwrap_or("")));
        }
        let mut v = json!({ "tier": "takeover", "results": results, "ms": t0.elapsed().as_millis() as u64, "restored_cursor": !user_moved, "restored_app": restored_app,
            "watchdog": { "tap": tap_ok, "own_events": seen.own.load(Ordering::SeqCst), "user_moves": seen.moves.load(Ordering::SeqCst), "user_clicks": seen.clicks.load(Ordering::SeqCst), "user_keys": seen.keys.load(Ordering::SeqCst), "user_events_replayed": replayed } });
        if let Some(why) = aborted {
            v["aborted"] = json!(why);
            v["ok_steps"] = json!(results.len());
            let held = if replayed > 0 { format!("; {replayed} keyboard event(s) the user made meanwhile were held back and delivered to their own app") } else { String::new() };
            return Err(format!(
                "takeover ended early ({why}) after {} of {} step(s); the user is using the computer{held} (watchdog saw {} key(s), {} click(s), {} move(s))",
                results.len(),
                steps.len(),
                seen.keys.load(Ordering::SeqCst),
                seen.clicks.load(Ordering::SeqCst),
                seen.moves.load(Ordering::SeqCst)
            ));
        }
        Ok(v)
    }

    // ---------- skills ----------

    fn skills_path(&self) -> std::path::PathBuf {
        self.data.join("skills.json")
    }

    fn load_skills(&self) -> Map<String, Value> {
        std::fs::read_to_string(self.skills_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    fn save_skills(&self, m: &Map<String, Value>) -> Result<(), String> {
        std::fs::write(self.skills_path(), serde_json::to_string_pretty(m).unwrap_or_default()).map_err(|e| e.to_string())
    }

    /// `{"do":"skill","save":"name","steps":[...]|"from":"last","description":"..."}`,
    /// `{"do":"skill","name":"name","args":{...}}` (runs it), `{"do":"skill","list":true}`,
    /// `{"do":"skill","delete":"name"}`. Strings in saved steps may contain `{{param}}`.
    pub fn step_skill(&mut self, sess: &mut Session, step: &Value, guard: &Guard) -> StepResult {
        let mut all = self.load_skills();
        if let Some(name) = s(step, "save") {
            let steps: Vec<Value> = match (step.get("steps").and_then(Value::as_array), s(step, "from")) {
                (Some(st), _) => st.clone(),
                (None, Some("last")) | (None, None) => sess.last_steps.clone().ok_or("no earlier successful call in this chat to save")?,
                _ => return Err("skill save needs \"steps\" or \"from\":\"last\"".into()),
            };
            let steps: Vec<Value> = steps.into_iter().filter(|x| !matches!(x.get("do").and_then(Value::as_str), Some("skill") | Some("snapshot") | Some("capture") | Some("ocr") | Some("find"))).collect();
            let mut params: Vec<String> = Vec::new();
            let re = regex::Regex::new(r"\{\{\s*([A-Za-z0-9_]+)\s*\}\}").unwrap();
            for c in re.captures_iter(&Value::Array(steps.clone()).to_string()) {
                let p = c[1].to_string();
                if !params.contains(&p) {
                    params.push(p);
                }
            }
            let app = sess.target.as_ref().map(|t| t.bundle.clone()).unwrap_or_default();
            all.insert(name.to_string(), json!({ "description": s(step, "description").unwrap_or(""), "app": app, "steps": steps, "params": params, "runs": 0 }));
            self.save_skills(&all)?;
            return Ok(json!({ "saved": name, "steps": all[name]["steps"].as_array().map(|a| a.len()).unwrap_or(0), "params": params }));
        }
        if let Some(name) = s(step, "delete") {
            let existed = all.remove(name).is_some();
            self.save_skills(&all)?;
            return Ok(json!({ "deleted": existed }));
        }
        if step.get("list").and_then(Value::as_bool).unwrap_or(false) || s(step, "name").is_none() {
            let list: Vec<Value> = all.iter().map(|(k, v)| json!({ "name": k, "description": v["description"], "app": v["app"], "params": v["params"], "steps": v["steps"].as_array().map(|a| a.len()) })).collect();
            return Ok(json!({ "skills": list }));
        }
        let name = s(step, "name").unwrap().to_string();
        let skill = all.get(&name).cloned().ok_or_else(|| format!("no skill \"{name}\" ({{\"do\":\"skill\",\"list\":true}} lists them)"))?;
        let args = step.get("args").cloned().unwrap_or(json!({}));
        let mut text = skill["steps"].to_string();
        for p in skill["params"].as_array().cloned().unwrap_or_default() {
            let p = p.as_str().unwrap_or_default();
            let v = args.get(p).ok_or_else(|| format!("skill \"{name}\" needs args.{p}"))?;
            let val = v.as_str().map(String::from).unwrap_or_else(|| v.to_string());
            let esc = serde_json::to_string(&val).unwrap();
            let esc = &esc[1..esc.len() - 1];
            text = regex::Regex::new(&format!(r"\{{\{{\s*{}\s*\}}\}}", regex::escape(p))).unwrap().replace_all(&text, regex::NoExpand(esc)).to_string();
        }
        let steps: Vec<Value> = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        // Saved for an app: run it there.
        if let Some(app) = skill["app"].as_str().filter(|a| !a.is_empty()) {
            if sess.target.as_ref().map(|t| t.bundle != app).unwrap_or(true) {
                if let Some(info) = apps::find(app) {
                    self.check_app(&info).map_err(|e| format!("skill \"{name}\" runs in another app: {e}"))?;
                    sess.target = Some(crate::engine::Target { pid: info.pid, name: info.name, bundle: info.bundle, pinned: None });
                    self.observe_pid(info.pid);
                }
            }
        }
        let t0 = Instant::now();
        let r = self.run_steps(sess, &steps, guard, false);
        if let Some(e) = all.get_mut(&name) {
            e["runs"] = json!(e["runs"].as_u64().unwrap_or(0) + 1);
            e["last_ok"] = r["ok"].clone();
        }
        let _ = self.save_skills(&all);
        if r["ok"] != json!(true) {
            return Err(format!(
                "skill \"{name}\" stopped at its step {} ({}): {}; finish the task step by step",
                r["error"]["step"],
                r["error"]["do"].as_str().unwrap_or(""),
                r["error"]["message"].as_str().unwrap_or("")
            ));
        }
        Ok(json!({ "skill": name, "steps": steps.len(), "results": r["results"], "replay_ms": t0.elapsed().as_millis() as u64 }))
    }

    /// `{"do":"if","text"|"ref"|"label":...,"gone"?:false,"then":[...],"else":[...]}`.
    pub fn step_if(&mut self, sess: &mut Session, step: &Value, guard: &Guard) -> StepResult {
        let gone = step.get("gone").and_then(Value::as_bool).unwrap_or(false);
        let found = if let Some(r) = s(step, "ref") {
            sess.refs.get(r).map(|e| e.el.alive()).unwrap_or(false)
        } else if let Some(q) = s(step, "text").or_else(|| s(step, "label")) {
            let w = self.current_window(sess)?;
            let walk = self.walk_window(&w, 3000);
            let ql = q.to_lowercase();
            walk.nodes.iter().any(|n| n.label().to_lowercase().contains(&ql) || (!n.is_secure() && n.value_text().map(|v| v.to_lowercase().contains(&ql)).unwrap_or(false)))
        } else if let Some(a) = s(step, "app") {
            apps::find(a).is_some()
        } else {
            return Err("if needs \"text\", \"ref\" or \"app\"".into());
        };
        let matched = found != gone;
        let branch: Vec<Value> = step.get(if matched { "then" } else { "else" }).and_then(Value::as_array).cloned().unwrap_or_default();
        if branch.is_empty() {
            return Ok(json!({ "matched": matched, "results": [] }));
        }
        let r = self.run_steps(sess, &branch, guard, false);
        if r["ok"] != json!(true) {
            return Err(format!("in {}: step {} ({}): {}", if matched { "then" } else { "else" }, r["error"]["step"], r["error"]["do"].as_str().unwrap_or(""), r["error"]["message"].as_str().unwrap_or("")));
        }
        Ok(json!({ "matched": matched, "results": r["results"] }))
    }
}

