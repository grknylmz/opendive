//! The step runner: per-chat sessions (target app/window, element refs), target resolution, the
//! focus guard, activity events, the audit log, per-app quirks and the speculative snapshot cache.

use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use crate::apps;
use crate::ax::{self, El, Observer};
use crate::cf::pump_run_loop;
use crate::ffi::{CGPoint, CGRect};
use crate::input::{self, Dest, Source};
use crate::tree::{self, Node, Refs, RenderOpts, WalkOpts};

pub const MAX_STEPS: usize = 120;
pub const SNAPSHOT_CHARS: usize = 6000;
pub const GLIMPSE_CHARS: usize = 4000;

/// Receives the engine's events (`activity`).
#[derive(Clone)]
pub struct Out(pub Arc<dyn Fn(&str, Value) + Send + Sync>);

impl Out {
    pub fn event(&self, name: &str, data: Value) {
        (self.0)(name, data);
    }
}

/// State shared with the reader thread: stop requests and the takeover kill flag.
#[derive(Default)]
pub struct Shared {
    /// Bumped by a global stop; jobs started before it end at the next step.
    pub stop_all: AtomicU64,
    /// Per-chat stop generations.
    pub stop_chat: Mutex<HashMap<String, u64>>,
    /// Set while a takeover lease runs; cleared by a stop to end it at once.
    pub lease_abort: AtomicBool,
}

impl Shared {
    pub fn stop(&self, chat: Option<&str>) {
        match chat {
            Some(c) => *self.stop_chat.lock().unwrap().entry(c.to_string()).or_default() += 1,
            None => {
                self.stop_all.fetch_add(1, Ordering::SeqCst);
            }
        }
        self.lease_abort.store(true, Ordering::SeqCst);
    }

    fn generation(&self, chat: &str) -> (u64, u64) {
        (self.stop_all.load(Ordering::SeqCst), self.stop_chat.lock().unwrap().get(chat).copied().unwrap_or(0))
    }
}

/// The app (and optionally pinned window) a session acts on.
#[derive(Clone)]
pub struct Target {
    pub pid: i32,
    pub name: String,
    pub bundle: String,
    /// A window chosen with `use`; otherwise the app's focused window is followed.
    pub pinned: Option<El>,
}

pub struct Prefetch {
    pub window: El,
    pub lines: Vec<String>,
    pub text: String,
    pub notes_at: u64,
    pub at: Instant,
    pub nodes: usize,
}

#[derive(Default)]
pub struct Session {
    pub target: Option<Target>,
    pub refs: Refs,
    pub windows: HashMap<String, El>,
    pub next_window: u32,
    /// Last snapshot lines per window (by window ref), the baseline for "changes".
    pub last_lines: HashMap<String, Vec<String>>,
    /// OCR refs: screen rect and text.
    pub ocr: HashMap<String, (CGRect, String)>,
    pub next_ocr: u32,
    pub prefetch: Option<Prefetch>,
    /// Steps of the last call that succeeded (for `skill` save from "last").
    pub last_steps: Option<Vec<Value>>,
}

impl Session {
    pub fn window_ref(&mut self, w: &El) -> String {
        if let Some((k, _)) = self.windows.iter().find(|(_, v)| *v == w) {
            return k.clone();
        }
        self.next_window += 1;
        let k = format!("w{}", self.next_window);
        self.windows.insert(k.clone(), w.clone());
        k
    }
}

/// What a step targets.
pub struct Resolved {
    pub el: Option<El>,
    pub node: Option<Node>,
    pub point: Option<CGPoint>,
    pub desc: String,
    pub matched: Option<String>,
    pub r#ref: Option<String>,
}

pub struct Engine {
    pub sessions: HashMap<String, Session>,
    pub observers: HashMap<i32, Observer>,
    pub src: Source,
    pub data: PathBuf,
    pub out: Out,
    pub shared: Arc<Shared>,
    pub quirks: HashMap<String, Map<String, Value>>,
    /// While a takeover lease runs, input goes through the HID stream.
    pub lease: Option<crate::extra::Lease>,
    pub chat: String,
    gen: (u64, u64),
    /// Steps since the job began (activity events).
    pub job_total: usize,
    pub job_index: usize,
    /// The user's clipboard before a `clipboard set`, and the change count our write produced.
    pub clip_saved: Option<(crate::extra::SavedClipboard, isize)>,
    /// Menu shortcuts per app (built on the first shortcut, refreshed when stale).
    pub menus: HashMap<i32, crate::act::MenuIndex>,
    /// The running step is the call's last action (it waits longer for the app to settle).
    pub last_in_batch: bool,
    /// The last call's guard when it acted: apps often activate themselves a moment later, so
    /// the guard keeps watching after the reply went out.
    pub pending_guard: Option<(crate::guard::Guard, String)>,
    /// Apps the running call may operate (bundle ids and names, lowercase): the chat's attached
    /// apps. Empty = any app.
    pub allowed: Vec<String>,
    /// Menu-bar titles per app.
    pub menu_names: HashMap<i32, Vec<String>>,
    /// This call brought an app to the front on purpose.
    pub fronted: bool,
    /// The window watched live, if any.
    pub live: Option<crate::live::Live>,
    /// A press whose control is still animating (see `press`).
    pub pressing: Option<std::thread::JoinHandle<Result<(), i32>>>,
}

pub type StepResult = Result<Value, String>;

