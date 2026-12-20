//! One-click import of usage history that predates installation.
//!
//! Sources (all local or official, read-only):
//! * **Codex session logs** (`$CODEX_HOME/sessions`, `archived_sessions`):
//!   `token_count` events carry the same `rate_limits` snapshot the App
//!   Server reports (used %, window length, reset time). They become real
//!   historical observations, and each event marks activity.
//! * **Claude Code transcripts** (`~/.claude/projects/**/*.jsonl`): message
//!   timestamps (activity) and per-response token counts (a local estimate).
//!   Claude Code never writes its rate-limit percentages to disk, so none can
//!   be imported.
//! * **Codex account usage** (`account/usage/read`): provider-reported daily
//!   token totals; fetched by the caller and passed in.
//!
//! Privacy: these files also contain conversation content. Lines are parsed
//! into tiny structs that name only `timestamp`, `type`, the rate-limit
//! numbers and token counts; serde skips every other field without
//! allocating it. Nothing else is read into memory as data or stored.
//!
//! Performance: files are streamed line by line, Codex lines are
//! pre-filtered by substring before parsing, files are scanned in parallel,
//! and all writes happen in one transaction. Re-running is idempotent.

use crate::db::{ActivityKind, Db, ObservationRow};
use crate::model::{DataSource, ProviderId, WindowKind};
use chrono::{DateTime, Duration, NaiveDate, TimeZone, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

pub fn codex_home() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("CODEX_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(d));
    }
    dirs::home_dir().map(|h| h.join(".codex"))
}

pub fn codex_log_dirs() -> Vec<PathBuf> {
    codex_home()
        .map(|h| vec![h.join("sessions"), h.join("archived_sessions")])
        .unwrap_or_default()
}

pub fn claude_log_dirs() -> Vec<PathBuf> {
    crate::providers::claude_settings::claude_config_dir()
        .map(|d| vec![d.join("projects")])
        .unwrap_or_default()
}

/// All `*.jsonl` files under the given directories (missing dirs are fine).
pub fn jsonl_files(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack: Vec<PathBuf> = dirs.to_vec();
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in entries.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            let p = e.path();
            if ft.is_dir() {
                stack.push(p);
            } else if ft.is_file() && p.extension().and_then(|x| x.to_str()) == Some("jsonl") {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

fn parse_ts(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

// ----- Codex ------------------------------------------------------------

#[derive(Deserialize)]
struct CodexLine<'a> {
    #[serde(borrow)]
    timestamp: Option<Cow<'a, str>>,
    payload: Option<CodexPayload>,
}

#[derive(Deserialize)]
struct CodexPayload {
    #[serde(rename = "type")]
    kind: Option<String>,
    rate_limits: Option<RolloutLimits>,
}

#[derive(Deserialize)]
struct RolloutLimits {
    limit_id: Option<String>,
    primary: Option<RolloutWindow>,
    secondary: Option<RolloutWindow>,
}

#[derive(Deserialize)]
struct RolloutWindow {
    used_percent: f64,
    window_minutes: Option<i64>,
    resets_at: Option<i64>,
    resets_in_seconds: Option<i64>,
}

/// One rate-limit reading from a session log.
#[derive(Debug, Clone, PartialEq)]
pub struct HistoricalReading {
    pub at: DateTime<Utc>,
    pub window_id: String,
    pub duration_minutes: Option<i64>,
    pub used_percent: f64,
    pub reset_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Default)]
pub struct CodexScan {
    pub readings: Vec<HistoricalReading>,
    pub activity: Vec<DateTime<Utc>>,
    pub files: usize,
    pub bytes: u64,
}

pub fn scan_codex_file(path: &Path) -> CodexScan {
    let mut scan = CodexScan {
        files: 1,
        bytes: std::fs::metadata(path).map(|m| m.len()).unwrap_or(0),
        ..Default::default()
    };
    let Ok(f) = std::fs::File::open(path) else {
        return scan;
    };
    let mut reader = BufReader::with_capacity(256 * 1024, f);
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        // Cheap pre-filter: only token_count events matter.
        if !line.contains("\"token_count\"") {
            continue;
        }
        let Ok(l) = serde_json::from_str::<CodexLine<'_>>(&line) else {
            continue;
        };
        let (Some(ts), Some(p)) = (l.timestamp.as_deref().and_then(parse_ts), l.payload) else {
            continue;
        };
        if p.kind.as_deref() != Some("token_count") {
            continue;
        }
        scan.activity.push(ts);
        let Some(rl) = p.rate_limits else { continue };
        let id: String = rl
            .limit_id
            .as_deref()
            .unwrap_or("codex")
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
            .take(40)
            .collect();
        for (slot, w) in [("primary", rl.primary), ("secondary", rl.secondary)] {
            let Some(w) = w else { continue };
            if !w.used_percent.is_finite() {
                continue;
            }
            let reset = w
                .resets_at
                .and_then(|s| Utc.timestamp_opt(s, 0).single())
                .or_else(|| w.resets_in_seconds.map(|s| ts + Duration::seconds(s)));
            scan.readings.push(HistoricalReading {
                at: ts,
                window_id: format!("{id}.{slot}"),
                duration_minutes: w.window_minutes.filter(|m| *m > 0),
                used_percent: w.used_percent,
                reset_at: reset,
            });
        }
    }
    scan
}

