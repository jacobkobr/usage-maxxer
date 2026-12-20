//! End-to-end: run the real binary as Claude Code's status line command.

use std::io::Write;
use std::process::{Command, Stdio};

const INPUT: &str = r#"{"session_id":"e2e","version":"2.1.353","cwd":"/private/project","transcript_path":"/t.jsonl",
"rate_limits":{"five_hour":{"used_percentage":31.5,"resets_at":4102444800},"seven_day":{"used_percentage":12,"resets_at":4102444800}}}"#;

fn run(data_dir: &std::path::Path) -> (i32, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_usage-maxxer"))
        .arg("statusline")
        .env("USAGE_MAXXER_DATA_DIR", data_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn helper");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(INPUT.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).trim().to_owned(),
    )
}

#[test]
fn records_usage_and_prints_default_line() {
    let dir = tempfile::tempdir().unwrap();
    let (code, out) = run(dir.path());
    assert_eq!(code, 0);
    assert!(out.starts_with("5h 32%"), "{out}");
    let spool: Vec<_> = std::fs::read_dir(dir.path().join("claude").join("sessions"))
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(spool.len(), 1);
    let text = std::fs::read_to_string(spool[0].path()).unwrap();
    assert!(text.contains("31.5"));
    for secret in ["private", "transcript", "e2e"] {
        assert!(!text.contains(secret), "spool leaked {secret}");
    }
}

#[test]
fn chains_to_the_original_status_line() {
    let dir = tempfile::tempdir().unwrap();
    let chain = serde_json::json!({
        "original": { "type": "command", "command": "echo my-original-status" },
        "installedAt": "2026-01-01T00:00:00Z",
        "settingsPath": "unused"
    });
    std::fs::create_dir_all(dir.path().join("claude")).unwrap();
    std::fs::write(
        dir.path().join("claude").join("statusline-chain.json"),
        chain.to_string(),
    )
    .unwrap();
    let (code, out) = run(dir.path());
    assert_eq!(code, 0);
    assert_eq!(out, "my-original-status");
}
