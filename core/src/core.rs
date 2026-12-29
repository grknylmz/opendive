//! The core's state and the messages it exchanges with the app.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use opendive_hands::watch::{UserEvent, Watcher};
use opendive_hands::{apps, Hands};
use serde_json::{json, Value};

use crate::config::Store;
use crate::formats::{self, Endpoint, Event, Format, Msg};
use crate::llama::{self, Llama};
use crate::providers::Registry;
use crate::runner::{Handle, In, Past, Run, Undo, SESSION};
use crate::store::{self, Downloads};
use crate::view::View;

const OWN_BUNDLE: &str = "app.opendive.OpenDive";

/// Apps on this Mac by name.
#[derive(Clone, Default)]
pub struct Apps(Arc<Mutex<Vec<String>>>);

impl Apps {
    pub fn scan(&self) {
        let home = std::env::var("HOME").unwrap_or_default();
        let mut out: Vec<String> = vec!["Finder".into()];
        for d in ["/Applications", "/Applications/Utilities", "/System/Applications", "/System/Applications/Utilities", &format!("{home}/Applications")] {
            for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                if let Some(n) = e.file_name().to_string_lossy().strip_suffix(".app") {
                    out.push(n.to_string());
                }
            }
        }
        out.sort();
        out.dedup();
        *self.0.lock().unwrap() = out;
    }

    /// The installed app a spoken name means: the whole name, or a word of it that only one app has.
    pub fn find(&self, name: &str) -> Option<String> {
        let want = opendive_hands::tree::norm_text(name);
        if want.is_empty() {
            return None;
        }
        let all = self.0.lock().unwrap();
        let norm = |s: &String| opendive_hands::tree::norm_text(s);
        if let Some(a) = all.iter().find(|a| norm(a) == want) {
            return Some(a.clone());
        }
        let near: Vec<&String> = all.iter().filter(|a| norm(a).ends_with(&format!(" {want}")) || norm(a).starts_with(&format!("{want} "))).collect();
        (near.len() == 1).then(|| near[0].clone())
    }
}

#[derive(Clone)]
struct Mark {
    id: u64,
    kind: String,
    r#ref: Option<String>,
    frame: [f64; 4],
    text: String,
    visible: bool,
}

pub struct Ctx {
    pub hands: Hands,
    pub rt: tokio::runtime::Handle,
    pub http: reqwest::Client,
    pub llama: Llama,
    pub registry: Registry,
    pub settings: Store,
    pub downloads: Downloads,
    pub apps: Apps,
    pub tasks: crate::tasks::Tasks,
    /// The steps of the last finished request, to keep or run again.
    pub last: Mutex<Option<crate::tasks::Task>>,
    pub past: Mutex<Past>,
    pub undo: Mutex<Vec<Undo>>,
    /// Shows what the planner was asked and wrote (`OPENDIVE_DEBUG`); never on in the app.
    pub debug: bool,
    /// For comparisons: works as if the decision model were missing.
    no_decision: bool,
    out: Box<dyn Fn(Value) + Send + Sync>,
    run: Mutex<Option<Handle>>,
    marks: Mutex<Vec<Mark>>,
    decided: Mutex<HashMap<String, (String, f64)>>,
    ids: AtomicU64,
    reviving: AtomicBool,
    /// Keys typed into OpenDive's own bar are not the user using the app.
    bar_focused: AtomicBool,
    watcher: Mutex<Option<Watcher>>,
    warm: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

pub fn client() -> reqwest::Client {
    reqwest::Client::builder().connect_timeout(Duration::from_secs(8)).pool_idle_timeout(Duration::from_secs(300)).tcp_nodelay(true).user_agent(concat!("OpenDive/", env!("CARGO_PKG_VERSION"))).build().expect("http client")
}

impl Ctx {
    pub fn new(rt: tokio::runtime::Handle, out: Box<dyn Fn(Value) + Send + Sync>) -> Arc<Ctx> {
        llama::reap();
        let hands = Hands::start(crate::config::home().join("hands"), opendive_hands::Out(Arc::new(|_, _| {})));
        let ctx = Arc::new(Ctx {
            hands,
            rt,
            http: client(),
            llama: Llama::default(),
            registry: Registry::load(),
            settings: Store::load(),
            downloads: Downloads::default(),
            apps: Apps::default(),
            tasks: crate::tasks::Tasks::load(),
            last: Mutex::default(),
            past: Mutex::default(),
            undo: Mutex::default(),
            no_decision: std::env::var_os("OPENDIVE_NO_DECISION").is_some(),
            debug: std::env::var_os("OPENDIVE_DEBUG").is_some(),
            out,
            run: Mutex::default(),
            marks: Mutex::default(),
            decided: Mutex::default(),
            ids: AtomicU64::new(1),
            reviving: AtomicBool::new(false),
            bar_focused: AtomicBool::new(false),
            watcher: Mutex::default(),
            warm: Mutex::default(),
        });
        let c = ctx.clone();
        std::thread::spawn(move || c.apps.scan());
        let c = Arc::downgrade(&ctx);
        *ctx.watcher.lock().unwrap() = Some(Watcher::start(move |e| {
            if let Some(c) = c.upgrade() {
                c.user_did(e);
            }
        }));
        ctx
    }

