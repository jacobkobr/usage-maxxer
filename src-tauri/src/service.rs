//! Background service: one event-driven loop that ingests provider data,
//! runs the scheduler, sends notifications and keeps the tray current.
//!
//! Cadence: the loop sleeps until the next due job (at most 15 s, which is
//! the Claude spool check — a directory listing of a few tiny files) or until
//! poked. Codex is polled every few minutes, more often only while a window
//! is visible. Countdowns are computed in the UI from timestamps, so the
//! backend never ticks per second.

use crate::providers_rt;
use crate::state::Shared;
use crate::tasks_rt;
use chrono::{DateTime, Duration, Utc};
use std::sync::atomic::Ordering;
use std::time::Instant;
use tauri::{AppHandle, Emitter};
use umcore::engine;
use umcore::forecast::ShortTermForecast;
use umcore::model::{ConnectionState, ProviderId};
use umcore::notify_rules::{self, FailedRun, NotifyInput, UpcomingTask};
use umcore::schedule::resolve_tz;
use umcore::tasks::TaskAction;

pub const EVENT_STATE_CHANGED: &str = "state-changed";

pub fn emit_changed(app: &AppHandle) {
    let _ = app.emit(EVENT_STATE_CHANGED, ());
}

pub fn notify_failed(app: &AppHandle, state: &Shared, run_id: i64, name: &str, msg: Option<&str>) {
    let settings = state.settings();
    let now = state.now();
    if !settings.notifications.enabled || !settings.notifications.task_failed {
        return;
    }
    if notify_rules::in_quiet_hours(&settings.notifications, resolve_tz(None), now) {
        return;
    }
    let key = format!("failed:{run_id}");
    if state
        .db()
        .mark_notified(&key, "task_failed", now)
        .unwrap_or(false)
    {
        tasks_rt::notify(
            app,
            state.simulated,
            &format!("Scheduled task failed: {name}"),
            msg.unwrap_or("Open the app for details."),
        );
    }
}

struct Timers {
    next_codex: DateTime<Utc>,
    next_notify: DateTime<Utc>,
    next_daily: DateTime<Utc>,
    next_detect: DateTime<Utc>,
    last_wall: DateTime<Utc>,
    last_mono: Instant,
}

pub fn spawn(app: AppHandle, state: Shared) {
    tauri::async_runtime::spawn(async move {
        run(app, state).await;
    });
}

async fn run(app: AppHandle, state: Shared) {
    if !state.simulated {
        let s = state.clone();
        let _ = tauri::async_runtime::spawn_blocking(move || providers_rt::detect(&s)).await;
    }
    let now = state.now();
    let _ = state.db().recover_interrupted_runs(now);
    let mut t = Timers {
        next_codex: now,
        next_notify: now,
        next_daily: now,
        next_detect: now + Duration::minutes(30),
        last_wall: Utc::now(),
        last_mono: Instant::now(),
    };
    crate::tray::refresh(&app, &state);
    emit_changed(&app);
    loop {
        let changed = cycle(&app, &state, &mut t).await;
        if changed {
            crate::tray::refresh(&app, &state);
            emit_changed(&app);
        }
        let sleep = std::time::Duration::from_secs(15);
        let codex_notify = state.codex.lock().await.notify_handle();
        tokio::select! {
            _ = tokio::time::sleep(sleep) => {}
            _ = state.wake.notified() => {}
            _ = async {
                match codex_notify {
                    Some(n) => n.notified().await,
                    None => std::future::pending::<()>().await,
                }
            } => {}
        }
    }
}

