//! Integration tests against a mock `codex app-server` process (built from
//! `tests/support/mock_codex.rs`). No real Codex usage is involved.

use chrono::{TimeZone, Utc};
use std::path::PathBuf;
use std::sync::Mutex;
use umcore::providers::codex::{self, AppServer, CodexError};
use umcore::providers::codex_monitor::CodexMonitor;

// Tests mutate MOCK_CODEX_MODE; run them one at a time.
static ENV_LOCK: Mutex<()> = Mutex::new(());

fn mock_exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_mock-codex"))
}

fn now() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 6, 1, 12, 0, 0).unwrap()
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn with_mode<T>(mode: &str, f: impl FnOnce() -> T) -> T {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    std::env::set_var("MOCK_CODEX_MODE", mode);
    f()
}

#[test]
fn handshake_account_and_rate_limits() {
    with_mode("normal", || {
        runtime().block_on(async {
            let server = AppServer::spawn(&mock_exe(), std::time::Duration::from_secs(10))
                .await
                .unwrap();
            let acc = codex::read_account(&server.conn).await.unwrap();
            assert_eq!(acc.plan_type.as_deref(), Some("plus"));
            let usage = codex::read_rate_limits(&server.conn, now()).await.unwrap();
            assert_eq!(usage.snapshot.windows.len(), 2);
            assert_eq!(usage.snapshot.windows[0].used_percent, Some(42.0));
            server.shutdown().await;
        })
    });
}

#[test]
fn initialize_timeout() {
    with_mode("hang", || {
        runtime().block_on(async {
            let err = AppServer::spawn(&mock_exe(), std::time::Duration::from_millis(500))
                .await
                .err()
                .unwrap();
            assert!(matches!(err, CodexError::Timeout(_)), "{err:?}");
        })
    });
}

#[test]
fn unexpected_exit_is_reported_and_process_is_gone() {
    with_mode("crash", || {
        runtime().block_on(async {
            let mut server = AppServer::spawn(&mock_exe(), std::time::Duration::from_secs(10))
                .await
                .unwrap();
            let err = codex::read_rate_limits(&server.conn, now())
                .await
                .unwrap_err();
            assert_eq!(err, CodexError::Exited);
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            assert!(!server.is_alive());
        })
    });
}

#[test]
fn malformed_and_unsupported_responses() {
    with_mode("malformed", || {
        runtime().block_on(async {
            let server = AppServer::spawn(&mock_exe(), std::time::Duration::from_secs(10))
                .await
                .unwrap();
            let err = codex::read_rate_limits(&server.conn, now())
                .await
                .unwrap_err();
            assert!(matches!(err, CodexError::Protocol(_)), "{err:?}");
            server.shutdown().await;
        })
    });
    with_mode("old", || {
        runtime().block_on(async {
            let server = AppServer::spawn(&mock_exe(), std::time::Duration::from_secs(10))
                .await
                .unwrap();
            let err = codex::read_rate_limits(&server.conn, now())
                .await
                .unwrap_err();
            assert_eq!(
                err,
                CodexError::Unsupported("account/rateLimits/read".into())
            );
            server.shutdown().await;
        })
    });
}

#[test]
fn monitor_reports_missing_auth() {
    for mode in ["no_auth", "api_key"] {
        with_mode(mode, || {
            runtime().block_on(async {
                let mut m = CodexMonitor::new(Some(mock_exe()));
                assert_eq!(
                    m.poll(now(), true).await.unwrap_err(),
                    CodexError::NotAuthenticated
                );
                m.shutdown().await;
            })
        });
    }
}

#[test]
fn monitor_merges_notifications_and_shuts_down_when_idle() {
    with_mode("notify", || {
        runtime().block_on(async {
            let mut m = CodexMonitor::new(Some(mock_exe()));
            let u = m.poll(now(), false).await.unwrap();
            assert_eq!(u.snapshot.windows[0].used_percent, Some(42.0));
            assert!(m.is_running());
            // The notification was sent before the response; it is merged on top.
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            let merged = m.take_updates(now()).expect("update");
            let p = merged
                .windows
                .iter()
                .find(|w| w.window_id == "codex.primary")
                .unwrap();
            assert_eq!(p.used_percent, Some(55.0));
            assert_eq!(p.duration_minutes, Some(300));
            m.idle_check(now() + chrono::Duration::minutes(1)).await;
            assert!(m.is_running(), "still within keepalive");
            m.idle_check(now() + chrono::Duration::minutes(10)).await;
            assert!(!m.is_running(), "shut down after keepalive");
            // Respawns on demand.
            assert!(m
                .poll(now() + chrono::Duration::minutes(11), false)
                .await
                .is_ok());
            m.shutdown().await;
        })
    });
}

#[test]
fn reads_daily_token_history() {
    with_mode("normal", || {
        runtime().block_on(async {
            let mut m = CodexMonitor::new(Some(mock_exe()));
            let days = m.read_token_usage(now()).await.unwrap();
            assert_eq!(days.len(), 2);
            assert_eq!(days[1].1, 2000);
            m.shutdown().await;
        })
    });
}