    pub fn emit(&self, v: Value) {
        (self.out)(v);
    }

    pub fn next_id(&self) -> u64 {
        self.ids.fetch_add(1, Ordering::SeqCst)
    }

    pub fn system(&self) -> String {
        let own = self.settings.get().instructions;
        if own.trim().is_empty() { crate::plan::SYSTEM.into() } else { format!("{}\n\nThe user's standing preferences:\n{}", crate::plan::SYSTEM, own.trim()) }
    }

    // ---------- the user's own input ----------

    fn user_did(&self, e: UserEvent) {
        let Some(h) = self.run.lock().unwrap().clone() else { return };
        let target = h.pid.load(Ordering::SeqCst);
        match e {
            UserEvent::DoubleEscape => self.stop(),
            UserEvent::Key { front } if front == Some(target) && !self.bar_focused.load(Ordering::SeqCst) => h.paused.store(true, Ordering::SeqCst),
            UserEvent::Click { pid } if pid == Some(target) => h.paused.store(true, Ordering::SeqCst),
            _ => {}
        }
    }

    pub fn stop(&self) {
        if let Some(h) = self.run.lock().unwrap().as_ref() {
            h.cancel.store(true, Ordering::SeqCst);
            // Nothing further is started from here on; a step already sent to the app may still end.
            self.emit(json!({ "event": "state", "id": h.id, "state": "stopping" }));
            self.hands.stop();
            let _ = h.tx.send(In::Stop);
        }
    }

    // ---------- looking ----------

    /// The app the user is in, not counting OpenDive itself.
    fn front_app(&self) -> Option<apps::AppInfo> {
        let front = apps::frontmost_pid().and_then(apps::by_pid);
        if let Some(a) = front.filter(|a| a.bundle != OWN_BUNDLE) {
            return Some(a);
        }
        // Our own window is in front: the topmost window behind it.
        apps::window_list(true).into_iter().filter(|w| w.layer == 0 && w.frame[2] > 80.0).find_map(|w| apps::by_pid(w.pid).filter(|a| a.bundle != OWN_BUNDLE))
    }

    pub fn view_front(&self) -> Result<View, String> {
        let aim = std::env::var("OPENDIVE_TARGET").ok().or_else(|| std::fs::read_to_string(crate::config::home().join("target")).ok());
        let a = match aim.and_then(|t| apps::find(t.trim())) {
            // Tests aim at an app without bringing it forward.
            Some(a) => a,
            None => self.front_app().ok_or("no app is open")?,
        };
        let r = self.hands.call(SESSION, json!([{ "do": "use", "pid": a.pid, "app": a.pid.to_string(), "look": false }, { "do": "view" }]));
        if r["ok"] == json!(true) {
            Ok(View::from(&r["results"][1]))
        } else {
            Err(r["error"]["message"].as_str().unwrap_or("the window cannot be read").into())
        }
    }

