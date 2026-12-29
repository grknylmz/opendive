//! `view`: the window as the planner sees it. Visible, useful controls only, one per line,
//! within a size budget, with the facts the runner and the safety rules need about each control.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{json, Value};

use crate::ax::El;
use crate::engine::{Engine, Session, StepResult};
use crate::tree::{self, Node, RenderOpts, WalkOpts};

static LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^(\S+)(?: "([^"]*)")? (e\d+)(.*)$"#).unwrap());
static VALUE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#" value="(?:[^"\\]|\\.)*""#).unwrap());
static IDENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#" id=\S+"#).unwrap());

/// Containers and decoration that say nothing without a name.
fn noise(role: &str, label: &str, rest: &str) -> bool {
    if matches!(role, "close-button" | "minimize-button" | "zoom-button" | "fullscreen-button" | "splitter" | "sort-button" | "busy" | "column" | "ruler" | "handle") {
        return true;
    }
    label.is_empty()
        && !rest.contains("focused")
        && !rest.contains("value=")
        && !matches!(role, "text-field" | "text-area" | "search-field" | "secure-field" | "combo-box" | "row" | "checkbox" | "switch" | "slider" | "popup" | "dialog" | "sheet" | "button" | "radio" | "stepper" | "date-field" | "table" | "outline" | "list")
}

/// Lower is kept first when the window does not fit the budget.
fn priority(role: &str, rest: &str, in_dialog: bool) -> u8 {
    if rest.contains("focused") || in_dialog || matches!(role, "window" | "dialog" | "sheet") {
        return 0;
    }
    match role {
        "text-field" | "text-area" | "search-field" | "secure-field" | "combo-box" | "popup" | "checkbox" | "radio" | "switch" | "slider" | "stepper" | "tabs" | "tab" | "date-field" => 1,
        "button" | "menu-button" | "link" | "disclosure" | "color-well" => 2,
        "row" | "cell" | "table" | "outline" | "list" => 3,
        "heading" => 3,
        "text" => 4,
        _ => 5,
    }
}

/// A stable description of what a control is, to notice when it became something else.
pub fn identity(el: &El, n: &Node) -> String {
    if n.role == "AXRow" {
        let walk = tree::walk(el, &WalkOpts { max_nodes: 80, max_depth: 8, ..Default::default() });
        return format!("row {}", tree::clip(&tree::row_summary(&walk.nodes, 0), 200));
    }
    if n.role == "AXWindow" {
        return "window".into();
    }
    tree::describe(n)
}

