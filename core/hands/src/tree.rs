//! Window snapshots: a bounded walk of the accessibility tree (one batched IPC per node), compact
//! text for the model with stable element refs, fuzzy element search and snapshot diffs.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::ax::{AxVal, El};
use crate::ffi::CGRect;

/// Attributes fetched per node in one round trip.
const ATTRS: [&str; 17] = [
    "AXRole",
    "AXSubrole",
    "AXTitle",
    "AXDescription",
    "AXValue",
    "AXIdentifier",
    "AXEnabled",
    "AXFocused",
    "AXSelected",
    "AXPosition",
    "AXSize",
    "AXChildren",
    "AXPlaceholderValue",
    "AXHelp",
    "AXExpanded",
    "AXMinValue",
    "AXMaxValue",
];

/// Containers whose children can run into thousands (only visible rows are walked).
const BIG: [&str; 6] = ["AXTable", "AXOutline", "AXList", "AXBrowser", "AXGrid", "AXCollection"];
const MAX_CHILDREN: usize = 120;
/// How much of a field's text the planner sees.
pub const SHOWN: usize = 500;

#[derive(Clone)]
pub struct Node {
    pub el: El,
    pub role: String,
    pub subrole: String,
    pub title: String,
    pub desc: String,
    pub value: Option<AxVal>,
    pub ident: String,
    pub placeholder: String,
    pub help: String,
    pub enabled: bool,
    pub focused: bool,
    pub selected: bool,
    pub expanded: Option<bool>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub frame: Option<CGRect>,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    /// Children the container really has when only some were walked.
    pub total: Option<usize>,
    /// Label taken from a separate title element (AXTitleUIElement).
    pub title_el: String,
}

impl Node {
    /// The name a user would read for this element.
    pub fn label(&self) -> String {
        for s in [&self.title, &self.desc, &self.title_el] {
            let t = s.trim();
            if !t.is_empty() {
                return clip(t, 120);
            }
        }
        if self.role == "AXStaticText" || self.role == "AXHeading" {
            if let Some(v) = self.value.as_ref().and_then(|v| v.display()) {
                return clip(v.trim(), 160);
            }
        }
        if !self.placeholder.trim().is_empty() {
            return clip(self.placeholder.trim(), 80);
        }
        if !self.help.trim().is_empty() {
            return clip(self.help.trim(), 80);
        }
        String::new()
    }

    pub fn value_text(&self) -> Option<String> {
        if self.role == "AXStaticText" || self.role == "AXHeading" {
            // Usually the text is the name. A display ("Edit field" showing 42) has both.
            let v = self.value.as_ref().and_then(|v| v.display())?;
            let named = [&self.title, &self.desc, &self.title_el].iter().any(|s| !s.trim().is_empty());
            return (named && norm_text(&v) != norm_text(&self.label())).then_some(v);
        }
        self.value.as_ref().and_then(|v| v.display())
    }

    pub fn short_role(&self) -> String {
        short_role(&self.role, &self.subrole)
    }

    pub fn is_secure(&self) -> bool {
        self.subrole == "AXSecureTextField" || self.role == "AXSecureTextField"
    }

    pub fn is_text_input(&self) -> bool {
        matches!(self.role.as_str(), "AXTextField" | "AXTextArea" | "AXComboBox" | "AXSearchField") || self.is_secure()
    }
}

pub fn clip(s: &str, n: usize) -> String {
    let flat: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= n {
        flat
    } else {
        let mut out: String = flat.chars().take(n).collect();
        out.push('…');
        out
    }
}

