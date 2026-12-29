//! Settings and where things live.

use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

/// `~/Library/Application Support/OpenDive`, or `$OPENDIVE_HOME`.
pub fn home() -> PathBuf {
    let p = std::env::var_os("OPENDIVE_HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Library/Application Support/OpenDive"));
    let _ = std::fs::create_dir_all(&p);
    p
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Speed {
    Deliberate,
    #[default]
    Balanced,
    Fast,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// `provider/model`; `local/<package>` for a model on this Mac.
    pub model: String,
    pub speed: Speed,
    /// Work without bringing apps to the front.
    pub background: bool,
    pub instructions: String,
    /// Bundle ids whose windows are never sent to an online provider.
    pub never_send: Vec<String>,
    /// Online providers that may also get pictures of windows.
    pub pictures: Vec<String>,
    /// Providers with a stored key.
    pub connected: Vec<String>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            model: String::new(),
            speed: Speed::Balanced,
            background: true,
            instructions: String::new(),
            never_send: ["com.1password.1password", "com.agilebits.onepassword7", "com.apple.Passwords", "com.apple.keychainaccess", "com.bitwarden.desktop", "org.keepassxc.keepassxc", "com.dashlane.Dashlane", "com.lastpass.LastPass"].map(String::from).to_vec(),
            pictures: vec![],
            connected: vec![],
        }
    }
}

pub struct Store(Mutex<Settings>);

impl Store {
    pub fn load() -> Store {
        Store(Mutex::new(std::fs::read_to_string(home().join("settings.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()))
    }

    pub fn get(&self) -> Settings {
        self.0.lock().unwrap().clone()
    }

    pub fn update(&self, f: impl FnOnce(&mut Settings)) -> Settings {
        let mut s = self.0.lock().unwrap();
        f(&mut s);
        write(&home().join("settings.json"), &serde_json::to_vec_pretty(&*s).unwrap_or_default());
        s.clone()
    }
}

/// Writes a file so that a crash leaves either the old or the new one.
pub fn write(path: &std::path::Path, bytes: &[u8]) {
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, bytes).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}
