//! Steps that act: click, set, type, key, menu, select, scroll, focus, drag, close, quit, hide,
//! window. Each prefers the accessibility action (no input at all), then input addressed to the
//! app's process; neither moves the user's cursor or takes their focus.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::apps;
use crate::ax::{ax_error_name, AxVal, El};
use crate::engine::{read_one, Engine, Resolved, Session, StepResult};
use crate::ffi::{CFRange, CGPoint};
use crate::input::{self, Button};
use crate::tree::{self, Node};

fn s<'a>(step: &'a Value, k: &str) -> Option<&'a str> {
    step.get(k).and_then(Value::as_str).filter(|v| !v.trim().is_empty())
}

fn err(what: &str, e: i32) -> String {
    format!("{what}: {}", ax_error_name(e))
}

/// The nearest ancestor (or self) offering `action`, at most `levels` up.
fn ancestor_with(el: &El, action: &str, levels: usize) -> Option<El> {
    let mut cur = Some(el.clone());
    for _ in 0..=levels {
        let e = cur?;
        if e.actions().iter().any(|a| a == action) {
            return Some(e);
        }
        cur = e.parent();
    }
    None
}

fn ancestor_role(el: &El, roles: &[&str], levels: usize) -> Option<El> {
    let mut cur = Some(el.clone());
    for _ in 0..=levels {
        let e = cur?;
        if e.role().map(|r| roles.contains(&r.as_str())).unwrap_or(false) {
            return Some(e);
        }
        cur = e.parent();
    }
    None
}

/// The key part of a chord ("cmd+shift+S" → "s").
fn key_name(spec: &str) -> String {
    let t = spec.trim();
    if t.ends_with("++") || t == "+" {
        return "+".into();
    }
    t.rsplit('+').next().unwrap_or(t).trim().to_lowercase()
}

fn utf16_len(s: &str) -> isize {
    s.encode_utf16().count() as isize
}

/// Menu items by keyboard shortcut: (CGEvent flags, lowercase key character) → item path.
pub type MenuIndex = std::collections::HashMap<(u64, String), (El, Vec<String>)>;

/// CGEvent flags of a menu item's shortcut (`AXMenuItemCmdModifiers`: 1 shift, 2 option,
/// 4 control, 8 no command).
fn menu_flags(mods: u32) -> u64 {
    let mut flags = 0u64;
    if mods & 8 == 0 {
        flags |= crate::ffi::kCGEventFlagMaskCommand;
    }
    if mods & 1 != 0 {
        flags |= crate::ffi::kCGEventFlagMaskShift;
    }
    if mods & 2 != 0 {
        flags |= crate::ffi::kCGEventFlagMaskAlternate;
    }
    if mods & 4 != 0 {
        flags |= crate::ffi::kCGEventFlagMaskControl;
    }
    flags
}

/// Every shortcut in the app's menu bar (three levels deep).
fn build_menu_index(pid: i32) -> MenuIndex {
    let mut idx = MenuIndex::new();
    let Some(bar) = El::app(pid).element("AXMenuBar") else { return idx };
    fn visit(items: Vec<El>, path: &mut Vec<String>, depth: usize, idx: &mut MenuIndex) {
        for it in items {
            let Ok((vals, _)) = it.many(&["AXTitle", "AXMenuItemCmdChar", "AXMenuItemCmdModifiers"]) else { continue };
            let title = vals.first().cloned().flatten().and_then(|v| v.display()).unwrap_or_default();
            let ch = vals.get(1).cloned().flatten().and_then(|v| v.display()).unwrap_or_default();
            let mods = vals.get(2).cloned().flatten().and_then(|v| v.as_num()).unwrap_or(0.0) as u32;
            path.push(title.clone());
            if !ch.is_empty() && !title.is_empty() {
                // Letters come uppercase whether or not shift is part of the shortcut (the
                // modifier bits say so).
                let flags = menu_flags(mods);
                idx.entry((flags, ch.to_lowercase())).or_insert((it.clone(), path.clone()));
            }
            if depth < 3 {
                let sub: Vec<El> = it.elements("AXChildren").into_iter().filter(|c| c.role().as_deref() == Some("AXMenu")).flat_map(|m| m.elements("AXChildren")).collect();
                if !sub.is_empty() {
                    visit(sub, path, depth + 1, idx);
                }
            }
            path.pop();
        }
    }
    let tops: Vec<El> = bar.elements("AXChildren");
    let mut path = Vec::new();
    for top in tops {
        let title = top.string("AXTitle").unwrap_or_default();
        // The Apple menu belongs to the system.
        if title == "Apple" {
            continue;
        }
        path.push(title);
        let items: Vec<El> = top.elements("AXChildren").into_iter().filter(|c| c.role().as_deref() == Some("AXMenu")).flat_map(|m| m.elements("AXChildren")).collect();
        visit(items, &mut path, 1, &mut idx);
        path.pop();
    }
    idx
}

/// What a menu item says: Chrome gives the choices of a web page's popup only a value.
fn item_name(it: &El) -> String {
    ["AXTitle", "AXValue", "AXDescription"].iter().filter_map(|a| it.string(a)).find(|t| !t.trim().is_empty()).unwrap_or_default()
}

impl Engine {
    /// ⌘A / ⌘C / ⌘X / ⌘V on the focused text element of the session's window, done with
    /// Accessibility. `None` when the shortcut is not one of them or no text has focus there.
    fn text_command(&mut self, sess: &Session, pid: i32, flags: u64, key: &str) -> Result<Option<&'static str>, String> {
        if flags != crate::ffi::kCGEventFlagMaskCommand || !matches!(key, "a" | "c" | "x" | "v") {
            return Ok(None);
        }
        let Ok(w) = self.current_window(sess) else { return Ok(None) };
        let Some(el) = El::app(pid).element("AXFocusedUIElement").filter(|f| f.window().as_ref() == Some(&w)) else { return Ok(None) };
        let role = el.role().unwrap_or_default();
        if !matches!(role.as_str(), "AXTextField" | "AXTextArea" | "AXComboBox" | "AXSearchField") {
            return Ok(None);
        }
        let value = el.string("AXValue").unwrap_or_default();
        match key {
            "a" => {
                el.set_range("AXSelectedTextRange", CFRange { location: 0, length: utf16_len(&value) }).map_err(|e| err("select all", e))?;
                Ok(Some("select all"))
            }
            "c" | "x" => {
                let sel = el.string("AXSelectedText").unwrap_or_default();
                crate::extra::set_clipboard_text(&sel);
                // The model asked for this clipboard: it stays after the call.
                self.clip_saved = None;
                if key == "x" {
                    el.set_str("AXSelectedText", "").map_err(|e| err("cut", e))?;
                    return Ok(Some("cut"));
                }
                Ok(Some("copy"))
            }
            _ => {
                let text = crate::extra::clipboard_text().unwrap_or_default();
                el.set_str("AXSelectedText", &text).map_err(|e| err("paste", e))?;
                Ok(Some("paste"))
            }
        }
    }

    /// Makes the window the app's main window (inside the app only: it stays in the background).
    /// Background apps route menu commands and typed keys to their main window.
    pub fn ensure_main(&self, w: &El) {
        if self.lease.is_none() && w.bool("AXMain") != Some(true) {
            let _ = w.set_bool("AXMain", true);
        }
    }

    /// The menu item a shortcut stands for, if the app has one.
    fn menu_for_shortcut(&mut self, pid: i32, flags: u64, key: &str) -> Option<(El, Vec<String>)> {
        if !self.menus.contains_key(&pid) {
            let idx = build_menu_index(pid);
            self.menus.insert(pid, idx);
        }
        let hit = self.menus.get(&pid)?.get(&(flags, key.to_lowercase())).cloned()?;
        if hit.0.alive() {
            return Some(hit);
        }
        // Rebuilt menus: index again once.
        let idx = build_menu_index(pid);
        let hit = idx.get(&(flags, key.to_lowercase())).cloned();
        self.menus.insert(pid, idx);
        hit
    }
}

