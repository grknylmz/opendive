//! OpenDive Core: reads windows, plans, acts, and asks before risky steps.
//!
//! `serve` (started by the app) exchanges JSON lines over stdin and stdout: pipes only the app
//! holds, so no other program can send it requests.

mod config;
mod core;
mod formats;
mod gate;
mod llama;
mod notes;
mod plan;
mod providers;
mod router;
mod runner;
mod store;
mod tasks;
mod trust;
mod view;

use std::io::{BufRead, Write};
use std::sync::Mutex;

use serde_json::{json, Value};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--version") => println!("{}", env!("CARGO_PKG_VERSION")),
        Some("--status") => println!("{}", opendive_hands::permissions()),
        // Cuts a models.dev download (stdin) down to the bundled catalog.
        Some("trim-catalog") => {
            let v: Value = serde_json::from_reader(std::io::stdin()).expect("JSON on stdin");
            let sorted: std::collections::BTreeMap<_, _> = providers::trim_catalog(&v).into_iter().collect();
            println!("{}", serde_json::to_string(&sorted).unwrap());
        }
        // For tests and development: steps straight to the engine.
        Some("hands") => {
            guard();
            opendive_hands::init();
            let steps: Value = serde_json::from_str(args.get(1).map(String::as_str).unwrap_or("[]")).expect("JSON steps");
            std::thread::spawn(move || {
                let h = opendive_hands::Hands::start(config::home().join("hands"), opendive_hands::Out(std::sync::Arc::new(|_, _| {})));
                println!("{}", serde_json::to_string_pretty(&h.call("cli", steps)).unwrap());
                std::process::exit(0);
            });
            opendive_hands::run_main_loop();
        }
        Some("serve") => {
            guard();
            opendive_hands::init();
            std::thread::spawn(serve);
            opendive_hands::run_main_loop();
        }
        _ => {
            eprintln!("OpenDive Core is part of the OpenDive app.");
            std::process::exit(2);
        }
    }
}

fn guard() {
    if let Err(e) = core::may_serve() {
        eprintln!("{e}");
        std::process::exit(3);
    }
}

fn serve() {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("runtime");
    let out = Mutex::new(std::io::stdout());
    let ctx = core::Ctx::new(
        rt.handle().clone(),
        Box::new(move |v| {
            let mut o = out.lock().unwrap();
            let _ = writeln!(o, "{v}");
            let _ = o.flush();
        }),
    );
    ctx.emit(json!({ "event": "ready" }));
    ctx.load_models();
    ctx.housekeeping();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        match serde_json::from_str::<Value>(&line) {
            Ok(v) => ctx.handle(&v),
            Err(_) if line.trim().is_empty() => {}
            Err(e) => ctx.emit(json!({ "event": "error", "text": format!("bad message: {e}") })),
        }
    }
    // The app is gone: so are we.
    ctx.shutdown();
    std::process::exit(0);
}
