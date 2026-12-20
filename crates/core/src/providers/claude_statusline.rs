//! Claude Code status line integration.
//!
//! Claude Code pipes a documented JSON object to the configured status line
//! command (https://code.claude.com/docs/en/statusline). The helper mode of
//! our binary reads that JSON, keeps **only** the `rate_limits` numbers, the
//! Claude Code version and an observation time, and writes them to a small
//! per-session spool file. It never stores the session id (only a hash used
//! as a file name), paths, transcript locations, model output or costs.
//!
//! The helper then runs the user's original status line command (if any)
//! with the same stdin and passes its output through, so existing status
//! lines keep working.

use crate::model::{DataSource, ProviderId, UsageSnapshot, UsageWindow, WindowKind};
use crate::paths::{write_atomic, AppPaths};
use chrono::{DateTime, Duration, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Maximum stdin we are willing to read (the payload is a few KB).
const MAX_INPUT: u64 = 1024 * 1024;
/// Spool files untouched for longer than this are removed.
pub const SPOOL_RETENTION: Duration = Duration::days(7);

/// A single window extracted from `rate_limits`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpoolWindow {
    pub id: String,
    pub used_percent: f64,
    /// Unix epoch seconds.
    pub resets_at: Option<i64>,
}

/// Contents of one spool file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpoolRecord {
    pub observed_at: DateTime<Utc>,
    pub claude_version: Option<String>,
    /// False when the payload had no `rate_limits` (API-key users, before
    /// the first API response of a session, unsupported plans).
    pub has_rate_limits: bool,
    pub windows: Vec<SpoolWindow>,
}

/// Documented window names and their durations. Unknown names are kept with
/// an unknown duration instead of being guessed.
fn known_duration_minutes(id: &str) -> Option<i64> {
    match id {
        "five_hour" => Some(300),
        "seven_day" => Some(7 * 24 * 60),
        _ => None,
    }
}

/// Extract the minimal usage record from status line JSON.
pub fn parse_status_input(input: &str, now: DateTime<Utc>) -> Result<SpoolRecord, String> {
    let v: Value =
        serde_json::from_str(input).map_err(|e| format!("invalid status line JSON: {e}"))?;
    let obj = v.as_object().ok_or("status line JSON is not an object")?;
    let claude_version = obj
        .get("version")
        .and_then(Value::as_str)
        .map(|s| s.chars().take(40).collect());
    let mut windows = Vec::new();
    let mut has_rate_limits = false;
    if let Some(rl) = obj.get("rate_limits").and_then(Value::as_object) {
        for (id, w) in rl {
            // spend_limit is a gateway dollar budget, not a subscription window.
            if id == "spend_limit" {
                continue;
            }
            let Some(wo) = w.as_object() else { continue };
            let Some(used) = wo.get("used_percentage").and_then(Value::as_f64) else {
                continue;
            };
            if !used.is_finite() {
                continue;
            }
            let resets_at = wo.get("resets_at").and_then(|r| {
                r.as_i64()
                    .or_else(|| r.as_f64().filter(|f| f.is_finite()).map(|f| f as i64))
            });
            has_rate_limits = true;
            windows.push(SpoolWindow {
                id: sanitize_id(id),
                used_percent: used,
                resets_at,
            });
        }
    }
    windows.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(SpoolRecord {
        observed_at: now,
        claude_version,
        has_rate_limits,
        windows,
    })
}

fn sanitize_id(id: &str) -> String {
    id.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .take(40)
        .collect()
}

