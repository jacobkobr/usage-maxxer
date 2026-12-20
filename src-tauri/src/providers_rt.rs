//! Runtime provider handling: CLI detection, Claude status line ingestion,
//! Codex polling and provider status reporting.

use crate::state::AppState;
use chrono::{DateTime, Duration, Utc};
use umcore::db::ActivityKind;
use umcore::model::{ConnectionState, ProviderId, ProviderStatus, UsageSnapshot};
use umcore::providers::claude_settings::{self, IntegrationState};
use umcore::providers::claude_statusline;
use umcore::providers::codex::CodexError;
use umcore::providers::{capabilities, cli_name, discovery};

/// Locate the CLIs and read their versions. Blocking; run off the UI thread.
pub fn detect(state: &AppState) {
    let claude = discovery::find_executable(cli_name(ProviderId::Claude));
    let codex = discovery::find_executable(cli_name(ProviderId::Codex));
    let claude_version = claude.as_deref().and_then(discovery::cli_version);
    let codex_version = codex.as_deref().and_then(discovery::cli_version);
    let mut rt = state.runtime();
    rt.claude_exe = claude;
    rt.claude_version = claude_version;
    rt.codex_exe = codex;
    rt.codex_version = codex_version;
    rt.detected = true;
}

/// Ingest new Claude status line observations. Returns true if anything new
/// was recorded.
pub fn ingest_claude(state: &AppState, now: DateTime<Utc>) -> bool {
    let records = claude_statusline::read_spool(&state.paths, now);
    let last = state.runtime().claude_last_record;
    let fresh: Vec<_> = records
        .iter()
        .filter(|r| last.is_none_or(|l| r.observed_at > l))
        .collect();
    if fresh.is_empty() {
        return false;
    }
    let db = state.db();
    for r in &fresh {
        // Each status line update is direct evidence of an active session.
        let _ = db.record_activity(ProviderId::Claude, r.observed_at, ActivityKind::Observed);
        if r.has_rate_limits {
            let _ = db.record_snapshot(&claude_statusline::record_to_snapshot(r));
        }
    }
    drop(db);
    let mut rt = state.runtime();
    let newest = fresh
        .iter()
        .max_by_key(|r| r.observed_at)
        .expect("non-empty");
    rt.claude_last_record = Some(newest.observed_at);
    rt.claude_latest_has_limits = newest.has_rate_limits;
    rt.claude_ever_limits |= fresh.iter().any(|r| r.has_rate_limits);
    if newest.claude_version.is_some() {
        rt.claude_seen_version = newest.claude_version.clone();
    }
    rt.disconnected_since.remove(&ProviderId::Claude);
    true
}

/// Record a Codex snapshot, inferring activity when usage increased.
pub fn record_codex_snapshot(state: &AppState, snap: &UsageSnapshot) {
    let db = state.db();
    let before = db.latest_windows(ProviderId::Codex).unwrap_or_default();
    let increased = snap.windows.iter().any(|w| {
        before.iter().any(|b| {
            b.window_id == w.window_id
                && b.reset_at
                    .zip(w.reset_at)
                    .is_some_and(|(x, y)| (x - y).num_seconds().abs() <= 120)
                && w.used_percent.unwrap_or(0.0) > b.used_percent.unwrap_or(0.0) + 0.05
        }) || (w.used_percent.unwrap_or(0.0) > 0.0
            && before.iter().any(|b| {
                b.window_id == w.window_id && b.reset_at != w.reset_at && w.reset_at.is_some()
            }))
    });
    let _ = db.record_snapshot(snap);
    if increased {
        let _ = db.record_activity(ProviderId::Codex, snap.observed_at, ActivityKind::Inferred);
    }
}

pub async fn poll_codex(state: &AppState, now: DateTime<Utc>, force: bool) -> bool {
    let exe = state.runtime().codex_exe.clone();
    let mut monitor = state.codex.lock().await;
    monitor.set_executable(exe);
    let result = monitor.poll(now, force).await;
    let plan = monitor.account().and_then(|a| a.plan_type.clone());
    drop(monitor);
    match result {
        Ok(usage) => {
            record_codex_snapshot(state, &usage.snapshot);
            let mut rt = state.runtime();
            rt.codex_plan = usage.snapshot.plan.clone().or(plan);
            rt.codex_error = None;
            rt.codex_not_authenticated = false;
            rt.codex_ok_at = Some(now);
            rt.disconnected_since.remove(&ProviderId::Codex);
            true
        }
        Err(e) => {
            let mut rt = state.runtime();
            rt.codex_not_authenticated = e == CodexError::NotAuthenticated;
            rt.codex_plan = plan.or(rt.codex_plan.take());
            rt.codex_error = (e != CodexError::NotInstalled).then(|| e.to_string());
            if rt.codex_ok_at.is_some() && e != CodexError::NotInstalled {
                rt.disconnected_since
                    .entry(ProviderId::Codex)
                    .or_insert(now);
            }
            false
        }
    }
}