    /// The bar opened: read the window, so a local planner has it before the request arrives. An
    /// online provider only gets its connection opened; nothing is sent.
    pub fn prepare(self: &Arc<Self>) {
        if self.run.lock().unwrap().is_some() {
            return;
        }
        let c = self.clone();
        std::thread::spawn(move || {
            let model = c.settings.get().model;
            if let Some((p, m)) = model.split_once('/').filter(|(p, _)| *p != "local") {
                if let Ok(e) = c.registry.endpoint(p, m) {
                    let http = c.http.clone();
                    c.rt.spawn(async move {
                        let _ = http.head(&e.base).timeout(Duration::from_secs(5)).send().await;
                    });
                }
                return;
            }
            let (Some(e), Ok(v)) = (c.llama.endpoint(), c.view_front()) else { return };
            if c.run.lock().unwrap().is_none() {
                let t = c.rt.spawn(llama::read_ahead(c.http.clone(), e, c.system(), crate::runner::window_part(&v)));
                if let Some(old) = c.warm.lock().unwrap().replace(t) {
                    old.abort();
                }
            }
        });
    }

    // ---------- models ----------

    /// The active planner; loads a local one when it is not running yet.
    pub fn planner(&self, state: impl Fn(&str)) -> Result<Endpoint, String> {
        let model = self.settings.get().model;
        let Some((p, m)) = model.split_once('/') else { return Err("Choose a model first: open Settings, then Models".into()) };
        if p != "local" {
            return self.registry.endpoint(p, m);
        }
        if self.llama.endpoint().is_none_or(|e| e.model != m) {
            state("loading");
        }
        self.llama.ensure(&self.rt, &self.http, m)?;
        self.llama.endpoint().ok_or("The model is not running".into())
    }

    /// Asks the decision model one question; the same question is not asked twice.
    pub fn decide(self: &Arc<Self>, state: Value, question: &str, options: &[(&str, &str)], within_ms: u64) -> Option<(String, f64)> {
        if self.no_decision {
            return None;
        }
        let Some(at) = self.llama.decision() else {
            self.revive();
            return None;
        };
        let key = format!("{state}|{question}|{options:?}");
        if let Some(a) = self.decided.lock().unwrap().get(&key) {
            return Some(a.clone());
        }
        let t0 = Instant::now();
        let o: Vec<(String, String)> = options.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        let a = self.rt.block_on(llama::decide(&self.http, at, state, question, &o, Duration::from_millis(within_ms)));
        self.emit(json!({ "event": "timing", "stage": "decision", "ms": t0.elapsed().as_millis() as u64, "answer": a }));
        if let Some(a) = &a {
            let mut d = self.decided.lock().unwrap();
            if d.len() > 500 {
                d.clear();
            }
            d.insert(key, a.clone());
        }
        a
    }

    /// Starts the decision model again when it is gone. Until it is back, unclear steps are asked
    /// about, as without it.
    fn revive(self: &Arc<Self>) {
        if store::installed("decision").is_none() || self.reviving.swap(true, Ordering::SeqCst) {
            return;
        }
        let c = self.clone();
        std::thread::spawn(move || {
            let r = c.llama.ensure(&c.rt, &c.http, "decision");
            c.emit(json!({ "event": "model", "which": "decision", "state": if r.is_ok() { "ready" } else { "failed" }, "text": r.err() }));
            // Not over and over, should it fail each time.
            std::thread::sleep(Duration::from_secs(2));
            c.reviving.store(false, Ordering::SeqCst);
        });
    }

