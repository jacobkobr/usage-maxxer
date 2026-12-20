//! Codex App Server client (https://developers.openai.com/codex/app-server).
//!
//! Wire format: JSON-RPC 2.0 messages without the `"jsonrpc"` field, one JSON
//! object per line over the child's stdio. After spawning `codex app-server`
//! we send `initialize`, then the `initialized` notification, and only then
//! issue requests. Usage comes from `account/rateLimits/read`, which reads
//! the account's limits without running a model. `account/rateLimits/updated`
//! notifications are merged while a connection is open.
//!
//! Lifecycle: the server is spawned on demand, kept briefly for push updates
//! and shut down when idle. On Windows the child is placed in a job object so
//! it (and any grandchildren, e.g. behind an npm `.cmd` shim) die with us.
//!
//! Never called by this module: `account/rateLimitResetCredit/consume`,
//! anything that starts a thread or turn, or anything returning tokens.

use crate::brand;
use crate::model::{DataSource, ProviderId, UsageSnapshot, UsageWindow, WindowKind};
use crate::providers::discovery::tokio_command_for;
use chrono::{DateTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{oneshot, Notify};

pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// Longest line we accept from the server; protects against runaway output.
const MAX_LINE: usize = 4 * 1024 * 1024;
const METHOD_NOT_FOUND: i64 = -32601;

#[derive(Debug, Clone, thiserror::Error, PartialEq)]
pub enum CodexError {
    #[error("Codex CLI was not found")]
    NotInstalled,
    #[error("could not start `codex app-server`: {0}")]
    Spawn(String),
    #[error("timed out waiting for {0}")]
    Timeout(String),
    #[error("the Codex app server exited unexpectedly")]
    Exited,
    #[error("malformed response from the Codex app server: {0}")]
    Protocol(String),
    #[error("Codex app server error {code}: {message}")]
    Rpc { code: i64, message: String },
    #[error("this Codex CLI version does not support `{0}`; update Codex")]
    Unsupported(String),
    #[error("Codex is not signed in with a ChatGPT account")]
    NotAuthenticated,
}

type Pending = Arc<Mutex<HashMap<i64, oneshot::Sender<Result<Value, CodexError>>>>>;

/// A JSON-RPC connection over any async byte stream pair.
pub struct RpcConnection {
    writer: tokio::sync::Mutex<Option<Box<dyn AsyncWrite + Send + Unpin>>>,
    pending: Pending,
    next_id: AtomicI64,
    notifications: Arc<Mutex<Vec<Value>>>,
    notify: Arc<Notify>,
    closed: Arc<std::sync::atomic::AtomicBool>,
    reader: tokio::task::JoinHandle<()>,
}

impl RpcConnection {
    pub fn new<R, W>(reader: R, writer: W) -> Self
    where
        R: AsyncRead + Send + Unpin + 'static,
        W: AsyncWrite + Send + Unpin + 'static,
    {
        let pending: Pending = Arc::default();
        let notifications: Arc<Mutex<Vec<Value>>> = Arc::default();
        let notify = Arc::new(Notify::new());
        let closed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let reader = tokio::spawn(read_loop(
            reader,
            pending.clone(),
            notifications.clone(),
            notify.clone(),
            closed.clone(),
        ));
        Self {
            writer: tokio::sync::Mutex::new(Some(Box::new(writer))),
            pending,
            next_id: AtomicI64::new(1),
            notifications,
            notify,
            closed,
            reader,
        }
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    async fn send(&self, msg: &Value) -> Result<(), CodexError> {
        let mut line = serde_json::to_vec(msg).map_err(|e| CodexError::Protocol(e.to_string()))?;
        line.push(b'\n');
        let mut guard = self.writer.lock().await;
        let w = guard.as_mut().ok_or(CodexError::Exited)?;
        w.write_all(&line).await.map_err(|_| CodexError::Exited)?;
        w.flush().await.map_err(|_| CodexError::Exited)
    }

    pub async fn notify_server(&self, method: &str) -> Result<(), CodexError> {
        self.send(&json!({ "method": method })).await
    }

    pub async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, CodexError> {
        if self.is_closed() {
            return Err(CodexError::Exited);
        }
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock()
            .expect("pending poisoned")
            .insert(id, tx);
        if let Err(e) = self
            .send(&json!({ "method": method, "id": id, "params": params }))
            .await
        {
            self.pending.lock().expect("pending poisoned").remove(&id);
            return Err(e);
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(res)) => res.map_err(|e| match e {
                CodexError::Rpc {
                    code: METHOD_NOT_FOUND,
                    ..
                } => CodexError::Unsupported(method.to_owned()),
                other => other,
            }),
            Ok(Err(_)) => Err(CodexError::Exited),
            Err(_) => {
                self.pending.lock().expect("pending poisoned").remove(&id);
                Err(CodexError::Timeout(method.to_owned()))
            }
        }
    }

    /// Take notifications received so far.
    pub fn drain_notifications(&self) -> Vec<Value> {
        std::mem::take(&mut *self.notifications.lock().expect("notifications poisoned"))
    }

    pub fn notified(&self) -> Arc<Notify> {
        self.notify.clone()
    }
}

impl Drop for RpcConnection {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

async fn read_loop<R: AsyncRead + Unpin>(
    reader: R,
    pending: Pending,
    notifications: Arc<Mutex<Vec<Value>>>,
    notify: Arc<Notify>,
    closed: Arc<std::sync::atomic::AtomicBool>,
) {
    let mut lines = BufReader::new(reader);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match lines.read_until(b'\n', &mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        if buf.len() > MAX_LINE {
            continue;
        }
        let Ok(msg) = serde_json::from_slice::<Value>(&buf) else {
            continue;
        };
        let id = msg.get("id").and_then(|i| {
            i.as_i64()
                .or_else(|| i.as_str().and_then(|s| s.parse().ok()))
        });
        let has_method = msg.get("method").is_some();
        match (id, has_method) {
            (Some(id), false) => {
                let tx = pending.lock().expect("pending poisoned").remove(&id);
                if let Some(tx) = tx {
                    let res = if let Some(err) = msg.get("error") {
                        Err(CodexError::Rpc {
                            code: err.get("code").and_then(Value::as_i64).unwrap_or(0),
                            message: err
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("unknown error")
                                .chars()
                                .take(300)
                                .collect(),
                        })
                    } else if let Some(r) = msg.get("result") {
                        Ok(r.clone())
                    } else {
                        Err(CodexError::Protocol(
                            "response without result or error".into(),
                        ))
                    };
                    let _ = tx.send(res);
                }
            }
            (None, true) => {
                // Keep only the notifications we act on; drop the rest.
                if msg.get("method").and_then(Value::as_str) == Some("account/rateLimits/updated") {
                    notifications
                        .lock()
                        .expect("notifications poisoned")
                        .push(msg);
                    notify.notify_waiters();
                }
            }
            // Server-initiated requests (approvals etc.) never apply to us
            // because we never start threads; ignore them.
            _ => {}
        }
    }
    closed.store(true, Ordering::SeqCst);
    for (_, tx) in pending.lock().expect("pending poisoned").drain() {
        let _ = tx.send(Err(CodexError::Exited));
    }
    notify.notify_waiters();
}

/// Plan/auth information we keep. Email and ids are intentionally dropped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountInfo {
    /// `chatgpt`, `apiKey`, `amazonBedrock`, `gcp`, or `none`.
    pub auth_type: String,
    pub plan_type: Option<String>,
}

impl AccountInfo {
    pub fn has_subscription_limits(&self) -> bool {
        self.auth_type == "chatgpt"
    }
}

pub fn parse_account(v: &Value) -> Result<AccountInfo, CodexError> {
    let obj = v
        .as_object()
        .ok_or_else(|| CodexError::Protocol("account/read result is not an object".into()))?;
    match obj.get("account") {
        None | Some(Value::Null) => Ok(AccountInfo {
            auth_type: "none".into(),
            plan_type: None,
        }),
        Some(acc) => Ok(AccountInfo {
            auth_type: acc
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned(),
            plan_type: acc
                .get("planType")
                .and_then(Value::as_str)
                .map(str::to_owned),
        }),
    }
}

/// Parsed `account/rateLimits/read` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexUsage {
    pub snapshot: UsageSnapshot,
    /// Backend permission for ordinary usage; `None` means unavailable.
    pub ordinary_usage_allowed: Option<bool>,
    pub rate_limit_reached: Option<String>,
}