/// Merge pushed Codex updates and stop an idle app server.
pub async fn codex_housekeeping(state: &AppState, now: DateTime<Utc>) -> bool {
    let mut monitor = state.codex.lock().await;
    let update = monitor.take_updates(now);
    monitor.idle_check(now).await;
    drop(monitor);
    if let Some(snap) = update {
        record_codex_snapshot(state, &snap);
        return true;
    }
    false
}

pub fn statuses(state: &AppState) -> Vec<ProviderStatus> {
    if state.simulated {
        if let Some(w) = state.sim.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            return w.statuses();
        }
    }
    let settings = state.settings();
    let rt = state.runtime();
    let db = state.db();
    let now = state.now();
    let mut out = Vec::new();

    // Claude Code
    let integration = claude_settings::status(&state.paths, None);
    let claude_installed = rt.claude_exe.is_some() || rt.claude_last_record.is_some();
    let recent_record = rt
        .claude_last_record
        .is_some_and(|t| now - t < Duration::days(7));
    let claude_conn = if !settings.claude_enabled {
        ConnectionState::Unsupported("Disabled in settings".into())
    } else if !claude_installed {
        ConnectionState::NotInstalled
    } else if integration.state == IntegrationState::SettingsUnreadable {
        ConnectionState::Error(
            "Claude Code settings.json is not valid JSON; the integration cannot be checked."
                .into(),
        )
    } else if integration.state != IntegrationState::Installed && !recent_record {
        ConnectionState::NotConfigured
    } else if rt.claude_ever_limits
        || db
            .last_observation_at(ProviderId::Claude)
            .ok()
            .flatten()
            .is_some()
    {
        ConnectionState::Connected
    } else if rt.claude_last_record.is_some() {
        ConnectionState::Unsupported(
            "Claude Code has not reported subscription limits. They appear for Pro, Max and Ultra plans after the first response of a session; API-key usage has no subscription windows.".into(),
        )
    } else {
        ConnectionState::Waiting
    };
    out.push(ProviderStatus {
        provider: ProviderId::Claude,
        display_name: ProviderId::Claude.display_name().into(),
        installed: claude_installed,
        executable: rt.claude_exe.as_ref().map(|p| p.display().to_string()),
        version: rt
            .claude_version
            .clone()
            .or_else(|| rt.claude_seen_version.clone()),
        connection: claude_conn,
        plan: None,
        capabilities: capabilities(ProviderId::Claude),
        last_observation_at: db.last_observation_at(ProviderId::Claude).ok().flatten(),
        last_error: None,
        simulated: false,
    });

    // Codex
    let codex_conn = if !settings.codex_enabled {
        ConnectionState::Unsupported("Disabled in settings".into())
    } else if rt.codex_exe.is_none() {
        ConnectionState::NotInstalled
    } else if rt.codex_not_authenticated {
        ConnectionState::NotAuthenticated
    } else if let Some(e) = &rt.codex_error {
        ConnectionState::Error(e.clone())
    } else if rt.codex_ok_at.is_some() {
        ConnectionState::Connected
    } else {
        ConnectionState::Waiting
    };
    out.push(ProviderStatus {
        provider: ProviderId::Codex,
        display_name: ProviderId::Codex.display_name().into(),
        installed: rt.codex_exe.is_some(),
        executable: rt.codex_exe.as_ref().map(|p| p.display().to_string()),
        version: rt.codex_version.clone(),
        connection: codex_conn,
        plan: rt.codex_plan.clone(),
        capabilities: capabilities(ProviderId::Codex),
        last_observation_at: db.last_observation_at(ProviderId::Codex).ok().flatten(),
        last_error: rt.codex_error.clone(),
        simulated: false,
    });
    out
}