pub fn short_role(role: &str, subrole: &str) -> String {
    match subrole {
        "AXSecureTextField" => return "secure-field".into(),
        "AXSearchField" => return "search-field".into(),
        "AXCloseButton" => return "close-button".into(),
        "AXMinimizeButton" => return "minimize-button".into(),
        "AXZoomButton" => return "zoom-button".into(),
        "AXFullScreenButton" => return "fullscreen-button".into(),
        "AXTabButton" => return "tab".into(),
        "AXSwitch" | "AXToggle" => return "switch".into(),
        "AXSortButton" => return "sort-button".into(),
        "AXDialog" | "AXSystemDialog" | "AXFloatingWindow" => return "dialog".into(),
        _ => {}
    }
    let r = match role {
        "AXButton" => "button",
        "AXStaticText" => "text",
        "AXTextField" => "text-field",
        "AXTextArea" => "text-area",
        "AXCheckBox" => "checkbox",
        "AXRadioButton" => "radio",
        "AXPopUpButton" => "popup",
        "AXMenuButton" => "menu-button",
        "AXComboBox" => "combo-box",
        "AXSlider" => "slider",
        "AXIncrementor" => "stepper",
        "AXTable" => "table",
        "AXOutline" => "outline",
        "AXList" => "list",
        "AXRow" => "row",
        "AXCell" => "cell",
        "AXColumn" => "column",
        "AXTabGroup" => "tabs",
        "AXToolbar" => "toolbar",
        "AXWindow" => "window",
        "AXSheet" => "sheet",
        "AXDrawer" => "drawer",
        "AXImage" => "image",
        "AXLink" => "link",
        "AXHeading" => "heading",
        "AXWebArea" => "web-area",
        "AXMenu" => "menu",
        "AXMenuItem" => "menu-item",
        "AXMenuBar" => "menu-bar",
        "AXMenuBarItem" => "menu-bar-item",
        "AXDisclosureTriangle" => "disclosure",
        "AXColorWell" => "color-well",
        "AXDateField" => "date-field",
        "AXProgressIndicator" => "progress",
        "AXBusyIndicator" => "busy",
        "AXLevelIndicator" => "level",
        "AXValueIndicator" => "value-indicator",
        "AXSplitter" => "splitter",
        "AXScrollArea" => "scroll-area",
        "AXScrollBar" => "scroll-bar",
        "AXGroup" => "group",
        "AXRadioGroup" => "radio-group",
        "AXBrowser" => "browser",
        "AXGrid" => "grid",
        "AXSplitGroup" => "split-group",
        "AXApplication" => "app",
        "AXLayoutArea" => "layout",
        "AXLayoutItem" => "item",
        "AXRuler" => "ruler",
        "AXHandle" => "handle",
        "AXPopover" => "popover",
        "AXDockItem" => "dock-item",
        other => {
            let s = other.trim_start_matches("AX");
            return kebab(s);
        }
    };
    r.to_string()
}

fn kebab(s: &str) -> String {
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            out.push('-');
        }
        out.extend(c.to_lowercase());
    }
    if out.is_empty() {
        "element".into()
    } else {
        out
    }
}

/// Roles shown only through their children when they carry no name of their own.
fn is_layout(n: &Node) -> bool {
    matches!(
        n.role.as_str(),
        "AXGroup" | "AXSplitGroup" | "AXScrollArea" | "AXLayoutArea" | "AXLayoutItem" | "AXUnknown" | "AXCell" | "AXColumn" | "AXRadioGroup" | "AXMatte" | "AXGrowArea"
    ) && n.title.trim().is_empty()
        && n.desc.trim().is_empty()
        && n.ident.trim().is_empty()
}

fn skipped(n: &Node) -> bool {
    matches!(n.role.as_str(), "AXScrollBar" | "AXMenuBar" | "AXValueIndicator" | "AXSplitter" | "AXGrowArea" | "AXRuler")
        || (n.role == "AXImage" && n.label().is_empty())
        || (n.role == "AXStaticText" && n.label().is_empty())
}

pub struct Walk {
    pub nodes: Vec<Node>,
    pub truncated: bool,
    pub ms: u128,
}

pub struct WalkOpts {
    pub max_nodes: usize,
    pub max_depth: usize,
    pub deadline: Duration,
    /// Skip subtrees outside this rect (the window's frame).
    pub clip: Option<CGRect>,
}

