//! Provider-agnostic data model.
//!
//! Invariant: missing data stays missing. `used_percent: None` means
//! "unknown", never 0%, and remaining percentages are only derived from a
//! known used percentage of a window that has not yet reset.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum ProviderId {
    Claude,
    Codex,
}

impl ProviderId {
    pub const ALL: [ProviderId; 2] = [ProviderId::Claude, ProviderId::Codex];

    pub fn as_str(self) -> &'static str {
        match self {
            ProviderId::Claude => "claude",
            ProviderId::Codex => "codex",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            ProviderId::Claude => "Claude Code",
            ProviderId::Codex => "Codex",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "claude" => Some(ProviderId::Claude),
            "codex" => Some(ProviderId::Codex),
            _ => None,
        }
    }
}

impl fmt::Display for ProviderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Coarse classification of a window by its duration, used for presentation
/// and for choosing which window drives scheduling. Classification is by
/// duration, not by provider-specific name, so new windows slot in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowKind {
    /// Rolling windows of up to a day (e.g. five hours).
    ShortTerm,
    /// Windows of several days (e.g. seven days).
    Weekly,
    /// Anything else, or duration unknown.
    Other,
}

impl WindowKind {
    pub fn from_duration_minutes(mins: Option<i64>) -> Self {
        match mins {
            Some(m) if m > 0 && m <= 24 * 60 => WindowKind::ShortTerm,
            Some(m) if m > 24 * 60 && m <= 31 * 24 * 60 => WindowKind::Weekly,
            _ => WindowKind::Other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataSource {
    /// Passively observed from Claude Code's documented status line input.
    ClaudeStatusLine,
    /// Read from the Codex App Server `account/rateLimits/read` method.
    CodexAppServer,
    /// Pushed by the Codex App Server `account/rateLimits/updated` notification.
    CodexNotification,
    /// Synthetic data from simulation mode.
    Simulation,
    /// Imported from Codex's local session logs (`~/.codex/sessions`).
    CodexSessionLog,
}

impl DataSource {
    pub fn as_str(self) -> &'static str {
        match self {
            DataSource::ClaudeStatusLine => "claude_status_line",
            DataSource::CodexAppServer => "codex_app_server",
            DataSource::CodexNotification => "codex_notification",
            DataSource::Simulation => "simulation",
            DataSource::CodexSessionLog => "codex_session_log",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "claude_status_line" => DataSource::ClaudeStatusLine,
            "codex_app_server" => DataSource::CodexAppServer,
            "codex_notification" => DataSource::CodexNotification,
            "simulation" => DataSource::Simulation,
            "codex_session_log" => DataSource::CodexSessionLog,
            _ => return None,
        })
    }
}

/// One provider-reported usage window as observed at a moment in time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageWindow {
    pub provider: ProviderId,
    /// Stable identifier, e.g. `five_hour`, `seven_day`, `codex.primary`.
    pub window_id: String,
    pub kind: WindowKind,
    pub duration_minutes: Option<i64>,
    /// Percentage used, 0..=100 (providers may report slightly above 100).
    pub used_percent: Option<f64>,
    pub reset_at: Option<DateTime<Utc>>,
    pub observed_at: DateTime<Utc>,
    pub source: DataSource,
}

impl UsageWindow {
    pub fn duration(&self) -> Option<Duration> {
        self.duration_minutes.map(Duration::minutes)
    }

    /// Estimated window start (reset minus duration) when both are known.
    pub fn started_at(&self) -> Option<DateTime<Utc>> {
        Some(self.reset_at? - self.duration()?)
    }
}

/// Whether a window is usable right now, derived from the last observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowState {
    /// Observed and its reset is in the future.
    Active,
    /// Observed but its reset time has passed. A new window begins with the
    /// next qualifying activity; current usage is unknown until observed.
    Reset,
    /// The provider has reported usage but no reset time for this window.
    NoReset,
    /// The previous window reset, and a *later* report from the provider no
    /// longer included it. Providers drop a window after its reset and only
    /// report a new one after the next request (documented for Claude Code),
    /// so no window is running: the full allowance is available.
    NotStarted,
    /// Never observed.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Freshness {
    Live,
    Recent,
    Stale,
    Unknown,
}