    /// Loads the local models in the background.
    pub fn load_models(self: &Arc<Self>) {
        let c = self.clone();
        std::thread::spawn(move || {
            for (what, pkg) in [("decision", "decision".to_string()), ("planner", c.settings.get().model.strip_prefix("local/").unwrap_or("").to_string())] {
                if pkg.is_empty() || store::installed(&pkg).is_none() {
                    continue;
                }
                c.emit(json!({ "event": "model", "which": what, "state": "loading" }));
                let r = c.llama.ensure(&c.rt, &c.http, &pkg);
                // The first real answer is slow: spend it on a warm-up.
                if r.is_ok() && what == "decision" {
                    c.decide(json!({ "a": 1 }), "Is a one?", &[("yes", "it is"), ("no", "it is not")], 5000);
                } else if r.is_ok() {
                    if let Some(e) = c.llama.endpoint() {
                        let (tx, _rx) = mpsc::channel();
                        c.rt.block_on(formats::stream(c.http.clone(), e, c.system(), vec![Msg::user("Window:\n")], 1, tx));
                    }
                }
                c.emit(json!({ "event": "model", "which": what, "state": if r.is_ok() { "ready" } else { "failed" }, "text": r.err() }));
            }
        });
    }

    /// Plans one made-up window: the time to the first step, and whether the plan was right.
    pub fn test(&self, ep: Endpoint) -> Value {
        let view = "Window:\napp \"Slides\", window \"Quarterly review\"\nmenus: File, Edit, Format, View\ne4 button \"Share\"\ne7 button \"Save\"\ne12 popup \"Chart type\" value=\"Line\"\ne15 popup \"Legend position\" value=\"Right\"\ne18 checkbox \"Show grid\" checked\ne20 text \"Rentals per quarter\"\n\nRequest: Make it a bar chart, put the legend at the bottom and save";
        let (tx, rx) = mpsc::channel();
        let t0 = Instant::now();
        let task = self.rt.spawn(formats::stream(self.http.clone(), ep, self.system(), vec![Msg::user(view)], 200, tx));
        let mut lines = crate::plan::Lines::default();
        let (mut all, mut first) = (Vec::new(), None);
        for e in rx {
            match e {
                Event::Text(s) => all.extend(lines.push(&s)),
                Event::End => all.extend(lines.finish()),
                Event::Error { message, .. } => return json!({ "ok": false, "text": message }),
                _ => {}
            }
            if first.is_none() && !all.is_empty() {
                first = Some(t0.elapsed().as_millis() as u64);
            }
        }
        task.abort();
        let right = all.len() >= 3 && all[0] == "select e12 \"Bar\"" && all[1] == "select e15 \"Bottom\"" && matches!(all[2].as_str(), "click e7" | "key cmd+s" | "menu File > Save");
        json!({ "ok": true, "first_ms": first, "total_ms": t0.elapsed().as_millis() as u64, "right": right, "plan": all })
    }

    // ---------- marks ----------