impl Default for WalkOpts {
    fn default() -> WalkOpts {
        WalkOpts { max_nodes: 2500, max_depth: 40, deadline: Duration::from_millis(2500), clip: None }
    }
}

fn read_node(el: &El, parent: Option<usize>) -> Option<(Node, Vec<El>)> {
    let (vals, mut kids) = el.many(&ATTRS).ok()?;
    let s = |i: usize| vals.get(i).cloned().flatten().and_then(|v| match v {
        AxVal::Str(s) => Some(s),
        _ => None,
    });
    let b = |i: usize| vals.get(i).cloned().flatten().and_then(|v| v.as_bool());
    let role = s(0).unwrap_or_default();
    let frame = match (vals.get(9).cloned().flatten(), vals.get(10).cloned().flatten()) {
        (Some(AxVal::Point(p)), Some(AxVal::Size(sz))) => Some(CGRect { origin: p, size: sz }),
        _ => None,
    };
    let mut total = None;
    if BIG.contains(&role.as_str()) {
        let all = el.count("AXChildren").unwrap_or(kids.len());
        let rows = el.elements("AXVisibleRows");
        let vis = if rows.is_empty() { el.elements("AXVisibleChildren") } else { rows };
        if !vis.is_empty() {
            if vis.len() < all {
                total = Some(all);
            }
            // Headers and columns stay out; visible rows are what the user sees.
            kids = vis;
        }
    }
    if kids.len() > MAX_CHILDREN {
        total = Some(total.unwrap_or(kids.len()));
        kids.truncate(MAX_CHILDREN);
    }
    let mut n = Node {
        el: el.clone(),
        role,
        subrole: s(1).unwrap_or_default(),
        title: s(2).unwrap_or_default(),
        desc: s(3).unwrap_or_default(),
        value: vals.get(4).cloned().flatten(),
        // AppKit's generated ids ("_NS:8") mean nothing to a reader.
        ident: s(5).filter(|i| !i.starts_with("_NS:")).unwrap_or_default(),
        enabled: b(6).unwrap_or(true),
        focused: b(7).unwrap_or(false),
        selected: b(8).unwrap_or(false),
        frame,
        children: Vec::new(),
        placeholder: s(12).unwrap_or_default(),
        help: s(13).unwrap_or_default(),
        expanded: b(14),
        min: vals.get(15).cloned().flatten().and_then(|v| v.as_num()),
        max: vals.get(16).cloned().flatten().and_then(|v| v.as_num()),
        parent,
        total,
        title_el: String::new(),
    };
    // Unlabelled inputs: the label lives in another element (AXTitleUIElement).
    if n.title.is_empty() && n.desc.is_empty() && matches!(n.role.as_str(), "AXTextField" | "AXPopUpButton" | "AXSlider" | "AXComboBox" | "AXTextArea" | "AXCheckBox") {
        if let Some(t) = el.element("AXTitleUIElement") {
            n.title_el = t.string("AXValue").or_else(|| t.string("AXTitle")).unwrap_or_default();
        }
    }
    Some((n, kids))
}

/// Walks the tree under `root` depth-first (pre-order) within the budget.
pub fn walk(root: &El, opts: &WalkOpts) -> Walk {
    let t0 = Instant::now();
    let mut nodes: Vec<Node> = Vec::new();
    let mut truncated = false;
    // Stack of (element, depth, parent index); children pushed in reverse for pre-order.
    let mut stack: Vec<(El, usize, Option<usize>)> = vec![(root.clone(), 0, None)];
    while let Some((el, depth, parent)) = stack.pop() {
        if nodes.len() >= opts.max_nodes || t0.elapsed() > opts.deadline {
            truncated = true;
            break;
        }
        let Some((node, kids)) = read_node(&el, parent) else { continue };
        // Off-window subtrees (scrolled away) are skipped.
        if let (Some(clip), Some(f)) = (opts.clip, node.frame) {
            if depth > 1 && !f.is_empty() && !f.intersects(&clip) {
                continue;
            }
        }
        let idx = nodes.len();
        if let Some(p) = parent {
            nodes[p].children.push(idx);
        }
        let skip_kids = node.role == "AXMenuBar" || (node.role == "AXMenu" && depth > 0 && node.parent.is_none());
        nodes.push(node);
        if depth < opts.max_depth && !skip_kids {
            for k in kids.into_iter().rev() {
                stack.push((k, depth + 1, Some(idx)));
            }
        }
    }
    if !stack.is_empty() {
        truncated = true;
    }
    Walk { nodes, truncated, ms: t0.elapsed().as_millis() }
}

