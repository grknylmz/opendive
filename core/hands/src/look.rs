//! Steps that look: apps, open, use, windows, snapshot, find, read, wait, capture, ocr.

use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{json, Value};

use crate::apps;
use crate::ax::{AxVal, El};
use crate::capture::{self, Mark};
use crate::cf::pump_run_loop;
use crate::engine::{Engine, Session, StepResult, Target, GLIMPSE_CHARS, SNAPSHOT_CHARS};
use crate::ffi::CGRect;
use crate::ocr;
use crate::tree::{self, RenderOpts};

fn s<'a>(step: &'a Value, k: &str) -> Option<&'a str> {
    step.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty())
}

impl Engine {
    pub fn step_apps(&mut self, step: &Value) -> StepResult {
        // With attached apps, only those are listed.
        let list: Vec<apps::AppInfo> = apps::running().into_iter().filter(|a| self.allows(&a.name, &a.bundle)).collect();
        let with_windows = step.get("windows").and_then(Value::as_bool).unwrap_or(true);
        let out: Vec<Value> = list
            .iter()
            .map(|a| {
                let mut v = json!({ "name": a.name, "bundle": a.bundle, "pid": a.pid });
                if a.frontmost {
                    v["frontmost"] = json!(true);
                }
                if a.hidden {
                    v["hidden"] = json!(true);
                }
                if with_windows {
                    let app = El::app(a.pid);
                    app.set_timeout(0.5);
                    v["windows"] = json!(app.count("AXWindows").unwrap_or(0));
                }
                v
            })
            .collect();
        Ok(json!({ "apps": out }))
    }

    fn select_app(&mut self, sess: &mut Session, info: &apps::AppInfo) -> Result<(), String> {
        self.check_app(info)?;
        let changed = sess.target.as_ref().map(|t| t.pid != info.pid).unwrap_or(true);
        if changed {
            sess.target = Some(Target { pid: info.pid, name: info.name.clone(), bundle: info.bundle.clone(), pinned: None });
        }
        let app = El::app(info.pid);
        app.set_timeout(2.0);
        // Chromium / Electron apps build their tree only when asked.
        let _ = app.set_bool("AXManualAccessibility", true);
        self.observe_pid(info.pid);
        Ok(())
    }

