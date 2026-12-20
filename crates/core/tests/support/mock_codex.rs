//! Test double for `codex app-server`, used by integration tests.
//! Behavior is selected with MOCK_CODEX_MODE:
//!   normal | no_auth | api_key | malformed | hang | crash | old | notify
//! Never contacts any service.

use std::io::{BufRead, Write};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--version") {
        println!("codex-cli 9.9.9-mock");
        return;
    }
    if args.get(1).map(String::as_str) != Some("app-server") {
        eprintln!("mock only supports app-server");
        std::process::exit(2);
    }
    let mode = std::env::var("MOCK_CODEX_MODE").unwrap_or_else(|_| "normal".into());
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    let mut initialized = false;
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let Ok(msg) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let id = msg.get("id").cloned();
        let reply = |out: &mut std::io::Stdout, v: serde_json::Value| {
            writeln!(out, "{v}").unwrap();
            out.flush().unwrap();
        };
        match (method, id) {
            ("initialized", None) => initialized = true,
            ("initialize", Some(id)) => {
                if mode == "hang" {
                    continue;
                }
                reply(
                    &mut out,
                    serde_json::json!({"method": "configWarning", "params": {"summary": "noise"}}),
                );
                reply(
                    &mut out,
                    serde_json::json!({"id": id, "result": {"userAgent": "mock", "platformFamily": "test", "platformOs": "test"}}),
                );
            }
            (_, Some(id)) if !initialized => {
                reply(
                    &mut out,
                    serde_json::json!({"id": id, "error": {"code": -32002, "message": "Not initialized"}}),
                );
            }
            ("account/read", Some(id)) => {
                let account = match mode.as_str() {
                    "no_auth" => serde_json::Value::Null,
                    "api_key" => serde_json::json!({"type": "apiKey"}),
                    _ => {
                        serde_json::json!({"type": "chatgpt", "email": "mock@example.invalid", "planType": "plus"})
                    }
                };
                reply(
                    &mut out,
                    serde_json::json!({"id": id, "result": {"account": account, "requiresOpenaiAuth": true}}),
                );
            }
            ("account/usage/read", Some(id)) => reply(
                &mut out,
                serde_json::json!({"id": id, "result": {
                "summary": {"lifetimeTokens": 3000},
                "dailyUsageBuckets": [{"startDate": "2026-05-30", "tokens": 1000}, {"startDate": "2026-05-31", "tokens": 2000}]}}),
            ),
            ("account/rateLimits/read", Some(id)) => match mode.as_str() {
                "crash" => std::process::exit(3),
                "malformed" => {
                    writeln!(out, "{{not json").unwrap();
                    reply(
                        &mut out,
                        serde_json::json!({"id": id, "result": "not an object"}),
                    );
                }
                "old" => reply(
                    &mut out,
                    serde_json::json!({"id": id, "error": {"code": -32601, "message": "Method not found"}}),
                ),
                _ => {
                    if mode == "notify" {
                        reply(
                            &mut out,
                            serde_json::json!({"method": "account/rateLimits/updated", "params": {"rateLimits": {
                            "limitId": "codex", "primary": {"usedPercent": 55, "windowDurationMins": null, "resetsAt": null}}}}),
                        );
                    }
                    reply(
                        &mut out,
                        serde_json::json!({"id": id, "result": {
                        "ordinaryUsageAllowed": true,
                        "rateLimits": {"limitId": "codex",
                            "primary": {"usedPercent": 42, "windowDurationMins": 300, "resetsAt": 1900000000},
                            "secondary": {"usedPercent": 7, "windowDurationMins": 10080, "resetsAt": 1900400000},
                            "planType": "plus"},
                        "rateLimitsByLimitId": null}}),
                    );
                }
            },
            (_, Some(id)) => reply(
                &mut out,
                serde_json::json!({"id": id, "error": {"code": -32601, "message": "Method not found"}}),
            ),
            _ => {}
        }
    }
}