/// FNV-1a; the session id is only used to separate concurrent sessions.
fn hash_session(id: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in id.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

pub fn spool_file_for(paths: &AppPaths, input: &str) -> PathBuf {
    let session = serde_json::from_str::<Value>(input)
        .ok()
        .and_then(|v| {
            v.get("session_id")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "unknown".to_owned());
    paths
        .claude_spool()
        .join(format!("{}.json", hash_session(&session)))
}

/// Write the record unless the file already holds identical windows that
/// were written less than a minute ago (limits disk writes during bursts).
pub fn write_spool(path: &Path, record: &SpoolRecord) -> std::io::Result<bool> {
    if let Ok(existing) = std::fs::read(path) {
        if let Ok(prev) = serde_json::from_slice::<SpoolRecord>(&existing) {
            let same = prev.windows == record.windows
                && prev.has_rate_limits == record.has_rate_limits
                && prev.claude_version == record.claude_version;
            if same && record.observed_at - prev.observed_at < Duration::seconds(60) {
                return Ok(false);
            }
        }
    }
    let bytes = serde_json::to_vec(record).map_err(std::io::Error::other)?;
    write_atomic(path, &bytes)?;
    Ok(true)
}

/// Read every spool file. Unreadable or corrupt files are skipped; files past
/// retention are deleted.
pub fn read_spool(paths: &AppPaths, now: DateTime<Utc>) -> Vec<SpoolRecord> {
    let dir = paths.claude_spool();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in entries.flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("json") {
            continue;
        }
        match std::fs::read(&p)
            .ok()
            .and_then(|b| serde_json::from_slice::<SpoolRecord>(&b).ok())
        {
            Some(rec) if now - rec.observed_at > SPOOL_RETENTION => {
                let _ = std::fs::remove_file(&p);
            }
            Some(rec) => out.push(rec),
            None => {}
        }
    }
    out.sort_by_key(|r| r.observed_at);
    out
}

/// Latest usage snapshot across all sessions. Limits are account-wide, so
/// the newest observation that carried `rate_limits` wins.
pub fn latest_snapshot(records: &[SpoolRecord]) -> Option<UsageSnapshot> {
    let rec = records
        .iter()
        .filter(|r| r.has_rate_limits)
        .max_by_key(|r| r.observed_at)?;
    Some(record_to_snapshot(rec))
}

pub fn record_to_snapshot(rec: &SpoolRecord) -> UsageSnapshot {
    let windows = rec
        .windows
        .iter()
        .map(|w| {
            let dur = known_duration_minutes(&w.id);
            UsageWindow {
                provider: ProviderId::Claude,
                window_id: w.id.clone(),
                kind: WindowKind::from_duration_minutes(dur),
                duration_minutes: dur,
                used_percent: Some(w.used_percent),
                reset_at: w.resets_at.and_then(|s| Utc.timestamp_opt(s, 0).single()),
                observed_at: rec.observed_at,
                source: DataSource::ClaudeStatusLine,
            }
        })
        .collect();
    UsageSnapshot {
        provider: ProviderId::Claude,
        observed_at: rec.observed_at,
        windows,
        plan: None,
    }
}

/// The user's previous status line, saved when the integration is enabled.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChainConfig {
    /// The complete original `statusLine` object, restored on removal.
    pub original: Option<Value>,
    pub installed_at: DateTime<Utc>,
    pub settings_path: String,
}

impl ChainConfig {
    pub fn original_command(&self) -> Option<&str> {
        let o = self.original.as_ref()?;
        if o.get("type").and_then(Value::as_str) != Some("command") {
            return None;
        }
        o.get("command")
            .and_then(Value::as_str)
            .filter(|c| !c.trim().is_empty())
    }
}

pub fn read_chain(paths: &AppPaths) -> Option<ChainConfig> {
    std::fs::read(paths.claude_chain_file())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
}

/// Default status line shown when the user had none: compact usage summary.
pub fn default_line(rec: &SpoolRecord, now: DateTime<Utc>) -> String {
    if !rec.has_rate_limits {
        return String::new();
    }
    let mut parts = Vec::new();
    for w in &rec.windows {
        let label = match w.id.as_str() {
            "five_hour" => "5h",
            "seven_day" => "7d",
            other => other,
        };
        let mut s = format!("{label} {:.0}%", w.used_percent.clamp(0.0, 999.0));
        if let Some(r) = w.resets_at {
            let mins = (r - now.timestamp()) / 60;
            if mins > 0 && mins < 24 * 60 {
                s.push_str(&format!(" ({}h{:02}m)", mins / 60, mins % 60));
            }
        }
        parts.push(s);
    }
    parts.join(" · ")
}