    pub fn step_open(&mut self, sess: &mut Session, step: &Value) -> StepResult {
        let mut app = s(step, "app");
        let file = s(step, "file").or_else(|| s(step, "path"));
        let url = s(step, "url");
        if app.is_none() && file.is_none() && url.is_none() {
            return Err("open needs \"app\" (name or bundle id), \"file\" or \"url\"".into());
        }
        // Attached apps: a file or URL opens in the first attached app, and nothing else launches.
        let first = self.allowed.first().cloned();
        if !self.allowed.is_empty() {
            match app {
                None => app = first.as_deref(),
                Some(a) => {
                    let ok = match apps::find(a) {
                        Some(i) => self.allows(&i.name, &i.bundle),
                        None => self.allows_query(a),
                    };
                    if !ok {
                        return Err(self.not_attached(a));
                    }
                }
            }
        }
        let new = step.get("new").and_then(Value::as_bool).unwrap_or(false);
        let args: Vec<String> = step.get("args").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
        // A running app is reused unless a file / URL / new instance is asked for.
        let info = match (app, file, url, new) {
            (Some(a), None, None, false) => match apps::find(a) {
                Some(i) => i,
                None => apps::launch(Some(a), None, None, false, &args).map_err(|e| e.to_string())?,
            },
            _ => apps::launch(app, file, url, new, &args).map_err(|e| e.to_string())?,
        };
        self.select_app(sess, &info)?;
        // Wait for a window (documents and launches take a moment).
        let wait_ms = step.get("timeout").and_then(Value::as_u64).unwrap_or(10_000);
        let want_title = file.map(|f| std::path::Path::new(f).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
        let t0 = Instant::now();
        let app_el = El::app(info.pid);
        let mut window = None;
        while t0.elapsed() < Duration::from_millis(wait_ms) {
            let wins = app_el.windows();
            let pick = match &want_title {
                Some(t) if !t.is_empty() => wins.iter().find(|w| w.string("AXTitle").map(|x| x.contains(t.trim_end_matches(".txt")) || x.contains(t.as_str())).unwrap_or(false)).cloned(),
                _ => app_el.element("AXFocusedWindow").or_else(|| wins.first().cloned()),
            };
            if let Some(w) = pick {
                window = Some(w);
                break;
            }
            pump_run_loop(0.05);
        }
        if let (Some(w), Some(t)) = (&window, sess.target.as_mut()) {
            if want_title.is_some() {
                t.pinned = Some(w.clone());
            }
        }
        let mut v = json!({ "app": info.name, "bundle": info.bundle, "pid": info.pid });
        if let Some(w) = &window {
            v["window"] = json!(sess.window_ref(w));
            v["title"] = json!(w.string("AXTitle").unwrap_or_default());
            if step.get("look").and_then(Value::as_bool).unwrap_or(true) {
                self.settle(info.pid, 120, 800);
                if let Ok(g) = self.snapshot_text(sess, GLIMPSE_CHARS) {
                    v["glimpse"] = json!(g);
                }
            }
        } else {
            v["note"] = json!("no window yet; the app may show one later (use wait or windows)");
        }
        Ok(v)
    }

    pub fn step_use(&mut self, sess: &mut Session, step: &Value) -> StepResult {
        if let Some(a) = s(step, "app").or_else(|| s(step, "pid")).map(String::from).or_else(|| step.get("pid").and_then(Value::as_i64).map(|p| p.to_string())) {
            let info = apps::find(&a).ok_or_else(|| {
                let names: Vec<String> = apps::running().into_iter().map(|x| x.name).collect();
                format!("no running app matches \"{a}\" (running: {}); open it with {{\"do\":\"open\",\"app\":...}}", names.join(", "))
            })?;
            self.select_app(sess, &info)?;
        }
        let t = self.require_target(sess)?;
        if let Some(wspec) = step.get("window") {
            let w = self.find_window(sess, &t, wspec)?;
            if let Some(tt) = sess.target.as_mut() {
                tt.pinned = Some(w);
            }
        } else if step.get("app").is_some() {
            if let Some(tt) = sess.target.as_mut() {
                tt.pinned = None;
            }
        }
        let mut v = json!({ "app": t.name, "bundle": t.bundle, "pid": t.pid });
        let quirks = self.quirks_of(&t.bundle);
        if !quirks.is_empty() {
            v["quirks"] = json!(quirks);
        }
        match self.current_window(sess) {
            Ok(w) => {
                v["window"] = json!(sess.window_ref(&w));
                v["title"] = json!(w.string("AXTitle").unwrap_or_default());
                if step.get("look").and_then(Value::as_bool).unwrap_or(true) {
                    if let Ok(g) = self.snapshot_text(sess, GLIMPSE_CHARS) {
                        v["glimpse"] = json!(g);
                    }
                }
            }
            Err(e) => v["note"] = json!(e),
        }
        Ok(v)
    }

    fn find_window(&mut self, sess: &mut Session, t: &Target, spec: &Value) -> Result<El, String> {
        let app = El::app(t.pid);
        let mut wins = app.windows();
        // A window on another Space is missing from the accessibility list: look it up too
        // when the wanted one is not among the visible ones.
        let wanted = spec.as_str().map(|s| s.trim().to_lowercase()).unwrap_or_default();
        let visible = spec.as_u64().map(|n| (n as usize) < wins.len()).unwrap_or(false)
            || sess.windows.get(spec.as_str().unwrap_or("")).map(|w| w.alive()).unwrap_or(false)
            || wins.iter().any(|w| w.string("AXTitle").map(|x| x.to_lowercase().contains(&wanted)).unwrap_or(false));
        if !visible {
            wins = app.windows_all_spaces();
        }
        if let Some(n) = spec.as_u64() {
            return wins.get(n as usize).cloned().ok_or_else(|| format!("{} has {} window(s)", t.name, wins.len()));
        }
        let q = spec.as_str().unwrap_or_default().trim().to_string();
        if let Some(w) = sess.windows.get(&q) {
            if w.alive() {
                return Ok(w.clone());
            }
        }
        let ql = q.to_lowercase();
        wins.iter()
            .find(|w| w.string("AXTitle").map(|x| x.to_lowercase() == ql).unwrap_or(false))
            .or_else(|| wins.iter().find(|w| w.string("AXTitle").map(|x| x.to_lowercase().contains(&ql)).unwrap_or(false)))
            .cloned()
            .ok_or_else(|| {
                let titles: Vec<String> = wins.iter().map(|w| format!("\"{}\"", w.string("AXTitle").unwrap_or_default())).collect();
                format!("no window \"{q}\" in {} (windows: {})", t.name, titles.join(", "))
            })
    }

    pub fn step_windows(&mut self, sess: &mut Session, step: &Value) -> StepResult {
        let t = match s(step, "app") {
            Some(a) => {
                let info = apps::find(a).ok_or_else(|| format!("no running app matches \"{a}\""))?;
                self.check_app(&info)?;
                Target { pid: info.pid, name: info.name, bundle: info.bundle, pinned: None }
            }
            None => self.require_target(sess)?,
        };
        let app = El::app(t.pid);
        let focused = app.element("AXFocusedWindow");
        let main = app.element("AXMainWindow");
        let visible = app.windows();
        let mut out = Vec::new();
        for w in app.windows_all_spaces() {
            let r = sess.window_ref(&w);
            let f = w.frame().unwrap_or_default();
            let mut v = json!({
                "ref": r,
                "title": w.string("AXTitle").unwrap_or_default(),
                "role": tree::short_role(&w.string("AXRole").unwrap_or_default(), &w.string("AXSubrole").unwrap_or_default()),
                "frame": [f.origin.x.round(), f.origin.y.round(), f.size.width.round(), f.size.height.round()],
            });
            if w.bool("AXMinimized") == Some(true) {
                v["minimized"] = json!(true);
            }
            if focused.as_ref() == Some(&w) {
                v["focused"] = json!(true);
            }
            if main.as_ref() == Some(&w) {
                v["main"] = json!(true);
            }
            if !visible.contains(&w) {
                v["other_space"] = json!(true);
            }
            if let Some(id) = w.window_id() {
                v["id"] = json!(id);
            }
            out.push(v);
        }
        Ok(json!({ "app": t.name, "windows": out }))
    }

    pub fn step_snapshot(&mut self, sess: &mut Session, step: &Value) -> StepResult {
        let t = self.require_target(sess)?;
        let max = step.get("max").or_else(|| step.get("maxChars")).and_then(Value::as_u64).map(|m| m as usize).unwrap_or(SNAPSHOT_CHARS).clamp(500, 60_000);
        let query = s(step, "query").map(String::from);
        let role = s(step, "role").map(String::from);
        let mode = s(step, "mode").unwrap_or("tree");
        let root = match s(step, "root") {
            Some(r) => self.resolve(sess, &json!({ "target": r }), "target")?.el.ok_or("root has no element")?,
            None => match step.get("window") {
                Some(w) => self.find_window(sess, &t, w)?,
                None => self.current_window(sess)?,
            },
        };
        let wref = sess.window_ref(&root);
        let fresh = step.get("fresh").and_then(Value::as_bool).unwrap_or(false);
        let t0 = Instant::now();
        // Served from the prefetch when the app reported no change since (and it is recent).
        pump_run_loop(0.0);
        let notes_now = self.notes_count(t.pid);
        let cached = !fresh
            && query.is_none()
            && role.is_none()
            && mode == "tree"
            && max == SNAPSHOT_CHARS
            && self.observers.contains_key(&t.pid)
            && sess.prefetch.as_ref().map(|p| p.window == root && p.notes_at == notes_now && p.at.elapsed() < Duration::from_secs(60)).unwrap_or(false);
        if cached {
            let p = sess.prefetch.as_ref().unwrap();
            let text = p.text.clone();
            let nodes = p.nodes;
            sess.last_lines.insert(wref.clone(), p.lines.clone());
            let others = self.other_windows(sess, t.pid, &root);
            return Ok(json!({ "window": wref, "snapshot": format!("app \"{}\" · {wref}{others}\n{text}", t.name), "nodes": nodes, "cached": true, "walk_ms": t0.elapsed().as_millis() as u64 }));
        }
        let walk = self.walk_window(&root, 3000);
        let r = tree::render(&walk.nodes, &mut sess.refs, t.pid, &RenderOpts { max_chars: max, query: query.clone(), role });
        let mut v = json!({ "window": wref, "nodes": walk.nodes.len(), "walk_ms": walk.ms });
        if mode == "diff" || mode == "changes" {
            let old = sess.last_lines.get(&wref).cloned().unwrap_or_default();
            let (added, removed) = tree::diff(&old, &r.lines, 60);
            v["added"] = json!(added);
            v["removed"] = json!(removed);
        } else {
            let others = self.other_windows(sess, t.pid, &root);
            v["snapshot"] = json!(format!("app \"{}\" · {wref}{}{others}\n{}", t.name, if walk.truncated { " (partial: very large window)" } else { "" }, r.text));
        }
        if query.is_none() {
            sess.last_lines.insert(wref, r.lines);
        }
        Ok(v)
    }

    pub fn step_find(&mut self, sess: &mut Session, step: &Value) -> StepResult {
        let t = self.require_target(sess)?;
        let q = s(step, "query").or_else(|| s(step, "text")).or_else(|| s(step, "label")).ok_or("find needs \"query\"")?.to_string();
        let role = s(step, "role").map(str::to_lowercase);
        let max = step.get("max").and_then(Value::as_u64).unwrap_or(10) as usize;
        let w = self.current_window(sess)?;
        let walk = self.walk_window(&w, 3000);
        let paths = tree::paths(&walk.nodes);
        let mut hits: Vec<(f64, usize)> = walk
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| role.as_ref().map(|r| n.short_role().contains(r.as_str())).unwrap_or(true))
            .filter_map(|(i, n)| {
                let sc = tree::score(n, &q);
                (sc > 0.0).then_some((sc + if tree::actionable(&n.role) { 0.05 } else { 0.0 }, i))
            })
            .collect();
        hits.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap().then(a.1.cmp(&b.1)));
        let out: Vec<Value> = hits
            .iter()
            .take(max)
            .map(|(sc, i)| {
                let n = &walk.nodes[*i];
                let r = sess.refs.get_or_add(n, t.pid, &paths[*i]);
                let mut v = json!({ "ref": r, "role": n.short_role(), "label": n.label(), "score": (sc * 100.0).round() / 100.0 });
                if let Some(val) = n.value_text().filter(|_| !n.is_secure()) {
                    v["value"] = json!(tree::clip(&val, 160));
                }
                if !n.enabled {
                    v["disabled"] = json!(true);
                }
                v
            })
            .collect();
        Ok(json!({ "matches": out, "searched": walk.nodes.len() }))
    }

    pub fn step_read(&mut self, sess: &mut Session, step: &Value) -> StepResult {
        let r = self.resolve(sess, step, "target")?;
        let el = r.el.ok_or("nothing to read at that point")?;
        let node = crate::engine::read_one(&el).ok_or("the element did not answer")?;
        let max = step.get("max").and_then(Value::as_u64).unwrap_or(20_000) as usize;
        let mut v = json!({ "ref": r.r#ref, "role": node.short_role(), "label": node.label(), "enabled": node.enabled });
        if node.is_secure() {
            v["value"] = json!(null);
            v["note"] = json!("secure field: macOS never exposes its value");
        } else if let Some(AxVal::Str(full)) = el.get("AXValue").ok() {
            let total = full.chars().count();
            v["value"] = json!(full.chars().take(max).collect::<String>());
            if total > max {
                v["truncated"] = json!(total);
            }
        } else if let Some(val) = node.value_text() {
            v["value"] = json!(val);
        }
        if let Some(sel) = el.string("AXSelectedText").filter(|x| !x.is_empty()) {
            v["selected_text"] = json!(sel);
        }
        // Containers: all their text, in order.
        if !node.is_text_input() && !node.children.is_empty() || matches!(node.role.as_str(), "AXGroup" | "AXRow" | "AXWebArea" | "AXScrollArea" | "AXWindow" | "AXSheet" | "AXTable" | "AXList" | "AXOutline") {
            let walk = tree::walk(&el, &tree::WalkOpts { max_nodes: 3000, ..Default::default() });
            let mut text: Vec<String> = Vec::new();
            for n in &walk.nodes {
                let t = if n.role == "AXStaticText" || n.role == "AXHeading" { n.label() } else if n.is_text_input() && !n.is_secure() { n.value_text().unwrap_or_default() } else { String::new() };
                if !t.is_empty() {
                    text.push(t);
                }
            }
            let joined = text.join("\n");
            if !joined.is_empty() {
                v["text"] = json!(joined.chars().take(max).collect::<String>());
            }
        }
        if let Some(f) = node.frame {
            v["frame"] = json!([f.origin.x.round(), f.origin.y.round(), f.size.width.round(), f.size.height.round()]);
        }
        v["actions"] = json!(el.actions());
        if node.focused {
            v["focused"] = json!(true);
        }
        if step.get("attributes").and_then(Value::as_bool).unwrap_or(false) {
            v["attributes"] = json!(el.attribute_names());
        }
        Ok(v)
    }

    pub fn step_wait(&mut self, sess: &mut Session, step: &Value) -> StepResult {
        let t0 = Instant::now();
        if let Some(ms) = step.get("ms").and_then(Value::as_u64) {
            let end = t0 + Duration::from_millis(ms.min(30_000));
            while Instant::now() < end && !self.cancelled() {
                pump_run_loop(0.05);
            }
            return Ok(json!({ "waited_ms": t0.elapsed().as_millis() as u64 }));
        }
        let t = self.require_target(sess)?;
        let timeout = Duration::from_millis(step.get("timeout").and_then(Value::as_u64).unwrap_or(10_000).min(120_000));
        let gone = step.get("gone").and_then(Value::as_bool).unwrap_or(false);
        let text = s(step, "text").or_else(|| s(step, "label")).map(String::from);
        let r#ref = s(step, "ref").map(String::from);
        let title = s(step, "title").map(String::from);
        let window_title = s(step, "window").map(String::from);
        if text.is_none() && r#ref.is_none() && title.is_none() && window_title.is_none() {
            return Err("wait needs \"ms\", \"text\", \"ref\", \"title\" or \"window\"".into());
        }
        self.observe_pid(t.pid);
        let mut checks = 0;
        let mut last_check = Instant::now() - Duration::from_secs(1);
        let mut seen_notes = u64::MAX;
        loop {
            if self.cancelled() {
                return Err("stopped by the user".into());
            }
            let notes = self.notes_count(t.pid);
            // Check when the app reported a change, and at least every 250 ms.
            if notes != seen_notes || last_check.elapsed() > Duration::from_millis(250) {
                seen_notes = notes;
                last_check = Instant::now();
                checks += 1;
                let found = self.wait_condition(sess, &t, text.as_deref(), r#ref.as_deref(), title.as_deref(), window_title.as_deref());
                if found != gone {
                    return Ok(json!({ "waited_ms": t0.elapsed().as_millis() as u64, "checks": checks }));
                }
            }
            if t0.elapsed() > timeout {
                let what = text.or(r#ref).or(title).or(window_title).unwrap_or_default();
                return Err(format!("timed out after {} ms waiting for \"{what}\" to {}", timeout.as_millis(), if gone { "disappear" } else { "appear" }));
            }
            pump_run_loop(0.03);
        }
    }

    fn wait_condition(&mut self, sess: &mut Session, t: &Target, text: Option<&str>, r#ref: Option<&str>, title: Option<&str>, window_title: Option<&str>) -> bool {
        if let Some(r) = r#ref {
            return sess.refs.get(r).map(|e| e.el.alive()).unwrap_or(false);
        }
        if let Some(wt) = window_title {
            let wl = wt.to_lowercase();
            return El::app(t.pid).windows().iter().any(|w| w.string("AXTitle").map(|x| x.to_lowercase().contains(&wl)).unwrap_or(false));
        }
        let Ok(w) = self.current_window(sess) else { return false };
        if let Some(tt) = title {
            return w.string("AXTitle").map(|x| x.to_lowercase().contains(&tt.to_lowercase())).unwrap_or(false);
        }
        if let Some(q) = text {
            let ql = q.to_lowercase();
            let walk = self.walk_window(&w, 3000);
            return walk.nodes.iter().any(|n| n.label().to_lowercase().contains(&ql) || (!n.is_secure() && n.value_text().map(|v| v.to_lowercase().contains(&ql)).unwrap_or(false)));
        }
        false
    }

    /// Window capture (and its frame in screen points) for capture / ocr.
    fn grab(&mut self, sess: &mut Session, step: &Value, max_px: usize) -> Result<(capture::Img, CGRect, El), String> {
        let t = self.require_target(sess)?;
        let w = match step.get("window") {
            Some(ws) => self.find_window(sess, &t, ws)?,
            None => self.current_window(sess)?,
        };
        let id = w.window_id().ok_or("this window has no window-server id (cannot capture it)")?;
        let frame = w.frame().ok_or("window has no frame")?;
        // A glance only helps when it is quick; a picture that is needed may take longer.
        let quick = step.get("do").and_then(Value::as_str) == Some("glance");
        let img = capture::capture_window(id, max_px, Duration::from_millis(if quick { 600 } else { 3000 }))?;
        Ok((img, frame, w))
    }

    /// A small raw picture of the window, only good for telling whether something changed.
    pub fn step_glance(&mut self, sess: &mut Session, step: &Value) -> StepResult {
        let t0 = Instant::now();
        let (img, _, _) = self.grab(sess, step, 240)?;
        let (w, h, px) = capture::pixels(&capture::scale(&img, 240));
        Ok(json!({ "width": w, "height": h, "pixels": base64::engine::general_purpose::STANDARD.encode(&px), "ms": t0.elapsed().as_millis() as u64 }))
    }

    /// Watches the current window live (`on`: true or false), and tells how often it changed.
    pub fn step_live(&mut self, sess: &mut Session, step: &Value) -> StepResult {
        match step.get("on").and_then(Value::as_bool) {
            Some(true) => {
                let id = self.current_window(sess)?.window_id().ok_or("this window cannot be captured")?;
                if self.live.as_ref().is_none_or(|l| l.window != id) {
                    self.live = None;
                    self.live = Some(crate::live::Live::start(id)?);
                }
            }
            Some(false) => self.live = None,
            None => {}
        }
        let Some(l) = &self.live else { return Ok(json!({ "running": false })) };
        let (changes, area, running) = l.state();
        Ok(json!({ "running": running, "changes": changes, "area": area }))
    }

    pub fn step_capture(&mut self, sess: &mut Session, step: &Value) -> StepResult {
        let t = self.require_target(sess)?;
        let max_px = step.get("max").and_then(Value::as_u64).unwrap_or(1280).clamp(200, 4096) as usize;
        let t0 = Instant::now();
        let element = ["target", "ref", "label", "role"].iter().any(|k| step.get(*k).is_some());
        let (mut img, frame, w) = self.grab(sess, step, if element { 4096 } else { max_px })?;
        let capture_ms = t0.elapsed().as_millis() as u64;
        let k = img.width() as f64 / frame.size.width.max(1.0);
        // An element: crop to it.
        if element {
            let r = self.resolve(sess, step, "target")?;
            let ef = r.el.as_ref().and_then(|e| e.frame()).ok_or("the element has no frame")?;
            let px = CGRect::new((ef.origin.x - frame.origin.x) * k, (ef.origin.y - frame.origin.y) * k, ef.size.width * k, ef.size.height * k);
            img = capture::crop(&img, px).ok_or("the element is outside the window")?;
            img = capture::scale(&img, max_px);
        }
        let mut marks_out = Vec::new();
        let k = img.width() as f64 / frame.size.width.max(1.0);
        if step.get("marks").and_then(Value::as_bool).unwrap_or(false) && !element {
            let walk = self.walk_window(&w, 2500);
            let paths = tree::paths(&walk.nodes);
            let mut marks = Vec::new();
            for (i, n) in walk.nodes.iter().enumerate() {
                if !tree::actionable(&n.role) || n.role == "AXRow" || n.role == "AXCell" {
                    continue;
                }
                let Some(f) = n.frame else { continue };
                if f.is_empty() || !f.intersects(&frame) {
                    continue;
                }
                let r = sess.refs.get_or_add(n, t.pid, &paths[i]);
                marks.push(Mark { rect: CGRect::new((f.origin.x - frame.origin.x) * k, (f.origin.y - frame.origin.y) * k, f.size.width * k, f.size.height * k), label: r.clone(), kind: 0 });
                marks_out.push(json!({ "ref": r, "role": n.short_role(), "label": n.label() }));
            }
            if step.get("ocr").and_then(Value::as_bool).unwrap_or(false) {
                if let Ok(lines) = ocr::recognize(&img, false, &[]) {
                    for l in lines {
                        sess.next_ocr += 1;
                        let r = format!("o{}", sess.next_ocr);
                        let screen = CGRect::new(frame.origin.x + l.rect.origin.x / k, frame.origin.y + l.rect.origin.y / k, l.rect.size.width / k, l.rect.size.height / k);
                        sess.ocr.insert(r.clone(), (screen, l.text.clone()));
                        marks.push(Mark { rect: l.rect, label: r.clone(), kind: 1 });
                        marks_out.push(json!({ "ref": r, "role": "ocr-text", "label": l.text }));
                    }
                }
            }
            img = capture::draw_marks(&img, &marks);
        }
        let png = s(step, "format") == Some("png");
        let bytes = capture::encode(&img, !png, step.get("quality").and_then(Value::as_f64).unwrap_or(0.72)).ok_or("could not encode the image")?;
        let variety = capture::color_variety(&img);
        let mut v = json!({
            "mime": if png { "image/png" } else { "image/jpeg" },
            "image": base64::engine::general_purpose::STANDARD.encode(&bytes),
            "width": img.width(),
            "height": img.height(),
            "bytes": bytes.len(),
            "capture_ms": capture_ms,
            "window": sess.window_ref(&w),
        });
        if variety <= 2 {
            v["warning"] = json!("the capture looks blank (is Screen Recording allowed for OpenDive Core?)");
        }
        if !marks_out.is_empty() {
            v["marks"] = json!(marks_out);
        }
        Ok(v)
    }

    pub fn step_ocr(&mut self, sess: &mut Session, step: &Value) -> StepResult {
        let t0 = Instant::now();
        let (img, frame, w) = self.grab(sess, step, 2600)?;
        let capture_ms = t0.elapsed().as_millis() as u64;
        let k = img.width() as f64 / frame.size.width.max(1.0);
        let accurate = step.get("accurate").and_then(Value::as_bool).unwrap_or(false);
        let langs: Vec<String> = step.get("languages").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
        let lines = ocr::recognize(&img, accurate, &langs)?;
        let q = s(step, "query").map(str::to_lowercase);
        let mut out = Vec::new();
        for l in lines {
            if let Some(q) = &q {
                if !l.text.to_lowercase().contains(q) {
                    continue;
                }
            }
            sess.next_ocr += 1;
            let r = format!("o{}", sess.next_ocr);
            let screen = CGRect::new(frame.origin.x + l.rect.origin.x / k, frame.origin.y + l.rect.origin.y / k, l.rect.size.width / k, l.rect.size.height / k);
            sess.ocr.insert(r.clone(), (screen, l.text.clone()));
            out.push(json!({
                "ref": r,
                "text": l.text,
                "frame": [screen.origin.x.round(), screen.origin.y.round(), screen.size.width.round(), screen.size.height.round()],
                "confidence": (l.confidence * 100.0).round() / 100.0,
            }));
        }
        Ok(json!({ "window": sess.window_ref(&w), "lines": out, "capture_ms": capture_ms, "ms": t0.elapsed().as_millis() as u64, "level": if accurate { "accurate" } else { "fast" } }))
    }
}
