//! The window as the loop sees it (see the engine's `view` step).

use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Control {
    pub r#ref: String,
    pub role: String,
    pub label: String,
    pub value: Option<String>,
    pub checked: Option<bool>,
    pub enabled: bool,
    pub secure: bool,
    pub dialog: bool,
    pub focused: bool,
    pub frame: [f64; 4],
    pub identity: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct View {
    pub app: String,
    pub bundle: String,
    pub pid: i32,
    pub window: String,
    pub title: String,
    pub text: String,
    pub controls: Vec<Control>,
    pub useful: usize,
    pub menus: Vec<String>,
    pub other_windows: Vec<String>,
    pub web: bool,
    pub dialog: String,
    pub frame: [f64; 4],
    /// Text found by reading pixels, as `o3 text "…"` lines.
    #[serde(skip)]
    pub pixels: Vec<String>,
}

impl View {
    pub fn from(v: &Value) -> View {
        serde_json::from_value(v.clone()).unwrap_or_default()
    }

    pub fn control(&self, r: &str) -> Option<&Control> {
        self.controls.iter().find(|c| c.r#ref == r)
    }

    /// The name of a control, or of text read from pixels.
    pub fn label(&self, r: &str) -> Option<String> {
        if let Some(c) = self.control(r) {
            return Some(c.label.clone());
        }
        self.pixels.iter().find(|p| p.starts_with(&format!("{r} "))).and_then(|p| p.split('"').nth(1)).map(String::from)
    }

    pub fn has(&self, r: &str) -> bool {
        self.control(r).is_some() || self.pixels.iter().any(|p| p.starts_with(&format!("{r} ")))
    }

    fn header(&self) -> String {
        let mut h = format!("app \"{}\", window \"{}\"", self.app, self.title);
        if !self.menus.is_empty() {
            h.push_str(&format!("\nmenus: {}", self.menus.join(", ")));
        }
        if !self.other_windows.is_empty() {
            h.push_str(&format!("\nother windows: {}", self.other_windows.join("; ")));
        }
        h
    }

    /// The window for the planner.
    pub fn prompt(&self) -> String {
        let mut s = format!("{}\n{}", self.header(), self.text);
        if !self.pixels.is_empty() {
            s.push_str("\ntext read from pixels (click works on these):\n");
            s.push_str(&self.pixels.join("\n"));
        }
        s
    }

    /// Only what changed since `old`, when that is shorter than the window.
    pub fn prompt_since(&self, old: &View) -> String {
        if self.window != old.window || self.pid != old.pid || !self.pixels.is_empty() || old.text.is_empty() {
            return format!("Window now:\n{}", self.prompt());
        }
        let a: std::collections::HashSet<&str> = old.text.lines().collect();
        let b: std::collections::HashSet<&str> = self.text.lines().collect();
        let added: Vec<&str> = self.text.lines().filter(|l| !a.contains(l)).collect();
        let gone: Vec<&str> = old.text.lines().filter(|l| !b.contains(l)).collect();
        if added.is_empty() && gone.is_empty() {
            return "The window has not changed.".into();
        }
        if (added.len() + gone.len()) * 2 > self.text.lines().count() {
            return format!("Window now:\n{}", self.prompt());
        }
        let mut s = String::from("Same window, with these changes.");
        if !added.is_empty() {
            s.push_str(&format!("\nnew or changed:\n{}", added.join("\n")));
        }
        if !gone.is_empty() {
            s.push_str(&format!("\nno longer there:\n{}", gone.join("\n")));
        }
        s
    }

    /// Filled fields, for a confirmation.
    pub fn filled(&self) -> Vec<(String, String)> {
        self.controls
            .iter()
            .filter(|c| !c.secure && matches!(c.role.as_str(), "text-field" | "text-area" | "combo-box" | "popup"))
            .filter_map(|c| {
                let v = c.value.as_deref().unwrap_or("").trim();
                (!v.is_empty()).then(|| (if c.label.is_empty() { "Text".into() } else { c.label.clone() }, clip(v, 200)))
            })
            .take(5)
            .collect()
    }
}

pub fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n).collect::<String>())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_changes_are_sent_for_the_same_window() {
        let lines: Vec<String> = (0..20).map(|i| format!("e{i} button \"B{i}\"")).collect();
        let a = View { window: "w1".into(), text: lines.join("\n"), ..Default::default() };
        let mut b = a.clone();
        b.text = b.text.replace("e3 button \"B3\"", "e3 button \"B3\" disabled");
        let s = b.prompt_since(&a);
        assert!(s.contains("e3 button \"B3\" disabled") && !s.contains("e7"), "{s}");
        assert_eq!(a.prompt_since(&a), "The window has not changed.");
        b.window = "w2".into();
        assert!(b.prompt_since(&a).contains("e7"));
    }
}