/// Stable short refs (`e12`) for elements of one session.
#[derive(Default)]
pub struct Refs {
    by_el: HashMap<El, String>,
    pub entries: HashMap<String, RefEntry>,
    next: u32,
}

#[derive(Clone)]
pub struct RefEntry {
    pub el: El,
    pub role: String,
    pub label: String,
    /// Role path from the window (`AXWindow/AXGroup[1]/AXButton[3]`) for re-finding.
    pub path: String,
}

impl Refs {
    pub fn get_or_add(&mut self, n: &Node, _pid: i32, path: &str) -> String {
        if let Some(r) = self.by_el.get(&n.el) {
            if let Some(e) = self.entries.get_mut(r) {
                e.label = n.label();
                e.path = path.to_string();
            }
            return r.clone();
        }
        self.next += 1;
        let r = format!("e{}", self.next);
        self.by_el.insert(n.el.clone(), r.clone());
        self.entries.insert(r.clone(), RefEntry { el: n.el.clone(), role: n.role.clone(), label: n.label(), path: path.to_string() });
        r
    }

    pub fn ref_of(&self, el: &El) -> Option<String> {
        self.by_el.get(el).cloned()
    }

    pub fn get(&self, r: &str) -> Option<&RefEntry> {
        self.entries.get(r.trim())
    }

    /// Forgets refs whose elements are gone (keeps the table small over long sessions).
    pub fn prune(&mut self) {
        if self.entries.len() < 4000 {
            return;
        }
        let dead: Vec<String> = self.entries.iter().filter(|(_, e)| !e.el.alive()).map(|(k, _)| k.clone()).collect();
        for k in dead {
            if let Some(e) = self.entries.remove(&k) {
                self.by_el.remove(&e.el);
            }
        }
    }
}

/// Role paths (`AXWindow/AXGroup[0]/AXButton[2]`) of every node, by index.
pub fn paths(nodes: &[Node]) -> Vec<String> {
    let mut out = vec![String::new(); nodes.len()];
    for i in 0..nodes.len() {
        let n = &nodes[i];
        out[i] = match n.parent {
            None => n.role.clone(),
            Some(p) => {
                let same = nodes[p].children.iter().take_while(|&&c| c != i).filter(|&&c| nodes[c].role == n.role).count();
                format!("{}/{}[{}]", out[p], n.role, same)
            }
        };
    }
    out
}

pub struct Rendered {
    pub text: String,
    pub lines: Vec<String>,
}

pub struct RenderOpts {
    pub max_chars: usize,
    /// Only nodes whose label/value/role matches this (plus their ancestors).
    pub query: Option<String>,
    pub role: Option<String>,
}

pub fn row_summary(nodes: &[Node], i: usize) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut stack: Vec<usize> = nodes[i].children.iter().rev().copied().collect();
    while let Some(c) = stack.pop() {
        let n = &nodes[c];
        let t = if n.role == "AXStaticText" || n.role == "AXHeading" {
            n.label()
        } else if n.is_text_input() || n.role == "AXCell" || n.role == "AXGroup" {
            n.value_text().map(|v| clip(&v, 80)).unwrap_or_default()
        } else {
            String::new()
        };
        if !t.is_empty() && !parts.contains(&t) && parts.len() < 8 {
            parts.push(t);
        }
        for k in n.children.iter().rev() {
            stack.push(*k);
        }
    }
    parts.join(" · ")
}