/// Collapse readings into observation intervals (consecutive identical
/// values of the same window instance become one row).
pub fn readings_to_rows(mut readings: Vec<HistoricalReading>) -> Vec<ObservationRow> {
    readings.sort_by(|a, b| a.window_id.cmp(&b.window_id).then(a.at.cmp(&b.at)));
    let mut rows: Vec<ObservationRow> = Vec::new();
    for r in readings {
        if let Some(last) = rows.last_mut() {
            let same_window = last.window_id == r.window_id;
            let same_value = last
                .used_percent
                .is_some_and(|u| (u - r.used_percent).abs() < 0.05);
            let same_reset = match (last.reset_at, r.reset_at) {
                (Some(a), Some(b)) => (a - b).num_seconds().abs() <= 120,
                (None, None) => true,
                _ => false,
            };
            if same_window && same_value && same_reset {
                last.last_seen_at = r.at;
                continue;
            }
        }
        rows.push(ObservationRow {
            provider: ProviderId::Codex,
            kind: WindowKind::from_duration_minutes(r.duration_minutes),
            window_id: r.window_id,
            duration_minutes: r.duration_minutes,
            used_percent: Some(r.used_percent),
            reset_at: r.reset_at,
            first_seen_at: r.at,
            last_seen_at: r.at,
            source: DataSource::CodexSessionLog,
        });
    }
    rows
}

// ----- Claude Code ------------------------------------------------------

#[derive(Deserialize)]
struct ClaudeLine<'a> {
    #[serde(borrow)]
    timestamp: Option<Cow<'a, str>>,
    #[serde(rename = "type", borrow)]
    kind: Option<Cow<'a, str>>,
    message: Option<ClaudeMessage>,
}

#[derive(Deserialize)]
struct ClaudeMessage {
    id: Option<String>,
    usage: Option<ClaudeUsage>,
}

#[derive(Deserialize)]
struct ClaudeUsage {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
}

#[derive(Debug, Default)]
pub struct ClaudeScan {
    pub activity: Vec<DateTime<Utc>>,
    /// (message id, time, tokens) for assistant responses; de-duplicated on merge.
    pub responses: Vec<(String, DateTime<Utc>, u64)>,
    pub files: usize,
    pub bytes: u64,
}

pub fn scan_claude_file(path: &Path) -> ClaudeScan {
    let mut scan = ClaudeScan {
        files: 1,
        bytes: std::fs::metadata(path).map(|m| m.len()).unwrap_or(0),
        ..Default::default()
    };
    let Ok(f) = std::fs::File::open(path) else {
        return scan;
    };
    let mut reader = BufReader::with_capacity(256 * 1024, f);
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        if !line.contains("\"timestamp\"") {
            continue;
        }
        let Ok(l) = serde_json::from_str::<ClaudeLine<'_>>(&line) else {
            continue;
        };
        let Some(ts) = l.timestamp.as_deref().and_then(parse_ts) else {
            continue;
        };
        match l.kind.as_deref() {
            Some("user") => scan.activity.push(ts),
            Some("assistant") => {
                scan.activity.push(ts);
                if let Some(m) = l.message {
                    if let (Some(id), Some(u)) = (m.id, m.usage) {
                        let tokens = u.input_tokens.unwrap_or(0)
                            + u.output_tokens.unwrap_or(0)
                            + u.cache_creation_input_tokens.unwrap_or(0);
                        scan.responses.push((id, ts, tokens));
                    }
                }
            }
            _ => {}
        }
    }
    scan
}

