//! Scheduled task execution, reminders, missed-run reconciliation and the
//! daily adaptive adjustment pass.

use crate::state::Shared;
use chrono::{DateTime, Duration, Utc};
use tauri::AppHandle;
use umcore::db::RunStatus;
use umcore::engine::{self, primary_window};
use umcore::model::{Support, WindowKind};
use umcore::optimizer::{adaptive_step, fmt_minute, Verdict};
use umcore::runner;
use umcore::schedule::resolve_tz;
use umcore::tasks::{
    due_occurrences, preflight, DueDecision, PreflightInput, SchedulingMode, TaskAction, TaskDef,
};

pub fn notify(app: &AppHandle, simulated: bool, title: &str, body: &str) {
    use tauri_plugin_notification::NotificationExt;
    let title = if simulated {
        format!("[Simulation] {title}")
    } else {
        title.to_owned()
    };
    let _ = app.notification().builder().title(title).body(body).show();
}

/// Process due occurrences since the last check. Returns true if anything
/// was recorded.
pub fn scheduler_tick(app: &AppHandle, state: &Shared, now: DateTime<Utc>) -> bool {
    let (tasks, last_check) = {
        let db = state.db();
        let last: Option<DateTime<Utc>> = db.get_pref("scheduler_last_check").ok().flatten();
        (
            db.tasks().unwrap_or_default(),
            last.unwrap_or(now - Duration::minutes(1)),
        )
    };
    let mut changed = false;
    for task in tasks.iter().filter(|t| t.enabled) {
        let done = state
            .db()
            .recorded_occurrences(task.id, now - Duration::days(3))
            .unwrap_or_default();
        for due in due_occurrences(task, last_check, now, &done) {
            changed = true;
            match due.decision {
                DueDecision::Missed => {
                    let db = state.db();
                    if let Ok(Some(id)) =
                        db.claim_run(task.id, due.scheduled_for, "schedule", RunStatus::Missed)
                    {
                        let _ = db.update_run(
                            id,
                            RunStatus::Missed,
                            None,
                            Some(now),
                            None,
                            None,
                            None,
                            None,
                            Some("Not run: the computer was asleep or the app was closed at the scheduled time."),
                        );
                    }
                }
                DueDecision::Run => start(app, state, task.clone(), due.scheduled_for, "schedule"),
            }
        }
    }
    // Dynamic tasks: re-planned every cycle; run when now is the best moment.
    for task in tasks
        .iter()
        .filter(|t| t.enabled && t.mode == SchedulingMode::Dynamic)
    {
        if state
            .running_tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&task.id)
        {
            continue;
        }
        let plan = umcore::engine::plan_primer(&state.db(), task, now);
        if let Ok(umcore::engine::TaskPlan {
            decision: umcore::primer::PrimerDecision::RunNow { .. },
            ..
        }) = plan
        {
            let at = now - Duration::seconds(now.timestamp().rem_euclid(60));
            start(app, state, task.clone(), at, "dynamic");
            changed = true;
        }
    }
    let _ = state.db().set_pref("scheduler_last_check", &now);
    changed
}