/// Freshness thresholds. Observations older than `recent` are stale.
#[derive(Debug, Clone, Copy)]
pub struct FreshnessPolicy {
    pub live: Duration,
    pub recent: Duration,
}

impl Default for FreshnessPolicy {
    fn default() -> Self {
        Self {
            live: Duration::minutes(10),
            recent: Duration::minutes(60),
        }
    }
}

impl FreshnessPolicy {
    pub fn classify(&self, observed_at: DateTime<Utc>, now: DateTime<Utc>) -> Freshness {
        let age = now - observed_at;
        if age < Duration::zero() {
            // Clock skew: treat future observations as live rather than fail.
            Freshness::Live
        } else if age <= self.live {
            Freshness::Live
        } else if age <= self.recent {
            Freshness::Recent
        } else {
            Freshness::Stale
        }
    }
}

/// A window evaluated against "now": what the UI and planners consume.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowView {
    #[serde(flatten)]
    pub window: UsageWindow,
    pub state: WindowState,
    pub freshness: Freshness,
    /// `None` when unknown (never derived from missing data).
    pub remaining_percent: Option<f64>,
    /// Used percentage that is still meaningful now (None after reset).
    pub current_used_percent: Option<f64>,
    pub age_seconds: i64,
}

pub fn clamp_percent(p: f64) -> f64 {
    if p.is_nan() {
        0.0
    } else {
        p.clamp(0.0, 100.0)
    }
}

pub fn evaluate_window(
    w: &UsageWindow,
    now: DateTime<Utc>,
    policy: &FreshnessPolicy,
) -> WindowView {
    let state = match w.reset_at {
        Some(r) if r <= now => WindowState::Reset,
        Some(_) => WindowState::Active,
        None if w.used_percent.is_some() => WindowState::NoReset,
        None => WindowState::Unknown,
    };
    let current_used = match state {
        WindowState::Active | WindowState::NoReset => w.used_percent.filter(|p| p.is_finite()),
        WindowState::NotStarted => Some(0.0),
        WindowState::Reset | WindowState::Unknown => None,
    };
    WindowView {
        window: w.clone(),
        state,
        freshness: policy.classify(w.observed_at, now),
        remaining_percent: current_used.map(|u| 100.0 - clamp_percent(u)),
        current_used_percent: current_used,
        age_seconds: (now - w.observed_at).num_seconds().max(0),
    }
}