/// Whether a row's descendant is a control worth its own line.
fn control_in_row(n: &Node) -> bool {
    matches!(
        n.role.as_str(),
        "AXButton" | "AXCheckBox" | "AXRadioButton" | "AXTextField" | "AXPopUpButton" | "AXMenuButton" | "AXComboBox" | "AXSlider" | "AXDisclosureTriangle" | "AXLink"
    )
}

/// The line for one node (without indentation and ref).
pub fn describe(n: &Node) -> String {
    let mut s = n.short_role();
    // Window buttons say what they are by role.
    if matches!(n.subrole.as_str(), "AXCloseButton" | "AXMinimizeButton" | "AXZoomButton" | "AXFullScreenButton") {
        return s;
    }
    let label = n.label();
    if !label.is_empty() {
        s.push_str(&format!(" \"{}\"", label.replace('"', "'")));
    }
    s
}

fn flags(n: &Node) -> String {
    let mut f: Vec<String> = Vec::new();
    match n.role.as_str() {
        "AXCheckBox" | "AXRadioButton" | "AXSwitch" => {
            if let Some(v) = n.value.as_ref().and_then(|v| v.as_num()) {
                f.push(if v >= 1.0 { "checked".into() } else { "unchecked".into() });
            }
        }
        _ => {
            if n.is_secure() {
                // Secure fields never expose their value.
            } else if let Some(v) = n.value_text() {
                let total = v.chars().count();
                // Written the way the planner writes it, so a line break is not taken for a mistake.
                let mut shown: String = v.chars().take(SHOWN).collect::<String>().replace('\\', "\\\\").replace('\n', "\\n").replace('"', "\\\"");
                if total > SHOWN {
                    shown.push('…');
                }
                if !(n.role == "AXButton" && v.is_empty()) {
                    let mut item = format!("value=\"{shown}\"");
                    if total > SHOWN {
                        item.push_str(&format!(" ({total} chars)"));
                    }
                    f.push(item);
                }
            }
        }
    }
    if matches!(n.role.as_str(), "AXSlider" | "AXIncrementor" | "AXProgressIndicator" | "AXLevelIndicator") {
        if let (Some(a), Some(b)) = (n.min, n.max) {
            f.push(format!("range={}..{}", fmt_num(a), fmt_num(b)));
        }
    }
    if n.focused {
        f.push("focused".into());
    }
    if n.selected && n.role != "AXRadioButton" {
        f.push("selected".into());
    }
    if !n.enabled {
        f.push("disabled".into());
    }
    if let Some(e) = n.expanded {
        if matches!(n.role.as_str(), "AXRow" | "AXDisclosureTriangle" | "AXPopUpButton" | "AXComboBox" | "AXMenuButton") {
            f.push(if e { "expanded".into() } else { "collapsed".into() });
        }
    }
    if let Some(t) = n.total {
        f.push(format!("{} of {t} shown", n.children.len()));
    }
    if !n.ident.is_empty() && n.title.is_empty() && n.desc.is_empty() {
        f.push(format!("id={}", n.ident));
    }
    f.join(" ")
}

fn fmt_num(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{}", v as i64)
    } else {
        format!("{v:.2}")
    }
}

