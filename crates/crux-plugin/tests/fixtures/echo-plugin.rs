//! Minimal test plugin: declares one handler "echo::reflect" that
//! returns its input unchanged.

use std::io::{self, BufRead, Write};

fn main() {
    let handler_name = std::env::var("ECHO_HANDLER").unwrap_or_else(|_| "echo::reflect".to_owned());
    let delay = std::env::var("ECHO_DELAY_MS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .map(std::time::Duration::from_millis);
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();

    for line in stdin.lock().lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => break,
        };
        if line.trim().is_empty() {
            continue;
        }

        let req: serde_json::Value = serde_json::from_str(&line).expect("invalid JSON");

        let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");

        let resp = match method {
            "Declare" => {
                // `ECHO_OUTPUT_SCHEMA` carries a raw JSON `ValueSchema`. Absent,
                // the declaration omits the field so the host types the handler
                // as `Dynamic` -- the shape of a plugin predating the field.
                let output_schema = std::env::var("ECHO_OUTPUT_SCHEMA").ok();
                let mut decl = serde_json::json!({
                    "name": handler_name,
                    "description": "Returns input unchanged"
                });
                if let Some(raw) = output_schema {
                    let schema: serde_json::Value =
                        serde_json::from_str(&raw).expect("ECHO_OUTPUT_SCHEMA must be JSON");
                    decl["output_schema"] = schema;
                }
                // Optional input contract and confidence capability, so
                // strict-mode contract completion can be exercised.
                if let Ok(raw) = std::env::var("ECHO_INPUT_SCHEMA") {
                    let schema: serde_json::Value =
                        serde_json::from_str(&raw).expect("ECHO_INPUT_SCHEMA must be JSON");
                    decl["input_schema"] = schema;
                }
                if let Ok(raw) = std::env::var("ECHO_CONFIDENCE") {
                    decl["confidence"] = serde_json::Value::String(raw);
                }
                let mut data = serde_json::json!({ "handlers": [decl] });
                // `ECHO_PROTOCOL_VERSION` (e.g. "0.9") simulates a plugin
                // speaking a different protocol; absent, the response omits
                // the field like a protocol 1.0 plugin.
                if let Ok(raw) = std::env::var("ECHO_PROTOCOL_VERSION") {
                    let parts: Vec<u16> = raw
                        .split('.')
                        .filter_map(|part| part.parse().ok())
                        .collect();
                    if let [major, minor] = parts.as_slice() {
                        data["version"] = serde_json::json!({ "major": major, "minor": minor });
                    }
                }
                serde_json::json!({
                    "status": "Declare",
                    "data": data
                })
            }
            "Invoke" => {
                if std::env::var("ECHO_CRASH_ON_INVOKE").is_ok() {
                    // Simulate a process crash mid-call: exit without a
                    // response so the host observes an I/O failure.
                    std::process::exit(1);
                }
                if let Ok(marker) = std::env::var("ECHO_CRASH_ONCE_FILE") {
                    // Crash exactly once across restarts of the same
                    // marker file: the first process to see it missing
                    // creates it and exits; any later process (e.g. one
                    // spawned by the host's automatic restart) finds the
                    // marker and behaves normally.
                    if !std::path::Path::new(&marker).exists() {
                        let _ = std::fs::write(&marker, b"crashed");
                        std::process::exit(1);
                    }
                }
                if let Some(delay) = delay {
                    std::thread::sleep(delay);
                }
                // `ECHO_CONNECT_ADDR` makes the plugin attempt a TCP
                // connection instead of echoing, so sandbox network policy
                // can be observed as `connected: true/false`.
                if let Ok(addr) = std::env::var("ECHO_CONNECT_ADDR") {
                    let connected = std::net::TcpStream::connect(&addr).is_ok();
                    let resp = serde_json::json!({
                        "status": "InvokeOk",
                        "data": { "output": { "connected": connected } }
                    });
                    serde_json::to_writer(&mut out, &resp).unwrap();
                    writeln!(out).unwrap();
                    out.flush().unwrap();
                    continue;
                }
                // `ECHO_WRITE_PROBE` reports whether writes to two paths
                // succeed, so filesystem sandbox policy can be observed.
                if std::env::var("ECHO_WRITE_PROBE").is_ok() {
                    let allowed_path = std::env::var("ECHO_WRITE_ALLOWED").unwrap_or_default();
                    let denied_path = std::env::var("ECHO_WRITE_DENIED").unwrap_or_default();
                    let resp = serde_json::json!({
                        "status": "InvokeOk",
                        "data": { "output": {
                            "allowed": std::fs::write(&allowed_path, b"x").is_ok(),
                            "denied": std::fs::write(&denied_path, b"x").is_ok(),
                        }}
                    });
                    serde_json::to_writer(&mut out, &resp).unwrap();
                    writeln!(out).unwrap();
                    out.flush().unwrap();
                    continue;
                }
                let input = req
                    .get("params")
                    .and_then(|p| p.get("input"))
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                serde_json::json!({
                    "status": "InvokeOk",
                    "data": { "output": input }
                })
            }
            "Shutdown" => {
                let resp = serde_json::json!({ "status": "ShutdownAck" });
                serde_json::to_writer(&mut out, &resp).ok();
                writeln!(out).ok();
                out.flush().ok();
                break;
            }
            _ => serde_json::json!({
                "status": "InvokeErr",
                "data": { "error": format!("unknown method: {method}") }
            }),
        };

        serde_json::to_writer(&mut out, &resp).unwrap();
        writeln!(out).unwrap();
        out.flush().unwrap();
    }
}