/// Whether a step acts (a menu listing or a clipboard read only looks).
pub fn is_action_step(step: &Value) -> bool {
    let op = step.get("do").and_then(Value::as_str).unwrap_or("");
    match op {
        "menu" => step.get("path").or_else(|| step.get("item")).is_some() && step.get("list").and_then(Value::as_bool) != Some(true),
        "skill" | "skills" => step.get("name").is_some(),
        _ => is_action(op),
    }
}

/// Steps that change something (the rest only look).
pub fn is_action(op: &str) -> bool {
    matches!(
        op,
        "click" | "set" | "type" | "key" | "menu" | "select" | "scroll" | "focus" | "drag" | "close" | "quit" | "window" | "takeover" | "skill" | "hide" | "unhide"
    )
}

impl Engine {
    pub fn new(data: PathBuf, out: Out, shared: Arc<Shared>) -> Engine {
        let _ = std::fs::create_dir_all(&data);
        let quirks = std::fs::read_to_string(data.join("quirks.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        Engine {
            sessions: HashMap::new(),
            observers: HashMap::new(),
            src: Source::new(),
            data,
            out,
            shared,
            quirks,
            lease: None,
            chat: String::new(),
            gen: (0, 0),
            job_total: 0,
            job_index: 0,
            clip_saved: None,
            menus: HashMap::new(),
            pressing: None,
            live: None,
            last_in_batch: true,
            pending_guard: None,
            allowed: Vec::new(),
            menu_names: HashMap::new(),
            fronted: false,
        }
    }

    // ---------- attached apps ----------

    /// Whether a running app (name, bundle id) may be operated.
    pub fn allows(&self, name: &str, bundle: &str) -> bool {
        self.allowed.is_empty() || self.allowed.iter().any(|a| a.eq_ignore_ascii_case(bundle) || a.eq_ignore_ascii_case(name))
    }

    /// Whether an app the model names (not running yet) is one of the attached apps: its bundle id
    /// or name, or a part of an attached name ("Excel" for "Microsoft Excel").
    pub fn allows_query(&self, q: &str) -> bool {
        if let Some((name, inner)) = apps::split_label(q.trim()) {
            return self.allows_query(inner) || self.allows_query(name);
        }
        let q = q.trim().trim_end_matches(".app").to_lowercase();
        self.allowed.is_empty() || (!q.is_empty() && self.allowed.iter().any(|a| *a == q || (!a.contains('.') && a.contains(&q))))
    }

    /// The error for an app outside the attached ones.
    pub fn not_attached(&self, app: &str) -> String {
        format!(
            "\"{app}\" is not attached to this chat: desktop control here may only operate {}. Ask the user to attach it in Tools → Desktop control if it is needed",
            self.allowed.join(", ")
        )
    }

    /// Checks a running app against the attached apps.
    pub fn check_app(&self, info: &apps::AppInfo) -> Result<(), String> {
        if self.allows(&info.name, &info.bundle) {
            Ok(())
        } else {
            Err(self.not_attached(&info.name))
        }
    }

    /// With attached apps, a session that has no (or a foreign) target starts on the first
    /// attached app that is running, so the model can act without a `use` step.
    fn preselect(&mut self, sess: &mut Session) {
        if self.allowed.is_empty() || sess.target.as_ref().is_some_and(|t| self.allows(&t.name, &t.bundle)) {
            return;
        }
        sess.target = None;
        let running = apps::running();
        let pick = self.allowed.iter().find_map(|a| running.iter().find(|r| r.bundle.eq_ignore_ascii_case(a) || r.name.eq_ignore_ascii_case(a)).cloned());
        if let Some(info) = pick {
            sess.target = Some(Target { pid: info.pid, name: info.name.clone(), bundle: info.bundle.clone(), pinned: None });
            self.observe_pid(info.pid);
        }
    }

    /// Puts the user's clipboard back after a call that wrote it, unless they copied something
    /// themselves meanwhile.
    pub fn restore_clipboard_if_needed(&mut self) {
        if let Some((saved, ours)) = self.clip_saved.take() {
            let now = objc2_app_kit::NSPasteboard::generalPasteboard().changeCount();
            if now == ours {
                crate::extra::restore_clipboard(&saved);
            }
        }
    }

    pub fn cancelled(&self) -> bool {
        self.shared.generation(&self.chat) != self.gen
    }

    /// Runs one tool call: `{"steps":[...]}` for `chat`.
    pub fn call(&mut self, chat: &str, args: &Value) -> Value {
        let t0 = Instant::now();
        self.chat = chat.to_string();
        self.gen = self.shared.generation(chat);
        let steps: Vec<Value> = match args.get("steps") {
            Some(Value::Array(a)) => a.clone(),
            Some(Value::String(s)) => serde_json::from_str(s).unwrap_or_default(),
            _ => Vec::new(),
        };
        if steps.is_empty() {
            return json!({ "ok": false, "results": [], "error": { "step": 0, "do": "", "message": "no steps: call with {\"steps\":[{\"do\":...}]}" } });
        }
        if steps.len() > MAX_STEPS {
            return json!({ "ok": false, "results": [], "error": { "step": 0, "do": "", "message": format!("at most {MAX_STEPS} steps per call") } });
        }
        if !ax::trusted() {
            return json!({ "ok": false, "results": [], "error": { "step": 0, "do": steps[0].get("do").and_then(Value::as_str).unwrap_or(""), "message": "OpenDive Core has no Accessibility permission. Ask the user to allow it in System Settings → Privacy & Security → Accessibility." } });
        }
        let mut sess = self.sessions.remove(chat).unwrap_or_default();
        self.preselect(&mut sess);
        self.fronted = false;
        self.job_total = steps.len();
        self.job_index = 0;
        // A step that follows closely goes on guarding the app the user was in before the first.
        let guard = match self.pending_guard.take() {
            Some((g, _)) if g.started.elapsed() < Duration::from_secs(3) && !g.user_switched() => g,
            _ => crate::guard::Guard::begin(),
        };
        let reply = self.run_steps(&mut sess, &steps, &guard, true);
        // Focus guard at the end of the call too (a late activation by the app).
        let mut reply = reply;
        if let Some(info) = guard.check_and_restore(self, &sess) {
            reply["focus_restored"] = info;
        }
        if steps.iter().any(is_action_step) && !self.fronted {
            self.pending_guard = Some((guard, chat.to_string()));
        }
        if reply["ok"] == json!(true) {
            sess.last_steps = Some(steps.clone());
        }
        reply["ms"] = json!(t0.elapsed().as_millis() as u64);
        if let Some(t) = &sess.target {
            reply["app"] = json!(t.name);
        }
        self.out.event("activity", json!({ "chat": chat, "state": "idle" }));
        sess.refs.prune();
        self.sessions.insert(chat.to_string(), sess);
        self.prune_observers();
        reply
    }

    /// Runs steps in order, stopping at the first failure. `top` marks the call's own list (not a
    /// nested takeover / skill list).
    pub fn run_steps(&mut self, sess: &mut Session, steps: &[Value], guard: &crate::guard::Guard, top: bool) -> Value {
        let mut results: Vec<Value> = Vec::new();
        let last_action = steps.iter().rposition(is_action_step);
        for (i, step) in steps.iter().enumerate() {
            if self.cancelled() {
                return json!({ "ok": false, "results": results, "error": { "step": i, "do": op_of(step), "message": "stopped by the user" }, "stopped": true });
            }
            let op = op_of(step).to_string();
            if top {
                self.job_index = i;
            }
            self.activity(sess, step);
            let t = Instant::now();
            let observe = step.get("observe").and_then(Value::as_str).map(String::from).unwrap_or_else(|| {
                if top && Some(i) == last_action && is_action_step(step) && !matches!(op.as_str(), "quit" | "takeover" | "skill") {
                    "changes".into()
                } else {
                    "none".into()
                }
            });
            // Baseline for "changes": the last snapshot of this window, else one taken now.
            let baseline = if observe == "changes" { self.baseline(sess) } else { None };
            self.last_in_batch = !top || last_action.map(|l| i >= l).unwrap_or(true);
            let res = self.dispatch(sess, &op, step, guard);
            let ms = t.elapsed().as_millis() as u64;
            match res {
                Ok(mut v) => {
                    if !v.is_object() {
                        v = json!({ "value": v });
                    }
                    if is_action(&op) && op != "takeover" && op != "skill" {
                        if let Some(info) = guard.check_and_restore(self, sess) {
                            v["focus_restored"] = info;
                        }
                    }
                    if observe == "changes" {
                        if let Some(ch) = self.changes(sess, baseline) {
                            // The window did change: the action had an effect after all.
                            if ch.get("none").is_none() && v.get("effect") == Some(&json!(false)) {
                                if let Some(o) = v.as_object_mut() {
                                    o.remove("effect");
                                    o.remove("hint");
                                }
                            }
                            v["changes"] = ch;
                        }
                    } else if observe == "snapshot" {
                        if let Ok(s) = self.snapshot_text(sess, GLIMPSE_CHARS) {
                            v["snapshot"] = json!(s);
                        }
                    }
                    v["ms"] = json!(ms);
                    self.audit(sess, &op, step, true, ms, &v);
                    results.push(v);
                }
                Err(message) => {
                    self.audit(sess, &op, step, false, ms, &json!({ "error": message }));
                    let mut reply = json!({ "ok": false, "results": results, "error": { "step": i, "do": op, "message": message } });
                    // Where things stand, so the model can continue from there.
                    if top && sess.target.is_some() && op != "use" && op != "open" {
                        if let Ok(g) = self.snapshot_text(sess, 2500) {
                            reply["glimpse"] = json!(g);
                        }
                    }
                    return reply;
                }
            }
        }
        json!({ "ok": true, "results": results })
    }

    fn dispatch(&mut self, sess: &mut Session, op: &str, step: &Value, guard: &crate::guard::Guard) -> StepResult {
        // Reading works while a button is still held down; acting and pictures wait for it.
        if !matches!(op, "use" | "view" | "read" | "get" | "frame" | "windows" | "apps" | "find" | "snapshot" | "tree" | "live") {
            self.release();
        }
        match op {
            "apps" => self.step_apps(step),
            "open" | "launch" => self.step_open(sess, step),
            "use" => self.step_use(sess, step),
            "windows" => self.step_windows(sess, step),
            "view" => self.step_view(sess, step),
            "frame" => self.step_frame(sess, step),
            "front" => self.step_front(sess),
            "snapshot" | "tree" => self.step_snapshot(sess, step),
            "find" => self.step_find(sess, step),
            "read" | "get" => self.step_read(sess, step),
            "wait" => self.step_wait(sess, step),
            "capture" | "screenshot" => self.step_capture(sess, step),
            "glance" => self.step_glance(sess, step),
            "live" => self.step_live(sess, step),
            "ocr" => self.step_ocr(sess, step),
            "menu" => self.step_menu(sess, step),
            "click" | "press" => self.step_click(sess, step),
            "set" => self.step_set(sess, step),
            "type" => self.step_type(sess, step),
            "key" | "keys" => self.step_key(sess, step),
            "select" => self.step_select(sess, step),
            "scroll" => self.step_scroll(sess, step),
            "focus" => self.step_focus(sess, step),
            "drag" => self.step_drag(sess, step),
            "close" => self.step_close(sess, step),
            "quit" => self.step_quit(sess, step),
            "hide" | "unhide" => self.step_hide(sess, step, op == "hide"),
            "window" => self.step_window(sess, step),
            "clipboard" => self.step_clipboard(step),
            "takeover" => self.step_takeover(sess, step, guard),
            "skill" | "skills" => self.step_skill(sess, step, guard),
            "if" => self.step_if(sess, step, guard),
            "" => Err("each step needs \"do\" (e.g. {\"do\":\"snapshot\"})".into()),
            other => Err(format!(
                "unknown step \"{other}\". Steps: apps, open, use, windows, snapshot, find, read, click, set, type, key, menu, select, scroll, focus, wait, capture, ocr, close, quit, window, clipboard, takeover, drag, skill, if"
            )),
        }
    }

    fn activity(&self, sess: &Session, step: &Value) {
        let app = sess.target.as_ref().map(|t| t.name.clone()).unwrap_or_default();
        self.out.event(
            "activity",
            json!({
                "chat": self.chat,
                "state": if self.lease.is_some() { "lease" } else { "running" },
                "app": app,
                "step": describe_step(step),
                "index": self.job_index + 1,
                "total": self.job_total,
                "lease_left_ms": self.lease.as_ref().map(|l| l.left_ms()),
            }),
        );
    }

    // ---------- targets ----------

    pub fn require_target(&self, sess: &Session) -> Result<Target, String> {
        let t = match sess.target.clone() {
            Some(t) => t,
            None if !self.allowed.is_empty() => {
                return Err(format!("no attached app is running: open one with {{\"do\":\"open\",\"app\":\"<name>\"}} (attached: {})", self.allowed.join(", ")))
            }
            None => return Err("no app selected: start with {\"do\":\"use\",\"app\":\"<name>\"} or {\"do\":\"open\",\"app\":\"<name>\"} ({\"do\":\"apps\"} lists running apps)".into()),
        };
        if !self.allows(&t.name, &t.bundle) {
            return Err(self.not_attached(&t.name));
        }
        // The kernel knows at once whether the process lives (AppKit's list catches up later).
        if unsafe { libc::kill(t.pid, 0) } != 0 {
            return Err(format!("{} is no longer running; open it again", t.name));
        }
        Ok(t)
    }

    /// The window steps act on: the pinned one, else the app's focused / main / first window.
    pub fn current_window(&self, sess: &Session) -> Result<El, String> {
        let t = self.require_target(sess)?;
        if let Some(w) = &t.pinned {
            if w.alive() {
                return Ok(w.clone());
            }
        }
        let app = El::app(t.pid);
        app.element("AXFocusedWindow")
            .or_else(|| app.element("AXMainWindow"))
            .or_else(|| app.windows().into_iter().next())
            // Its windows may be on another Space (the user is in a full-screen app).
            .or_else(|| app.windows_all_spaces().into_iter().next())
            .ok_or_else(|| format!("{} has no open window (open one with a menu, e.g. {{\"do\":\"menu\",\"path\":[\"File\",\"New\"]}})", t.name))
    }

    pub fn observe_pid(&mut self, pid: i32) {
        if !self.observers.contains_key(&pid) {
            if let Some(o) = Observer::new(pid) {
                self.observers.insert(pid, o);
            }
        }
    }

    fn prune_observers(&mut self) {
        let live: Vec<i32> = self.sessions.values().filter_map(|s| s.target.as_ref().map(|t| t.pid)).collect();
        self.observers.retain(|pid, _| live.contains(pid));
    }

    pub fn notes_count(&self, pid: i32) -> u64 {
        self.observers.get(&pid).map(|o| o.pending()).unwrap_or(0)
    }

    /// Lets the app react: services AX notifications until it has been quiet for `quiet_ms`
    /// (at most `max_ms`). Returns how many notifications arrived.
    pub fn settle(&mut self, pid: i32, quiet_ms: u64, max_ms: u64) -> u64 {
        let t0 = Instant::now();
        let mut last = Instant::now();
        let mut total = 0;
        let start = self.notes_count(pid);
        loop {
            pump_run_loop(0.01);
            let n = self.notes_count(pid);
            if n > start + total {
                total = n - start;
                last = Instant::now();
            }
            if last.elapsed() >= Duration::from_millis(quiet_ms) || t0.elapsed() >= Duration::from_millis(max_ms) {
                break;
            }
        }
        total
    }

    /// Presses a control and returns once the app has reacted. AppKit holds a pressed button down
    /// for 100 ms (longer for a napping app) and only then answers, though its action ran at once.
    pub fn press(&mut self, pid: i32, el: &El) -> Result<(), i32> {
        self.release();
        let before = self.notes_count(pid);
        let e = el.clone();
        let t = Instant::now();
        let Ok(h) = std::thread::Builder::new().name("press".into()).spawn(move || e.perform("AXPress")) else { return el.perform("AXPress") };
        loop {
            if h.is_finished() {
                return h.join().unwrap_or(Err(crate::ffi::kAXErrorCannotComplete));
            }
            pump_run_loop(0.003);
            // A refusal comes at once: leave time for it.
            if self.notes_count(pid) > before && t.elapsed() > Duration::from_millis(15) {
                self.pressing = Some(h);
                return Ok(());
            }
        }
    }

    /// Waits for the last press to end.
    pub fn release(&mut self) {
        if let Some(h) = self.pressing.take() {
            let _ = h.join();
        }
    }

    /// Settling after an action: a short quiet window between the steps of a batch, a longer
    /// one after the last action (its changes go back to the model).
    pub fn settle_action(&mut self, pid: i32) -> u64 {
        if self.last_in_batch {
            self.settle(pid, 70, 500)
        } else {
            self.settle(pid, 25, 250)
        }
    }

    pub fn walk_window(&self, w: &El, max_nodes: usize) -> tree::Walk {
        let clip = w.frame();
        tree::walk(w, &WalkOpts { max_nodes, clip, ..Default::default() })
    }

    /// Compact text of the current window, with a header line.
    pub fn snapshot_text(&mut self, sess: &mut Session, max_chars: usize) -> Result<String, String> {
        let t = self.require_target(sess)?;
        let w = self.current_window(sess)?;
        let walk = self.walk_window(&w, 2500);
        let r = tree::render(&walk.nodes, &mut sess.refs, t.pid, &RenderOpts { max_chars, query: None, role: None });
        let wref = sess.window_ref(&w);
        sess.last_lines.insert(wref.clone(), r.lines.clone());
        let others = self.other_windows(sess, t.pid, &w);
        Ok(format!("app \"{}\" · {} {}{}\n{}", t.name, wref, if walk.truncated { "(partial)" } else { "" }, others, r.text).replace(" \n", "\n"))
    }

    /// ` · other windows: w2 "Inspector"` for snapshot headers (empty when there are none).
    pub fn other_windows(&self, sess: &mut Session, pid: i32, current: &El) -> String {
        let list: Vec<String> = El::app(pid)
            .windows()
            .into_iter()
            .filter(|w| w != current)
            .take(8)
            .map(|w| {
                let title = w.string("AXTitle").unwrap_or_default();
                format!("{} \"{}\"", sess.window_ref(&w), title.replace('"', "'"))
            })
            .collect();
        if list.is_empty() {
            String::new()
        } else {
            format!(" · other windows: {} (switch with {{\"do\":\"use\",\"window\":\"w2\"}})", list.join(", "))
        }
    }

    fn baseline(&mut self, sess: &mut Session) -> Option<(String, Vec<String>)> {
        let w = self.current_window(sess).ok()?;
        let wref = sess.window_ref(&w);
        if let Some(l) = sess.last_lines.get(&wref) {
            return Some((wref, l.clone()));
        }
        let t = sess.target.clone()?;
        let walk = self.walk_window(&w, 2500);
        let r = tree::render(&walk.nodes, &mut sess.refs, t.pid, &RenderOpts { max_chars: 60_000, query: None, role: None });
        Some((wref, r.lines))
    }

    /// What changed in the current window since `baseline` (or a note that the window changed).
    fn changes(&mut self, sess: &mut Session, baseline: Option<(String, Vec<String>)>) -> Option<Value> {
        let t = sess.target.clone()?;
        let w = self.current_window(sess).ok()?;
        let wref = sess.window_ref(&w);
        let walk = self.walk_window(&w, 2500);
        let r = tree::render(&walk.nodes, &mut sess.refs, t.pid, &RenderOpts { max_chars: 60_000, query: None, role: None });
        sess.last_lines.insert(wref.clone(), r.lines.clone());
        match baseline {
            Some((bref, old)) if bref == wref => {
                let (added, removed) = tree::diff(&old, &r.lines, 30);
                if added.is_empty() && removed.is_empty() {
                    Some(json!({ "window": wref, "none": true }))
                } else {
                    Some(json!({ "window": wref, "added": added, "removed": removed }))
                }
            }
            _ => {
                // Another window is in front now: show it.
                let text: String = r.lines.iter().take(60).cloned().collect::<Vec<_>>().join("\n");
                Some(json!({ "window": wref, "new_window": true, "snapshot": text }))
            }
        }
    }

    /// Resolves the element a step targets: `ref` / `target` / `label` / `text` (fuzzy), `role`,
    /// `index`, an OCR ref (`o3`) or a screen point `at: [x, y]`.
    pub fn resolve(&mut self, sess: &mut Session, step: &Value, key: &str) -> Result<Resolved, String> {
        let t = self.require_target(sess)?;
        let mut role = step.get("role").and_then(Value::as_str).map(str::to_lowercase);
        let index = step.get("index").and_then(Value::as_u64).map(|i| i as usize);
        // A ref wins over other target fields; a role word given as the target is a role filter.
        let mut spec = step.get(key).cloned().or_else(|| if key == "target" { step.get("ref").cloned() } else { None });
        if key == "target" {
            let r = step.get("ref").and_then(Value::as_str).map(str::trim).unwrap_or("");
            if let Some(found) = ref_in(r) {
                spec = Some(json!(found));
            } else if let Some(tg) = spec.as_ref().and_then(Value::as_str) {
                if role.is_none() && is_role_word(tg) && ref_in(tg).is_none() {
                    role = Some(tg.trim().to_lowercase());
                    spec = step.get("label").or_else(|| step.get("name")).cloned();
                }
            }
        }
        let spec = match spec {
            Some(v) => v,
            None if key == "target" => {
                if let Some(at) = step.get("at").filter(|v| v.is_array()) {
                    json!({ "at": at })
                } else if let Some(l) = step.get("label").or_else(|| step.get("name")).or_else(|| {
                    // For "type" and "set", "text"/"value" is what goes in, not a name.
                    (!matches!(op_of(step), "type" | "set" | "clipboard")).then(|| step.get("text")).flatten()
                }) {
                    l.clone()
                } else if let Some(r) = step.get("role").and_then(Value::as_str) {
                    // Only a role: the focused element of that role, else the first one.
                    let w = self.current_window(sess)?;
                    let walk = self.walk_window(&w, 3000);
                    let paths = tree::paths(&walk.nodes);
                    let rl = r.to_lowercase();
                    let matches: Vec<usize> = walk.nodes.iter().enumerate().filter(|(_, n)| n.short_role() == rl || n.short_role().contains(rl.as_str()) || n.role.to_lowercase().contains(rl.as_str())).map(|(i, _)| i).collect();
                    let pick = match index {
                        Some(k) => matches.get(k).copied(),
                        None => matches.iter().copied().find(|&i| walk.nodes[i].focused).or_else(|| matches.first().copied()),
                    }
                    .ok_or_else(|| format!("no {r} in this window"))?;
                    let n = &walk.nodes[pick];
                    let rf = sess.refs.get_or_add(n, t.pid, &paths[pick]);
                    return Ok(Resolved { el: Some(n.el.clone()), node: Some(n.clone()), desc: tree::describe(n), point: None, matched: None, r#ref: Some(rf) });
                } else {
                    return Err("this step needs a target: \"ref\" (e.g. \"e12\"), \"label\" (visible text), \"role\" or \"at\": [x, y]".into());
                }
            }
            None => return Err(format!("this step needs \"{key}\"")),
        };
        if let Some(at) = spec.get("at").or_else(|| spec.as_array().map(|_| &spec)) {
            let xy: Vec<f64> = at.as_array().map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
            if xy.len() != 2 {
                return Err("\"at\" is [x, y] in screen points".into());
            }
            let p = CGPoint { x: xy[0], y: xy[1] };
            let el = El::app(t.pid).element_at(p.x, p.y);
            return Ok(Resolved { el, node: None, point: Some(p), desc: format!("point ({:.0}, {:.0})", p.x, p.y), matched: None, r#ref: None });
        }
        let mut s = spec.as_str().map(str::trim).unwrap_or_default().to_string();
        if s.is_empty() {
            return Err("empty target".into());
        }
        // A whole glimpse line (`button "Save" e12`): its ref, else its quoted name.
        if !is_ref(&s) {
            if let Some(r) = ref_in(&s) {
                s = r;
            } else if let Some(q) = quoted(&s) {
                s = q;
            }
        }
        // Element ref.
        if is_ref(&s) {
            let entry = sess.refs.get(&s).cloned().ok_or_else(|| format!("unknown ref {s}: take a snapshot first (refs come from snapshot, find or changes)"))?;
            if entry.el.alive() {
                let node = read_one(&entry.el);
                // The plan was made for a control that read like this; tables reuse their rows and
                // apps relabel buttons, so make sure it still is that control.
                if let (Some(want), Some(n)) = (step.get("expect").and_then(Value::as_str), &node) {
                    let now = crate::view::identity(&entry.el, n);
                    if now != want {
                        return Err(format!("changed: {s} was {want} and is now {now}"));
                    }
                }
                return Ok(Resolved { el: Some(entry.el.clone()), desc: node.as_ref().map(tree::describe).unwrap_or(entry.label.clone()), node, point: None, matched: None, r#ref: Some(s) });
            }
            // Re-find a rebuilt element by its path and name in the current window.
            if let Ok(w) = self.current_window(sess) {
                let walk = self.walk_window(&w, 2500);
                let paths = tree::paths(&walk.nodes);
                let hit = walk.nodes.iter().enumerate().find(|(i, n)| paths[*i] == entry.path && n.label() == entry.label).or_else(|| {
                    let same: Vec<_> = walk.nodes.iter().enumerate().filter(|(_, n)| n.role == entry.role && !entry.label.is_empty() && n.label() == entry.label).collect();
                    (same.len() == 1).then(|| same[0])
                });
                if let Some((_, n)) = hit {
                    let r = sess.refs.get_or_add(n, t.pid, &entry.path);
                    return Ok(Resolved { el: Some(n.el.clone()), node: Some(n.clone()), desc: tree::describe(n), point: None, matched: Some(format!("{s} was rebuilt; now {r}")), r#ref: Some(r) });
                }
            }
            return Err(format!("{s} ({}) no longer exists; take a new snapshot", entry.label));
        }
        // OCR ref: a point (and whatever element is there).
        if s.starts_with('o') && s[1..].chars().all(|c| c.is_ascii_digit()) && s.len() > 1 {
            let (rect, text) = sess.ocr.get(&s).cloned().ok_or_else(|| format!("unknown OCR ref {s}: run {{\"do\":\"ocr\"}} first"))?;
            let p = rect.center();
            let el = El::app(t.pid).element_at(p.x, p.y);
            return Ok(Resolved { el, node: None, point: Some(p), desc: format!("text \"{text}\""), matched: None, r#ref: Some(s) });
        }
        // Window ref as a target (e.g. close w2).
        if s.starts_with('w') && s[1..].chars().all(|c| c.is_ascii_digit()) && s.len() > 1 {
            if let Some(w) = sess.windows.get(&s).cloned() {
                return Ok(Resolved { el: Some(w.clone()), node: read_one(&w), point: None, desc: format!("window {s}"), matched: None, r#ref: Some(s) });
            }
        }
        // Visible name (fuzzy), best actionable match in the current window.
        let w = self.current_window(sess)?;
        let walk = self.walk_window(&w, 3000);
        let paths = tree::paths(&walk.nodes);
        let mut scored: Vec<(f64, usize)> = walk
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| role.as_ref().map(|r| n.short_role() == *r || n.short_role().contains(r.as_str()) || n.role.to_lowercase().contains(r.as_str())).unwrap_or(true))
            .filter_map(|(i, n)| {
                let sc = tree::score(n, &s);
                if sc <= 0.0 {
                    return None;
                }
                let bonus = if tree::actionable(&n.role) { 0.08 } else { 0.0 } + if n.enabled { 0.02 } else { 0.0 };
                Some((sc + bonus, i))
            })
            .collect();
        scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap().then(a.1.cmp(&b.1)));
        if scored.is_empty() {
            return Err(format!("nothing named \"{s}\"{} in this window; use find or snapshot to see what is there", role.map(|r| format!(" (role {r})")).unwrap_or_default()));
        }
        let pick = match index {
            Some(k) => scored.get(k).copied().ok_or_else(|| format!("only {} match(es) for \"{s}\"", scored.len()))?,
            None => scored[0],
        };
        let n = &walk.nodes[pick.1];
        let r = sess.refs.get_or_add(n, t.pid, &paths[pick.1]);
        let label = n.label();
        let matched = (tree::norm_text(&label) != tree::norm_text(&s)).then(|| if label.is_empty() { tree::describe(n) } else { label.clone() });
        Ok(Resolved { el: Some(n.el.clone()), node: Some(n.clone()), desc: tree::describe(n), point: None, matched, r#ref: Some(r) })
    }

    // ---------- bookkeeping ----------

    fn audit(&self, sess: &Session, op: &str, step: &Value, ok: bool, ms: u64, res: &Value) {
        let mut s = step.clone();
        // Typed or set text is logged as its length only.
        for k in ["text", "value"] {
            if let Some(v) = s.get(k) {
                let n = v.as_str().map(|t| t.chars().count()).unwrap_or_else(|| v.to_string().len());
                s[k] = json!(format!("<{n} chars>"));
            }
        }
        if let Some(st) = s.get_mut("steps") {
            *st = json!(format!("<{} nested steps>", st.as_array().map(|a| a.len()).unwrap_or(0)));
        }
        let line = json!({
            "ts": chrono_now(),
            "chat": self.chat,
            "app": sess.target.as_ref().map(|t| t.bundle.clone()),
            "do": op,
            "step": s,
            "ok": ok,
            "ms": ms,
            "tier": res.get("tier"),
            "error": res.get("error"),
            "focus_restored": res.get("focus_restored").is_some(),
            "lease": self.lease.is_some(),
        });
        let path = self.data.join("audit.jsonl");
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(f, "{line}");
        }
    }

    pub fn quirk(&mut self, bundle: &str, key: &str) {
        if bundle.is_empty() {
            return;
        }
        let e = self.quirks.entry(bundle.to_string()).or_default();
        let n = e.get(key).and_then(Value::as_u64).unwrap_or(0) + 1;
        e.insert(key.to_string(), json!(n));
        let _ = std::fs::write(self.data.join("quirks.json"), serde_json::to_string_pretty(&self.quirks).unwrap_or_default());
    }

    /// What this helper learned about an app (e.g. "steals_focus"), for the model.
    pub fn quirks_of(&self, bundle: &str) -> Vec<String> {
        self.quirks.get(bundle).map(|m| m.iter().filter(|(_, v)| v.as_u64().unwrap_or(0) > 0).map(|(k, _)| k.clone()).collect()).unwrap_or_default()
    }

    /// Input destination for the current step: the target process, or the HID stream in a lease.
    pub fn dest(&self, pid: i32) -> Dest {
        if self.lease.is_some() {
            Dest::Hid
        } else {
            Dest::Pid(pid)
        }
    }

    /// In a takeover, real pointer input goes wherever the screen has it: refuses unless every
    /// point is over a window of the target app (raising its window once if needed).
    pub fn ensure_reachable(&self, pid: i32, points: &[CGPoint], window: Option<&El>) -> Result<(), String> {
        if self.lease.is_none() {
            return Ok(());
        }
        // Window managers (Stage Manager) animate windows into place: keep checking for a while,
        // raising the app's window again now and then.
        let t0 = Instant::now();
        let mut raised = Instant::now() - Duration::from_secs(1);
        loop {
            let blocked: Vec<String> = points
                .iter()
                .filter_map(|p| match apps::window_at(*p) {
                    Some((owner, _, _)) if owner == pid => None,
                    Some((_, _, name)) => Some(format!("{name} at ({:.0}, {:.0})", p.x, p.y)),
                    None => Some(format!("no window at ({:.0}, {:.0})", p.x, p.y)),
                })
                .collect();
            if blocked.is_empty() {
                return Ok(());
            }
            if t0.elapsed() > Duration::from_millis(1500) {
                return Err(format!("not done: another window would get the real mouse input ({}); nothing was clicked", blocked.join(", ")));
            }
            if raised.elapsed() > Duration::from_millis(500) {
                apps::activate_all(pid);
                if let Some(w) = window {
                    let _ = w.perform("AXRaise");
                }
                raised = Instant::now();
            }
            std::thread::sleep(Duration::from_millis(60));
        }
    }

    /// Waits briefly while the user is typing, so injected keys never interleave with theirs.
    pub fn yield_to_typing(&self) {
        if self.lease.is_some() {
            return;
        }
        let t0 = Instant::now();
        while input::idle_keyboard_secs() < 0.3 && t0.elapsed() < Duration::from_millis(1000) {
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// After the reply: keeps the focus guard of an acting call watching for a late activation.
    pub fn linger_guard(&mut self, mut busy: impl FnMut() -> bool) {
        let Some((guard, chat)) = self.pending_guard.take() else { return };
        let Some(sess) = self.sessions.remove(&chat) else { return };
        self.chat = chat.clone();
        let (info, interrupted) = guard.watch(self, &sess, 400, &mut busy);
        if interrupted {
            self.pending_guard = Some((guard, chat.clone()));
        }
        if let Some(info) = info {
            self.out.event("activity", json!({ "chat": chat, "state": "idle", "focus_restored": info }));
            self.audit(&sess, "guard", &json!({ "do": "guard" }), true, 0, &json!({ "focus_restored": info }));
        }
        self.sessions.insert(chat, sess);
    }
}

/// The ref at the end of a glimpse line or a bare ref: `button "Save" e12` → `e12`.
pub fn ref_in(s: &str) -> Option<String> {
    let last = s.trim().trim_end_matches([',', '.', ';', ')']).rsplit(|c: char| c.is_whitespace() || c == '(').next()?;
    let ok = last.len() > 1 && matches!(last.as_bytes()[0], b'e' | b'o' | b'w') && last[1..].chars().all(|c| c.is_ascii_digit());
    ok.then(|| last.to_string())
}

/// The quoted name in `button "Save"`.
fn quoted(s: &str) -> Option<String> {
    let a = s.find('"')?;
    let b = s[a + 1..].find('"')? + a + 1;
    let q = s[a + 1..b].trim();
    (!q.is_empty() && s[..a].trim().chars().all(|c| c.is_ascii_lowercase() || c == '-')).then(|| q.to_string())
}

/// Words that name a kind of element rather than a particular one.
fn is_role_word(s: &str) -> bool {
    matches!(
        s.trim().to_lowercase().as_str(),
        "text-field" | "text field" | "textfield" | "text-area" | "button" | "checkbox" | "radio" | "popup" | "combo-box" | "slider" | "stepper" | "table" | "row" | "list" | "tabs" | "tab" | "link" | "search-field" | "secure-field" | "window" | "menu-button" | "image" | "text" | "outline"
    )
}

pub fn is_ref(s: &str) -> bool {
    s.len() > 1 && s.starts_with('e') && s[1..].chars().all(|c| c.is_ascii_digit())
}

pub fn op_of(step: &Value) -> &str {
    step.get("do").and_then(Value::as_str).unwrap_or("")
}

/// One node read on its own (for a ref target).
pub fn read_one(el: &El) -> Option<Node> {
    let walk = tree::walk(el, &WalkOpts { max_nodes: 1, max_depth: 0, deadline: Duration::from_millis(500), clip: None });
    walk.nodes.into_iter().next()
}

/// Short human text for a step (activity HUD, approvals).
pub fn describe_step(step: &Value) -> String {
    let op = op_of(step);
    let target = ["ref", "target", "label", "text", "app", "keys", "query"]
        .iter()
        .find_map(|k| step.get(*k).and_then(Value::as_str).map(|v| (*k, v.to_string())));
    match (op, target) {
        ("type", _) => format!("type {} chars", step.get("text").and_then(Value::as_str).map(|t| t.chars().count()).unwrap_or(0)),
        ("set", Some((_, t))) => format!("set {t}"),
        ("menu", _) => format!("menu {}", step.get("path").map(|p| p.to_string()).unwrap_or_default()),
        (op, Some((_, t))) => format!("{op} {}", tree::clip(&t, 40)),
        (op, None) => op.to_string(),
    }
}

pub fn chrono_now() -> String {
    let d = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    format!("{}.{:03}", d.as_secs(), d.subsec_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refs_come_out_of_glimpse_lines() {
        assert_eq!(ref_in("e12").as_deref(), Some("e12"));
        assert_eq!(ref_in("button \"All Clear\" e1").as_deref(), Some("e1"));
        assert_eq!(ref_in("text-field \"To\" e7 value=\"x\"").as_deref(), None);
        assert_eq!(ref_in("o3").as_deref(), Some("o3"));
        assert_eq!(ref_in("w2").as_deref(), Some("w2"));
        assert_eq!(ref_in("Save"), None);
        assert_eq!(ref_in("e"), None);
        assert_eq!(quoted("button \"Save As…\"").as_deref(), Some("Save As…"));
        assert_eq!(quoted("He said \"hi\""), None);
    }

    #[test]
    fn role_words_are_not_names() {
        assert!(is_role_word("text-field"));
        assert!(is_role_word("Button"));
        assert!(!is_role_word("Submit"));
        assert!(!is_role_word("Full name"));
    }

    #[test]
    fn steps_that_act() {
        assert!(is_action_step(&json!({ "do": "click", "label": "OK" })));
        assert!(!is_action_step(&json!({ "do": "menu" })));
        assert!(!is_action_step(&json!({ "do": "menu", "path": ["File"], "list": true })));
        assert!(is_action_step(&json!({ "do": "menu", "path": ["File", "New"] })));
        assert!(!is_action_step(&json!({ "do": "skill", "list": true })));
        assert!(is_action_step(&json!({ "do": "skill", "name": "x" })));
        assert!(!is_action_step(&json!({ "do": "snapshot" })));
    }

    #[test]
    fn steps_are_described_without_their_text() {
        assert_eq!(describe_step(&json!({ "do": "type", "text": "secret words" })), "type 12 chars");
        assert_eq!(describe_step(&json!({ "do": "click", "label": "Submit" })), "click Submit");
        assert_eq!(describe_step(&json!({ "do": "menu", "path": ["File", "Save"] })), "menu [\"File\",\"Save\"]");
    }
}