/// Scan files on a few threads. `f` scans one file; `merge` folds results.
fn scan_parallel<T: Send + Default>(
    files: &[PathBuf],
    f: fn(&Path) -> T,
    merge: fn(&mut T, T),
) -> T {
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(2)
        .clamp(1, 8);
    let chunk = files.len().div_ceil(threads).max(1);
    let parts: Vec<T> = std::thread::scope(|s| {
        let handles: Vec<_> = files
            .chunks(chunk)
            .map(|c| {
                s.spawn(move || {
                    let mut acc = T::default();
                    for p in c {
                        merge(&mut acc, f(p));
                    }
                    acc
                })
            })
            .collect();
        handles.into_iter().filter_map(|h| h.join().ok()).collect()
    });
    let mut acc = T::default();
    for p in parts {
        merge(&mut acc, p);
    }
    acc
}

/// Files under `dirs` modified at or after `since` (all files if `None`).
/// Used for incremental sync: unchanged logs are never re-read.
pub fn files_modified_since(
    dirs: &[PathBuf],
    since: Option<std::time::SystemTime>,
) -> Vec<PathBuf> {
    let all = jsonl_files(dirs);
    match since {
        None => all,
        Some(t) => all
            .into_iter()
            .filter(|p| {
                std::fs::metadata(p)
                    .and_then(|m| m.modified())
                    .map(|m| m >= t)
                    .unwrap_or(true)
            })
            .collect(),
    }
}

pub fn scan_codex_files(files: &[PathBuf]) -> CodexScan {
    scan_parallel(files, scan_codex_file, |a, b| {
        a.readings.extend(b.readings);
        a.activity.extend(b.activity);
        a.files += b.files;
        a.bytes += b.bytes;
    })
}

pub fn scan_claude_files(files: &[PathBuf]) -> ClaudeScan {
    scan_parallel(files, scan_claude_file, |a, b| {
        a.activity.extend(b.activity);
        a.responses.extend(b.responses);
        a.files += b.files;
        a.bytes += b.bytes;
    })
}

pub fn scan_codex(dirs: &[PathBuf]) -> CodexScan {
    scan_parallel(&jsonl_files(dirs), scan_codex_file, |a, b| {
        a.readings.extend(b.readings);
        a.activity.extend(b.activity);
        a.files += b.files;
        a.bytes += b.bytes;
    })
}

pub fn scan_claude(dirs: &[PathBuf]) -> ClaudeScan {
    scan_parallel(&jsonl_files(dirs), scan_claude_file, |a, b| {
        a.activity.extend(b.activity);
        a.responses.extend(b.responses);
        a.files += b.files;
        a.bytes += b.bytes;
    })
}

// ----- apply ------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportSummary {
    pub codex_readings: usize,
    pub codex_rows_added: usize,
    pub codex_active_days: usize,
    pub codex_token_days: usize,
    pub claude_messages: usize,
    pub claude_active_days: usize,
    pub claude_token_days: usize,
    pub earliest: Option<DateTime<Utc>>,
    pub latest: Option<DateTime<Utc>>,
    pub files_scanned: usize,
    pub bytes_scanned: u64,
    pub notes: Vec<String>,
}

pub const SOURCE_CODEX_ACCOUNT: &str = "codex_account";
pub const SOURCE_CLAUDE_TRANSCRIPTS: &str = "claude_transcripts";