/// Compact text of a walk. Every printed node gets a ref.
pub fn render(nodes: &[Node], refs: &mut Refs, pid: i32, opts: &RenderOpts) -> Rendered {
    let paths = paths(nodes);
    // Which nodes match the query (with their ancestors kept for context).
    let keep: Option<Vec<bool>> = opts.query.as_ref().map(|q| {
        let ql = q.to_lowercase();
        let rl = opts.role.as_ref().map(|r| r.to_lowercase());
        let mut keep = vec![false; nodes.len()];
        for (i, n) in nodes.iter().enumerate() {
            let hay = format!("{} {} {}", n.label(), n.value_text().unwrap_or_default(), n.ident).to_lowercase();
            let role_ok = rl.as_ref().map(|r| n.short_role().contains(r.as_str()) || n.role.to_lowercase().contains(r.as_str())).unwrap_or(true);
            if role_ok && (ql.is_empty() || hay.contains(&ql)) {
                let mut j = Some(i);
                while let Some(k) = j {
                    if keep[k] {
                        break;
                    }
                    keep[k] = true;
                    j = nodes[k].parent;
                }
            }
        }
        keep
    });
    let mut lines: Vec<String> = Vec::new();
    let mut chars = 0usize;
    let mut truncated = false;
    // (node, printed depth)
    let mut stack: Vec<(usize, usize)> = if nodes.is_empty() { vec![] } else { vec![(0, 0)] };
    while let Some((i, d)) = stack.pop() {
        let n = &nodes[i];
        if let Some(k) = &keep {
            if !k[i] {
                continue;
            }
        }
        if skipped(n) && i != 0 {
            continue;
        }
        let layout = is_layout(n) && i != 0;
        let mut child_depth = d;
        if !layout {
            let r = refs.get_or_add(n, pid, &paths[i]);
            let mut line = format!("{}{} {}", "  ".repeat(d), describe(n), r);
            let fl = flags(n);
            if !fl.is_empty() {
                line.push(' ');
                line.push_str(&fl);
            }
            if n.role == "AXRow" {
                let sum = row_summary(nodes, i);
                if !sum.is_empty() {
                    line.push_str(&format!(": {}", clip(&sum, 200)));
                }
            }
            if chars + line.len() > opts.max_chars {
                truncated = true;
                break;
            }
            chars += line.len() + 1;
            lines.push(line);
            child_depth = d + 1;
        }
        // Rows: only their controls get lines of their own (texts are in the summary; table
        // cells that merely display a value are text fields too, and are left out).
        let kids: Vec<usize> = if n.role == "AXRow" {
            let summary = row_summary(nodes, i);
            let mut found = Vec::new();
            let mut st: Vec<usize> = n.children.clone();
            while let Some(c) = st.pop() {
                let cn = &nodes[c];
                let shown = cn.role == "AXTextField" && cn.value_text().map(|v| !v.is_empty() && summary.contains(&clip(&v, 80))).unwrap_or(false);
                if control_in_row(cn) && !shown {
                    found.push(c);
                } else if !shown {
                    st.extend(cn.children.iter().copied());
                }
            }
            found.sort();
            found
        } else {
            n.children.clone()
        };
        // A button's own static text repeats its label.
        let label = n.label();
        for &c in kids.iter().rev() {
            let cn = &nodes[c];
            if cn.role == "AXStaticText" && !label.is_empty() && cn.label() == label && n.role != "AXWindow" {
                continue;
            }
            stack.push((c, child_depth));
        }
    }
    if truncated {
        lines.push(format!("… (cut at {} chars; use \"query\" or \"root\" to see the rest)", opts.max_chars));
    }
    Rendered { text: lines.join("\n"), lines }
}

/// Lines added and removed between two snapshots (ignoring indentation), in order.
pub fn diff(old: &[String], new: &[String], max: usize) -> (Vec<String>, Vec<String>) {
    let norm = |s: &String| s.trim().to_string();
    let mut old_count: HashMap<String, i32> = HashMap::new();
    for l in old {
        *old_count.entry(norm(l)).or_default() += 1;
    }
    let mut new_count: HashMap<String, i32> = HashMap::new();
    for l in new {
        *new_count.entry(norm(l)).or_default() += 1;
    }
    let mut added = Vec::new();
    let mut seen: HashMap<String, i32> = HashMap::new();
    for l in new {
        let k = norm(l);
        let c = seen.entry(k.clone()).or_default();
        *c += 1;
        if *c > *old_count.get(&k).unwrap_or(&0) && added.len() < max {
            added.push(k);
        }
    }
    let mut removed = Vec::new();
    let mut seen: HashMap<String, i32> = HashMap::new();
    for l in old {
        let k = norm(l);
        let c = seen.entry(k.clone()).or_default();
        *c += 1;
        if *c > *new_count.get(&k).unwrap_or(&0) && removed.len() < max {
            removed.push(k);
        }
    }
    (added, removed)
}

