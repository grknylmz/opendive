//! The bundled `llama-server`: one process for the decision model, one for a local planner.

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::config::home;
use crate::formats::{Endpoint, Format, Thinking};
use crate::store;

pub struct Server {
    child: Child,
    pub base: String,
    pub key: String,
    pub package: String,
    pub images: bool,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Default)]
pub struct Llama {
    decision: Mutex<Option<Server>>,
    planner: Mutex<Option<Server>>,
}

fn binary() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let mut c = vec![std::env::var_os("OPENDIVE_LLAMA").map(PathBuf::from)];
    // OpenDive Core.app/Contents/MacOS/opendive-core → …/Resources/llama
    c.push(exe.parent().and_then(|p| p.parent()).map(|p| p.join("Resources/llama/llama-server")));
    // In development: target/<profile>/opendive-core → vendor/llama
    c.push(exe.ancestors().nth(3).map(|p| p.join("vendor/llama/llama-server")));
    c.into_iter().flatten().find(|p| p.is_file())
}

fn random_key() -> String {
    let mut b = [0u8; 24];
    unsafe { libc::arc4random_buf(b.as_mut_ptr() as *mut _, b.len()) };
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn pid_file() -> PathBuf {
    home().join("servers.pid")
}

/// Ends servers a crashed run left behind.
pub fn reap() {
    for line in std::fs::read_to_string(pid_file()).unwrap_or_default().lines() {
        let Ok(pid) = line.trim().parse::<i32>() else { continue };
        let cmd = Command::new("/bin/ps").args(["-o", "comm=", "-p", &pid.to_string()]).output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
        // The number may belong to something else by now.
        if cmd.trim().ends_with("llama-server") {
            unsafe { libc::kill(pid, libc::SIGTERM) };
        }
    }
    let _ = std::fs::remove_file(pid_file());
}

fn start(package: &str) -> Result<Server, String> {
    let bin = binary().ok_or("The model engine is missing from the app. Please reinstall OpenDive")?;
    let p = store::package(package).ok_or("unknown model")?;
    let files = store::installed(package).ok_or_else(|| format!("{} is not downloaded yet", p.name))?;
    let port = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map_err(|e| e.to_string())?.port();
    let key = random_key();
    let decision = p.from_gb == 0;
    let mut c = Command::new(&bin);
    c.arg("-m").arg(&files[0]).args(["--host", "127.0.0.1", "--port", &port.to_string(), "-ngl", "99", "--no-webui"]);
    if decision {
        c.args(["-c", "8192", "-np", "2", "--no-mmproj"]);
    } else {
        c.args(["-c", "24576", "-np", "1", "--jinja", "--reasoning", "off", "--cache-ram", "0"]);
        if let Some(i) = p.projector {
            c.arg("--mmproj").arg(&files[i]);
        }
    }
    // The key keeps other programs on this Mac from using the server; in the environment it does
    // not show in the process list.
    c.env("LLAMA_API_KEY", &key).stdin(Stdio::null());
    let log = std::fs::File::create(home().join(format!("{}.log", if decision { "decision" } else { "planner" }))).ok();
    match log.and_then(|l| Some((l.try_clone().ok()?, l))) {
        Some((a, b)) => c.stdout(a).stderr(b),
        None => c.stdout(Stdio::null()).stderr(Stdio::null()),
    };
    if let Some(d) = bin.parent() {
        c.current_dir(d);
    }
    let child = c.spawn().map_err(|e| format!("The model engine did not start: {e}"))?;
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(pid_file()) {
        let _ = writeln!(f, "{}", child.id());
    }
    Ok(Server { child, base: format!("http://127.0.0.1:{port}/v1"), key, package: package.into(), images: p.projector.is_some() })
}

impl Llama {
    fn slot(&self, decision: bool) -> &Mutex<Option<Server>> {
        if decision { &self.decision } else { &self.planner }
    }

    /// Starts (or keeps) the server for a package and waits until it answers.
    pub fn ensure(&self, rt: &tokio::runtime::Handle, http: &reqwest::Client, package: &str) -> Result<(), String> {
        let slot = self.slot(package == "decision");
        let mut s = slot.lock().unwrap();
        if let Some(x) = s.as_mut() {
            if x.package == package && matches!(x.child.try_wait(), Ok(None)) {
                return Ok(());
            }
        }
        *s = None;
        let mut srv = start(package)?;
        let url = srv.base.replace("/v1", "/health");
        let t = Instant::now();
        loop {
            if let Ok(Some(_)) = srv.child.try_wait() {
                return Err("The model could not be loaded. There may not be enough free memory".into());
            }
            let ok = rt.block_on(async { http.get(&url).timeout(Duration::from_secs(1)).send().await.is_ok_and(|r| r.status().is_success()) });
            if ok {
                break;
            }
            if t.elapsed() > Duration::from_secs(240) {
                return Err("The model took too long to load".into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        *s = Some(srv);
        Ok(())
    }

    pub fn stop(&self, decision: bool) {
        *self.slot(decision).lock().unwrap() = None;
    }

    /// Where the decision model answers, once loaded.
    pub fn decision(&self) -> Option<(String, String)> {
        // Loading holds the lock: then there is no decision model yet.
        let mut s = self.decision.try_lock().ok()?;
        // It may have crashed since.
        if s.as_mut().is_some_and(|x| !matches!(x.child.try_wait(), Ok(None))) {
            *s = None;
        }
        s.as_ref().map(|s| (s.base.clone(), s.key.clone()))
    }

    pub fn endpoint(&self) -> Option<Endpoint> {
        let s = self.planner.lock().unwrap();
        s.as_ref().map(|s| Endpoint {
            provider: "local".into(),
            provider_name: "this Mac".into(),
            base: s.base.clone(),
            format: Format::OpenAiChat,
            key: Some(s.key.clone()),
            model: s.package.clone(),
            images: s.images,
            thinking: Thinking::default(),
            temperature: true,
            local: true,
            cost: None,
        })
    }
}

/// One typed question to the decision model: the chosen option and how sure it is. `None` when it
/// is not loaded, too slow or fails; callers then do what they would do without it.
pub async fn decide(http: &reqwest::Client, at: (String, String), state: serde_json::Value, question: &str, options: &[(String, String)], within: Duration) -> Option<(String, f64)> {
    let criteria: serde_json::Map<String, serde_json::Value> = options.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
    let body = json!({ "state": state, "questions": { "q": { "type": "choice", "instructions": question, "criteria": criteria } } });
    let r = http.post(format!("{}/systemone", at.0)).bearer_auth(at.1).json(&body).timeout(within).send().await.ok()?;
    let v: serde_json::Value = r.json().await.ok()?;
    let a = &v["answers"]["q"];
    let c = a["choice"].as_str()?.to_string();
    let p = a["probabilities"][&c].as_f64()?;
    Some((c, p))
}

/// Lets the local planner read the start of a prompt before the rest is known. The text is sent
/// exactly as the chat template will place it, and stops there, so nothing is read twice.
pub async fn read_ahead(http: reqwest::Client, e: Endpoint, system: String, start: String) {
    const CUT: &str = "\u{2}CUT\u{2}";
    let root = e.base.trim_end_matches("/v1").to_string();
    let key = e.key.unwrap_or_default();
    let ask = |path: &str, body: serde_json::Value| http.post(format!("{root}{path}")).bearer_auth(&key).json(&body).timeout(Duration::from_secs(60)).send();
    let messages = json!([{ "role": "system", "content": system }, { "role": "user", "content": format!("{start}{CUT}") }]);
    let Ok(r) = ask("/apply-template", json!({ "messages": messages })).await else { return };
    let Ok(v) = r.json::<serde_json::Value>().await else { return };
    let Some(prompt) = v["prompt"].as_str().and_then(|p| p.split(CUT).next()) else { return };
    let _ = ask("/completion", json!({ "prompt": prompt, "n_predict": 0, "cache_prompt": true })).await;
}