impl Engine {
    fn target_el(&mut self, sess: &mut Session, step: &Value) -> Result<(Resolved, El, Node), String> {
        let r = self.resolve(sess, step, "target")?;
        let el = r.el.clone().ok_or_else(|| format!("no element at {}", r.desc))?;
        let node = r.node.clone().or_else(|| read_one(&el)).ok_or("the element did not answer")?;
        Ok((r, el, node))
    }

    fn base(&self, r: &Resolved, tier: &str) -> Value {
        let mut v = json!({ "tier": tier, "target": r.desc });
        if let Some(rf) = &r.r#ref {
            v["ref"] = json!(rf);
        }
        if let Some(m) = &r.matched {
            v["matched"] = json!(m);
        }
        v
    }

    fn pid(&self, sess: &Session) -> Result<i32, String> {
        Ok(self.require_target(sess)?.pid)
    }

    /// The window an element is in, for routing background mouse events.
    fn win_of(&self, el: &El) -> Option<input::Win> {
        let w = el.window().or_else(|| (el.role().as_deref() == Some("AXWindow")).then(|| el.clone()))?;
        Some(input::Win { id: w.window_id()?, origin: w.frame()?.origin })
    }

    fn win_current(&self, sess: &Session) -> Option<input::Win> {
        let w = self.current_window(sess).ok()?;
        Some(input::Win { id: w.window_id()?, origin: w.frame()?.origin })
    }

    /// Clicks with input events at the element's centre (or the resolved point).
    fn input_click(&mut self, sess: &Session, r: &Resolved, button: Button, count: u32) -> Result<(), String> {
        let pid = self.pid(sess)?;
        let at = match r.point {
            Some(p) => p,
            None => r.el.as_ref().and_then(|e| e.frame()).map(|f| f.center()).ok_or("the element has no position to click")?,
        };
        let win = r.el.as_ref().and_then(|e| self.win_of(e)).or_else(|| self.win_current(sess));
        if let Some(w) = r.el.as_ref().and_then(|e| e.window()) {
            self.ensure_main(&w);
        }
        self.ensure_reachable(pid, &[at], r.el.as_ref().and_then(|e| e.window()).as_ref())?;
        let dest = self.dest(pid);
        if dest == input::Dest::Hid {
            input::move_to(&self.src, dest, at);
            std::thread::sleep(Duration::from_millis(40));
        }
        input::click(&self.src, dest, at, button, count, win, 0);
        Ok(())
    }

    pub fn step_click(&mut self, sess: &mut Session, step: &Value) -> StepResult {
        let pid = self.pid(sess)?;
        let r = self.resolve(sess, step, "target")?;
        let count = step.get("count").and_then(Value::as_u64).unwrap_or(1).clamp(1, 3) as u32;
        let right = s(step, "button") == Some("right");
        let via = s(step, "via").unwrap_or("auto");
        // Make the window main first and let its notifications pass, so they do not count as
        // the click's effect.
        if let Some(w) = r.el.as_ref().and_then(|e| e.window()) {
            if w.bool("AXMain") != Some(true) && self.lease.is_none() {
                let _ = w.set_bool("AXMain", true);
                self.settle(pid, 20, 150);
            }
        }
        let before = self.notes_count(pid);
        let node = r.el.as_ref().and_then(read_one);
        if let Some(n) = &node {
            if !n.enabled && self.lease.is_none() {
                return Err(format!("{} is disabled", tree::describe(n)));
            }
        }
        let mut tier = "input";
        if self.lease.is_none() && via != "input" {
            if let Some(el) = r.el.clone() {
                let role = node.as_ref().map(|n| n.role.clone()).unwrap_or_default();
                if right {
                    if let Some(e) = ancestor_with(&el, "AXShowMenu", 2) {
                        e.perform("AXShowMenu").map_err(|e| err("context menu", e))?;
                        tier = "ax";
                    }
                } else if count >= 2 {
                    if let Some(e) = ancestor_with(&el, "AXOpen", 2) {
                        e.perform("AXOpen").map_err(|e| err("open", e))?;
                        tier = "ax";
                    }
                } else if let Some(row) = (role == "AXRow" || role == "AXCell" || role == "AXStaticText" || role == "AXImage" || role == "AXTextField" && (!el.settable("AXValue") || el.bool("AXFocused") != Some(true)))
                    .then(|| ancestor_role(&el, &["AXRow"], 3))
                    .flatten()
                    .filter(|row| !row.actions().iter().any(|a| a == "AXPress"))
                {
                    // Rows are selected, not pressed.
                    if row.set_bool("AXSelected", true).is_ok() {
                        tier = "ax";
                    } else if let Some(table) = row.parent() {
                        let arr = crate::cf::make_array(&[row.ptr()]);
                        if table.set_raw("AXSelectedRows", arr.as_ptr()).is_ok() {
                            tier = "ax";
                        }
                    }
                } else if matches!(role.as_str(), "AXTextArea" | "AXTextField") && el.settable("AXFocused") && el.settable("AXValue") && (el.bool("AXFocused") == Some(true) || el.set_bool("AXFocused", true).is_ok() && self.took_focus(&el)) {
                    // Text is focused without the pointer; the cursor stays where it was.
                    tier = "ax";
                } else if let Some(e) = ancestor_with(&el, "AXPress", if role == "AXStaticText" || role == "AXImage" { 3 } else { 0 }) {
                    match self.press(pid, &e) {
                        Ok(()) => tier = "ax",
                        // Some apps answer "cannot complete" while still acting (modal dialogs).
                        Err(crate::ffi::kAXErrorCannotComplete) => tier = "ax",
                        Err(code) if via == "ax" => return Err(err("press", code)),
                        Err(_) => {}
                    }
                } else if let Some(a) = ["AXConfirm", "AXPick"].iter().find(|a| el.actions().iter().any(|x| x == *a)) {
                    if el.perform(a).is_ok() {
                        tier = "ax";
                    }
                } else if via == "ax" {
                    return Err(format!("{} needs the real mouse", r.desc));
                }
            }
        }
        if tier == "input" && via == "ax" && self.lease.is_none() {
            return Err(format!("{} needs the real mouse", r.desc));
        }
        if tier == "input" {
            self.input_click(sess, &r, if right { Button::Right } else { Button::Left }, count)?;
            if self.lease.is_some() {
                tier = "takeover";
            }
            // Keys that follow must land in this field, not in the one before it.
            if let Some(el) = r.el.clone().filter(|_| !right && node.as_ref().is_some_and(|n| n.is_text_input())) {
                if !self.took_focus(&el) {
                    let _ = el.set_bool("AXFocused", true);
                }
            }
        }
        let n = self.settle_action(pid);
        let mut v = self.base(&r, tier);
        // "No effect" is claimed for an accessibility press only on the call's last action, where
        // the window diff can confirm it (some apps post no notifications at all).
        if n == 0 && self.notes_count(pid) == before && (tier != "ax" || self.last_in_batch) {
            v["effect"] = json!(false);
            if tier == "input" {
                let bundle = sess.target.as_ref().map(|t| t.bundle.clone()).unwrap_or_default();
                self.quirk(&bundle, "background_click_no_effect");
                v["hint"] = json!("the window ignored a background click (some views only react once their window is in front): use a takeover step for it");
            }
        }
        Ok(v)
    }

    pub fn step_set(&mut self, sess: &mut Session, step: &Value) -> StepResult {
        let pid = self.pid(sess)?;
        let value = step.get("value").cloned().ok_or("set needs \"value\"")?;
        let (r, el, node) = self.target_el(sess, step)?;
        // Any settable attribute by name (AXMain, AXMinimized, AXSelected, AXFocused, ...).
        if let Some(attr) = s(step, "attribute") {
            let name: &'static str = Box::leak(attr.to_string().into_boxed_str());
            let res = match &value {
                Value::Bool(b) => el.set_bool(name, *b),
                Value::Number(n) => el.set_num(name, n.as_f64().unwrap_or(0.0)),
                Value::String(t) => el.set_str(name, t),
                _ => return Err("attribute values are true/false, numbers or text".into()),
            };
            res.map_err(|e| err(&format!("set {attr}"), e))?;
            self.settle(pid, 40, 300);
            let mut v = self.base(&r, "ax");
            v["attribute"] = json!(attr);
            v["value"] = el.get(name).ok().and_then(|x| x.display()).map(Value::from).unwrap_or(Value::Null);
            return Ok(v);
        }
        if !node.enabled {
            return Err(format!("{} is disabled", tree::describe(&node)));
        }
        let mut v = self.base(&r, "ax");
        match node.role.as_str() {
            "AXCheckBox" | "AXRadioButton" | "AXSwitch" | "AXToggle" => {
                let want = match &value {
                    Value::Bool(b) => *b,
                    Value::Number(n) => n.as_f64().unwrap_or(0.0) != 0.0,
                    Value::String(t) => matches!(t.to_lowercase().as_str(), "true" | "on" | "yes" | "1" | "checked"),
                    _ => true,
                };
                let cur = el.get("AXValue").ok().and_then(|x| x.as_num()).unwrap_or(0.0) >= 1.0;
                if cur != want {
                    if el.set_num("AXValue", if want { 1.0 } else { 0.0 }).is_err() || !self.check_bool(&el, want) {
                        el.perform("AXPress").map_err(|e| err("toggle", e))?;
                    }
                }
                self.settle(pid, 50, 300);
                let now = el.get("AXValue").ok().and_then(|x| x.as_num()).unwrap_or(0.0) >= 1.0;
                if now != want {
                    return Err(format!("{} did not change (still {})", r.desc, if now { "checked" } else { "unchecked" }));
                }
                v["value"] = json!(now);
            }
            "AXSlider" | "AXIncrementor" | "AXLevelIndicator" => {
                let want = value.as_f64().or_else(|| value.as_str().and_then(|t| t.trim().parse().ok())).ok_or("a slider takes a number")?;
                // Number fields in web pages are steppers that take text; a number would empty them.
                if node.role == "AXIncrementor" && ancestor_role(&el, &["AXWebArea"], 40).is_some() {
                    let shown = |el: &El| el.get("AXValue").ok().and_then(|x| x.display()).and_then(|v| v.trim().parse::<f64>().ok());
                    let _ = el.set_str("AXValue", value.as_str().unwrap_or(&want.to_string()));
                    let t0 = Instant::now();
                    while shown(&el) != Some(want) && t0.elapsed() < Duration::from_millis(500) {
                        self.settle(pid, 30, 100);
                    }
                    v["value"] = json!(shown(&el));
                    v["rejected"] = json!(shown(&el) != Some(want));
                    return Ok(v);
                }
                if el.set_num("AXValue", want).is_err() || (el.get("AXValue").ok().and_then(|x| x.as_num()).unwrap_or(f64::NAN) - want).abs() > 0.51 {
                    // Step towards it.
                    for _ in 0..400 {
                        let cur = el.get("AXValue").ok().and_then(|x| x.as_num()).ok_or("the slider has no value")?;
                        if (cur - want).abs() < 0.51 {
                            break;
                        }
                        let a = if cur < want { "AXIncrement" } else { "AXDecrement" };
                        el.perform(a).map_err(|e| err("step", e))?;
                        let after = el.get("AXValue").ok().and_then(|x| x.as_num()).unwrap_or(cur);
                        if after == cur || (cur < want) != (after < want) && (after - want).abs() > (cur - want).abs() {
                            break;
                        }
                    }
                }
                self.settle(pid, 40, 300);
                let now = el.get("AXValue").ok().and_then(|x| x.as_num());
                let whole = |a: &'static str| el.get(a).ok().and_then(|x| x.as_num());
                let span = whole("AXMaxValue").zip(whole("AXMinValue")).map(|(a, b)| (a - b).abs()).unwrap_or(0.0);
                // Sliders with stops land on the nearest one.
                if now.is_none_or(|n| (n - want).abs() > (span * 0.1).max(0.51)) {
                    return Err(format!("{} did not take {want}; it shows {}", r.desc, now.map(|n| n.to_string()).unwrap_or("nothing".into())));
                }
                v["value"] = json!(now);
            }
            "AXPopUpButton" | "AXMenuButton" => {
                let option = value.as_str().map(String::from).unwrap_or_else(|| value.to_string());
                let picked = self.pick_from_menu(&el, &option, pid, step.get("strict").and_then(Value::as_bool).unwrap_or(false))?;
                v["value"] = json!(picked);
            }
            "AXRow" | "AXTab" | "AXTabButton" if value.is_string() => {
                return Err(format!("{} is not a text field, so it has no text to set", r.desc));
            }
            "AXRow" | "AXTab" | "AXTabButton" => {
                el.set_bool("AXSelected", value.as_bool().unwrap_or(true)).map_err(|e| err("select", e))?;
            }
            _ => {
                let text = match &value {
                    Value::String(t) => t.clone(),
                    other => other.to_string(),
                };
                // Safari's pages only take text in the field that has the focus.
                let web = ancestor_role(&el, &["AXWebArea"], 40).is_some();
                if web && el.bool("AXFocused") != Some(true) && el.set_bool("AXFocused", true).is_ok() {
                    self.took_focus(&el);
                }
                el.set_str("AXValue", &text).map_err(|e| err(&format!("set {}", r.desc), e))?;
                if web && !node.is_secure() {
                    self.settle(pid, 40, 300);
                    let now = el.string("AXValue").unwrap_or_default();
                    if tree::norm_text(&now) != tree::norm_text(&text) && el.set_range("AXSelectedTextRange", CFRange { location: 0, length: utf16_len(&now) }).is_ok() {
                        let _ = el.set_str("AXSelectedText", &text);
                    }
                }
                // Text fields commit on focus loss in some apps: confirm where offered. Search
                // fields only search on their action.
                if step.get("confirm").and_then(Value::as_bool).unwrap_or(node.subrole == "AXSearchField") {
                    v["confirmed"] = json!(el.perform("AXConfirm").is_ok());
                }
                self.settle(pid, 40, 300);
                if !node.is_secure() {
                    let now = el.string("AXValue").unwrap_or_default();
                    if now != text {
                        v["value"] = json!(now);
                        v["note"] = json!("the app changed or rejected the value");
                        v["rejected"] = json!(tree::norm_text(&now) != tree::norm_text(&text));
                    } else {
                        v["value"] = json!(tree::clip(&now, 120));
                    }
                } else {
                    v["value"] = json!(format!("<{} chars set>", text.chars().count()));
                }
            }
        }
        Ok(v)
    }

    fn took_focus(&mut self, el: &El) -> bool {
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_millis(300) {
            if el.bool("AXFocused") == Some(true) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        false
    }

    /// Whether a menu command can run. An app in front knows; it may need a moment after it came
    /// there. Apps in the background check their menus only when shown, so they are not believed.
    fn unavailable(&mut self, sess: &Session, pid: i32, item: &El) -> bool {
        if apps::frontmost_pid() != Some(pid) {
            return false;
        }
        let t0 = Instant::now();
        let mut raised = false;
        while item.bool("AXEnabled") == Some(false) {
            if t0.elapsed() > Duration::from_millis(700) {
                return true;
            }
            if !raised && t0.elapsed() > Duration::from_millis(150) {
                // Another window of the app may have come first.
                if let Ok(w) = self.current_window(sess) {
                    let _ = w.set_bool("AXMain", true);
                    let _ = w.perform("AXRaise");
                }
                raised = true;
            }
            crate::cf::pump_run_loop(0.03);
        }
        false
    }

    fn check_bool(&mut self, el: &El, want: bool) -> bool {
        std::thread::sleep(Duration::from_millis(20));
        el.get("AXValue").ok().and_then(|x| x.as_num()).map(|v| (v >= 1.0) == want).unwrap_or(false)
    }

    /// Opens a popup / menu button's menu and presses the best-matching item.
    fn pick_from_menu(&mut self, el: &El, option: &str, pid: i32, strict: bool) -> Result<String, String> {
        // Already showing it?
        if el.string("AXValue").or_else(|| el.string("AXTitle")).map(|v| tree::norm_text(&v) == tree::norm_text(option)).unwrap_or(false) {
            return Ok(option.to_string());
        }
        el.perform("AXPress").or_else(|_| el.perform("AXShowMenu")).map_err(|e| err("open the menu", e))?;
        let t0 = Instant::now();
        let mut items: Vec<El> = Vec::new();
        while t0.elapsed() < Duration::from_millis(1500) {
            crate::cf::pump_run_loop(0.02);
            let menus: Vec<El> = el.elements("AXChildren").into_iter().filter(|c| c.role().as_deref() == Some("AXMenu")).collect();
            if let Some(m) = menus.first() {
                items = m.elements("AXChildren");
                if !items.is_empty() {
                    break;
                }
            }
            // Popups in web pages show their choices elsewhere: in the window, or as the focused menu.
            if t0.elapsed() > Duration::from_millis(150) {
                let roots = El::app(pid).element("AXFocusedUIElement").into_iter().chain(el.window());
                for root in roots {
                    let walk = tree::walk(&root, &tree::WalkOpts { max_nodes: 3000, ..Default::default() });
                    items = walk.nodes.iter().filter(|n| n.role == "AXMenuItem").map(|n| n.el.clone()).collect();
                    if !items.is_empty() {
                        break;
                    }
                }
                if !items.is_empty() {
                    break;
                }
            }
        }
        if items.is_empty() {
            return Err("the menu did not open".into());
        }
        let mut best: Option<(f64, El, String)> = None;
        for it in &items {
            let title = item_name(it);
            if title.is_empty() {
                continue;
            }
            let sc = if strict { (tree::norm_text(&title) == tree::norm_text(option)) as u8 as f64 } else { tree::score(&Node::stub(it.clone(), "AXMenuItem", &title), option) };
            if sc > 0.0 && best.as_ref().map(|b| sc > b.0).unwrap_or(true) {
                best = Some((sc, it.clone(), title));
            }
        }
        let Some((_, item, title)) = best else {
            let names: Vec<String> = items.iter().map(item_name).filter(|t| !t.is_empty()).collect();
            let _ = el.perform("AXCancel");
            let _ = input::key_chord(&self.src, input::Dest::Pid(pid), 0, 53);
            return Err(format!("no option \"{option}\" (options: {})", names.join(", ")));
        };
        let shown = el.string("AXValue");
        item.perform("AXPress").map_err(|e| err("choose", e))?;
        self.settle(pid, 60, 400);
        // The app applies the choice once the menu has closed: wait until the popup shows it.
        if shown.is_some() {
            let t0 = Instant::now();
            while t0.elapsed() < Duration::from_millis(800) && el.string("AXValue").map(|v| tree::norm_text(&v) != tree::norm_text(&title)).unwrap_or(false) {
                crate::cf::pump_run_loop(0.02);
            }
            let now = el.string("AXValue").unwrap_or_default();
            if !now.is_empty() && el.role().as_deref() == Some("AXPopUpButton") && tree::norm_text(&now) != tree::norm_text(&title) {
                return Err(format!("the choice did not take effect; it still shows \"{now}\""));
            }
        }
        Ok(title)
    }

    pub fn step_type(&mut self, sess: &mut Session, step: &Value) -> StepResult {
        let pid = self.pid(sess)?;
        let text = step.get("text").and_then(Value::as_str).ok_or("type needs \"text\"")?.to_string();
        let keys = step.get("keys").and_then(Value::as_bool).unwrap_or(false) || self.lease.is_some();
        let clear = step.get("clear").and_then(Value::as_bool).unwrap_or(false);
        let at = s(step, "at").unwrap_or("end");
        let has_target = ["target", "ref", "label", "role"].iter().any(|k| step.get(*k).is_some()) || step.get("at").map(|v| v.is_array()).unwrap_or(false);
        if !has_target && step.get("cursor").and_then(Value::as_bool) == Some(true) {
            // At the cursor, wherever the user or a step before put it: real keys, and never a
            // field picked by us.
            self.yield_to_typing();
            input::type_text(&self.src, self.dest(pid), &text, 6);
            self.settle(pid, 60, 400);
            return Ok(json!({ "tier": "input", "chars": text.chars().count() }));
        }
        let r = if has_target {
            self.resolve(sess, step, "target")?
        } else {
            // The focused element when it is in the session's window, else that window's first
            // editable text.
            let w = self.current_window(sess)?;
            let focused = El::app(pid).element("AXFocusedUIElement").filter(|f| f.window().as_ref() == Some(&w));
            let el = match focused {
                Some(f) => f,
                None => {
                    let walk = self.walk_window(&w, 3000);
                    walk.nodes.iter().find(|n| n.is_text_input() && n.enabled).map(|n| n.el.clone()).ok_or("no target and no text field in this window: give a \"ref\" or \"label\"")?
                }
            };
            let node = read_one(&el);
            let rf = node.as_ref().map(|n| sess.refs.get_or_add(n, pid, ""));
            Resolved { desc: node.as_ref().map(tree::describe).unwrap_or_default(), node, el: Some(el), point: None, matched: None, r#ref: rf }
        };
        let el = r.el.clone().ok_or("no element to type into")?;
        let node = r.node.clone().or_else(|| read_one(&el)).ok_or("the element did not answer")?;
        let mut tier = "ax";
        let mut done = false;
        if !keys && (node.is_text_input() || el.settable("AXValue")) {
            if clear {
                done = el.set_str("AXValue", &text).is_ok();
            } else {
                let old = el.string("AXValue").unwrap_or_default();
                let pos = match at {
                    "start" => Some(0),
                    "caret" => None,
                    _ => Some(utf16_len(&old)),
                };
                if el.bool("AXFocused") != Some(true) && el.set_bool("AXFocused", true).is_ok() {
                    self.took_focus(&el);
                }
                let placed = match pos {
                    Some(p) => el.set_range("AXSelectedTextRange", CFRange { location: p, length: 0 }).is_ok(),
                    None => true,
                };
                if placed && el.set_str("AXSelectedText", &text).is_ok() {
                    self.settle(pid, 30, 200);
                    // Verify (secure fields cannot be read).
                    let now = el.string("AXValue").unwrap_or_default();
                    done = node.is_secure() || now.contains(&text) || now.len() > old.len();
                }
                if !done {
                    let joined = match at {
                        "start" => format!("{text}{old}"),
                        _ => format!("{old}{text}"),
                    };
                    done = el.set_str("AXValue", &joined).is_ok();
                }
            }
        }
        if !done {
            // Keyboard events to the app (focus the element inside the app first).
            if let Some(w) = el.window() {
                self.ensure_main(&w);
            }
            if el.bool("AXFocused") != Some(true) {
                let _ = el.set_bool("AXFocused", true);
                // Another field that reports the focus would get the text.
                if !self.took_focus(&el) && node.is_text_input() {
                    if let Some(f) = El::app(pid).element("AXFocusedUIElement").filter(|f| *f != el).and_then(|f| read_one(&f)).filter(|n| n.is_text_input()) {
                        return Err(format!("{} did not take the keyboard; {} has it", r.desc, tree::describe(&f)));
                    }
                }
            }
            if clear {
                input::key_chord(&self.src, self.dest(pid), crate::ffi::kCGEventFlagMaskCommand, 0);
                input::key_chord(&self.src, self.dest(pid), 0, 51);
            }
            self.yield_to_typing();
            input::type_text(&self.src, self.dest(pid), &text, 6);
            tier = if self.lease.is_some() { "takeover" } else { "input" };
        }
        if step.get("submit").and_then(Value::as_bool).unwrap_or(false) {
            if el.perform("AXConfirm").is_err() {
                input::key_chord(&self.src, self.dest(pid), 0, 36);
            }
        } else if node.subrole == "AXSearchField" && tier == "ax" {
            // Search fields only search on their action.
            let _ = el.perform("AXConfirm");
        }
        self.settle(pid, 50, 400);
        let mut v = self.base(&r, tier);
        v["chars"] = json!(text.chars().count());
        if !node.is_secure() && tier == "ax" {
            let now = el.string("AXValue").unwrap_or_default();
            v["value"] = json!(tree::clip(&now, 200));
        }
        Ok(v)
    }

    pub fn step_key(&mut self, sess: &mut Session, step: &Value) -> StepResult {
        let pid = self.pid(sess)?;
        let specs: Vec<String> = match step.get("keys").or_else(|| step.get("key")) {
            Some(Value::String(k)) => vec![k.clone()],
            Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str().map(String::from)).collect(),
            _ => return Err("key needs \"keys\", e.g. \"cmd+s\" or [\"tab\",\"enter\"]".into()),
        };
        let parsed: Vec<(u64, u16)> = specs.iter().map(|k| input::parse_chord(k)).collect::<Result<_, _>>()?;
        let mut v = json!({ "keys": specs });
        if ["target", "ref", "label"].iter().any(|k| step.get(*k).is_some()) {
            let r = self.resolve(sess, step, "target")?;
            if let Some(el) = &r.el {
                let _ = el.set_bool("AXFocused", true);
            }
            v = self.base(&r, "input");
            v["keys"] = json!(specs);
        }
        let repeat = step.get("repeat").and_then(Value::as_u64).unwrap_or(1).clamp(1, 50);
        if let Ok(w) = self.current_window(sess) {
            self.ensure_main(&w);
        }
        // Text editing shortcuts act on the focused text through Accessibility: background apps
        // ignore them as keys or menu commands.
        if self.lease.is_none() && repeat == 1 && specs.len() == 1 {
            if let Some(done) = self.text_command(sess, pid, parsed[0].0, &key_name(&specs[0]))? {
                v["tier"] = json!("ax");
                v["text_command"] = json!(done);
                self.settle_action(pid);
                return Ok(v);
            }
        }
        self.yield_to_typing();
        let before = self.notes_count(pid);
        let mods = crate::ffi::kCGEventFlagMaskCommand | crate::ffi::kCGEventFlagMaskControl | crate::ffi::kCGEventFlagMaskAlternate;
        let mut via_menu: Vec<String> = Vec::new();
        for _ in 0..repeat {
            for (spec, (flags, code)) in specs.iter().zip(parsed.iter()) {
                // Background apps ignore key equivalents: press the menu item the shortcut stands for.
                if flags & mods != 0 && self.lease.is_none() {
                    if let Some((item, path)) = self.menu_for_shortcut(pid, *flags, &key_name(spec)) {
                        if self.unavailable(sess, pid, &item) {
                            return Err(format!("{} is not available now; something may have to be selected first", path.join(" > ")));
                        }
                        if item.perform("AXPress").is_ok() {
                            via_menu.push(path.join(" > "));
                            self.settle(pid, 40, 300);
                            continue;
                        }
                    }
                }
                input::key_chord(&self.src, self.dest(pid), *flags, *code);
                std::thread::sleep(Duration::from_millis(25));
            }
        }
        if !via_menu.is_empty() {
            v["menu"] = json!(via_menu);
        }
        let n = self.settle_action(pid);
        let all_menu = !via_menu.is_empty() && via_menu.len() == specs.len() * repeat as usize;
        v["tier"] = json!(if self.lease.is_some() { "takeover" } else if all_menu { "ax" } else { "input" });
        if all_menu && n == 0 && self.notes_count(pid) == before {
            v["effect"] = json!("unknown");
        }
        if !all_menu && self.lease.is_none() && n == 0 && self.notes_count(pid) == before {
            v["effect"] = json!(false);
            v["hint"] = json!("the app did not react to background keys; shortcuts for the focused document need a takeover step");
        }
        Ok(v)
    }

    pub fn step_menu(&mut self, sess: &mut Session, step: &Value) -> StepResult {
        let t = self.require_target(sess)?;
        let path: Vec<String> = match step.get("path").or_else(|| step.get("item")) {
            Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str().map(String::from)).collect(),
            Some(Value::String(p)) => p.split(['>', '→']).map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect(),
            _ => Vec::new(),
        };
        let app = El::app(t.pid);
        let bar = app.element("AXMenuBar").ok_or("the app has no menu bar")?;
        // Without a path (or to list a menu): the items, so the model can pick.
        let list = step.get("list").and_then(Value::as_bool).unwrap_or(path.is_empty());
        let mut cur_items: Vec<El> = bar.elements("AXChildren");
        let mut trail: Vec<String> = Vec::new();
        // `strict`: the caller judged these very names, so a similar item will not do.
        let strict = step.get("strict").and_then(Value::as_bool).unwrap_or(false);
        for (i, name) in path.iter().enumerate() {
            let mut best: Option<(f64, El, String)> = None;
            for it in &cur_items {
                let title = it.string("AXTitle").unwrap_or_default();
                if title.is_empty() {
                    continue;
                }
                let sc = if strict { (tree::norm_text(&title) == tree::norm_text(name)) as u8 as f64 } else { tree::score(&Node::stub(it.clone(), "AXMenuItem", &title), name) };
                if sc > 0.0 && best.as_ref().map(|b| sc > b.0).unwrap_or(true) {
                    best = Some((sc, it.clone(), title));
                }
            }
            let Some((_, item, title)) = best else {
                let names: Vec<String> = cur_items.iter().filter_map(|i| i.string("AXTitle")).filter(|x| !x.is_empty()).collect();
                return Err(format!("no menu item \"{name}\" under {} (items: {})", if trail.is_empty() { "the menu bar".into() } else { trail.join(" > ") }, names.join(", ")));
            };
            trail.push(title.clone());
            let last = i + 1 == path.len();
            let sub: Vec<El> = item.elements("AXChildren").into_iter().filter(|c| c.role().as_deref() == Some("AXMenu")).flat_map(|m| m.elements("AXChildren")).collect();
            if !last || (list && !sub.is_empty()) {
                cur_items = sub;
                if cur_items.is_empty() && !last {
                    return Err(format!("{} has no submenu", trail.join(" > ")));
                }
                continue;
            }
            if !sub.is_empty() {
                let names: Vec<String> = sub.iter().filter_map(|i| i.string("AXTitle")).filter(|x| !x.is_empty()).collect();
                return Err(format!("{} is a submenu; choose one of its items: {}", trail.join(" > "), names.join(", ")));
            }
            if let Ok(w) = self.current_window(sess) {
                self.ensure_main(&w);
            }
            // Edit commands on text: done with Accessibility (background apps ignore them).
            if trail.len() == 2 && trail[0] == "Edit" {
                let key = match tree::norm_text(&trail[1]).as_str() {
                    "paste" => Some("v"),
                    "copy" => Some("c"),
                    "cut" => Some("x"),
                    "select all" => Some("a"),
                    _ => None,
                };
                if let Some(k) = key {
                    if let Some(done) = self.text_command(sess, t.pid, crate::ffi::kCGEventFlagMaskCommand, k)? {
                        self.settle_action(t.pid);
                        return Ok(json!({ "item": trail.join(" > "), "tier": "ax", "text_command": done }));
                    }
                }
            }
            // Press the item. Background apps validate menus only when shown, so a stale
            // "disabled" is tried anyway; the keyboard shortcut is the fallback.
            if self.unavailable(sess, t.pid, &item) {
                return Err(format!("menu item {} is not available now; something may have to be selected first", trail.join(" > ")));
            }
            let enabled = item.bool("AXEnabled").unwrap_or(true);
            let before = self.notes_count(t.pid);
            let mut tier = "ax";
            let pressed = item.perform("AXPress").is_ok() && (enabled || self.settle(t.pid, 80, 600) > 0);
            if !pressed {
                // Menus validate their items only when shown: the keyboard shortcut still works.
                let ch = item.string("AXMenuItemCmdChar").filter(|c| !c.is_empty());
                let Some(ch) = ch else {
                    return Err(format!("menu item {} is {}", trail.join(" > "), if enabled { "not pressable" } else { "disabled" }));
                };
                let mods = item.get("AXMenuItemCmdModifiers").ok().and_then(|v| v.as_num()).unwrap_or(0.0) as u32;
                let mut flags = 0u64;
                if mods & 8 == 0 {
                    flags |= crate::ffi::kCGEventFlagMaskCommand;
                }
                if mods & 1 != 0 {
                    flags |= crate::ffi::kCGEventFlagMaskShift;
                }
                if mods & 2 != 0 {
                    flags |= crate::ffi::kCGEventFlagMaskAlternate;
                }
                if mods & 4 != 0 {
                    flags |= crate::ffi::kCGEventFlagMaskControl;
                }
                let code = input::keycode(&ch.to_lowercase()).ok_or_else(|| format!("menu item {} is disabled", trail.join(" > ")))?;
                input::key_chord(&self.src, self.dest(t.pid), flags, code);
                tier = "input";
            }
            let n = self.settle_action(t.pid);
            let mut v = json!({ "item": trail.join(" > "), "tier": tier });
            if n == 0 && self.notes_count(t.pid) == before {
                if tier != "ax" {
                    v["effect"] = json!(false);
                } else {
                    // Pressed, but nothing visible changed: commands for the focused document
                    // (save, undo, print, ...) do nothing while the app is in the background, or
                    // without a selection.
                    v["effect"] = json!("unknown");
                }
                if apps::frontmost_pid() != Some(t.pid) {
                    v["hint"] = json!("background apps ignore commands that act on the focused document (save, undo, print…); if it did not happen, run it inside a takeover step");
                }
            }
            return Ok(v);
        }
        // Listing.
        let items: Vec<Value> = cur_items
            .iter()
            .filter_map(|it| {
                let title = it.string("AXTitle").unwrap_or_default();
                if title.is_empty() {
                    return None;
                }
                let mut v = json!({ "title": title });
                if it.bool("AXEnabled") == Some(false) {
                    v["disabled"] = json!(true);
                }
                if let Some(ch) = it.string("AXMenuItemCmdChar").filter(|c| !c.is_empty()) {
                    let mods = it.get("AXMenuItemCmdModifiers").ok().and_then(|v| v.as_num()).unwrap_or(0.0) as u32;
                    let mut k = String::new();
                    if mods & 4 != 0 {
                        k.push('⌃');
                    }
                    if mods & 2 != 0 {
                        k.push('⌥');
                    }
                    if mods & 1 != 0 {
                        k.push('⇧');
                    }
                    if mods & 8 == 0 {
                        k.push('⌘');
                    }
                    k.push_str(&ch);
                    v["shortcut"] = json!(k);
                }
                if it.elements("AXChildren").iter().any(|c| c.role().as_deref() == Some("AXMenu")) && !trail.is_empty() {
                    v["submenu"] = json!(true);
                }
                Some(v)
            })
            .collect();
        Ok(json!({ "menu": if trail.is_empty() { "menu bar".to_string() } else { trail.join(" > ") }, "items": items }))
    }

    pub fn step_select(&mut self, sess: &mut Session, step: &Value) -> StepResult {
        let pid = self.pid(sess)?;
        let option = step.get("option").or_else(|| step.get("value")).or_else(|| step.get("item")).cloned();
        let index = step.get("index").and_then(Value::as_u64);
        let (r, el, node) = self.target_el(sess, step)?;
        let mut v = self.base(&r, "ax");
        match node.role.as_str() {
            "AXPopUpButton" | "AXMenuButton" => {
                let opt = option.and_then(|o| o.as_str().map(String::from)).ok_or("select on a popup needs \"option\"")?;
                v["selected"] = json!(self.pick_from_menu(&el, &opt, pid, step.get("strict").and_then(Value::as_bool).unwrap_or(false))?);
            }
            "AXComboBox" => {
                let opt = option.and_then(|o| o.as_str().map(String::from)).ok_or("select on a combo box needs \"option\"")?;
                el.set_str("AXValue", &opt).map_err(|e| err("set", e))?;
                let _ = el.perform("AXConfirm");
                v["selected"] = json!(opt);
            }
            "AXTable" | "AXOutline" | "AXList" | "AXBrowser" | "AXGrid" => {
                let rows = { let vr = el.elements("AXRows"); if vr.is_empty() { el.elements("AXChildren") } else { vr } };
                let row = match (&option, index) {
                    (_, Some(i)) => rows.get(i as usize).cloned().ok_or_else(|| format!("only {} rows", rows.len()))?,
                    (Some(o), None) => {
                        let want = o.as_str().map(String::from).unwrap_or_else(|| o.to_string());
                        let mut best: Option<(f64, El)> = None;
                        for row in &rows {
                            let walk = tree::walk(row, &tree::WalkOpts { max_nodes: 60, max_depth: 6, ..Default::default() });
                            let text: Vec<String> = walk.nodes.iter().map(|n| if n.role == "AXStaticText" { n.label() } else { n.value_text().unwrap_or_default() }).filter(|t| !t.is_empty()).collect();
                            let sc = tree::score(&Node::stub(row.clone(), "AXRow", &text.join(" ")), &want).max(text.iter().map(|t| tree::score(&Node::stub(row.clone(), "AXRow", t), &want)).fold(0.0, f64::max));
                            if sc > 0.0 && best.as_ref().map(|b| sc > b.0).unwrap_or(true) {
                                best = Some((sc, row.clone()));
                            }
                        }
                        best.map(|b| b.1).ok_or_else(|| format!("no row matching \"{want}\""))?
                    }
                    _ => return Err("select on a list needs \"option\" (row text) or \"index\"".into()),
                };
                if row.set_bool("AXSelected", true).is_err() {
                    let arr = crate::cf::make_array(&[row.ptr()]);
                    el.set_raw("AXSelectedRows", arr.as_ptr()).map_err(|e| err("select row", e))?;
                }
                let _ = row.perform("AXScrollToVisible");
                if let Some(rf) = read_one(&row).map(|n| sess.refs.get_or_add(&n, pid, "")) {
                    v["row"] = json!(rf);
                }
            }
            "AXTabGroup" | "AXRadioGroup" => {
                let want = option.and_then(|o| o.as_str().map(String::from)).ok_or("select on tabs needs \"option\"")?;
                let tabs: Vec<El> = el.elements("AXTabs").into_iter().chain(el.elements("AXChildren")).filter(|c| matches!(c.role().as_deref(), Some("AXRadioButton") | Some("AXButton"))).collect();
                let mut best: Option<(f64, El, String)> = None;
                for t in &tabs {
                    let title = t.string("AXTitle").or_else(|| t.string("AXDescription")).unwrap_or_default();
                    let sc = tree::score(&Node::stub(t.clone(), "AXRadioButton", &title), &want);
                    if sc > 0.0 && best.as_ref().map(|b| sc > b.0).unwrap_or(true) {
                        best = Some((sc, t.clone(), title));
                    }
                }
                let (_, tab, title) = best.ok_or_else(|| format!("no tab \"{want}\""))?;
                tab.perform("AXPress").map_err(|e| err("switch tab", e))?;
                v["selected"] = json!(title);
            }
            _ => {
                // E.g. "select Pro under the label Plan": radio buttons, tabs and segments have no
                // group to select in, so the option itself is pressed.
                let opt = option.as_ref().and_then(|o| o.as_str()).ok_or_else(|| format!("select works on popups, combo boxes, lists, tables and tab groups; {} is {}", r.desc, node.short_role()))?;
                let pick = self.resolve(sess, &json!({ "label": opt }), "target").ok().filter(|p| p.node.as_ref().map(|n| matches!(n.role.as_str(), "AXRadioButton" | "AXButton" | "AXCheckBox" | "AXMenuItem" | "AXCell" | "AXRow" | "AXStaticText")).unwrap_or(false));
                let Some(p) = pick else {
                    return Err(format!("select works on popups, combo boxes, lists, tables and tab groups; {} is {} and nothing named \"{opt}\" can be chosen here", r.desc, node.short_role()));
                };
                let el = p.el.clone().ok_or("no element")?;
                if let Some(e) = ancestor_with(&el, "AXPress", 1) {
                    e.perform("AXPress").map_err(|e| err("choose", e))?;
                } else if let Some(row) = ancestor_role(&el, &["AXRow"], 3) {
                    row.set_bool("AXSelected", true).map_err(|e| err("select", e))?;
                } else {
                    return Err(format!("\"{opt}\" cannot be chosen"));
                }
                v["selected"] = json!(opt);
                v["via"] = json!(p.desc);
            }
        }
        self.settle(pid, 60, 500);
        Ok(v)
    }

    pub fn step_scroll(&mut self, sess: &mut Session, step: &Value) -> StepResult {
        let pid = self.pid(sess)?;
        let to = s(step, "to");
        let dir = s(step, "dir").or_else(|| s(step, "direction")).unwrap_or("down");
        let amount = step.get("amount").and_then(Value::as_f64).unwrap_or(1.0).clamp(0.1, 50.0);
        let has_target = ["target", "ref", "label"].iter().any(|k| step.get(*k).is_some());
        // An element: bring it into view.
        if has_target && to.is_none() && step.get("dir").is_none() {
            let (r, el, node) = self.target_el(sess, step)?;
            if node.role != "AXScrollArea" {
                el.perform("AXScrollToVisible").map_err(|e| err("scroll to it", e))?;
                self.settle(pid, 50, 300);
                return Ok(self.base(&r, "ax"));
            }
        }
        // The scroll area: the target, else the largest one in the window.
        let area = if has_target {
            let (_, el, _) = self.target_el(sess, step)?;
            ancestor_role(&el, &["AXScrollArea"], 4).unwrap_or(el)
        } else {
            let w = self.current_window(sess)?;
            let walk = self.walk_window(&w, 1500);
            walk.nodes
                .iter()
                .filter(|n| n.role == "AXScrollArea")
                .max_by(|a, b| {
                    let fa = a.frame.map(|f| f.size.width * f.size.height).unwrap_or(0.0);
                    let fb = b.frame.map(|f| f.size.width * f.size.height).unwrap_or(0.0);
                    fa.partial_cmp(&fb).unwrap()
                })
                .map(|n| n.el.clone())
                .ok_or("no scrollable area in this window")?
        };
        let vertical = !matches!(dir, "left" | "right");
        let bar = area.element(if vertical { "AXVerticalScrollBar" } else { "AXHorizontalScrollBar" });
        let mut v = json!({ "tier": "ax" });
        if let Some(bar) = bar {
            let cur = bar.get("AXValue").ok().and_then(|x| x.as_num()).unwrap_or(0.0);
            let target = match to {
                Some("top") | Some("start") => 0.0,
                Some("bottom") | Some("end") => 1.0,
                _ => {
                    // One "amount" is roughly a page: the visible share of the content.
                    let page = area.frame().and_then(|f| {
                        let doc = area.elements("AXChildren").into_iter().next()?.frame()?;
                        Some(if vertical { f.size.height / doc.size.height.max(1.0) } else { f.size.width / doc.size.width.max(1.0) })
                    });
                    let step_v = page.unwrap_or(0.2).clamp(0.02, 1.0) * amount;
                    if matches!(dir, "up" | "left") {
                        cur - step_v
                    } else {
                        cur + step_v
                    }
                }
            }
            .clamp(0.0, 1.0);
            if bar.set_num("AXValue", target).is_ok() {
                // The bar itself says where it is; only the redraw is waited for.
                self.settle(pid, 25, 300);
                let now = bar.get("AXValue").ok().and_then(|x| x.as_num()).unwrap_or(target);
                v["position"] = json!((now * 1000.0).round() / 1000.0);
                v["at_end"] = json!(now >= 0.999);
                v["at_start"] = json!(now <= 0.001);
                return Ok(v);
            }
        }
        // Wheel events to the app at the area's centre.
        let f = area.frame().ok_or("the scroll area has no frame")?;
        let lines = (amount * 8.0).round() as i32 * if matches!(dir, "up" | "left") { -1 } else { 1 };
        let lines = match to {
            Some("top") | Some("start") => -5000,
            Some("bottom") | Some("end") => 5000,
            _ => lines,
        };
        let win = self.win_of(&area);
        let (dy, dx) = if vertical { (lines, 0) } else { (0, lines) };
        input::scroll(&self.src, self.dest(pid), f.center(), dy, dx, win);
        self.settle(pid, 60, 400);
        v["tier"] = json!("input");
        Ok(v)
    }

    pub fn step_focus(&mut self, sess: &mut Session, step: &Value) -> StepResult {
        let (r, el, _) = self.target_el(sess, step)?;
        el.set_bool("AXFocused", true).map_err(|e| err("focus", e))?;
        Ok(self.base(&r, "ax"))
    }

    pub fn step_drag(&mut self, sess: &mut Session, step: &Value) -> StepResult {
        let pid = self.pid(sess)?;
        let from = self.resolve(sess, step, "from")?;
        let to = self.resolve(sess, step, "to")?;
        let p = |r: &Resolved| -> Result<CGPoint, String> { r.point.or_else(|| r.el.as_ref().and_then(|e| e.frame()).map(|f| f.center())).ok_or_else(|| format!("{} has no position", r.desc)) };
        let (a, b) = (p(&from)?, p(&to)?);
        self.ensure_reachable(pid, &[a, b], from.el.as_ref().and_then(|e| e.window()).as_ref())?;
        let win = from.el.as_ref().and_then(|e| self.win_of(e)).or_else(|| self.win_current(sess));
        let before = self.notes_count(pid);
        input::drag(&self.src, self.dest(pid), a, b, 12, win);
        let n = self.settle(pid, 100, 800);
        let mut v = json!({ "from": from.desc, "to": to.desc, "tier": if self.lease.is_some() { "takeover" } else { "input" } });
        if n == 0 && self.notes_count(pid) == before {
            v["effect"] = json!(false);
            if self.lease.is_none() {
                v["hint"] = json!("drag and drop usually needs the real mouse: wrap it in a takeover step");
            }
        }
        Ok(v)
    }

    pub fn step_close(&mut self, sess: &mut Session, step: &Value) -> StepResult {
        let t = self.require_target(sess)?;
        let w = match step.get("window") {
            Some(Value::String(ws)) if sess.windows.contains_key(ws) => sess.windows[ws].clone(),
            _ => self.current_window(sess)?,
        };
        let title = w.string("AXTitle").unwrap_or_default();
        let btn = w.element("AXCloseButton").ok_or("this window has no close button")?;
        btn.perform("AXPress").map_err(|e| err("close", e))?;
        self.settle(t.pid, 100, 800);
        if let Some(tt) = sess.target.as_mut() {
            if tt.pinned.as_ref() == Some(&w) {
                tt.pinned = None;
            }
        }
        // A "save changes?" sheet keeps the window open.
        let still = w.alive() && El::app(t.pid).windows().contains(&w);
        Ok(json!({ "closed": !still, "title": title, "tier": "ax", "note": if still { "the window is still open (it may be asking to save: snapshot to see)" } else { "" } }))
    }

    pub fn step_quit(&mut self, sess: &mut Session, step: &Value) -> StepResult {
        let info = match s(step, "app") {
            Some(a) => apps::find(a).ok_or_else(|| format!("no running app matches \"{a}\""))?,
            None => {
                let t = self.require_target(sess)?;
                apps::by_pid(t.pid).ok_or("the app is not running")?
            }
        };
        self.check_app(&info)?;
        let force = step.get("force").and_then(Value::as_bool).unwrap_or(false);
        if !apps::quit(info.pid, force) {
            return Err(format!("{} refused to quit", info.name));
        }
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(5) && apps::by_pid(info.pid).is_some() {
            std::thread::sleep(Duration::from_millis(100));
        }
        let gone = apps::by_pid(info.pid).is_none();
        if gone && sess.target.as_ref().map(|t| t.pid) == Some(info.pid) {
            sess.target = None;
        }
        Ok(json!({ "app": info.name, "quit": gone, "note": if gone { "" } else { "still running (it may be asking to save)" } }))
    }

    pub fn step_hide(&mut self, sess: &mut Session, step: &Value, hide: bool) -> StepResult {
        let t = match s(step, "app") {
            Some(a) => {
                let info = apps::find(a).ok_or_else(|| format!("no running app matches \"{a}\""))?;
                self.check_app(&info)?;
                info.pid
            }
            None => self.require_target(sess)?.pid,
        };
        apps::hide(t, hide);
        Ok(json!({ "hidden": hide }))
    }

    pub fn step_window(&mut self, sess: &mut Session, step: &Value) -> StepResult {
        let t = self.require_target(sess)?;
        let w = match step.get("window") {
            Some(Value::String(ws)) if sess.windows.contains_key(ws) => sess.windows[ws].clone(),
            _ => self.current_window(sess)?,
        };
        let action = s(step, "action").unwrap_or("raise");
        match action {
            // Raises it among the app's own windows; the app itself stays where it is.
            "raise" => w.perform("AXRaise").map_err(|e| err("raise", e))?,
            "minimize" => w.set_bool("AXMinimized", true).map_err(|e| err("minimize", e))?,
            "restore" | "unminimize" => w.set_bool("AXMinimized", false).map_err(|e| err("restore", e))?,
            "move" | "resize" | "frame" => {
                if let (Some(x), Some(y)) = (step.get("x").and_then(Value::as_f64), step.get("y").and_then(Value::as_f64)) {
                    w.set_point("AXPosition", CGPoint { x, y }).map_err(|e| err("move", e))?;
                }
                if let (Some(wd), Some(h)) = (step.get("w").or_else(|| step.get("width")).and_then(Value::as_f64), step.get("h").or_else(|| step.get("height")).and_then(Value::as_f64)) {
                    w.set_size("AXSize", crate::ffi::CGSize { width: wd, height: h }).map_err(|e| err("resize", e))?;
                }
            }
            other => return Err(format!("unknown window action \"{other}\" (raise, minimize, restore, move, resize)")),
        }
        self.settle(t.pid, 60, 400);
        let f = w.frame().unwrap_or_default();
        Ok(json!({ "window": sess.window_ref(&w), "action": action, "frame": [f.origin.x, f.origin.y, f.size.width, f.size.height], "tier": "ax" }))
    }
}

impl Node {
    /// A node with just a role and label (for scoring menu items and rows).
    pub fn stub(el: El, role: &str, label: &str) -> Node {
        Node {
            el,
            role: role.into(),
            subrole: String::new(),
            title: label.into(),
            desc: String::new(),
            value: None::<AxVal>,
            ident: String::new(),
            placeholder: String::new(),
            help: String::new(),
            enabled: true,
            focused: false,
            selected: false,
            expanded: None,
            min: None,
            max: None,
            frame: None,
            parent: None,
            children: Vec::new(),
            total: None,
            title_el: String::new(),
        }
    }
}