fn ts(v: Option<&Value>) -> Option<DateTime<Utc>> {
    let n = v?.as_f64()?;
    if !n.is_finite() || n <= 0.0 {
        return None;
    }
    // Defensive: accept milliseconds if a future version switches units.
    let secs = if n > 1e11 { n / 1000.0 } else { n };
    Utc.timestamp_opt(secs as i64, 0).single()
}

fn parse_window(
    limit_id: &str,
    slot: &str,
    v: &Value,
    observed_at: DateTime<Utc>,
    source: DataSource,
) -> Option<UsageWindow> {
    let o = v.as_object()?;
    let used = o
        .get("usedPercent")
        .and_then(Value::as_f64)
        .filter(|u| u.is_finite())?;
    let dur = o
        .get("windowDurationMins")
        .and_then(Value::as_i64)
        .filter(|d| *d > 0);
    Some(UsageWindow {
        provider: ProviderId::Codex,
        window_id: format!("{limit_id}.{slot}"),
        kind: WindowKind::from_duration_minutes(dur),
        duration_minutes: dur,
        used_percent: Some(used),
        reset_at: ts(o.get("resetsAt")),
        observed_at,
        source,
    })
}

fn parse_bucket(
    bucket: &Value,
    fallback_id: &str,
    observed_at: DateTime<Utc>,
    source: DataSource,
) -> Vec<UsageWindow> {
    let id = bucket
        .get("limitId")
        .and_then(Value::as_str)
        .unwrap_or(fallback_id);
    let id: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        .take(40)
        .collect();
    let mut out = Vec::new();
    for slot in ["primary", "secondary"] {
        if let Some(w) = bucket
            .get(slot)
            .and_then(|w| parse_window(&id, slot, w, observed_at, source))
        {
            out.push(w);
        }
    }
    out
}

