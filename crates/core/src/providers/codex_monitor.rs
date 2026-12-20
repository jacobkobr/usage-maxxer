//! Lifecycle management for the Codex App Server connection: spawn on
//! demand, keep alive briefly to receive push updates, shut down when idle,
//! and back off exponentially after failures.

use crate::model::UsageSnapshot;
use crate::providers::codex::{self, AccountInfo, AppServer, CodexError, CodexUsage};
use chrono::{DateTime, Duration, Utc};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::Notify;

#[derive(Debug, Clone, Default)]
pub struct Backoff {
    failures: u32,
    until: Option<DateTime<Utc>>,
}

impl Backoff {
    pub const BASE: Duration = Duration::seconds(30);
    pub const MAX: Duration = Duration::minutes(30);

    pub fn fail(&mut self, now: DateTime<Utc>) -> Duration {
        self.failures = self.failures.saturating_add(1);
        let factor = 1i32 << (self.failures - 1).min(10);
        let delay = (Self::BASE * factor).min(Self::MAX);
        self.until = Some(now + delay);
        delay
    }

    pub fn reset(&mut self) {
        self.failures = 0;
        self.until = None;
    }

    pub fn blocked_until(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        self.until.filter(|u| *u > now)
    }

    pub fn failures(&self) -> u32 {
        self.failures
    }
}

pub struct CodexMonitor {
    exe: Option<PathBuf>,
    server: Option<AppServer>,
    last_activity: Option<DateTime<Utc>>,
    pub keepalive: Duration,
    backoff: Backoff,
    account: Option<AccountInfo>,
    last_usage: Option<CodexUsage>,
    last_error: Option<CodexError>,
}

impl CodexMonitor {
    pub fn new(exe: Option<PathBuf>) -> Self {
        Self {
            exe,
            server: None,
            last_activity: None,
            keepalive: Duration::minutes(3),
            backoff: Backoff::default(),
            account: None,
            last_usage: None,
            last_error: None,
        }
    }

    pub fn set_executable(&mut self, exe: Option<PathBuf>) {
        if self.exe != exe {
            self.exe = exe;
            self.backoff.reset();
            self.account = None;
        }
    }

    pub fn account(&self) -> Option<&AccountInfo> {
        self.account.as_ref()
    }

    pub fn last_error(&self) -> Option<&CodexError> {
        self.last_error.as_ref()
    }

    pub fn backoff(&self) -> &Backoff {
        &self.backoff
    }

    pub fn is_running(&mut self) -> bool {
        self.server.as_mut().is_some_and(AppServer::is_alive)
    }

    pub fn notify_handle(&self) -> Option<Arc<Notify>> {
        self.server.as_ref().map(|s| s.conn.notified())
    }

    /// Read current limits, spawning the server if needed. `force` ignores
    /// the backoff (user-initiated refresh).
    pub async fn poll(
        &mut self,
        now: DateTime<Utc>,
        force: bool,
    ) -> Result<CodexUsage, CodexError> {
        if !force {
            if let Some(_until) = self.backoff.blocked_until(now) {
                return Err(self
                    .last_error
                    .clone()
                    .unwrap_or(CodexError::Timeout("retry backoff".into())));
            }
        }
        let result = self.poll_inner(now).await;
        match &result {
            Ok(u) => {
                self.backoff.reset();
                self.last_error = None;
                self.last_usage = Some(u.clone());
            }
            Err(e) => {
                self.last_error = Some(e.clone());
                // Auth problems are not transient failures of the process,
                // but there is still no point re-asking every minute.
                self.backoff.fail(now);
                if matches!(
                    e,
                    CodexError::Exited | CodexError::Timeout(_) | CodexError::Protocol(_)
                ) {
                    self.drop_server().await;
                }
            }
        }
        result
    }

    async fn ensure_server(&mut self) -> Result<(), CodexError> {
        let exe = self.exe.clone().ok_or(CodexError::NotInstalled)?;
        if !self.is_running() {
            self.drop_server().await;
            self.server = Some(AppServer::spawn(&exe, codex::DEFAULT_REQUEST_TIMEOUT).await?);
            self.account = None;
        }
        Ok(())
    }

    /// Account-wide daily token totals (provider-reported history).
    pub async fn read_token_usage(
        &mut self,
        now: DateTime<Utc>,
    ) -> Result<Vec<(chrono::NaiveDate, u64)>, CodexError> {
        self.ensure_server().await?;
        self.last_activity = Some(now);
        let server = self.server.as_ref().expect("server present");
        codex::read_token_usage(&server.conn).await
    }

    async fn poll_inner(&mut self, now: DateTime<Utc>) -> Result<CodexUsage, CodexError> {
        self.ensure_server().await?;
        let server = self.server.as_ref().expect("server present");
        self.last_activity = Some(now);
        if self.account.is_none() {
            self.account = Some(codex::read_account(&server.conn).await?);
        }
        if !self
            .account
            .as_ref()
            .is_some_and(AccountInfo::has_subscription_limits)
        {
            return Err(CodexError::NotAuthenticated);
        }
        codex::read_rate_limits(&server.conn, now).await
    }

    /// Merge any push updates received since the last call.
    pub fn take_updates(&mut self, now: DateTime<Utc>) -> Option<UsageSnapshot> {
        let notes = self.server.as_ref()?.conn.drain_notifications();
        if notes.is_empty() {
            return None;
        }
        let base = self.last_usage.as_ref()?.snapshot.clone();
        let merged = notes
            .iter()
            .fold(base, |acc, n| codex::merge_update(&acc, n, now));
        if let Some(u) = self.last_usage.as_mut() {
            u.snapshot = merged.clone();
        }
        Some(merged)
    }

    /// Shut the server down once it has been idle for `keepalive`.
    pub async fn idle_check(&mut self, now: DateTime<Utc>) {
        let idle = self
            .last_activity
            .map(|t| now - t >= self.keepalive)
            .unwrap_or(true);
        if self.server.is_some() && (idle || !self.is_running()) {
            self.drop_server().await;
        }
    }

    pub async fn shutdown(&mut self) {
        self.drop_server().await;
    }

    async fn drop_server(&mut self) {
        if let Some(s) = self.server.take() {
            s.shutdown().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn backoff_grows_and_caps() {
        let t = Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap();
        let mut b = Backoff::default();
        assert_eq!(b.fail(t), Duration::seconds(30));
        assert_eq!(b.fail(t), Duration::seconds(60));
        assert_eq!(b.fail(t), Duration::seconds(120));
        for _ in 0..20 {
            b.fail(t);
        }
        assert_eq!(b.fail(t), Duration::minutes(30));
        assert!(b.blocked_until(t + Duration::minutes(29)).is_some());
        assert!(b.blocked_until(t + Duration::minutes(31)).is_none());
        b.reset();
        assert_eq!(b.failures(), 0);
        assert!(b.blocked_until(t).is_none());
    }

    #[tokio::test]
    async fn missing_executable_is_not_installed() {
        let mut m = CodexMonitor::new(None);
        let t = Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap();
        assert_eq!(
            m.poll(t, false).await.unwrap_err(),
            CodexError::NotInstalled
        );
        // Backed off: an unforced poll returns the cached error immediately.
        assert_eq!(
            m.poll(t + Duration::seconds(1), false).await.unwrap_err(),
            CodexError::NotInstalled
        );
    }
}
