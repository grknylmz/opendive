//! The four wire formats, spoken directly: building a streaming request and reading its events.

use std::time::Duration;

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Format {
    #[serde(rename = "openai-completions")]
    OpenAiChat,
    #[serde(rename = "openai-responses")]
    OpenAiResponses,
    #[serde(rename = "anthropic-messages")]
    Anthropic,
    #[serde(rename = "google-generative-ai")]
    Google,
}

/// How to keep the model from thinking long before it answers.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Thinking {
    /// It can be switched off.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub toggle: bool,
    /// The lowest effort it offers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Endpoint {
    pub provider: String,
    pub provider_name: String,
    pub base: String,
    pub format: Format,
    pub key: Option<String>,
    pub model: String,
    pub images: bool,
    pub thinking: Thinking,
    pub temperature: bool,
    /// Runs on this Mac: nothing leaves it.
    pub local: bool,
    pub cost: Option<(f64, f64)>,
}

#[derive(Debug, Clone, Default)]
pub struct Msg {
    pub assistant: bool,
    pub text: String,
    /// A JPEG, base64.
    pub image: Option<String>,
}

impl Msg {
    pub fn user(text: impl Into<String>) -> Msg {
        Msg { text: text.into(), ..Default::default() }
    }
    pub fn assistant(text: impl Into<String>) -> Msg {
        Msg { assistant: true, text: text.into(), ..Default::default() }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Usage {
    pub input: u64,
    pub cached: u64,
    pub output: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Text(String),
    Usage(Usage),
    End,
    Error { message: String, retry: bool },
}

pub struct Request {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Value,
}

pub fn request(e: &Endpoint, system: &str, msgs: &[Msg], max: u32) -> Request {
    let base = e.base.trim_end_matches('/');
    let mut headers = Vec::new();
    let bearer = |h: &mut Vec<(String, String)>| {
        if let Some(k) = &e.key {
            h.push(("authorization".into(), format!("Bearer {k}")));
        }
    };
    let role = |m: &Msg| if m.assistant { "assistant" } else { "user" };
    // Thinking counts towards the limit where it cannot be switched off.
    let max = if e.thinking.effort.is_some() && !e.thinking.toggle && e.thinking.effort.as_deref() != Some("none") { max + 4000 } else { max };
    match e.format {
        Format::OpenAiChat => {
            bearer(&mut headers);
            let mut m = vec![json!({ "role": "system", "content": system })];
            for x in msgs {
                m.push(match &x.image {
                    Some(i) => json!({ "role": role(x), "content": [{ "type": "text", "text": x.text }, { "type": "image_url", "image_url": { "url": format!("data:image/jpeg;base64,{i}") } }] }),
                    None => json!({ "role": role(x), "content": x.text }),
                });
            }
            let mut b = json!({ "model": e.model, "messages": m, "stream": true, "stream_options": { "include_usage": true } });
            b[if e.provider == "openai" { "max_completion_tokens" } else { "max_tokens" }] = json!(max);
            if e.temperature {
                b["temperature"] = json!(0);
            }
            match e.provider.as_str() {
                "local" => {
                    b["cache_prompt"] = json!(true);
                    b["grammar"] = json!(crate::plan::GRAMMAR);
                }
                "openrouter" if e.thinking.effort.is_some() || e.thinking.toggle => b["reasoning"] = if e.thinking.toggle { json!({ "enabled": false }) } else { json!({ "effort": e.thinking.effort }) },
                "deepseek" | "zai" | "zhipuai" if e.thinking.toggle => b["thinking"] = json!({ "type": "disabled" }),
                "ollama" => b["reasoning_effort"] = json!("none"),
                _ => {
                    if let Some(x) = &e.thinking.effort {
                        b["reasoning_effort"] = json!(x);
                    }
                }
            }
            Request { url: format!("{base}/chat/completions"), headers, body: b }
        }
        Format::OpenAiResponses => {
            bearer(&mut headers);
            let input: Vec<Value> = msgs
                .iter()
                .map(|x| {
                    let mut c = vec![json!({ "type": if x.assistant { "output_text" } else { "input_text" }, "text": x.text })];
                    if let Some(i) = &x.image {
                        c.push(json!({ "type": "input_image", "image_url": format!("data:image/jpeg;base64,{i}") }));
                    }
                    json!({ "type": "message", "role": role(x), "content": c })
                })
                .collect();
            let mut b = json!({ "model": e.model, "instructions": system, "input": input, "stream": true, "store": false, "max_output_tokens": max });
            if let Some(x) = &e.thinking.effort {
                b["reasoning"] = json!({ "effort": x });
            }
            Request { url: format!("{base}/responses"), headers, body: b }
        }
        Format::Anthropic => {
            if let Some(k) = &e.key {
                headers.push(("x-api-key".into(), k.clone()));
            }
            headers.push(("anthropic-version".into(), "2026-10-21".into()));
            let m: Vec<Value> = msgs
                .iter()
                .map(|x| {
                    let mut c = vec![json!({ "type": "text", "text": x.text })];
                    if let Some(i) = &x.image {
                        c.push(json!({ "type": "image", "source": { "type": "base64", "media_type": "image/jpeg", "data": i } }));
                    }
                    json!({ "role": role(x), "content": c })
                })
                .collect();
            // The fixed instructions are the cached part.
            let mut b = json!({ "model": e.model, "max_tokens": max, "stream": true, "messages": m,
                "system": [{ "type": "text", "text": system, "cache_control": { "type": "ephemeral" } }] });
            if e.thinking.toggle {
                b["thinking"] = json!({ "type": "disabled" });
            }
            if let Some(x) = &e.thinking.effort {
                b["output_config"] = json!({ "effort": x });
            }
            let url = if base.ends_with("/v1") { format!("{base}/messages") } else { format!("{base}/v1/messages") };
            Request { url, headers, body: b }
        }
        Format::Google => {
            if let Some(k) = &e.key {
                headers.push(("x-goog-api-key".into(), k.clone()));
            }
            let m: Vec<Value> = msgs
                .iter()
                .map(|x| {
                    let mut p = vec![json!({ "text": x.text })];
                    if let Some(i) = &x.image {
                        p.push(json!({ "inlineData": { "mimeType": "image/jpeg", "data": i } }));
                    }
                    json!({ "role": if x.assistant { "model" } else { "user" }, "parts": p })
                })
                .collect();
            let mut g = json!({ "maxOutputTokens": max });
            if e.temperature {
                g["temperature"] = json!(0);
            }
            if let Some(x) = &e.thinking.effort {
                g["thinkingConfig"] = json!({ "thinkingLevel": x });
            } else if e.thinking.toggle {
                g["thinkingConfig"] = json!({ "thinkingBudget": 0 });
            }
            Request { url: format!("{base}/models/{}:streamGenerateContent?alt=sse", e.model), headers, body: json!({ "systemInstruction": { "parts": [{ "text": system }] }, "contents": m, "generationConfig": g }) }
        }
    }
}

/// Reads one `data:` payload.
pub fn read(format: Format, v: &Value) -> Vec<Event> {
    let mut out = Vec::new();
    let text = |s: Option<&str>, out: &mut Vec<Event>| {
        if let Some(s) = s.filter(|s| !s.is_empty()) {
            out.push(Event::Text(s.to_string()));
        }
    };
    let n = |v: &Value| v.as_u64().unwrap_or(0);
    let err = v.get("error").filter(|e| !e.is_null()).or_else(|| (v["type"] == "error").then_some(v));
    if let Some(e) = err {
        out.push(Event::Error { message: message_of(e), retry: false });
        return out;
    }
    match format {
        Format::OpenAiChat => {
            text(v["choices"][0]["delta"]["content"].as_str(), &mut out);
            if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
                out.push(Event::Usage(Usage { input: n(&u["prompt_tokens"]), cached: n(&u["prompt_tokens_details"]["cached_tokens"]), output: n(&u["completion_tokens"]) }));
            }
        }
        Format::OpenAiResponses => match v["type"].as_str().unwrap_or("") {
            "response.output_text.delta" => text(v["delta"].as_str(), &mut out),
            "response.completed" | "response.incomplete" => {
                let u = &v["response"]["usage"];
                out.push(Event::Usage(Usage { input: n(&u["input_tokens"]), cached: n(&u["input_tokens_details"]["cached_tokens"]), output: n(&u["output_tokens"]) }));
                out.push(Event::End);
            }
            "response.failed" => out.push(Event::Error { message: message_of(&v["response"]["error"]), retry: false }),
            _ => {}
        },
        Format::Anthropic => match v["type"].as_str().unwrap_or("") {
            "content_block_delta" => text(v["delta"]["text"].as_str(), &mut out),
            "message_start" => {
                let u = &v["message"]["usage"];
                let cached = n(&u["cache_read_input_tokens"]);
                out.push(Event::Usage(Usage { input: n(&u["input_tokens"]) + cached + n(&u["cache_creation_input_tokens"]), cached, output: 0 }));
            }
            "message_delta" => out.push(Event::Usage(Usage { input: 0, cached: 0, output: n(&v["usage"]["output_tokens"]) })),
            "message_stop" => out.push(Event::End),
            _ => {}
        },
        Format::Google => {
            for p in v["candidates"][0]["content"]["parts"].as_array().into_iter().flatten() {
                if p["thought"] != json!(true) {
                    text(p["text"].as_str(), &mut out);
                }
            }
            if let Some(u) = v.get("usageMetadata") {
                out.push(Event::Usage(Usage { input: n(&u["promptTokenCount"]), cached: n(&u["cachedContentTokenCount"]), output: n(&u["candidatesTokenCount"]) + n(&u["thoughtsTokenCount"]) }));
            }
        }
    }
    out
}

fn message_of(e: &Value) -> String {
    e["message"].as_str().or_else(|| e["error"]["message"].as_str()).or_else(|| e.as_str()).unwrap_or("the provider reported an error").chars().take(300).collect()
}

/// What an HTTP error means for the user, and whether trying once more makes sense.
pub fn explain(name: &str, status: u16, body: &str) -> Event {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    // Google wraps its error in a list.
    let v = v.get(0).cloned().unwrap_or(v);
    let detail = v.get("error").or_else(|| v.get("message").map(|_| &v)).map(message_of).unwrap_or_default();
    let (message, retry) = match status {
        401 | 403 => (format!("{name} did not accept the key"), false),
        402 => (format!("{name} says there is no credit left"), false),
        404 => (format!("{name} does not have this model"), false),
        429 => (format!("{name}'s limit is reached"), false),
        500..=599 => (format!("{name} has a problem right now"), true),
        _ => (format!("{name} refused the request"), false),
    };
    Event::Error { message: if detail.is_empty() { message } else { format!("{message}: {detail}") }, retry }
}

/// Splits a byte stream into server-sent `data:` payloads.
#[derive(Default)]
pub struct Sse {
    buf: Vec<u8>,
}

impl Sse {
    pub fn push(&mut self, b: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(b);
        let mut out = Vec::new();
        while let Some(i) = self.buf.iter().position(|&c| c == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=i).collect();
            let line = String::from_utf8_lossy(&line);
            if let Some(d) = line.trim_end().strip_prefix("data:") {
                out.push(d.trim_start().to_string());
            }
        }
        out
    }
}