/// How to run the chained command so it behaves as it did under Claude Code:
/// Git Bash on Windows when present (else PowerShell), `sh` elsewhere.
fn chain_shell(command: &str) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut c = match crate::providers::discovery::git_bash() {
            Some(bash) => {
                let mut c = Command::new(bash);
                c.arg("-c").arg(command);
                c
            }
            None => {
                let mut c = Command::new("powershell");
                c.args(["-NoProfile", "-NonInteractive", "-Command", command]);
                c
            }
        };
        c.creation_flags(CREATE_NO_WINDOW);
        c
    }
    #[cfg(not(windows))]
    {
        let mut c = Command::new("/bin/sh");
        c.arg("-c").arg(command);
        c
    }
}

/// Entry point of `usage-maxxer statusline`. Must be fast and must never
/// make Claude Code's status line worse than it was: failures in our own
/// bookkeeping are ignored and the original command still runs.
pub fn run_helper(paths: &AppPaths) -> i32 {
    let mut input = String::new();
    let _ = std::io::stdin().take(MAX_INPUT).read_to_string(&mut input);
    let now = Utc::now();

    let record = parse_status_input(&input, now).ok();
    if let Some(rec) = &record {
        let _ = write_spool(&spool_file_for(paths, &input), rec);
    }

    let chain = read_chain(paths);
    if let Some(cmd) = chain.as_ref().and_then(|c| c.original_command()) {
        return run_chained(cmd, &input);
    }
    if let Some(rec) = &record {
        let line = default_line(rec, now);
        if !line.is_empty() {
            let _ = writeln!(std::io::stdout(), "{line}");
        }
    }
    0
}