pub fn parse_rate_limits(v: &Value, observed_at: DateTime<Utc>) -> Result<CodexUsage, CodexError> {
    let obj = v
        .as_object()
        .ok_or_else(|| CodexError::Protocol("rate limits result is not an object".into()))?;
    let mut windows = Vec::new();
    let mut plan = None;
    let mut reached = None;
    let by_id = obj
        .get("rateLimitsByLimitId")
        .and_then(Value::as_object)
        .filter(|m| !m.is_empty());
    let buckets: Vec<(&str, &Value)> = match by_id {
        Some(m) => m.iter().map(|(k, v)| (k.as_str(), v)).collect(),
        None => match obj.get("rateLimits") {
            Some(v) if v.is_object() => vec![("codex", v)],
            _ => return Err(CodexError::Protocol("missing rateLimits".into())),
        },
    };
    for (id, bucket) in buckets {
        windows.extend(parse_bucket(
            bucket,
            id,
            observed_at,
            DataSource::CodexAppServer,
        ));
        if plan.is_none() {
            plan = bucket
                .get("planType")
                .and_then(Value::as_str)
                .map(str::to_owned);
        }
        if reached.is_none() {
            reached = bucket
                .get("rateLimitReachedType")
                .and_then(Value::as_str)
                .map(str::to_owned);
        }
    }
    windows.sort_by(|a, b| a.window_id.cmp(&b.window_id));
    Ok(CodexUsage {
        snapshot: UsageSnapshot {
            provider: ProviderId::Codex,
            observed_at,
            windows,
            plan,
        },
        ordinary_usage_allowed: obj.get("ordinaryUsageAllowed").and_then(Value::as_bool),
        rate_limit_reached: reached,
    })
}