async fn cycle(app: &AppHandle, state: &Shared, t: &mut Timers) -> bool {
    let now = state.now();
    let mut changed = false;
    let forced = state.force_refresh.swap(false, Ordering::SeqCst);

    // Sleep/wake detection: wall time advanced much more than monotonic time.
    let wall = Utc::now();
    let mono = t.last_mono.elapsed();
    let wall_delta = wall - t.last_wall;
    let woke = !state.simulated
        && wall_delta - Duration::from_std(mono).unwrap_or_default() > Duration::minutes(2);
    // Large backward/forward jumps also cover manual clock or time zone changes.
    t.last_wall = wall;
    t.last_mono = Instant::now();
    if woke {
        t.next_codex = now;
        t.next_notify = now;
        changed = true;
    }

    if state.simulated {
        // Simulated providers are advanced explicitly by the user.
    } else {
        let settings = state.settings();
        if now >= t.next_detect || forced {
            let s = state.clone();
            let _ = tauri::async_runtime::spawn_blocking(move || providers_rt::detect(&s)).await;
            t.next_detect = now + Duration::minutes(30);
        }
        if settings.claude_enabled && providers_rt::ingest_claude(state, now) {
            changed = true;
        }
        if settings.codex_enabled {
            if forced || now >= t.next_codex {
                // Status may change even when the poll fails, so always refresh.
                let _ = providers_rt::poll_codex(state, now, forced).await;
                changed = true;
                let visible = state.ui_visible.load(Ordering::SeqCst);
                let minutes = if visible {
                    2
                } else {
                    settings.codex_idle_poll_minutes.clamp(5, 60)
                };
                t.next_codex = now + Duration::minutes(minutes);
            }
            changed |= providers_rt::codex_housekeeping(state, now).await;
        }
    }

    if tasks_rt::scheduler_tick(app, state, now) {
        changed = true;
    }

    if now >= t.next_notify || changed {
        notifications(app, state, now);
        t.next_notify = now + Duration::minutes(1);
    }

    // Release the popover webview after a long idle period; it is recreated
    // on the next tray click. Keeps the always-running footprint small.
    let idle_popover = state
        .popover_hidden_at
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some_and(|h| h.elapsed() > std::time::Duration::from_secs(600));
    if idle_popover {
        crate::tray::release_popover(app);
    }

    if now >= t.next_daily {
        let s = state.settings();
        let _ = state.db().apply_retention(&s.retention, now);
        let _ = state.db().resolve_forecasts(now);
        // Once a day: look for a newer signed release.
        if !state.simulated && state.settings().auto_update_check {
            check_for_update_daily(app, state, now).await;
        }
        // After a first import, keep history in sync from new/changed logs.
        if !state.simulated && matches!(crate::commands::run_import(state, true).await, Ok(Some(_)))
        {
            changed = true;
        }
        // Keep the learned schedule current as new activity arrives.
        let _ = umcore::engine::refresh_learned_schedule(&state.db(), now);
        if tasks_rt::adaptive_pass(app, state, now) {
            changed = true;
        }
        t.next_daily = now + Duration::hours(1);
    }
    changed || forced
}

fn notifications(app: &AppHandle, state: &Shared, now: DateTime<Utc>) {
    let settings = state.settings();
    if !settings.notifications.enabled {
        return;
    }
    let statuses = providers_rt::statuses(state);
    let Ok(dash) = engine::dashboard(&state.db(), statuses.clone(), now, state.simulated) else {
        return;
    };
    let views: Vec<_> = dash
        .providers
        .iter()
        .flat_map(|p| p.windows.clone())
        .collect();
    let forecasts: Vec<(ProviderId, ShortTermForecast)> = dash
        .providers
        .iter()
        .filter_map(|p| p.short_forecast.clone().map(|f| (p.status.provider, f)))
        .collect();
    let tasks = state.db().tasks().unwrap_or_default();
    let upcoming: Vec<UpcomingTask> = tasks
        .iter()
        .filter(|t| t.enabled)
        .filter_map(|t| {
            t.next_occurrence(now - Duration::seconds(1))
                .map(|at| UpcomingTask {
                    task_id: t.id,
                    name: t.name.clone(),
                    at,
                    remind_only: t.action == TaskAction::Remind,
                })
        })
        // Reminders are delivered at their time by the scheduler itself.
        .filter(|u| !u.remind_only)
        .collect();
    let failed: Vec<FailedRun> = Vec::new(); // delivered immediately by notify_failed
    let disconnected: Vec<(ProviderId, DateTime<Utc>)> = {
        let rt = state.runtime();
        statuses
            .iter()
            .filter(|s| {
                matches!(
                    s.connection,
                    ConnectionState::Error(_) | ConnectionState::NotAuthenticated
                )
            })
            .filter_map(|s| {
                rt.disconnected_since
                    .get(&s.provider)
                    .map(|t| (s.provider, *t))
            })
            .collect()
    };
    let tz = resolve_tz(
        state
            .db()
            .effective_schedule(None)
            .ok()
            .and_then(|s| s.timezone)
            .as_deref(),
    );
    let candidates = notify_rules::evaluate(&NotifyInput {
        views: &views,
        forecasts: &forecasts,
        upcoming: &upcoming,
        failed: &failed,
        disconnected: &disconnected,
        prefs: &settings.notifications,
        tz,
        now,
    });
    for c in candidates {
        if state
            .db()
            .mark_notified(&c.key, &c.kind, now)
            .unwrap_or(false)
        {
            tasks_rt::notify(app, state.simulated, &c.title, &c.body);
        }
    }
}

async fn check_for_update_daily(app: &AppHandle, state: &Shared, now: DateTime<Utc>) {
    let today = now.date_naive();
    let last: Option<chrono::NaiveDate> = state.db().get_pref("update_checked_day").ok().flatten();
    if last == Some(today) {
        return;
    }
    let _ = state.db().set_pref("update_checked_day", &today);
    if let Ok(info) = crate::commands::check_update_inner(app).await {
        if let Some(v) = info.available {
            let key = format!("update:{v}");
            if state
                .db()
                .mark_notified(&key, "update", now)
                .unwrap_or(false)
            {
                tasks_rt::notify(
                    app,
                    false,
                    &format!("{} {v} is available", umcore::brand::APP_NAME),
                    "Open Settings → About to install it.",
                );
            }
        }
    }
}