impl Engine {
    pub fn step_view(&mut self, sess: &mut Session, step: &Value) -> StepResult {
        let max = step.get("max").and_then(Value::as_u64).unwrap_or(2600) as usize;
        let t = self.require_target(sess)?;
        let menus = self.menu_titles(t.pid);
        let w = match self.current_window(sess) {
            Ok(w) => w,
            Err(e) => {
                return Ok(json!({ "app": t.name, "bundle": t.bundle, "pid": t.pid, "window": "", "title": "", "text": "(no open window)", "note": e, "controls": [], "menus": menus, "web": false, "dialog": "" }));
            }
        };
        let walk = self.walk_window(&w, 3000);
        let r = tree::render(&walk.nodes, &mut sess.refs, t.pid, &RenderOpts { max_chars: 200_000, query: None, role: None });
        let by_ref: HashMap<String, usize> = walk.nodes.iter().enumerate().filter_map(|(i, n)| sess.refs.ref_of(&n.el).map(|r| (r, i))).collect();
        // The sheet or dialog a control sits in, and that dialog's text.
        let dialog_of = |mut i: usize| -> Option<usize> {
            loop {
                let n = &walk.nodes[i];
                if n.role == "AXSheet" || n.role == "AXPopover" || matches!(n.subrole.as_str(), "AXDialog" | "AXSystemDialog") {
                    return Some(i);
                }
                i = n.parent?;
            }
        };
        let mut by_label: HashMap<String, u32> = HashMap::new();
        for l in &r.lines {
            if let Some(c) = LINE.captures(l.trim()).and_then(|c| c.get(2)).filter(|m| m.as_str().chars().count() == 1) {
                *by_label.entry(c.as_str().to_string()).or_default() += 1;
            }
        }
        let mut controls = Vec::new();
        // (order, priority, text)
        let mut lines: Vec<(u8, String)> = Vec::new();
        let mut dialog = String::new();
        let mut web = false;
        for raw in &r.lines {
            let Some(c) = LINE.captures(raw.trim()) else { continue };
            let (role, label, rf) = (c[1].to_string(), c.get(2).map(|m| m.as_str().to_string()).unwrap_or_default(), c[3].to_string());
            let rest = IDENT.replace_all(&c[4], "").to_string();
            // Only fields have values worth reading; links and headings carry empty or technical ones.
            let rest = if matches!(role.as_str(), "link" | "heading" | "group" | "web-area" | "button" | "image" | "tab" | "row") { VALUE.replace(&rest, "").to_string() } else { rest };
            let Some(&i) = by_ref.get(&rf) else { continue };
            let n = &walk.nodes[i];
            web |= role == "web-area";
            let d = dialog_of(i);
            if let Some(d) = d {
                if role == "text" && dialog.len() < 600 {
                    dialog.push_str(&label);
                    dialog.push(' ');
                }
                let _ = d;
            }
            if noise(&role, &label, &rest) {
                continue;
            }
            let f = n.frame.unwrap_or_default();
            controls.push(json!({
                "ref": rf, "role": role, "label": label,
                "value": if n.is_secure() { Value::Null } else { json!(n.value_text()) },
                "checked": match n.role.as_str() { "AXCheckBox" | "AXRadioButton" | "AXSwitch" => n.value.as_ref().and_then(|v| v.as_num()).map(|v| v >= 1.0), _ => None },
                "enabled": n.enabled, "secure": n.is_secure(), "dialog": d.is_some(), "focused": n.focused,
                "frame": [f.origin.x, f.origin.y, f.size.width, f.size.height],
                "identity": if n.role == "AXRow" { format!("row {}", tree::clip(&tree::row_summary(&walk.nodes, i), 200)) } else if n.role == "AXWindow" { "window".into() } else { tree::describe(n) },
            }));
            let named = if label.is_empty() { role.clone() } else { format!("{role} \"{label}\"") };
            // Keypads: next to "7", a number like e47 invites mistakes. These go by name only.
            let keypad = matches!(role.as_str(), "button" | "radio") && label.chars().count() == 1 && by_label.get(label.as_str()) == Some(&1);
            lines.push((priority(&role, &rest, d.is_some()), if keypad { format!("{named}{rest}") } else { format!("{rf} {named}{rest}") }));
        }
        // A caption next to a control of the same name, or the window's own title, says nothing new.
        let names: std::collections::HashSet<String> = controls.iter().filter(|c| c["role"] != "text").filter_map(|c| c["label"].as_str().map(tree::norm_text)).filter(|l| !l.is_empty()).collect();
        lines.retain(|(_, l)| !(l.split(' ').nth(1) == Some("text") && !l.contains("focused") && !l.contains("value=") && l.split('"').nth(1).is_some_and(|t| names.contains(&tree::norm_text(t)))));
        // Keep the most useful lines within the budget, in window order.
        let mut order: Vec<usize> = (0..lines.len()).collect();
        order.sort_by_key(|&i| (lines[i].0, i));
        let mut keep = vec![false; lines.len()];
        let mut used = 0;
        let mut dropped = 0;
        for i in order {
            let len = lines[i].1.chars().count() + 1;
            if used + len > max {
                dropped += 1;
                continue;
            }
            used += len;
            keep[i] = true;
        }
        let mut text: Vec<String> = lines.iter().zip(&keep).filter(|(_, k)| **k).map(|(l, _)| l.1.clone()).collect();
        if dropped > 0 {
            text.push(format!("({dropped} more lines not shown)"));
        }
        let others: Vec<String> = El::app(t.pid).windows().into_iter().filter(|x| *x != w).filter_map(|x| x.string("AXTitle")).filter(|s| !s.is_empty()).take(6).collect();
        let f = w.frame().unwrap_or_default();
        let useful = controls.iter().filter(|c| !matches!(c["role"].as_str(), Some("window") | Some("text") | Some("heading") | Some("web-area"))).count();
        Ok(json!({
            "app": t.name, "bundle": t.bundle, "pid": t.pid,
            "window": sess.window_ref(&w), "title": w.string("AXTitle").unwrap_or_default(),
            "text": text.join("\n"), "controls": controls, "useful": useful, "menus": menus, "other_windows": others,
            "web": web, "dialog": dialog.trim(), "frame": [f.origin.x, f.origin.y, f.size.width, f.size.height],
            "walk_ms": walk.ms as u64, "partial": walk.truncated,
        }))
    }

    /// Where a control is now (for marks that follow it).
    pub fn step_frame(&mut self, sess: &mut Session, step: &Value) -> StepResult {
        let r = self.resolve(sess, step, "target")?;
        let f = r.el.as_ref().and_then(|e| e.frame()).ok_or("no frame")?;
        let w = r.el.as_ref().and_then(|e| e.window()).and_then(|w| w.frame());
        let visible = w.map(|w| w.intersects(&f)).unwrap_or(true) && !f.is_empty();
        Ok(json!({ "frame": [f.origin.x, f.origin.y, f.size.width, f.size.height], "visible": visible }))
    }

    /// Brings the session's app and its current window to the front.
    pub fn step_front(&mut self, sess: &mut Session) -> StepResult {
        let t = self.require_target(sess)?;
        // Activation may put another window of the app first: keep the one in use.
        let w = self.current_window(sess);
        // On purpose: the focus guard must not undo it.
        self.fronted = true;
        crate::apps::activate(t.pid);
        if let Ok(w) = w {
            let _ = w.set_bool("AXMain", true);
            let _ = w.perform("AXRaise");
        }
        Ok(json!({ "front": t.name }))
    }

    fn menu_titles(&mut self, pid: i32) -> Vec<String> {
        if let Some(m) = self.menu_names.get(&pid) {
            return m.clone();
        }
        let m: Vec<String> = El::app(pid)
            .element("AXMenuBar")
            .map(|b| b.elements("AXChildren").iter().filter_map(|c| c.string("AXTitle")).filter(|t| t != "Apple" && !t.is_empty()).collect())
            .unwrap_or_default();
        if !m.is_empty() {
            self.menu_names.insert(pid, m.clone());
        }
        m
    }
}
