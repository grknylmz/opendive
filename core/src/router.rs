//! Chooses the shortest path for a request: a fixed command, one named control, or a plan.

use std::sync::LazyLock;

use regex::Regex;

use crate::view::{Control, View};

#[derive(Debug, Clone, PartialEq)]
pub enum Route {
    /// No model needed.
    Reflex(Reflex),
    /// One action on a control the user named.
    Direct { verb: Verb, name: String },
    /// Everything else.
    Plan(Mode),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mode {
    /// Do it.
    Act,
    /// Show where or how; touch nothing.
    Show,
    /// Answer a question; may move around to find the answer, but change nothing.
    Answer,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Reflex {
    Stop,
    Clear,
    Undo,
    /// Keep the last request under a name, or run it once more.
    Remember(String),
    Again,
    /// Say when something has happened.
    Watch(String),
    Scroll(String),
    Open(String),
    Key(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Verb {
    Press,
    On,
    Off,
}

fn re(s: &str) -> Regex {
    Regex::new(s).unwrap()
}

static POLITE: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(please |can you |could you |would you |ok |okay |hey |now |just )+|( please| for me| now)+$"));
static SCROLL: LazyLock<Regex> = LazyLock::new(|| re(r"^scroll( all the way)?( to)?( the)? (up|down|left|right|top|bottom)( of the page| a bit)?$"));
static OPEN: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(open|launch|start|switch to|go to) (the )?(.+?)( app)?$"));
static KEY: LazyLock<Regex> = LazyLock::new(|| re(r"^(press|hit) (enter|return|escape|esc|space|tab|(?:(?:cmd|command|ctrl|control|alt|option|shift)[ +-]+)+[a-z0-9])$"));
static PRESS: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(press|click|click on|tap|hit|push) (the )?(.+?)( button| link| tab| checkbox| icon)?$"));
static ON: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(check|tick|enable|turn on|switch on|uncheck|untick|disable|turn off|switch off) (the )?(.+?)( checkbox| option| switch| setting)?$"));
static REMEMBER: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^remember (?:this|that|it)(?: as (.+))?$"));
static WATCH: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(?:(?:tell|notify|alert|ping|remind) me|let me know) (?:when|once|as soon as) (.+)$"));
static SHOW: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(where|show me (where|how)|how (do|can|would|to)|teach me|point (to|at|out)|circle |highlight )"));
static ANSWER: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(what|which|who|when|why|how (many|much|long|old|big|far)|is |are |does |do i|did |explain|read |summari[sz]e|tell me)"));

pub fn clean(text: &str) -> String {
    let t = text.trim().trim_end_matches(['.', '!']).trim();
    POLITE.replace_all(t, "").trim().to_string()
}

/// Routes by the words alone. `apps` answers whether an app of that name is installed.
pub fn route(text: &str, is_app: impl Fn(&str) -> Option<String>) -> Route {
    let t = clean(text);
    let l = t.to_lowercase();
    match l.as_str() {
        "stop" | "cancel" | "never mind" | "nevermind" => return Route::Reflex(Reflex::Stop),
        "clear" | "clear that" | "clear the screen" | "clear the drawing" | "clear the drawings" | "clear the note" | "remove the drawing" | "remove the note" => return Route::Reflex(Reflex::Clear),
        "undo" | "undo that" | "undo it" => return Route::Reflex(Reflex::Undo),
        "again" | "do that again" | "do it again" | "do this again" | "repeat" | "repeat that" | "once more" | "one more time" => return Route::Reflex(Reflex::Again),
        _ => {}
    }
    if let Some(c) = REMEMBER.captures(&t) {
        return Route::Reflex(Reflex::Remember(c.get(1).map(|m| m.as_str().trim_matches(['"', '“', '”', '\'']).to_string()).unwrap_or_default()));
    }
    if let Some(c) = WATCH.captures(&t) {
        return Route::Reflex(Reflex::Watch(c[1].trim_end_matches('?').trim().to_string()));
    }
    if let Some(c) = SCROLL.captures(&l) {
        return Route::Reflex(Reflex::Scroll(c[4].to_string()));
    }
    if let Some(c) = KEY.captures(&l) {
        let k = c[2].split([' ', '+', '-']).filter(|s| !s.is_empty()).map(|p| match p {
            "command" => "cmd",
            "control" => "ctrl",
            "option" => "alt",
            "escape" => "esc",
            "return" => "enter",
            p => p,
        });
        return Route::Reflex(Reflex::Key(k.collect::<Vec<_>>().join("+")));
    }
    if let Some(c) = OPEN.captures(&t) {
        if let Some(app) = is_app(&c[3]) {
            return Route::Reflex(Reflex::Open(app));
        }
    }
    if SHOW.is_match(&l) {
        return Route::Plan(Mode::Show);
    }
    if ANSWER.is_match(&l) {
        return Route::Plan(Mode::Answer);
    }
    // "Can you turn it on?" is a request: `clean` has removed the "can you".
    if l.ends_with('?') {
        return Route::Plan(Mode::Act);
    }
    if let Some(c) = PRESS.captures(&t) {
        return Route::Direct { verb: Verb::Press, name: c[3].to_string() };
    }
    if let Some(c) = ON.captures(&t) {
        let v = c[1].to_lowercase();
        let off = matches!(v.as_str(), "uncheck" | "untick" | "disable" | "turn off" | "switch off");
        return Route::Direct { verb: if off { Verb::Off } else { Verb::On }, name: c[3].to_string() };
    }
    Route::Plan(Mode::Act)
}

/// How well the window answers a named control.
#[derive(Debug, PartialEq)]
pub enum Match<'a> {
    One(&'a Control),
    Several(Vec<&'a Control>),
    None,
}

fn pressable(c: &Control, verb: Verb) -> bool {
    let toggle = matches!(c.role.as_str(), "checkbox" | "switch");
    match verb {
        Verb::Press => toggle || matches!(c.role.as_str(), "button" | "link" | "tab" | "radio" | "menu-button" | "popup" | "disclosure" | "menu-item" | "color-well"),
        _ => toggle,
    }
}

pub fn find<'a>(view: &'a View, verb: Verb, name: &str) -> Match<'a> {
    let want = opendive_hands::tree::norm_text(name);
    if want.is_empty() {
        return Match::None;
    }
    let all: Vec<&Control> = view.controls.iter().filter(|c| c.enabled && pressable(c, verb) && !c.label.is_empty()).collect();
    let exact: Vec<&Control> = all.iter().copied().filter(|c| opendive_hands::tree::norm_text(&c.label) == want).collect();
    match exact.len() {
        1 => return Match::One(exact[0]),
        n if n > 1 => return Match::Several(exact),
        _ => {}
    }
    // Whole words of the label, in order ("contacts" for "Export Contacts"): never certain.
    let pad = format!(" {want} ");
    let near: Vec<&Control> = all.iter().copied().filter(|c| format!(" {} ", opendive_hands::tree::norm_text(&c.label)).contains(&pad)).collect();
    if near.is_empty() { Match::None } else { Match::Several(near) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(s: &str) -> Route {
        route(s, |a| ["safari", "notes", "system settings"].contains(&a.to_lowercase().as_str()).then(|| a.to_string()))
    }

    #[test]
    fn fixed_commands_need_no_model() {
        assert_eq!(r("Scroll down."), Route::Reflex(Reflex::Scroll("down".into())));
        assert_eq!(r("please scroll to the bottom"), Route::Reflex(Reflex::Scroll("bottom".into())));
        assert_eq!(r("Open Safari"), Route::Reflex(Reflex::Open("Safari".into())));
        assert_eq!(r("switch to the Notes app"), Route::Reflex(Reflex::Open("Notes".into())));
        assert_eq!(r("press command shift s"), Route::Reflex(Reflex::Key("cmd+shift+s".into())));
        assert_eq!(r("do that again"), Route::Reflex(Reflex::Again));
        assert_eq!(r("Remember this as weekly report"), Route::Reflex(Reflex::Remember("weekly report".into())));
        assert_eq!(r("Tell me when the export finishes."), Route::Reflex(Reflex::Watch("the export finishes".into())));
        assert_eq!(r("Tell me when the shop opens?"), Route::Reflex(Reflex::Watch("the shop opens".into())));
        assert_eq!(r("undo that"), Route::Reflex(Reflex::Undo));
        assert_eq!(r("Stop!"), Route::Reflex(Reflex::Stop));
    }

    #[test]
    fn named_controls_go_direct_and_the_rest_is_planned() {
        assert_eq!(r("click the Save button"), Route::Direct { verb: Verb::Press, name: "Save".into() });
        assert_eq!(r("turn off Bluetooth"), Route::Direct { verb: Verb::Off, name: "Bluetooth".into() });
        assert_eq!(r("open Safari and go to apple.com"), Route::Plan(Mode::Act));
        assert_eq!(r("open the quarterly report"), Route::Plan(Mode::Act));
        assert_eq!(r("make it a bar chart"), Route::Plan(Mode::Act));
    }

    #[test]
    fn questions_are_guided() {
        assert_eq!(r("Where do I turn on dark mode?"), Route::Plan(Mode::Show));
        assert_eq!(r("show me how to add a layer mask"), Route::Plan(Mode::Show));
        assert_eq!(r("What does this cost?"), Route::Plan(Mode::Answer));
        assert_eq!(r("How many lines are there?"), Route::Plan(Mode::Answer));
        assert_eq!(r("Can you turn it on for me?"), Route::Plan(Mode::Act));
        assert_eq!(r("show the sidebar"), Route::Plan(Mode::Act));
    }

    #[test]
    fn matching_controls() {
        let c = |r: &str, role: &str, label: &str| Control { r#ref: r.into(), role: role.into(), label: label.into(), enabled: true, ..Default::default() };
        let v = View { controls: vec![c("e1", "button", "Save"), c("e2", "button", "Save As…"), c("e3", "button", "Delete"), c("e4", "button", "Delete"), c("e5", "text", "Hello")], ..Default::default() };
        assert!(matches!(find(&v, Verb::Press, "save"), Match::One(c) if c.r#ref == "e1"));
        assert!(matches!(find(&v, Verb::Press, "delete"), Match::Several(x) if x.len() == 2));
        assert_eq!(find(&v, Verb::Press, "hello"), Match::None);
        assert_eq!(find(&v, Verb::On, "save"), Match::None);
    }
}