/// Fuzzy score of `query` against a node (higher is better; 0 = no match).
pub fn score(n: &Node, query: &str) -> f64 {
    let q = norm_text(query);
    if q.is_empty() {
        return 0.0;
    }
    let mut best: f64 = 0.0;
    let cands = [n.label(), n.value_text().unwrap_or_default(), n.ident.clone(), n.placeholder.clone(), n.help.clone(), n.title_el.clone()];
    for (k, c) in cands.iter().enumerate() {
        let c = norm_text(c);
        if c.is_empty() {
            continue;
        }
        let weight = if k == 0 { 1.0 } else { 0.8 };
        let s = if c == q {
            1.0
        } else if c.starts_with(&q) || q.starts_with(&c) && c.len() * 2 >= q.len() {
            0.85
        } else if c.contains(&q) {
            0.7
        } else {
            let sim = similarity(&c, &q);
            if sim >= 0.72 {
                sim * 0.8
            } else {
                0.0
            }
        };
        best = best.max(s * weight);
    }
    best
}

pub fn norm_text(s: &str) -> String {
    s.to_lowercase()
        .replace('…', "")
        .replace("...", "")
        .chars()
        .map(|c| if c.is_alphanumeric() || c.is_whitespace() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Normalized Levenshtein similarity (0..1).
pub fn similarity(a: &str, b: &str) -> f64 {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    1.0 - prev[b.len()] as f64 / a.len().max(b.len()) as f64
}

/// Roles that do something when pressed or edited.
pub fn actionable(role: &str) -> bool {
    matches!(
        role,
        "AXButton"
            | "AXCheckBox"
            | "AXRadioButton"
            | "AXPopUpButton"
            | "AXMenuButton"
            | "AXMenuItem"
            | "AXMenuBarItem"
            | "AXTextField"
            | "AXTextArea"
            | "AXComboBox"
            | "AXSlider"
            | "AXIncrementor"
            | "AXLink"
            | "AXDisclosureTriangle"
            | "AXRow"
            | "AXCell"
            | "AXTabButton"
            | "AXColorWell"
            | "AXDateField"
            | "AXSearchField"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_are_short_and_readable() {
        assert_eq!(short_role("AXButton", ""), "button");
        assert_eq!(short_role("AXTextField", "AXSecureTextField"), "secure-field");
        assert_eq!(short_role("AXFooBarThing", ""), "foo-bar-thing");
        assert_eq!(short_role("AXWindow", "AXDialog"), "dialog");
    }

    #[test]
    fn diff_reports_added_and_removed_lines() {
        let old = vec!["window \"A\" e1".to_string(), "  button \"Save\" e2".to_string(), "  text \"x\" e3".to_string()];
        let new = vec!["window \"A\" e1".to_string(), "  button \"Save\" e2 disabled".to_string(), "  text \"x\" e3".to_string(), "  text \"Saved\" e4".to_string()];
        let (a, r) = diff(&old, &new, 10);
        assert_eq!(a, vec!["button \"Save\" e2 disabled", "text \"Saved\" e4"]);
        assert_eq!(r, vec!["button \"Save\" e2"]);
    }

    #[test]
    fn similarity_and_normalization() {
        assert_eq!(norm_text("Save As…"), "save as");
        assert!(similarity("sign in", "sign-in".replace('-', " ").as_str()) > 0.99);
        assert!(similarity("preferences", "preferneces") > 0.7);
        assert!(similarity("ok", "cancel") < 0.3);
    }

    #[test]
    fn clip_flattens_whitespace() {
        assert_eq!(clip("a\n  b\tc", 10), "a b c");
        assert_eq!(clip("abcdefghijkl", 5), "abcde…");
    }
}