/// Merge a sparse `account/rateLimits/updated` notification into the latest
/// snapshot. Windows present in the update replace their counterparts;
/// absent or null values leave previous observations untouched.
pub fn merge_update(
    prev: &UsageSnapshot,
    notification: &Value,
    observed_at: DateTime<Utc>,
) -> UsageSnapshot {
    let mut next = prev.clone();
    let Some(rl) = notification.get("params").and_then(|p| p.get("rateLimits")) else {
        return next;
    };
    let updates = parse_bucket(rl, "codex", observed_at, DataSource::CodexNotification);
    for u in updates {
        match next.windows.iter_mut().find(|w| w.window_id == u.window_id) {
            Some(w) => {
                let duration = u.duration_minutes.or(w.duration_minutes);
                let reset = u.reset_at.or(w.reset_at);
                *w = UsageWindow {
                    duration_minutes: duration,
                    reset_at: reset,
                    kind: WindowKind::from_duration_minutes(duration),
                    ..u
                };
            }
            None => next.windows.push(u),
        }
    }
    if let Some(p) = rl.get("planType").and_then(Value::as_str) {
        next.plan = Some(p.to_owned());
    }
    next.observed_at = observed_at;
    next
}

/// A running `codex app-server` child plus its connection.
pub struct AppServer {
    child: tokio::process::Child,
    pub conn: RpcConnection,
}

impl AppServer {
    pub async fn spawn(exe: &Path, timeout: Duration) -> Result<Self, CodexError> {
        let mut cmd = tokio_command_for(exe);
        cmd.arg("app-server")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        let mut child = cmd.spawn().map_err(|e| CodexError::Spawn(e.to_string()))?;
        crate::process::adopt_child(&child);
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| CodexError::Spawn("no stdin".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| CodexError::Spawn("no stdout".into()))?;
        let conn = RpcConnection::new(stdout, stdin);
        let server = Self { child, conn };
        initialize(&server.conn, timeout).await?;
        Ok(server)
    }

    pub fn is_alive(&mut self) -> bool {
        !self.conn.is_closed() && matches!(self.child.try_wait(), Ok(None))
    }

    /// Close stdin, give the server a moment to exit, then kill it.
    pub async fn shutdown(mut self) {
        // Dropping stdin closes the pipe; app-server exits on EOF.
        if let Some(mut w) = self.conn.writer.lock().await.take() {
            let _ = w.shutdown().await;
        }
        if tokio::time::timeout(Duration::from_secs(2), self.child.wait())
            .await
            .is_err()
        {
            let _ = self.child.kill().await;
        }
    }

    pub fn pid(&self) -> Option<u32> {
        self.child.id()
    }
}

pub async fn initialize(conn: &RpcConnection, timeout: Duration) -> Result<Value, CodexError> {
    let res = conn
        .request(
            "initialize",
            json!({
                "clientInfo": {
                    "name": brand::CODEX_CLIENT_NAME,
                    "title": brand::APP_NAME,
                    "version": brand::VERSION
                },
                "capabilities": {
                    "experimentalApi": false,
                    "requestAttestation": false,
                    // Suppress chatter we never use.
                    "optOutNotificationMethods": [
                        "skills/changed", "remoteControl/status/changed", "configWarning"
                    ]
                }
            }),
            timeout,
        )
        .await
        .map_err(|e| match e {
            CodexError::Timeout(_) => CodexError::Timeout("Codex app server initialization".into()),
            other => other,
        })?;
    conn.notify_server("initialized").await?;
    Ok(res)
}

pub async fn read_account(conn: &RpcConnection) -> Result<AccountInfo, CodexError> {
    let v = conn
        .request(
            "account/read",
            json!({ "refreshToken": false }),
            DEFAULT_REQUEST_TIMEOUT,
        )
        .await?;
    parse_account(&v)
}

pub async fn read_rate_limits(
    conn: &RpcConnection,
    now: DateTime<Utc>,
) -> Result<CodexUsage, CodexError> {
    let v = conn
        .request(
            "account/rateLimits/read",
            json!({ "excludeResetCreditDetails": true }),
            DEFAULT_REQUEST_TIMEOUT,
        )
        .await?;
    parse_rate_limits(&v, now)
}