    pub fn mark(self: &Arc<Self>, kind: &str, r: Option<String>, frame: [f64; 4], text: &str) {
        let m = Mark { id: self.next_id(), kind: kind.into(), r#ref: r, frame, text: text.into(), visible: true };
        let mut all = self.marks.lock().unwrap();
        let follow = all.iter().all(|m| m.r#ref.is_none()) && m.r#ref.is_some();
        all.push(m);
        self.draw(&all);
        drop(all);
        if follow {
            // Marks stay on their controls when windows move or scroll.
            let c = self.clone();
            std::thread::spawn(move || loop {
                std::thread::sleep(Duration::from_millis(120));
                let refs: Vec<(u64, String)> = c.marks.lock().unwrap().iter().filter_map(|m| Some((m.id, m.r#ref.clone()?))).collect();
                if refs.is_empty() {
                    return;
                }
                let mut changed = false;
                for (id, r) in refs {
                    let v = c.hands.one(SESSION, json!({ "do": "frame", "ref": r }));
                    let mut all = c.marks.lock().unwrap();
                    let Some(m) = all.iter_mut().find(|m| m.id == id) else { continue };
                    let (f, vis) = match &v {
                        Ok(v) => (serde_json::from_value(v["frame"].clone()).unwrap_or(m.frame), v["visible"] == json!(true)),
                        Err(_) => (m.frame, false),
                    };
                    if f != m.frame || vis != m.visible {
                        m.frame = f;
                        m.visible = vis;
                        changed = true;
                    }
                }
                if changed {
                    c.draw(&c.marks.lock().unwrap());
                }
            });
        }
    }

    fn draw(&self, marks: &[Mark]) {
        self.emit(json!({ "event": "draw", "marks": marks.iter().filter(|m| m.visible).map(|m| json!({ "id": m.id, "kind": m.kind, "frame": m.frame, "text": m.text })).collect::<Vec<_>>() }));
    }

    pub fn clear_marks(&self) {
        let mut m = self.marks.lock().unwrap();
        if !m.is_empty() {
            m.clear();
            self.draw(&m);
        }
    }

    // ---------- requests ----------

    pub fn finished(&self, id: u64) {
        let mut r = self.run.lock().unwrap();
        if r.as_ref().is_some_and(|h| h.id == id) {
            *r = None;
            if let Some(w) = self.watcher.lock().unwrap().as_ref() {
                w.set(false);
            }
        }
    }

    pub fn request(self: &Arc<Self>, id: u64, text: &str) {
        // A new request replaces the running one; what that one did is passed on.
        let old = self.run.lock().unwrap().clone();
        if let Some(h) = old {
            self.stop();
            let t = Instant::now();
            while self.run.lock().unwrap().as_ref().is_some_and(|r| r.id == h.id) && t.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        self.clear_marks();
        let (tx, rx) = mpsc::channel();
        let h = Handle { id, text: text.trim().into(), cancel: Arc::default(), paused: Arc::default(), pid: Arc::new(AtomicI32::new(0)), tx };
        *self.run.lock().unwrap() = Some(h.clone());
        if let Some(w) = self.watcher.lock().unwrap().as_ref() {
            w.set(true);
        }
        let c = self.clone();
        std::thread::Builder::new()
            .name("run".into())
            .spawn(move || {
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| Run::new(c.clone(), h, rx).go()));
                if r.is_err() {
                    c.finished(id);
                    c.emit(json!({ "event": "result", "id": id, "result": "failed", "text": "OpenDive ran into an internal error" }));
                }
            })
            .expect("run thread");
    }

    fn tell(&self, m: In) {
        if let Some(h) = self.run.lock().unwrap().as_ref() {
            let _ = h.tx.send(m);
        }
    }

    pub fn send_status(&self) {
        let s = self.settings.get();
        self.emit(json!({ "event": "status", "version": env!("CARGO_PKG_VERSION"), "permissions": opendive_hands::permissions(), "settings": s, "models": store::status(&self.downloads), "tasks": self.tasks.names(),
            "groups": self.registry.groups(&s), "memory_gb": store::memory_gb(), "engine": { "decision": self.llama.decision().is_some(), "planner": self.llama.endpoint().map(|e| e.model) } }));
    }

    /// One message from the app.
    pub fn handle(self: &Arc<Self>, m: &Value) {
        let str = |k: &str| m[k].as_str().unwrap_or("").to_string();
        match m["do"].as_str().unwrap_or("") {
            "status" => self.send_status(),
            "open" => self.prepare(),
            "bar" => self.bar_focused.store(m["focused"] == json!(true), Ordering::SeqCst),
            "partial" => {
                // Unfinished speech may only start harmless preparation: launching a named app
                // behind the others.
                let c = self.clone();
                let text = str("text");
                std::thread::spawn(move || {
                    if let crate::router::Route::Reflex(crate::router::Reflex::Open(app)) = crate::router::route(&text, |n| c.apps.find(n)) {
                        if apps::find(&app).is_none() {
                            c.hands.call("prepare", json!([{ "do": "open", "app": app, "look": false, "timeout": 1 }]));
                        }
                    }
                });
            }
            "request" => {
                let id = m["id"].as_u64().unwrap_or_else(|| self.next_id());
                if str("text").trim().is_empty() {
                    return;
                }
                self.request(id, &str("text"));
            }
            "stop" => self.stop(),
            "continue" => self.tell(In::Continue),
            "approve" => self.tell(In::Approve(m["key"].as_u64().unwrap_or(0))),
            "decline" => self.tell(In::Decline),
            "undo" => self.request(m["id"].as_u64().unwrap_or_else(|| self.next_id()), "undo"),
            "clear" => match m["mark"].as_u64() {
                Some(id) => {
                    let mut all = self.marks.lock().unwrap();
                    all.retain(|x| x.id != id);
                    self.draw(&all);
                }
                None => self.clear_marks(),
            },
            "remember" => {
                if let Some(mut t) = self.last.lock().unwrap().clone() {
                    if !str("name").trim().is_empty() {
                        t.name = str("name").trim().into();
                    }
                    self.tasks.keep(t);
                }
                self.send_status();
            }
            "forget_task" => {
                self.tasks.forget(&str("name"));
                self.send_status();
            }
            "forget" => {
                *self.past.lock().unwrap() = Past::default();
                self.undo.lock().unwrap().clear();
            }
            "settings" => {
                let before = self.settings.get();
                let mut v = serde_json::to_value(&before).unwrap_or_default();
                for (k, x) in m["set"].as_object().into_iter().flatten() {
                    // Connections change through connect and disconnect only.
                    if v.get(k).is_some() && k != "connected" {
                        v[k] = x.clone();
                    }
                }
                if let Ok(s) = serde_json::from_value::<crate::config::Settings>(v) {
                    self.settings.update(|x| *x = s.clone());
                    if s.model != before.model {
                        if !s.model.starts_with("local/") {
                            self.llama.stop(false);
                        }
                        self.load_models();
                    }
                }
                self.send_status();
            }
            "catalog" => self.emit(json!({ "event": "catalog", "providers": self.registry.catalog() })),
            "discover" => {
                let c = self.clone();
                self.rt.spawn(async move {
                    c.registry.discover(&c.http).await;
                    c.send_status();
                });
            }
            "connect" => self.connect(m),
            "disconnect" => {
                let id = str("provider");
                self.registry.forget_key(&id);
                Registry::remove_custom(&id);
                self.settings.update(|s| {
                    s.connected.retain(|c| *c != id);
                    s.pictures.retain(|c| *c != id);
                    if s.model.starts_with(&format!("{id}/")) {
                        s.model.clear();
                    }
                });
                self.send_status();
            }
            "test" => {
                let c = self.clone();
                let model = str("model");
                std::thread::spawn(move || {
                    let mut r = match model.split_once('/') {
                        Some(("local", _)) => c.llama.endpoint().ok_or("The model is not running".to_string()),
                        Some((p, m)) => c.registry.endpoint(p, m),
                        None => Err("Choose a model".into()),
                    }
                    .map(|e| c.test(e))
                    .unwrap_or_else(|e| json!({ "ok": false, "text": e }));
                    r["event"] = json!("tested");
                    r["model"] = json!(model);
                    c.emit(r);
                });
            }
            "download" => {
                let c = self.clone();
                let id = str("id");
                self.rt.spawn(async move {
                    let (c2, id2) = (c.clone(), id.clone());
                    let r = c.downloads.run(c.http.clone(), &id, move |n, t| c2.emit(json!({ "event": "download", "id": id2, "done": n, "total": t }))).await;
                    c.emit(json!({ "event": "downloaded", "id": id, "ok": r.is_ok(), "text": r.as_ref().err() }));
                    if r.is_ok() {
                        // The first planner on this Mac becomes the active one.
                        if id != "decision" && c.settings.get().model.is_empty() {
                            c.settings.update(|s| s.model = format!("local/{id}"));
                        }
                        c.load_models();
                    }
                    c.send_status();
                });
            }
            "cancel_download" => self.downloads.cancel(&str("id")),
            "permission" => {
                opendive_hands::request_permission(&str("kind"));
                self.send_status();
            }
            other => self.emit(json!({ "event": "error", "text": format!("unknown message {other}") })),
        }
    }

    fn connect(self: &Arc<Self>, m: &Value) {
        let c = self.clone();
        let (mut id, key, name, base) = (m["provider"].as_str().unwrap_or("").to_string(), m["key"].as_str().unwrap_or("").trim().to_string(), m["name"].as_str().unwrap_or("").trim().to_string(), m["base"].as_str().unwrap_or("").trim().trim_end_matches('/').to_string());
        let api: Format = serde_json::from_value(m["api"].clone()).unwrap_or(Format::OpenAiChat);
        std::thread::spawn(move || {
            let fail = |id: &str, t: String| c.emit(json!({ "event": "connected", "provider": id, "ok": false, "text": t }));
            let custom = !base.is_empty();
            if custom {
                if let Err(e) = crate::providers::check_address(&base) {
                    return fail(&id, e);
                }
                if id.is_empty() {
                    let host = reqwest::Url::parse(&base).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default();
                    id = host.chars().map(|c| if c.is_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
                }
                Registry::save_custom(&id, if name.is_empty() { &id } else { &name }, &base, api);
            }
            let Some(p) = c.registry.provider(&id) else { return fail(&id, "Unknown provider".into()) };
            let local = crate::providers::is_local(&p.base);
            if key.is_empty() && !local && !custom {
                return fail(&id, "Paste a key first".into());
            }
            if !key.is_empty() {
                if let Err(e) = c.registry.set_key(&id, &key) {
                    return fail(&id, e);
                }
            }
            let undo = |c: &Ctx| {
                c.registry.forget_key(&id);
                if custom {
                    Registry::remove_custom(&id);
                }
            };
            let listed = c.rt.block_on(c.registry.list(&c.http, &id));
            let Some(model) = c.registry.quick_model(&id) else {
                let e = listed.err().unwrap_or_else(|| format!("{} has no models", p.name));
                undo(&c);
                return fail(&id, e);
            };
            // Local servers may need to load the model first; do not make connecting wait for it.
            let test = if local { json!({ "ok": true }) } else { c.registry.endpoint(&id, &model).map(|e| c.test(e)).unwrap_or_else(|e| json!({ "ok": false, "text": e })) };
            if test["ok"] != json!(true) {
                undo(&c);
                return fail(&id, test["text"].as_str().unwrap_or("The test did not work").into());
            }
            c.settings.update(|s| {
                if !s.connected.contains(&id) {
                    s.connected.push(id.clone());
                }
            });
            c.emit(json!({ "event": "connected", "provider": id, "ok": true, "name": p.name, "model": format!("{id}/{model}"), "test": test }));
            c.send_status();
        });
    }

    pub fn shutdown(&self) {
        self.stop();
        self.llama.stop(true);
        self.llama.stop(false);
    }

    /// Keeps the catalog and the list of local servers current.
    pub fn housekeeping(self: &Arc<Self>) {
        let c = self.clone();
        self.rt.spawn(async move {
            c.registry.discover(&c.http).await;
            c.registry.refresh(&c.http).await;
            c.send_status();
        });
    }
}

/// Checks that whoever started us may use our permissions.
pub fn may_serve() -> Result<(), String> {
    // Without permissions of our own there is nothing to lend: macOS judges the starter.
    if !opendive_hands::owns_permissions() {
        return Ok(());
    }
    match option_env!("OPENDIVE_PARENT_REQUIREMENT") {
        Some(r) => crate::trust::parent_satisfies(r),
        None => Err("this build does not know which app may start it".into()),
    }
}