/// Run (or remind about) one occurrence of a task.
pub fn start(
    app: &AppHandle,
    state: &Shared,
    task: TaskDef,
    scheduled_for: DateTime<Utc>,
    trigger: &str,
) {
    let now = state.now();
    if task.action == TaskAction::Remind {
        let claimed = state
            .db()
            .claim_run(task.id, scheduled_for, trigger, RunStatus::Reminded)
            .ok()
            .flatten();
        if let Some(id) = claimed {
            let _ = state.db().update_run(
                id,
                RunStatus::Reminded,
                Some(now),
                Some(now),
                None,
                None,
                None,
                None,
                Some("Reminder shown."),
            );
            notify(
                app,
                state.simulated,
                &format!("Reminder: {}", task.name),
                "It's time for this task.",
            );
        }
        return;
    }
    let statuses = crate::providers_rt::statuses(state);
    let status = statuses.iter().find(|s| s.provider == task.provider);
    let views = engine::provider_views(&state.db(), task.provider, now).unwrap_or_default();
    let settings = state.settings();
    let availability = state.db().availability().unwrap_or_default();
    let supports_headless = state.simulated
        || status.is_some_and(|s| s.capabilities.headless_tasks == Support::Supported);
    let pf = preflight(&PreflightInput {
        task: &task,
        windows: &views,
        availability: &availability,
        provider_installed: state.simulated || status.is_some_and(|s| s.installed),
        provider_supports_headless: supports_headless,
        now,
        min_short_term_remaining: settings.min_short_term_remaining,
        min_weekly_remaining: settings.min_weekly_remaining,
    });
    // Pause applies only to scheduled runs; "Run now" is explicit.
    let blocking: Vec<_> = pf
        .reasons
        .iter()
        .filter(|r| !(trigger == "manual" && r.contains("paused")))
        .cloned()
        .collect();
    let Ok(Some(run_id)) =
        state
            .db()
            .claim_run(task.id, scheduled_for, trigger, RunStatus::Running)
    else {
        return;
    };
    if !blocking.is_empty() {
        let msg = format!("Skipped: {}", blocking.join(" "));
        let _ = state.db().update_run(
            run_id,
            RunStatus::Skipped,
            None,
            Some(now),
            None,
            None,
            None,
            None,
            Some(&msg),
        );
        return;
    }
    let usage_before =
        primary_window(&views, WindowKind::ShortTerm).and_then(|v| v.current_used_percent);
    let _ = state.db().update_run(
        run_id,
        RunStatus::Running,
        Some(now),
        None,
        None,
        usage_before,
        None,
        None,
        None,
    );
    state
        .running_tasks
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(task.id);

    let app = app.clone();
    let state = state.clone();
    tauri::async_runtime::spawn(async move {
        let finished = run_task(&app, &state, &task, run_id).await;
        state
            .running_tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&task.id);
        if let Some((status, msg)) = finished {
            if status == RunStatus::Failed || status == RunStatus::TimedOut {
                crate::service::notify_failed(&app, &state, run_id, &task.name, msg.as_deref());
            }
        }
        state.request_refresh();
        crate::service::emit_changed(&app);
    });
}

async fn run_task(
    _app: &AppHandle,
    state: &Shared,
    task: &TaskDef,
    run_id: i64,
) -> Option<(RunStatus, Option<String>)> {
    let now = state.now();
    if state.simulated {
        // Simulation never calls a provider. The task's estimated cost is
        // applied to the simulated allowance.
        if let Some(world) = state.sim.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            if let Some(p) = world
                .providers
                .iter_mut()
                .find(|p| p.provider == task.provider)
            {
                if p.short.reset_at.is_none() {
                    p.short.reset_at = Some(now + Duration::minutes(umcore::sim::SHORT_MINUTES));
                }
                p.short.used =
                    (p.short.used + task.estimated_cost_percent.unwrap_or(5.0)).min(100.0);
            }
        }
        let msg = "Simulated run: no provider was called.";
        let _ = state.db().update_run(
            run_id,
            RunStatus::Succeeded,
            None,
            Some(now),
            Some(0),
            None,
            None,
            None,
            Some(msg),
        );
        return Some((RunStatus::Succeeded, None));
    }
    let exe = {
        let rt = state.runtime();
        match task.provider {
            umcore::model::ProviderId::Claude => rt.claude_exe.clone(),
            umcore::model::ProviderId::Codex => rt.codex_exe.clone(),
        }
    };
    let Some(exe) = exe else {
        let _ = state.db().update_run(
            run_id,
            RunStatus::Failed,
            None,
            Some(now),
            None,
            None,
            None,
            None,
            Some("CLI not found"),
        );
        return Some((RunStatus::Failed, Some("CLI not found".into())));
    };
    let report = state.paths.reports().join(format!(
        "task-{}-{}.md",
        task.id,
        now.format("%Y%m%d-%H%M%S")
    ));
    let spec = match runner::build_command(task, &exe, &report) {
        Ok(s) => s,
        Err(e) => {
            let _ = state.db().update_run(
                run_id,
                RunStatus::Failed,
                None,
                Some(now),
                None,
                None,
                None,
                None,
                Some(&e),
            );
            return Some((RunStatus::Failed, Some(e)));
        }
    };
    let timeout = std::time::Duration::from_secs(u64::from(task.timeout_minutes.max(1)) * 60);
    let outcome = runner::execute(&spec, task.provider, &report, timeout).await;
    let end = state.now();
    // Codex can report usage after the run; Claude cannot without a session.
    let usage_after = if task.provider == umcore::model::ProviderId::Codex
        && crate::providers_rt::poll_codex(state, end, true).await
    {
        let views = engine::provider_views(&state.db(), task.provider, end).unwrap_or_default();
        primary_window(&views, WindowKind::ShortTerm).and_then(|v| v.current_used_percent)
    } else {
        None
    };
    let status = if outcome.success {
        RunStatus::Succeeded
    } else if outcome.timed_out {
        RunStatus::TimedOut
    } else {
        RunStatus::Failed
    };
    let report_path = outcome.report_written.then(|| report.display().to_string());
    let _ = state.db().update_run(
        run_id,
        status,
        None,
        Some(end),
        outcome.exit_code.map(i64::from),
        None,
        usage_after,
        report_path.as_deref(),
        outcome.message.as_deref(),
    );
    Some((status, outcome.message))
}