/// Daily token totals from `account/usage/read` (account-wide, provider-reported).
pub fn parse_token_usage(v: &Value) -> Result<Vec<(chrono::NaiveDate, u64)>, CodexError> {
    let obj = v
        .as_object()
        .ok_or_else(|| CodexError::Protocol("usage result is not an object".into()))?;
    let Some(buckets) = obj.get("dailyUsageBuckets").and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    let mut out: Vec<_> = buckets
        .iter()
        .filter_map(|b| {
            let date = b.get("startDate")?.as_str()?.get(..10)?.parse().ok()?;
            let tokens = b
                .get("tokens")
                .and_then(|t| t.as_u64().or_else(|| t.as_str()?.parse().ok()))?;
            Some((date, tokens))
        })
        .collect();
    out.sort();
    Ok(out)
}

pub async fn read_token_usage(
    conn: &RpcConnection,
) -> Result<Vec<(chrono::NaiveDate, u64)>, CodexError> {
    let v = conn
        .request("account/usage/read", json!({}), DEFAULT_REQUEST_TIMEOUT)
        .await?;
    parse_token_usage(&v)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shape captured from codex-cli 0.179.0 (identifiers removed).
    fn sample() -> Value {
        json!({
            "ordinaryUsageAllowed": true,
            "rateLimits": {
                "limitId": "codex", "limitName": null, "normalModelSlug": null,
                "primary": { "usedPercent": 64, "windowDurationMins": 300, "resetsAt": 1797754800 },
                "secondary": { "usedPercent": 10, "windowDurationMins": 10080, "resetsAt": 1798341600 },
                "credits": { "hasCredits": false, "unlimited": false, "balance": "0" },
                "individualLimit": null, "spendControlReached": false, "planType": "plus",
                "rateLimitReachedType": null
            },
            "rateLimitsByLimitId": {
                "codex": {
                    "limitId": "codex",
                    "primary": { "usedPercent": 64, "windowDurationMins": 300, "resetsAt": 1797754800 },
                    "secondary": { "usedPercent": 10, "windowDurationMins": 10080, "resetsAt": 1798341600 },
                    "planType": "plus", "rateLimitReachedType": null
                }
            },
            "rateLimitResetCredits": { "availableCount": 1, "credits": null },
            "accountId": "redacted",
            "rateLimitUpsell": null
        })
    }

    fn now() -> DateTime<Utc> {
        Utc.timestamp_opt(1797740623, 0).unwrap()
    }

    #[test]
    fn parses_real_shape() {
        let u = parse_rate_limits(&sample(), now()).unwrap();
        assert_eq!(u.ordinary_usage_allowed, Some(true));
        assert_eq!(u.snapshot.plan.as_deref(), Some("plus"));
        assert_eq!(u.snapshot.windows.len(), 2);
        let p = &u.snapshot.windows[0];
        assert_eq!(p.window_id, "codex.primary");
        assert_eq!(p.kind, WindowKind::ShortTerm);
        assert_eq!(p.used_percent, Some(64.0));
        assert_eq!(p.reset_at.unwrap().timestamp(), 1797754800);
        assert_eq!(u.snapshot.windows[1].kind, WindowKind::Weekly);
        let json = serde_json::to_string(&u).unwrap();
        assert!(
            !json.contains("redacted"),
            "account id must not be retained"
        );
    }

    #[test]
    fn falls_back_to_single_bucket_and_handles_null_windows() {
        let v = json!({
            "rateLimits": { "primary": null, "secondary": { "usedPercent": 5, "windowDurationMins": 10080, "resetsAt": null } },
            "rateLimitsByLimitId": null
        });
        let u = parse_rate_limits(&v, now()).unwrap();
        assert_eq!(u.snapshot.windows.len(), 1, "weekly-only plan");
        assert_eq!(u.snapshot.windows[0].reset_at, None);
        assert_eq!(u.ordinary_usage_allowed, None);
    }

    #[test]
    fn multiple_limit_buckets() {
        let v = json!({
            "rateLimits": {},
            "rateLimitsByLimitId": {
                "codex": { "limitId": "codex", "primary": { "usedPercent": 1, "windowDurationMins": 300, "resetsAt": 1797754800 } },
                "codex_other": { "limitId": "codex_other", "primary": { "usedPercent": 50, "windowDurationMins": 300, "resetsAt": 1797754800 } }
            }
        });
        let u = parse_rate_limits(&v, now()).unwrap();
        let ids: Vec<_> = u
            .snapshot
            .windows
            .iter()
            .map(|w| w.window_id.as_str())
            .collect();
        assert_eq!(ids, vec!["codex.primary", "codex_other.primary"]);
    }

    #[test]
    fn malformed_results() {
        assert!(parse_rate_limits(&json!("nope"), now()).is_err());
        assert!(parse_rate_limits(&json!({}), now()).is_err());
        let u = parse_rate_limits(
            &json!({"rateLimits": {"primary": {"usedPercent": "x"}}}),
            now(),
        )
        .unwrap();
        assert!(u.snapshot.windows.is_empty());
    }

    #[test]
    fn sparse_update_merges_without_clearing() {
        let base = parse_rate_limits(&sample(), now()).unwrap().snapshot;
        let n = json!({ "method": "account/rateLimits/updated", "params": { "rateLimits": {
            "limitId": "codex", "primary": { "usedPercent": 70, "windowDurationMins": null, "resetsAt": null },
            "secondary": null
        }}});
        let later = now() + chrono::Duration::minutes(3);
        let merged = merge_update(&base, &n, later);
        let p = merged
            .windows
            .iter()
            .find(|w| w.window_id == "codex.primary")
            .unwrap();
        assert_eq!(p.used_percent, Some(70.0));
        assert_eq!(
            p.duration_minutes,
            Some(300),
            "null duration keeps previous value"
        );
        assert_eq!(p.reset_at.unwrap().timestamp(), 1797754800);
        assert_eq!(p.source, DataSource::CodexNotification);
        let s = merged
            .windows
            .iter()
            .find(|w| w.window_id == "codex.secondary")
            .unwrap();
        assert_eq!(s.used_percent, Some(10.0), "absent window untouched");
    }

    #[test]
    fn account_parsing_drops_email() {
        let a = parse_account(&json!({"account": {"type": "chatgpt", "email": "x@y.z", "planType": "pro"}, "requiresOpenaiAuth": true})).unwrap();
        assert_eq!(
            a,
            AccountInfo {
                auth_type: "chatgpt".into(),
                plan_type: Some("pro".into())
            }
        );
        assert!(a.has_subscription_limits());
        let none = parse_account(&json!({"account": null, "requiresOpenaiAuth": true})).unwrap();
        assert_eq!(none.auth_type, "none");
        assert!(!parse_account(&json!({"account": {"type": "apiKey"}}))
            .unwrap()
            .has_subscription_limits());
    }

    #[test]
    fn token_usage_parsing() {
        let v = json!({"summary": {"lifetimeTokens": 5}, "dailyUsageBuckets": [
            {"startDate": "2026-12-19", "tokens": 1568567},
            {"startDate": "2026-12-14", "tokens": "1203657"},
            {"startDate": "bad", "tokens": 1}
        ]});
        let b = parse_token_usage(&v).unwrap();
        assert_eq!(b.len(), 2);
        assert_eq!(b[0].0.to_string(), "2026-12-14");
        assert_eq!(b[1].1, 1568567);
        assert!(parse_token_usage(&json!({"dailyUsageBuckets": null}))
            .unwrap()
            .is_empty());
    }

    #[test]
    fn millisecond_timestamps_are_tolerated() {
        assert_eq!(
            ts(Some(&json!(1797754800000_i64))).unwrap().timestamp(),
            1797754800
        );
        assert_eq!(ts(Some(&json!(0))), None);
    }
}