fn run_chained(cmd: &str, input: &str) -> i32 {
    let mut c = chain_shell(cmd);
    c.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    let Ok(mut child) = c.spawn() else { return 1 };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input.as_bytes());
    }
    match child.wait_with_output() {
        Ok(out) => {
            let _ = std::io::stdout().write_all(&out.stdout);
            out.status.code().unwrap_or(1)
        }
        Err(_) => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
      "cwd": "/secret/project",
      "session_id": "abc123",
      "transcript_path": "/path/to/transcript.jsonl",
      "model": { "id": "claude-opus-5-5", "display_name": "Opus" },
      "version": "2.1.90",
      "cost": { "total_cost_usd": 0.01234 },
      "rate_limits": {
        "five_hour": { "used_percentage": 23.5, "resets_at": 1738425600 },
        "seven_day": { "used_percentage": 41.2, "resets_at": 1738857600 },
        "spend_limit": { "used_percentage": 62.8, "resets_at": 1740787200, "used_usd": 314.12 }
      }
    }"#;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2025, 2, 1, 14, 0, 0).unwrap()
    }

    #[test]
    fn parses_documented_rate_limits() {
        let rec = parse_status_input(SAMPLE, now()).unwrap();
        assert!(rec.has_rate_limits);
        assert_eq!(rec.claude_version.as_deref(), Some("2.1.90"));
        assert_eq!(rec.windows.len(), 2, "spend_limit is ignored");
        let five = rec.windows.iter().find(|w| w.id == "five_hour").unwrap();
        assert_eq!(five.used_percent, 23.5);
        assert_eq!(five.resets_at, Some(1738425600));
    }

    #[test]
    fn stores_no_sensitive_fields() {
        let rec = parse_status_input(SAMPLE, now()).unwrap();
        let json = serde_json::to_string(&rec).unwrap();
        for needle in ["secret", "transcript", "abc123", "0.01234", "Opus"] {
            assert!(
                !json.contains(needle),
                "spool must not contain {needle}: {json}"
            );
        }
    }

    #[test]
    fn missing_rate_limits_is_not_zero_usage() {
        let rec = parse_status_input(r#"{"session_id":"x","version":"2.0.0"}"#, now()).unwrap();
        assert!(!rec.has_rate_limits);
        assert!(rec.windows.is_empty());
        assert!(latest_snapshot(&[rec]).is_none());
    }

    #[test]
    fn independently_absent_windows() {
        let rec = parse_status_input(
            r#"{"rate_limits":{"seven_day":{"used_percentage":12,"resets_at":1738857600}}}"#,
            now(),
        )
        .unwrap();
        let snap = record_to_snapshot(&rec);
        assert_eq!(snap.windows.len(), 1);
        assert_eq!(snap.windows[0].kind, WindowKind::Weekly);
        assert_eq!(snap.windows[0].duration_minutes, Some(10080));
    }

    #[test]
    fn malformed_input_is_rejected() {
        assert!(parse_status_input("not json", now()).is_err());
        assert!(parse_status_input("[]", now()).is_err());
        let rec = parse_status_input(
            r#"{"rate_limits":{"five_hour":{"used_percentage":"lots"}}}"#,
            now(),
        )
        .unwrap();
        assert!(!rec.has_rate_limits);
    }

    #[test]
    fn spool_roundtrip_and_dedupe() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path());
        let rec = parse_status_input(SAMPLE, now()).unwrap();
        let file = spool_file_for(&paths, SAMPLE);
        assert!(!file.to_string_lossy().contains("abc123"));
        assert!(write_spool(&file, &rec).unwrap());
        let mut again = rec.clone();
        again.observed_at = now() + Duration::seconds(5);
        assert!(
            !write_spool(&file, &again).unwrap(),
            "identical data within a minute is not rewritten"
        );
        again.observed_at = now() + Duration::seconds(120);
        assert!(write_spool(&file, &again).unwrap());
        let all = read_spool(&paths, now() + Duration::minutes(3));
        assert_eq!(all.len(), 1);
        let snap = latest_snapshot(&all).unwrap();
        assert_eq!(snap.windows.len(), 2);
        assert_eq!(snap.windows[0].source, DataSource::ClaudeStatusLine);
    }

    #[test]
    fn concurrent_sessions_newest_wins_and_old_files_expire() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path());
        let a = r#"{"session_id":"a","rate_limits":{"five_hour":{"used_percentage":10,"resets_at":1738425600}}}"#;
        let b = r#"{"session_id":"b","rate_limits":{"five_hour":{"used_percentage":30,"resets_at":1738425600}}}"#;
        write_spool(
            &spool_file_for(&paths, a),
            &parse_status_input(a, now()).unwrap(),
        )
        .unwrap();
        write_spool(
            &spool_file_for(&paths, b),
            &parse_status_input(b, now() + Duration::minutes(2)).unwrap(),
        )
        .unwrap();
        let all = read_spool(&paths, now() + Duration::minutes(3));
        assert_eq!(all.len(), 2);
        assert_eq!(
            latest_snapshot(&all).unwrap().windows[0].used_percent,
            Some(30.0)
        );
        let later = read_spool(&paths, now() + Duration::days(8));
        assert!(later.is_empty());
        assert_eq!(std::fs::read_dir(paths.claude_spool()).unwrap().count(), 0);
    }

    #[test]
    fn default_line_is_compact() {
        let rec = parse_status_input(
            SAMPLE,
            Utc.timestamp_opt(1738425600 - 3600 - 23 * 60, 0).unwrap(),
        )
        .unwrap();
        let line = default_line(&rec, rec.observed_at);
        assert_eq!(line, "5h 24% (1h23m) · 7d 41%");
    }
}
