//! Finished requests the user wants again: their steps run without the planner, each checked and
//! asked about like any other.

use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::plan::{Action, Step};
use crate::view::{Control, View};

/// A control as it can be found again, in a window that has other references by now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub role: String,
    pub label: String,
    pub identity: String,
    /// Which one, when several look the same.
    nth: usize,
    of: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    pub action: Action,
    pub at: Option<Place>,
    /// Where a drag ends.
    pub to: Option<Place>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub name: String,
    pub request: String,
    pub app: String,
    pub bundle: String,
    pub steps: Vec<Kept>,
}

/// A list item without its changing columns ("notes.txt · Today at 12:08").
fn head(s: &str) -> &str {
    s.split(" · ").next().unwrap_or(s).trim()
}

impl Place {
    fn same(&self, c: &Control) -> bool {
        c.role == self.role && if c.role == "row" { head(&c.identity) == head(&self.identity) } else { c.label == self.label && c.identity == self.identity }
    }

    pub fn of(r: &str, view: &View) -> Option<Place> {
        let Some(c) = view.control(r) else {
            // Text read from pixels goes by its words.
            let label = view.label(r)?;
            return Some(Place { role: "pixels".into(), identity: label.clone(), label, nth: 0, of: 1 });
        };
        let mut p = Place { role: c.role.clone(), label: c.label.clone(), identity: c.identity.clone(), nth: 0, of: 1 };
        let all: Vec<&Control> = view.controls.iter().filter(|x| p.same(x)).collect();
        p.of = all.len();
        p.nth = all.iter().position(|x| x.r#ref == r)?;
        Some(p)
    }

    /// The reference this place has now; `None` when it is not there or no longer clear.
    pub fn find(&self, view: &View) -> Option<String> {
        if self.role == "pixels" {
            let hits: Vec<&String> = view.pixels.iter().filter(|p| p.split('"').nth(1) == Some(self.label.as_str())).collect();
            return (hits.len() == 1).then(|| hits[0].split(' ').next().unwrap_or("").to_string());
        }
        let all: Vec<&Control> = view.controls.iter().filter(|c| self.same(c)).collect();
        (all.len() == self.of).then(|| all[self.nth].r#ref.clone())
    }
}

impl Kept {
    pub fn from(step: &Step, view: &View) -> Option<Kept> {
        let at = match &step.target {
            Some(t) => Some(Place::of(t, view)?),
            None => None,
        };
        let to = match &step.action {
            Action::Drag(t) => Some(Place::of(t, view)?),
            _ => None,
        };
        Some(Kept { action: step.action.clone(), at, to })
    }

    /// The step for the window as it is now.
    pub fn step(&self, view: &View) -> Option<Step> {
        let target = match &self.at {
            Some(p) => Some(p.find(view)?),
            None => None,
        };
        let action = match &self.to {
            Some(p) => Action::Drag(p.find(view)?),
            None => self.action.clone(),
        };
        Some(Step::new(action, target.as_deref()))
    }
}

pub struct Tasks(Mutex<Vec<Task>>);

fn file() -> std::path::PathBuf {
    crate::config::home().join("tasks.json")
}

fn same(a: &str, b: &str) -> bool {
    opendive_hands::tree::norm_text(&crate::router::clean(a)) == opendive_hands::tree::norm_text(&crate::router::clean(b))
}

impl Tasks {
    pub fn load() -> Tasks {
        Tasks(Mutex::new(std::fs::read_to_string(file()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()))
    }

    fn save(all: &[Task]) {
        crate::config::write(&file(), &serde_json::to_vec_pretty(all).unwrap_or_default());
        // Steps contain the text they type.
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(file(), std::fs::Permissions::from_mode(0o600));
    }

    pub fn names(&self) -> Vec<String> {
        self.0.lock().unwrap().iter().map(|t| t.name.clone()).collect()
    }

    /// The task a request means: its name, or "run" and its name.
    pub fn find(&self, request: &str) -> Option<Task> {
        let all = self.0.lock().unwrap();
        let short = crate::router::clean(request);
        let short = ["run ", "Run "].iter().find_map(|p| short.strip_prefix(p)).unwrap_or(&short).to_string();
        all.iter().find(|t| same(&t.name, request) || same(&t.name, &short)).cloned()
    }

    pub fn keep(&self, t: Task) {
        let mut all = self.0.lock().unwrap();
        all.retain(|x| !same(&x.name, &t.name));
        all.push(t);
        Self::save(&all);
    }

    pub fn forget(&self, name: &str) {
        let mut all = self.0.lock().unwrap();
        all.retain(|x| x.name != name);
        Self::save(&all);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(r: &str, role: &str, label: &str, identity: &str) -> Control {
        Control { r#ref: r.into(), role: role.into(), label: label.into(), identity: identity.into(), ..Default::default() }
    }

    #[test]
    fn controls_are_found_again_under_other_references() {
        let v = View { controls: vec![c("e1", "button", "Save", "button \"Save\""), c("e2", "row", "", "row notes.txt · Today at 12:08"), c("e3", "button", "Add", "button \"Add\""), c("e4", "button", "Add", "button \"Add\"")], ..Default::default() };
        let now = View { controls: vec![c("e9", "button", "Add", "button \"Add\""), c("e10", "button", "Add", "button \"Add\""), c("e11", "row", "", "row notes.txt · Yesterday"), c("e12", "button", "Save", "button \"Save\"")], ..Default::default() };
        let again = |r: &str| Kept::from(&Step::new(Action::Click { count: 1, right: false }, Some(r)), &v).unwrap().step(&now).and_then(|s| s.target);
        assert_eq!(again("e1").as_deref(), Some("e12"));
        assert_eq!(again("e2").as_deref(), Some("e11"));
        assert_eq!(again("e4").as_deref(), Some("e10"));
        // One of two is gone: which one was meant is no longer clear.
        let fewer = View { controls: vec![c("e9", "button", "Add", "button \"Add\"")], ..Default::default() };
        assert_eq!(Place::of("e4", &v).unwrap().find(&fewer), None);
    }
}