/// Write scanned history. Idempotent: activity buckets and token days
/// upsert; observation intervals are skipped where data already exists.
pub fn apply(
    db: &mut Db,
    codex: CodexScan,
    claude: ClaudeScan,
    codex_tokens: Option<Vec<(NaiveDate, u64)>>,
    tz: Tz,
    claude_tokens_from: Option<NaiveDate>,
) -> crate::db::Result<ImportSummary> {
    let mut s = ImportSummary {
        codex_readings: codex.readings.len(),
        files_scanned: codex.files + claude.files,
        bytes_scanned: codex.bytes + claude.bytes,
        ..Default::default()
    };
    let days = |v: &[DateTime<Utc>]| {
        v.iter()
            .map(|t| t.with_timezone(&tz).date_naive())
            .collect::<HashSet<_>>()
            .len()
    };
    s.codex_active_days = days(&codex.activity);
    s.claude_active_days = days(&claude.activity);
    s.claude_messages = claude.activity.len();
    let all_times = codex.activity.iter().chain(claude.activity.iter());
    s.earliest = all_times.clone().min().copied();
    s.latest = all_times.max().copied();

    // Claude tokens per local day, de-duplicated by message id (streamed
    // responses repeat the same message several times).
    let mut seen = HashSet::new();
    let mut claude_days: BTreeMap<NaiveDate, u64> = BTreeMap::new();
    for (id, at, tokens) in claude.responses {
        let day = at.with_timezone(&tz).date_naive();
        // Incremental syncs only rescan recently modified files, so only days
        // from the sync window are complete; earlier days keep their totals.
        if claude_tokens_from.is_some_and(|from| day < from) {
            continue;
        }
        if seen.insert(id) {
            *claude_days
                .entry(at.with_timezone(&tz).date_naive())
                .or_default() += tokens;
        }
    }
    let rows = readings_to_rows(codex.readings);
    db.transaction(|db| {
        for t in &codex.activity {
            db.record_activity(ProviderId::Codex, *t, ActivityKind::Observed)?;
        }
        for t in &claude.activity {
            db.record_activity(ProviderId::Claude, *t, ActivityKind::Observed)?;
        }
        for r in &rows {
            if db.insert_historical(r)? {
                s.codex_rows_added += 1;
            }
        }
        for (d, t) in &claude_days {
            db.set_daily_tokens(ProviderId::Claude, *d, SOURCE_CLAUDE_TRANSCRIPTS, *t)?;
        }
        if let Some(buckets) = &codex_tokens {
            for (d, t) in buckets {
                db.set_daily_tokens(ProviderId::Codex, *d, SOURCE_CODEX_ACCOUNT, *t)?;
            }
        }
        Ok(())
    })?;
    s.claude_token_days = claude_days.len();
    s.codex_token_days = codex_tokens.as_ref().map(Vec::len).unwrap_or(0);
    if s.claude_active_days > 0 {
        s.notes.push(
            "Claude Code doesn't save its usage percentages to disk, so only activity times and token estimates were imported for it."
                .into(),
        );
    }
    if codex_tokens.is_none() {
        s.notes.push(
            "Codex daily totals were unavailable (is Codex installed and signed in?).".into(),
        );
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CODEX_LOG: &str = r#"{"timestamp":"2026-12-15T20:00:00.000Z","type":"response_item","payload":{"type":"message","content":"SECRET CODE"}}
{"timestamp":"2026-12-15T20:01:00.000Z","type":"event_msg","payload":{"type":"token_count","info":null,"rate_limits":{"limit_id":"codex","primary":{"used_percent":10.0,"window_minutes":300,"resets_at":1797379689},"secondary":{"used_percent":1.0,"window_minutes":10080,"resets_at":1797868848},"plan_type":"plus"}}}
{"timestamp":"2026-12-15T20:05:00.000Z","type":"event_msg","payload":{"type":"token_count","rate_limits":{"limit_id":"codex","primary":{"used_percent":10.0,"window_minutes":300,"resets_at":1797379689},"secondary":null}}}
{"timestamp":"2026-12-15T20:30:00.000Z","type":"event_msg","payload":{"type":"token_count","rate_limits":{"limit_id":"codex","primary":{"used_percent":25.0,"window_minutes":300,"resets_at":1797379700}}}}
{"timestamp":"2026-12-15T20:31:00.000Z","type":"event_msg","payload":{"type":"token_count","rate_limits":{"limit_id":"premium","primary":null,"secondary":null}}}
not json at all
"#;

    const CLAUDE_LOG: &str = r#"{"type":"user","timestamp":"2026-11-02T15:00:00.000Z","message":{"role":"user","content":"secret prompt"},"cwd":"/private"}
{"type":"assistant","timestamp":"2026-11-02T15:00:05.000Z","message":{"id":"msg_1","content":[{"type":"text","text":"secret answer"}],"usage":{"input_tokens":100,"output_tokens":50,"cache_creation_input_tokens":10,"cache_read_input_tokens":9999}}}
{"type":"assistant","timestamp":"2026-11-02T15:00:06.000Z","message":{"id":"msg_1","content":[],"usage":{"input_tokens":100,"output_tokens":50,"cache_creation_input_tokens":10}}}
{"type":"summary","summary":"x","leafUuid":"y"}
{"type":"user","timestamp":"2026-11-03T09:00:00.000Z","message":{"content":[{"type":"tool_result","content":"{\"timestamp\":\"1999-01-01T00:00:00Z\"}"}]}}
"#;

    fn write(dir: &Path, rel: &str, body: &str) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }

    #[test]
    fn codex_logs_yield_readings_and_activity_only() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "sessions/2026/12/15/rollout-a.jsonl", CODEX_LOG);
        let scan = scan_codex(&[dir.path().join("sessions"), dir.path().join("missing")]);
        assert_eq!(scan.files, 1);
        assert_eq!(scan.activity.len(), 4, "every token_count is activity");
        assert_eq!(scan.readings.len(), 4, "null windows skipped");
        let rows = readings_to_rows(scan.readings);
        let primary: Vec<_> = rows
            .iter()
            .filter(|r| r.window_id == "codex.primary")
            .collect();
        assert_eq!(primary.len(), 2, "identical consecutive readings collapse");
        assert_eq!(
            primary[0].last_seen_at,
            parse_ts("2026-12-15T20:05:00Z").unwrap()
        );
        assert_eq!(primary[1].used_percent, Some(25.0));
        assert_eq!(primary[0].kind, WindowKind::ShortTerm);
        assert_eq!(
            rows.iter().filter(|r| r.kind == WindowKind::Weekly).count(),
            1
        );
    }

    #[test]
    fn claude_transcripts_yield_activity_and_deduped_tokens() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "projects/C--repo/s1.jsonl", CLAUDE_LOG);
        let scan = scan_claude(&[dir.path().join("projects")]);
        assert_eq!(scan.activity.len(), 4);
        assert!(
            scan.activity.iter().all(|t| t.timestamp() > 1_700_000_000),
            "nested timestamps inside content are ignored"
        );
        let mut db = Db::open_in_memory().unwrap();
        let s = apply(&mut db, CodexScan::default(), scan, None, Tz::UTC, None).unwrap();
        assert_eq!(s.claude_active_days, 2);
        let tokens = db.daily_tokens(NaiveDate::MIN).unwrap();
        assert_eq!(tokens.len(), 1);
        assert_eq!(
            tokens[0].tokens, 160,
            "deduped by message id, cache reads excluded"
        );
        assert!(!s.notes.is_empty());
    }

    #[test]
    fn incremental_selection_and_token_cutoff() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "projects/a/old.jsonl", CLAUDE_LOG);
        let future = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);
        assert!(files_modified_since(&[dir.path().join("projects")], Some(future)).is_empty());
        assert_eq!(
            files_modified_since(&[dir.path().join("projects")], None).len(),
            1
        );
        // Days before the cutoff keep their stored totals.
        let mut db = Db::open_in_memory().unwrap();
        db.set_daily_tokens(
            ProviderId::Claude,
            NaiveDate::from_ymd_opt(2026, 11, 2).unwrap(),
            SOURCE_CLAUDE_TRANSCRIPTS,
            999,
        )
        .unwrap();
        let scan = scan_claude_files(&files_modified_since(&[dir.path().join("projects")], None));
        apply(
            &mut db,
            CodexScan::default(),
            scan,
            None,
            Tz::UTC,
            NaiveDate::from_ymd_opt(2026, 11, 3),
        )
        .unwrap();
        let t = db.daily_tokens(NaiveDate::MIN).unwrap();
        assert_eq!(t[0].tokens, 999, "pre-cutoff day untouched");
    }

    #[test]
    fn apply_is_idempotent_and_respects_live_data() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "sessions/a.jsonl", CODEX_LOG);
        let mut db = Db::open_in_memory().unwrap();
        let tokens = vec![(NaiveDate::from_ymd_opt(2026, 12, 15).unwrap(), 1234)];
        let s1 = apply(
            &mut db,
            scan_codex(&[dir.path().to_path_buf()]),
            ClaudeScan::default(),
            Some(tokens.clone()),
            Tz::UTC,
            None,
        )
        .unwrap();
        assert_eq!(s1.codex_rows_added, 3);
        assert_eq!(s1.codex_token_days, 1);
        let counts = db.counts().unwrap();
        let s2 = apply(
            &mut db,
            scan_codex(&[dir.path().to_path_buf()]),
            ClaudeScan::default(),
            Some(tokens),
            Tz::UTC,
            None,
        )
        .unwrap();
        assert_eq!(s2.codex_rows_added, 0, "re-import adds nothing");
        assert_eq!(db.counts().unwrap(), counts);
        // Imported intervals feed the normal analytics.
        let rows = db
            .observations(
                Some(ProviderId::Codex),
                parse_ts("2026-12-15T00:00:00Z").unwrap(),
                parse_ts("2026-12-16T00:00:00Z").unwrap(),
            )
            .unwrap();
        let segs = crate::analytics::consumption_segments(&rows);
        assert!(segs.iter().any(|s| (s.delta - 15.0).abs() < 1e-9));
    }
}