/// Streams a reply into `tx`. Dropping the task closes the connection, which stops the model.
pub async fn stream(http: reqwest::Client, e: Endpoint, system: String, msgs: Vec<Msg>, max: u32, tx: std::sync::mpsc::Sender<Event>) {
    let r = request(&e, &system, &msgs, max);
    let quiet = Duration::from_secs(if e.local { 120 } else { 10 });
    let mut q = http.post(&r.url).json(&r.body);
    for (k, v) in &r.headers {
        q = q.header(k, v);
    }
    let name = if e.local { "The local model" } else { &e.provider_name };
    let silent = || Event::Error { message: format!("{name} did not answer for {} seconds", quiet.as_secs()), retry: true };
    let resp = match tokio::time::timeout(quiet, q.send()).await {
        Err(_) => {
            let _ = tx.send(silent());
            return;
        }
        Ok(Err(x)) => {
            let _ = tx.send(Event::Error { message: format!("{name} cannot be reached{}", if x.is_connect() { "" } else { ": the connection broke" }), retry: true });
            return;
        }
        Ok(Ok(r)) => r,
    };
    if !resp.status().is_success() {
        let s = resp.status().as_u16();
        let _ = tx.send(explain(name, s, &resp.text().await.unwrap_or_default()));
        return;
    }
    let mut sse = Sse::default();
    let mut body = resp.bytes_stream();
    loop {
        match tokio::time::timeout(quiet, body.next()).await {
            Err(_) => {
                let _ = tx.send(silent());
                return;
            }
            Ok(None) => break,
            Ok(Some(Err(_))) => {
                let _ = tx.send(Event::Error { message: format!("the connection to {name} broke"), retry: true });
                return;
            }
            Ok(Some(Ok(b))) => {
                for d in sse.push(&b) {
                    if d == "[DONE]" {
                        let _ = tx.send(Event::End);
                        return;
                    }
                    let Ok(v) = serde_json::from_str::<Value>(&d) else { continue };
                    for ev in read(e.format, &v) {
                        let last = matches!(ev, Event::End | Event::Error { .. });
                        if tx.send(ev).is_err() || last {
                            return;
                        }
                    }
                }
            }
        }
    }
    let _ = tx.send(Event::End);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ep(format: Format, provider: &str) -> Endpoint {
        Endpoint { provider: provider.into(), provider_name: "P".into(), base: "https://x.test/v1".into(), format, key: Some("k".into()), model: "m".into(), images: true, thinking: Thinking { toggle: false, effort: Some("low".into()) }, temperature: false, local: false, cost: None }
    }

    fn replay(format: Format, body: &str) -> (String, Usage) {
        let mut sse = Sse::default();
        let (mut t, mut u) = (String::new(), Usage::default());
        // In awkward pieces, as networks deliver it.
        for chunk in body.as_bytes().chunks(7) {
            for d in sse.push(chunk) {
                if d == "[DONE]" {
                    continue;
                }
                for e in read(format, &serde_json::from_str(&d).unwrap()) {
                    match e {
                        Event::Text(s) => t.push_str(&s),
                        Event::Usage(x) => u = Usage { input: u.input.max(x.input), cached: u.cached.max(x.cached), output: u.output.max(x.output) },
                        _ => {}
                    }
                }
            }
        }
        (t, u)
    }

    #[test]
    fn each_format_streams_text_and_usage() {
        let want = ("click e1\ndone".to_string(), Usage { input: 100, cached: 40, output: 9 });
        assert_eq!(replay(Format::OpenAiChat, "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\",\"content\":null}}]}\n\ndata: {\"choices\":[{\"delta\":{\"reasoning_content\":\"hmm\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"click e1\\n\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"done\"}}]}\n\ndata: {\"choices\":[],\"usage\":{\"prompt_tokens\":100,\"completion_tokens\":9,\"prompt_tokens_details\":{\"cached_tokens\":40}}}\n\ndata: [DONE]\n\n"), want);
        assert_eq!(replay(Format::OpenAiResponses, "event: response.created\ndata: {\"type\":\"response.created\"}\n\ndata: {\"type\":\"response.reasoning_summary_text.delta\",\"delta\":\"no\"}\n\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"click e1\\n\"}\n\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"done\"}\n\ndata: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":100,\"input_tokens_details\":{\"cached_tokens\":40},\"output_tokens\":9}}}\n\n"), want);
        assert_eq!(replay(Format::Anthropic, "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":60,\"cache_read_input_tokens\":40}}}\n\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"no\"}}\n\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"click e1\\n\"}}\n\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"done\"}}\n\ndata: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":9}}\n\ndata: {\"type\":\"message_stop\"}\n\n"), want);
        assert_eq!(replay(Format::Google, "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"no\",\"thought\":true},{\"text\":\"click e1\\n\"}]}}]}\r\n\r\ndata: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"done\"}]}}],\"usageMetadata\":{\"promptTokenCount\":100,\"cachedContentTokenCount\":40,\"candidatesTokenCount\":5,\"thoughtsTokenCount\":4}}\r\n\r\n"), want);
    }

    #[test]
    fn requests_follow_each_format() {
        let msgs = [Msg::user("hi"), Msg::assistant("click e1"), Msg { image: Some("QUJD".into()), ..Msg::user("now") }];
        let r = request(&ep(Format::OpenAiChat, "openai"), "S", &msgs, 100);
        assert_eq!(r.url, "https://x.test/v1/chat/completions");
        assert_eq!(r.body["messages"][0]["role"], "system");
        assert_eq!(r.body["messages"][3]["content"][1]["image_url"]["url"], "data:image/jpeg;base64,QUJD");
        assert_eq!(r.body["reasoning_effort"], "low");
        assert!(r.body.get("temperature").is_none());
        let r = request(&ep(Format::OpenAiResponses, "openai"), "S", &msgs, 100);
        assert_eq!((r.url.as_str(), &r.body["instructions"], &r.body["store"]), ("https://x.test/v1/responses", &json!("S"), &json!(false)));
        assert_eq!(r.body["input"][1]["content"][0]["type"], "output_text");
        let mut a = ep(Format::Anthropic, "anthropic");
        a.thinking.toggle = true;
        let r = request(&a, "S", &msgs, 100);
        assert_eq!(r.url, "https://x.test/v1/messages");
        assert!(r.headers.contains(&("x-api-key".into(), "k".into())));
        assert_eq!((&r.body["thinking"]["type"], &r.body["output_config"]["effort"], &r.body["max_tokens"]), (&json!("disabled"), &json!("low"), &json!(100)));
        assert_eq!(r.body["system"][0]["cache_control"]["type"], "ephemeral");
        let mut g = ep(Format::Google, "google");
        g.base = "https://x.test/v1beta".into();
        let r = request(&g, "S", &msgs, 100);
        assert_eq!(r.url, "https://x.test/v1beta/models/m:streamGenerateContent?alt=sse");
        assert_eq!(r.body["contents"][1]["role"], "model");
        // A key must never end up in an address.
        assert!(!r.url.contains("key"));
    }

    #[test]
    fn errors_say_what_to_do() {
        let e = |s, b| match explain("Acme", s, b) {
            Event::Error { message, retry } => (message, retry),
            _ => unreachable!(),
        };
        assert_eq!(e(401, "{\"error\":{\"message\":\"bad key\"}}"), ("Acme did not accept the key: bad key".into(), false));
        assert_eq!(e(429, ""), ("Acme's limit is reached".into(), false));
        assert_eq!(e(503, "<html>"), ("Acme has a problem right now".into(), true));
        assert_eq!(e(400, "[{\"error\":{\"message\":\"nope\"}}]").0, "Acme refused the request: nope");
    }
}
