//! The non-interruption guard: remembers which app the user was in, and puts focus back when a
//! driven app takes it while the user was not clicking or typing. Apps often activate themselves
//! a moment after the action that caused it, so the guard keeps watching briefly after actions.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::apps;
use crate::engine::{Engine, Session};
use crate::ffi::{kCGEventKeyDown, kCGEventLeftMouseDown, kCGEventRightMouseDown, kCGEventSourceStateHIDSystemState, CGEventSourceSecondsSinceLastEventType};

pub struct Guard {
    pub front: Option<i32>,
    pub started: Instant,
}

/// Seconds since the user last clicked or pressed a key (moving the mouse cannot switch apps).
fn since_user_switch_input() -> f64 {
    unsafe {
        let k = CGEventSourceSecondsSinceLastEventType(kCGEventSourceStateHIDSystemState, kCGEventKeyDown);
        let l = CGEventSourceSecondsSinceLastEventType(kCGEventSourceStateHIDSystemState, kCGEventLeftMouseDown);
        let r = CGEventSourceSecondsSinceLastEventType(kCGEventSourceStateHIDSystemState, kCGEventRightMouseDown);
        k.min(l).min(r)
    }
}

impl Guard {
    pub fn begin() -> Guard {
        Guard { front: apps::frontmost_pid(), started: Instant::now() }
    }

    /// The user clicked or typed since the call began (they may have switched apps themselves).
    pub fn user_switched(&self) -> bool {
        since_user_switch_input() + 0.05 < self.started.elapsed().as_secs_f64()
    }

    /// Checks now and, for `linger_ms`, keeps checking: when the frontmost app changed and the
    /// user did not cause it, brings their app back. Returns what happened.
    /// `busy` ends the watch early (then the second value is true).
    pub fn watch(&self, eng: &mut Engine, sess: &Session, linger_ms: u64, busy: &mut dyn FnMut() -> bool) -> (Option<Value>, bool) {
        let t0 = Instant::now();
        loop {
            if let Some(v) = self.check_and_restore(eng, sess) {
                return (Some(v), false);
            }
            if busy() {
                return (None, true);
            }
            if t0.elapsed() >= Duration::from_millis(linger_ms) {
                return (None, false);
            }
            crate::cf::pump_run_loop(0.01);
        }
    }

    pub fn check_and_restore(&self, eng: &mut Engine, sess: &Session) -> Option<Value> {
        if eng.lease.is_some() || eng.fronted {
            return None;
        }
        let before = self.front?;
        let now = apps::frontmost_pid()?;
        if now == before || self.user_switched() {
            return None;
        }
        // The user's app quit meanwhile: nothing to go back to.
        apps::by_pid(before)?;
        let thief = apps::by_pid(now).map(|a| a.name).unwrap_or_else(|| format!("pid {now}"));
        if let Some(t) = &sess.target {
            if t.pid == now {
                let b = t.bundle.clone();
                eng.quirk(&b, "steals_focus");
            }
        }
        let t0 = Instant::now();
        let mut ok = false;
        while t0.elapsed() < Duration::from_millis(600) {
            apps::activate(before);
            std::thread::sleep(Duration::from_millis(40));
            if apps::frontmost_pid() == Some(before) {
                ok = true;
                break;
            }
        }
        Some(json!({ "taken_by": thief, "restored": ok, "ms": t0.elapsed().as_millis() as u64 }))
    }
}
