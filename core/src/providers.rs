//! Connections: the model catalog, stored keys, local servers and custom addresses.

use std::collections::HashMap;
use std::sync::{Mutex, RwLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::{home, Settings};
use crate::formats::{Endpoint, Format, Thinking};

/// A trimmed models.dev catalog (MIT), made by `opendive-core trim-catalog`.
const BUNDLED: &[u8] = include_bytes!("../resources/catalog.json");
const SERVICE: &str = "OpenDive";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Provider {
    pub name: String,
    #[serde(rename = "baseUrl")]
    pub base: String,
    pub api: Format,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keys: Option<String>,
    #[serde(default)]
    pub models: Vec<Model>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Model {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub input: Vec<String>,
    #[serde(default)]
    pub thinking: Thinking,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub temperature: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<(f64, f64)>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub released: String,
}

/// An entry of the user's `providers.json`; with a catalog provider's id it changes only what it sets.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Custom {
    name: Option<String>,
    #[serde(rename = "baseUrl")]
    base: Option<String>,
    api: Option<Format>,
    #[serde(default)]
    models: Vec<Model>,
}

/// Servers other apps run on this Mac.
const LOCAL: &[(&str, &str, &str)] = &[("ollama", "Ollama", "http://127.0.0.1:11434/v1"), ("lmstudio", "LM Studio", "http://127.0.0.1:1234/v1"), ("localllm", "LocalLLM", "http://127.0.0.1:11435/v1")];

pub struct Registry {
    catalog: RwLock<HashMap<String, Provider>>,
    /// Keys read from the Keychain, so it is asked once per run.
    keys: Mutex<HashMap<String, String>>,
    /// Models local servers and custom addresses reported.
    found: Mutex<HashMap<String, Vec<Model>>>,
}

fn catalog_of(bytes: &[u8]) -> Option<HashMap<String, Provider>> {
    serde_json::from_slice(bytes).ok()
}

pub fn is_local(base: &str) -> bool {
    // Tests treat one server on this Mac as if it were online; this only ever adds restrictions.
    if std::env::var("OPENDIVE_TREAT_AS_ONLINE").is_ok_and(|o| !o.is_empty() && base.contains(&o)) {
        return false;
    }
    on_this_mac(base)
}

fn on_this_mac(base: &str) -> bool {
    reqwest::Url::parse(base).ok().and_then(|u| u.host_str().map(|h| matches!(h, "localhost" | "127.0.0.1" | "[::1]" | "::1"))).unwrap_or(false)
}

/// Keys must not travel unencrypted.
pub fn check_address(base: &str) -> Result<(), String> {
    let u = reqwest::Url::parse(base).map_err(|_| "That is not a web address".to_string())?;
    match u.scheme() {
        "https" => Ok(()),
        "http" if on_this_mac(base) => Ok(()),
        _ => Err("The address must start with https://, unless the server runs on this Mac".into()),
    }
}

impl Registry {
    pub fn load() -> Registry {
        let cached = std::fs::read(home().join("catalog.json")).ok().and_then(|b| catalog_of(&b));
        Registry { catalog: RwLock::new(cached.or_else(|| catalog_of(BUNDLED)).unwrap_or_default()), keys: Mutex::default(), found: Mutex::default() }
    }

    fn custom() -> HashMap<String, Custom> {
        let v: Value = std::fs::read(home().join("providers.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(json!({}));
        v["providers"].as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), serde_json::from_value(v.clone()).ok()?))).collect()
    }

    pub fn save_custom(id: &str, name: &str, base: &str, api: Format) {
        let p = home().join("providers.json");
        let mut v: Value = std::fs::read(&p).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(json!({ "providers": {} }));
        v["providers"][id] = json!({ "name": name, "baseUrl": base, "api": api, "models": v["providers"][id]["models"].as_array().cloned().unwrap_or_default() });
        crate::config::write(&p, &serde_json::to_vec_pretty(&v).unwrap_or_default());
    }

    pub fn remove_custom(id: &str) {
        let p = home().join("providers.json");
        if let Some(mut v) = std::fs::read(&p).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) {
            if v["providers"].as_object_mut().is_some_and(|m| m.remove(id).is_some()) {
                crate::config::write(&p, &serde_json::to_vec_pretty(&v).unwrap_or_default());
            }
        }
    }

    pub fn provider(&self, id: &str) -> Option<Provider> {
        let mut p = self.catalog.read().unwrap().get(id).cloned();
        if let Some((_, name, base)) = LOCAL.iter().find(|l| l.0 == id) {
            p = Some(Provider { name: name.to_string(), base: base.to_string(), api: Format::OpenAiChat, keys: None, models: vec![] });
        }
        if let Some(c) = Self::custom().remove(id) {
            let mut q = p.unwrap_or(Provider { name: id.into(), base: String::new(), api: Format::OpenAiChat, keys: None, models: vec![] });
            q.name = c.name.unwrap_or(q.name);
            q.base = c.base.unwrap_or(q.base);
            q.api = c.api.unwrap_or(q.api);
            for m in c.models {
                q.models.retain(|x| x.id != m.id);
                q.models.push(m);
            }
            p = Some(q);
        }
        let mut p = p?;
        for m in self.found.lock().unwrap().get(id).into_iter().flatten() {
            if !p.models.iter().any(|x| x.id == m.id) {
                p.models.push(m.clone());
            }
        }
        Some(p)
    }

    /// Providers for the Connect screen: well-known ones first, then by name.
    pub fn catalog(&self) -> Vec<Value> {
        let first = ["anthropic", "openai", "google", "openrouter", "groq", "mistral", "xai", "deepseek"];
        let c = self.catalog.read().unwrap();
        let mut ids: Vec<&String> = c.keys().collect();
        ids.sort_by_key(|id| (first.iter().position(|f| f == id).unwrap_or(99), c[*id].name.to_lowercase()));
        ids.into_iter().map(|id| json!({ "id": id, "name": c[id].name, "keys": c[id].keys, "models": c[id].models.len() })).collect()
    }

    pub fn endpoint(&self, provider: &str, model: &str) -> Result<Endpoint, String> {
        let p = self.provider(provider).ok_or_else(|| format!("{provider} is not connected"))?;
        check_address(&p.base)?;
        let local = is_local(&p.base);
        let m = p.models.iter().find(|m| m.id == model).cloned().unwrap_or(Model { id: model.into(), ..Default::default() });
        Ok(Endpoint {
            provider: provider.into(),
            provider_name: p.name,
            base: p.base,
            format: p.api,
            key: self.key(provider),
            model: m.id,
            images: m.input.iter().any(|i| i == "image"),
            thinking: m.thinking,
            temperature: m.temperature || local,
            local,
            cost: m.cost,
        })
    }

    // ---------- keys ----------

    pub fn key(&self, provider: &str) -> Option<String> {
        if let Some(k) = self.keys.lock().unwrap().get(provider) {
            return Some(k.clone()).filter(|k| !k.is_empty());
        }
        // Tests must not touch the user's Keychain.
        let k = if std::env::var_os("OPENDIVE_NO_KEYCHAIN").is_some() { None } else { keyring::Entry::new(SERVICE, provider).ok().and_then(|e| e.get_password().ok()) };
        self.keys.lock().unwrap().insert(provider.into(), k.clone().unwrap_or_default());
        k
    }

    pub fn set_key(&self, provider: &str, key: &str) -> Result<(), String> {
        self.keys.lock().unwrap().insert(provider.into(), key.into());
        if std::env::var_os("OPENDIVE_NO_KEYCHAIN").is_some() {
            return Ok(());
        }
        keyring::Entry::new(SERVICE, provider).and_then(|e| e.set_password(key)).map_err(|e| format!("The key could not be stored in the Keychain: {e}"))
    }

    pub fn forget_key(&self, provider: &str) {
        self.keys.lock().unwrap().remove(provider);
        if std::env::var_os("OPENDIVE_NO_KEYCHAIN").is_none() {
            let _ = keyring::Entry::new(SERVICE, provider).and_then(|e| e.delete_credential());
        }
    }

    // ---------- discovery ----------

    /// Asks a server for its model list.
    pub async fn list(&self, http: &reqwest::Client, id: &str) -> Result<usize, String> {
        let p = self.provider(id).ok_or("unknown provider")?;
        check_address(&p.base)?;
        let mut q = http.get(format!("{}/models", p.base.trim_end_matches('/'))).timeout(Duration::from_millis(if is_local(&p.base) { 700 } else { 10_000 }));
        if let Some(k) = self.key(id) {
            q = match p.api {
                Format::Anthropic => q.header("x-api-key", k).header("anthropic-version", "2026-10-21"),
                Format::Google => q.header("x-goog-api-key", k),
                _ => q.bearer_auth(k),
            };
        }
        let r = q.send().await.map_err(|_| format!("{} cannot be reached", p.name))?;
        if !r.status().is_success() {
            let s = r.status().as_u16();
            return match crate::formats::explain(&p.name, s, &r.text().await.unwrap_or_default()) {
                crate::formats::Event::Error { message, .. } => Err(message),
                _ => Err("no answer".into()),
            };
        }
        let v: Value = r.json().await.map_err(|_| format!("{} did not send a model list", p.name))?;
        let models: Vec<Model> = v["data"]
            .as_array()
            .or_else(|| v["models"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|m| m["id"].as_str().or_else(|| m["name"].as_str()))
            .map(|i| i.trim_start_matches("models/"))
            .filter(|i| !["embed", "whisper", "tts", "rerank", "moderation"].iter().any(|x| i.to_lowercase().contains(x)))
            .map(|i| Model { id: i.into(), name: i.into(), ..Default::default() })
            .collect();
        let n = models.len();
        self.found.lock().unwrap().insert(id.into(), models);
        Ok(n)
    }

    /// Looks for local servers and refreshes custom addresses.
    pub async fn discover(&self, http: &reqwest::Client) {
        let mut ids: Vec<String> = LOCAL.iter().map(|l| l.0.to_string()).collect();
        let cat: Vec<String> = self.catalog.read().unwrap().keys().cloned().collect();
        ids.extend(Self::custom().into_keys().filter(|k| !cat.contains(k)));
        futures_util::future::join_all(ids.iter().map(|id| async move {
            if self.list(http, id).await.is_err() {
                self.found.lock().unwrap().remove(id);
            }
        }))
        .await;
    }

    /// Fetches a newer catalog when ours is over a day old.
    pub async fn refresh(&self, http: &reqwest::Client) {
        let path = home().join("catalog.json");
        let fresh = std::fs::metadata(&path).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|e| e < Duration::from_secs(86_400));
        if fresh {
            return;
        }
        let Ok(r) = http.get("https://models.dev/api.json").timeout(Duration::from_secs(30)).send().await else { return };
        let Ok(v) = r.json::<Value>().await else { return };
        let c = trim_catalog(&v);
        // A broken download must not empty the list.
        if c.len() > 50 {
            crate::config::write(&path, &serde_json::to_vec(&c).unwrap_or_default());
            *self.catalog.write().unwrap() = c;
        }
    }

    /// Groups for the Models screen: connected providers and local servers with their models.
    pub fn groups(&self, s: &Settings) -> Vec<Value> {
        let found = self.found.lock().unwrap().clone();
        let mut ids: Vec<String> = LOCAL.iter().map(|l| l.0.to_string()).filter(|i| found.get(i).is_some_and(|m| !m.is_empty())).collect();
        let mut custom: Vec<String> = Self::custom().into_iter().filter(|(k, c)| c.base.is_some() && !ids.contains(k)).map(|c| c.0).collect();
        custom.sort();
        for i in s.connected.iter().cloned().chain(custom) {
            if !ids.contains(&i) {
                ids.push(i);
            }
        }
        ids.into_iter()
            .filter_map(|id| {
                let p = self.provider(&id)?;
                let mut models = p.models.clone();
                models.sort_by(|a, b| b.released.cmp(&a.released).then(a.name.cmp(&b.name)));
                let local = is_local(&p.base);
                Some(json!({ "id": id, "name": p.name, "local": local, "pictures": s.pictures.contains(&id),
                    "models": models.iter().take(60).map(|m| json!({ "id": format!("{id}/{}", m.id), "name": if m.name.is_empty() { &m.id } else { &m.name }, "cost": m.cost })).collect::<Vec<_>>() }))
            })
            .collect()
    }

    /// A quick, inexpensive model to test a new connection with.
    pub fn quick_model(&self, id: &str) -> Option<String> {
        let p = self.provider(id)?;
        let rate = |m: &Model| m.cost.map(|c| c.0 + c.1).filter(|c| *c > 0.0).unwrap_or(1e9);
        let newest = p.models.iter().map(|m| m.released.clone()).max().unwrap_or_default();
        // Among models of roughly the last year: the cheapest.
        let year = newest.get(..4).and_then(|y| y.parse::<i32>().ok()).map(|y| format!("{}{}", y - 1, &newest[4..])).unwrap_or_default();
        p.models.iter().filter(|m| m.released >= year).min_by(|a, b| rate(a).total_cmp(&rate(b)).then(b.released.cmp(&a.released))).map(|m| m.id.clone())
    }
}