/// Connection status of a provider integration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state", content = "detail")]
pub enum ConnectionState {
    /// CLI not found on this machine.
    NotInstalled,
    /// CLI found, integration not set up (e.g. status line helper not installed).
    NotConfigured,
    /// CLI found but signed out / using an auth mode without subscription limits.
    NotAuthenticated,
    /// Waiting for the first observation.
    Waiting,
    Connected,
    /// The plan does not expose usage windows through supported interfaces.
    Unsupported(String),
    Error(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Support {
    Supported,
    Unsupported,
    /// Depends on plan or version; determined at runtime.
    Conditional,
}

/// What a provider integration can do, so the core never assumes parity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    /// Usage can be read on demand without consuming inference.
    pub on_demand_usage: Support,
    /// Usage arrives passively while the user works (e.g. status line).
    pub passive_usage: Support,
    /// Provider can push usage updates over a live connection.
    pub push_updates: Support,
    pub short_term_window: Support,
    pub weekly_window: Support,
    /// A documented headless mode exists for running user-approved tasks.
    pub headless_tasks: Support,
    /// Needs an active CLI session for fresh data.
    pub requires_active_session: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderStatus {
    pub provider: ProviderId,
    pub display_name: String,
    pub installed: bool,
    pub executable: Option<String>,
    pub version: Option<String>,
    pub connection: ConnectionState,
    pub plan: Option<String>,
    pub capabilities: Capabilities,
    pub last_observation_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub simulated: bool,
}

/// A batch of windows reported together by one provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSnapshot {
    pub provider: ProviderId,
    pub observed_at: DateTime<Utc>,
    pub windows: Vec<UsageWindow>,
    pub plan: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn w(used: Option<f64>, reset_in_min: Option<i64>, now: DateTime<Utc>) -> UsageWindow {
        UsageWindow {
            provider: ProviderId::Claude,
            window_id: "five_hour".into(),
            kind: WindowKind::ShortTerm,
            duration_minutes: Some(300),
            used_percent: used,
            reset_at: reset_in_min.map(|m| now + Duration::minutes(m)),
            observed_at: now,
            source: DataSource::ClaudeStatusLine,
        }
    }

    #[test]
    fn missing_usage_is_unknown_not_zero() {
        let now = Utc.with_ymd_and_hms(2026, 3, 1, 12, 0, 0).unwrap();
        let v = evaluate_window(&w(None, None, now), now, &FreshnessPolicy::default());
        assert_eq!(v.state, WindowState::Unknown);
        assert_eq!(v.remaining_percent, None);
        assert_eq!(v.current_used_percent, None);
    }

    #[test]
    fn remaining_is_complement_of_used() {
        let now = Utc.with_ymd_and_hms(2026, 3, 1, 12, 0, 0).unwrap();
        let v = evaluate_window(
            &w(Some(23.5), Some(60), now),
            now,
            &FreshnessPolicy::default(),
        );
        assert_eq!(v.state, WindowState::Active);
        assert!((v.remaining_percent.unwrap() - 76.5).abs() < 1e-9);
    }

    #[test]
    fn over_100_percent_clamps_remaining_to_zero() {
        let now = Utc.with_ymd_and_hms(2026, 3, 1, 12, 0, 0).unwrap();
        let v = evaluate_window(
            &w(Some(104.0), Some(60), now),
            now,
            &FreshnessPolicy::default(),
        );
        assert_eq!(v.remaining_percent, Some(0.0));
    }

    #[test]
    fn expired_window_forgets_used_percent() {
        let obs = Utc.with_ymd_and_hms(2026, 3, 1, 12, 0, 0).unwrap();
        let later = obs + Duration::minutes(90);
        let v = evaluate_window(
            &w(Some(80.0), Some(60), obs),
            later,
            &FreshnessPolicy::default(),
        );
        assert_eq!(v.state, WindowState::Reset);
        assert_eq!(
            v.remaining_percent, None,
            "after reset usage is unknown until observed"
        );
        assert_eq!(v.freshness, Freshness::Stale);
    }

    #[test]
    fn freshness_thresholds() {
        let p = FreshnessPolicy::default();
        let t = Utc.with_ymd_and_hms(2026, 3, 1, 12, 0, 0).unwrap();
        assert_eq!(p.classify(t, t + Duration::minutes(5)), Freshness::Live);
        assert_eq!(p.classify(t, t + Duration::minutes(30)), Freshness::Recent);
        assert_eq!(p.classify(t, t + Duration::minutes(61)), Freshness::Stale);
        assert_eq!(p.classify(t, t - Duration::minutes(1)), Freshness::Live);
    }

    #[test]
    fn kind_from_duration() {
        assert_eq!(
            WindowKind::from_duration_minutes(Some(300)),
            WindowKind::ShortTerm
        );
        assert_eq!(
            WindowKind::from_duration_minutes(Some(10080)),
            WindowKind::Weekly
        );
        assert_eq!(WindowKind::from_duration_minutes(None), WindowKind::Other);
        assert_eq!(
            WindowKind::from_duration_minutes(Some(0)),
            WindowKind::Other
        );
    }
}