/// Once per local day: compute recommendations; apply bounded adjustments
/// for adaptive tasks and store pending ones for assisted tasks.
pub fn adaptive_pass(app: &AppHandle, state: &Shared, now: DateTime<Utc>) -> bool {
    let settings = state.settings();
    let sched_tz = resolve_tz(
        state
            .db()
            .effective_schedule(None)
            .ok()
            .and_then(|s| s.timezone)
            .as_deref(),
    );
    let today = now.with_timezone(&sched_tz).date_naive();
    let last: Option<chrono::NaiveDate> = state.db().get_pref("adaptive_last_day").ok().flatten();
    if last == Some(today) {
        return false;
    }
    let _ = state.db().set_pref("adaptive_last_day", &today);
    let tasks = state.db().tasks().unwrap_or_default();
    let mut changed = false;
    for task in tasks.iter().filter(|t| {
        t.enabled && matches!(t.mode, SchedulingMode::Assisted | SchedulingMode::Adaptive)
    }) {
        let Ok(tr) = engine::recommend_for_task(&state.db(), task, now, &settings.planner) else {
            continue;
        };
        let Some(rec) = tr.recommendation else {
            continue;
        };
        let payload = serde_json::to_value(&rec).unwrap_or_default();
        match (task.mode, rec.verdict) {
            (SchedulingMode::Adaptive, Verdict::Change) => {
                let bounds = task.bounds.unwrap_or(tr.bounds);
                let new_time = adaptive_step(
                    task.time_min,
                    rec.recommended_time_min,
                    bounds,
                    settings.planner.adaptive_max_shift,
                );
                if new_time != task.time_min {
                    let db = state.db();
                    let _ = db.set_task_time(task.id, new_time, now);
                    let _ = db.insert_recommendation(
                        Some(task.id),
                        task.provider,
                        "applied",
                        &payload,
                        now,
                    );
                    drop(db);
                    notify(
                        app,
                        state.simulated,
                        &format!("Adjusted \"{}\"", task.name),
                        &format!(
                            "Moved from {} to {}. {}",
                            fmt_minute(task.time_min),
                            fmt_minute(new_time),
                            rec.explanation
                        ),
                    );
                    changed = true;
                }
            }
            (SchedulingMode::Assisted, Verdict::Change | Verdict::Suggestion) => {
                let _ = state.db().insert_recommendation(
                    Some(task.id),
                    task.provider,
                    "pending",
                    &payload,
                    now,
                );
                changed = true;
            }
            _ => {}
        }
    }
    changed
}