/// models.dev's full catalog, cut down to what OpenDive can use.
pub fn trim_catalog(v: &Value) -> HashMap<String, Provider> {
    let bases: HashMap<&str, &str> = HashMap::from([
        ("openai", "https://api.openai.com/v1"),
        ("anthropic", "https://api.anthropic.com/v1"),
        ("google", "https://generativelanguage.googleapis.com/v1beta"),
        ("groq", "https://api.groq.com/openai/v1"),
        ("xai", "https://api.x.ai/v1"),
        ("mistral", "https://api.mistral.ai/v1"),
        ("togetherai", "https://api.together.xyz/v1"),
        ("cerebras", "https://api.cerebras.ai/v1"),
        ("openrouter", "https://openrouter.ai/api/v1"),
    ]);
    let mut out = HashMap::new();
    for (id, p) in v.as_object().into_iter().flatten() {
        // Copilot needs its own sign-in; LM Studio is found on this Mac.
        if matches!(id.as_str(), "github-copilot" | "lmstudio") {
            continue;
        }
        let npm = p["npm"].as_str().unwrap_or("");
        let api = match npm {
            "@ai-sdk/openai" => Format::OpenAiResponses,
            "@ai-sdk/anthropic" => Format::Anthropic,
            "@ai-sdk/google" => Format::Google,
            "@ai-sdk/openai-compatible" => Format::OpenAiChat,
            _ if bases.contains_key(id.as_str()) => Format::OpenAiChat,
            _ => continue,
        };
        let Some(base) = p["api"].as_str().or_else(|| bases.get(id.as_str()).copied()) else { continue };
        if check_address(base).is_err() || base.contains("${") || is_local(base) {
            continue;
        }
        let models: Vec<Model> = p["models"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, m)| m["modalities"]["output"].as_array().is_some_and(|o| o.contains(&json!("text"))) && m["modalities"]["input"].as_array().is_some_and(|o| o.contains(&json!("text"))) && m["status"] != "deprecated" && m["type"].as_str().unwrap_or("chat") == "chat")
            .map(|(k, m)| {
                let mut t = Thinking::default();
                for o in m["reasoning_options"].as_array().into_iter().flatten() {
                    match o["type"].as_str() {
                        Some("toggle") => t.toggle = true,
                        Some("effort") => t.effort = o["values"][0].as_str().map(String::from),
                        _ => {}
                    }
                }
                Model {
                    id: k.clone(),
                    name: m["name"].as_str().unwrap_or(k).into(),
                    input: if m["modalities"]["input"].as_array().is_some_and(|o| o.contains(&json!("image"))) { vec!["text".into(), "image".into()] } else { vec![] },
                    thinking: t,
                    temperature: m["temperature"] == json!(true),
                    cost: m["cost"]["input"].as_f64().zip(m["cost"]["output"].as_f64()),
                    released: m["release_date"].as_str().unwrap_or("").into(),
                }
            })
            .collect();
        if models.is_empty() {
            continue;
        }
        let keys = p["doc"].as_str().and_then(|d| reqwest::Url::parse(d).ok()).and_then(|u| u.host_str().map(String::from));
        let keys = match id.as_str() {
            "anthropic" => Some("platform.claude.com".into()),
            "openai" => Some("platform.openai.com".into()),
            "google" => Some("aistudio.google.com".into()),
            _ => keys,
        };
        out.insert(id.clone(), Provider { name: p["name"].as_str().unwrap_or(id).into(), base: base.trim_end_matches('/').into(), api, keys, models });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bundled_catalog_covers_the_big_providers() {
        let c = catalog_of(BUNDLED).unwrap();
        assert!(c.len() > 200, "{}", c.len());
        for id in ["anthropic", "openai", "google", "openrouter", "groq", "mistral", "xai", "deepseek"] {
            assert!(c.get(id).is_some_and(|p| !p.models.is_empty()), "{id}");
        }
        for p in c.values() {
            assert!(p.base.starts_with("https://"), "{}", p.base);
        }
        let haiku = c["anthropic"].models.iter().find(|m| m.id == "claude-haiku-5-5").unwrap();
        assert_eq!((haiku.thinking.toggle, haiku.thinking.effort.as_deref(), haiku.temperature), (true, Some("low"), false));
    }

    #[test]
    fn keys_only_travel_encrypted() {
        assert!(check_address("https://a.example/v1").is_ok());
        assert!(check_address("http://127.0.0.1:1234/v1").is_ok());
        assert!(check_address("http://localhost:1/v1").is_ok());
        for bad in ["http://a.example/v1", "http://127.0.0.1.evil.example/v1", "http://localhost.evil.example", "ftp://a", "nonsense"] {
            assert!(check_address(bad).is_err(), "{bad}");
        }
        assert!(!is_local("https://127.0.0.1.evil.example/v1"));
    }
}
