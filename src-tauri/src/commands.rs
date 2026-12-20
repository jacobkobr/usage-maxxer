//! Tauri commands: the only interface between the UI and the core.

use crate::providers_rt;
use crate::state::{AppSettings, Shared};
use chrono::{DateTime, Duration, NaiveDate, NaiveTime, Utc};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State};
use umcore::analytics::{self, HourlyProfile, Insights};
use umcore::db::{StoredRecommendation, TaskRun};
use umcore::engine::{self, Dashboard, TaskRecommendation};
use umcore::model::{ProviderId, ProviderStatus, WindowKind};
use umcore::providers::claude_settings::{
    self, ApplyResult, InstallPreview, IntegrationStatus, RemoveResult,
};
use umcore::schedule::{
    self, local_to_utc, resolve_tz, system_tz, AvailabilityState, Interval, ScheduleOverride,
    WorkSchedule,
};
use umcore::sim::Scenario;
use umcore::tasks::{SchedulingMode, TaskDef, TaskTemplate};

type CmdResult<T> = Result<T, String>;

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

fn changed(app: &AppHandle, state: &Shared) {
    crate::tray::refresh(app, state);
    crate::service::emit_changed(app);
}

// ----- dashboard & providers ----------------------------------------------

#[tauri::command]
pub fn get_dashboard(state: State<'_, Shared>) -> CmdResult<Dashboard> {
    let statuses = providers_rt::statuses(&state);
    engine::dashboard(&state.db(), statuses, state.now(), state.simulated).map_err(err)
}

#[tauri::command]
pub fn refresh_now(state: State<'_, Shared>) {
    state.request_refresh();
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderDetail {
    pub status: ProviderStatus,
    pub claude_integration: Option<IntegrationStatus>,
    pub helper_command: Option<String>,
    pub troubleshooting: Vec<String>,
}

#[tauri::command]
pub fn get_providers(state: State<'_, Shared>) -> CmdResult<Vec<ProviderDetail>> {
    let statuses = providers_rt::statuses(&state);
    let exe = std::env::current_exe().ok();
    Ok(statuses
        .into_iter()
        .map(|s| {
            let claude = s.provider == ProviderId::Claude && !state.simulated;
            let integration = claude.then(|| claude_settings::status(&state.paths, None));
            let mut tips = Vec::new();
            match s.provider {
                ProviderId::Claude => {
                    tips.push("Usage is read from Claude Code's status line while a session is running; it is not fetched when Claude Code is idle.".into());
                    tips.push("Subscription limits appear for Pro, Max and Ultra plans after the first response in a session.".into());
                    tips.push("A project's .claude/settings.json can define its own statusLine, which takes precedence there.".into());
                    if cfg!(windows) {
                        tips.push("Claude Code runs status line commands through Git Bash when installed, otherwise PowerShell; the helper path uses forward slashes so both work.".into());
                    }
                }
                ProviderId::Codex => {
                    tips.push("Usage is read on demand from the Codex app server (`codex app-server`) using your existing Codex sign-in. Reading usage does not run a model.".into());
                    tips.push("If Codex shows as not signed in, run `codex login` in a terminal and choose ChatGPT sign-in.".into());
                    tips.push("Pro plans report no five-hour window; only the weekly window is shown.".into());
                }
            }
            ProviderDetail {
                status: s,
                claude_integration: integration,
                helper_command: if claude { exe.as_deref().map(claude_settings::helper_command) } else { None },
                troubleshooting: tips,
            }
        })
        .collect())
}

#[tauri::command]
pub fn redetect_providers(state: State<'_, Shared>) {
    state.request_refresh();
}

#[tauri::command]
pub fn claude_preview_install() -> CmdResult<InstallPreview> {
    let exe = std::env::current_exe().map_err(err)?;
    claude_settings::preview_install(&exe, None).map_err(err)
}

#[tauri::command]
pub fn claude_apply_install(
    app: AppHandle,
    state: State<'_, Shared>,
    preview: InstallPreview,
) -> CmdResult<ApplyResult> {
    if state.simulated {
        return Err("Provider configuration is disabled in simulation mode.".into());
    }
    let r = claude_settings::apply_install(&state.paths, &preview, Utc::now()).map_err(err)?;
    changed(&app, &state);
    Ok(r)
}

#[tauri::command]
pub fn claude_remove_install(app: AppHandle, state: State<'_, Shared>) -> CmdResult<RemoveResult> {
    if state.simulated {
        return Err("Provider configuration is disabled in simulation mode.".into());
    }
    let r = claude_settings::remove_install(&state.paths, None).map_err(err)?;
    changed(&app, &state);
    Ok(r)
}

// ----- schedule -----------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleBundle {
    pub scope: String,
    pub schedule: WorkSchedule,
    pub is_custom: bool,
    pub overrides: Vec<ScheduleOverride>,
    pub availability: AvailabilityState,
    pub effective_timezone: String,
    pub system_timezone: String,
    /// Automatic (learned) or manual; applies to the shared schedule.
    pub mode: umcore::schedule_learn::ScheduleMode,
    pub learned: Option<umcore::schedule_learn::LearnedSchedule>,
}

fn check_scope(scope: &str) -> CmdResult<()> {
    matches!(scope, "default" | "claude" | "codex")
        .then_some(())
        .ok_or_else(|| "invalid scope".into())
}

#[tauri::command]
pub fn get_schedule(state: State<'_, Shared>, scope: String) -> CmdResult<ScheduleBundle> {
    check_scope(&scope)?;
    let db = state.db();
    let custom = db.work_schedule(&scope).map_err(err)?;
    let schedule = match (&custom, scope.as_str()) {
        (Some(s), _) => s.clone(),
        (None, "default") => WorkSchedule::default(),
        (None, _) => db.effective_schedule(None).map_err(err)?,
    };
    Ok(ScheduleBundle {
        effective_timezone: resolve_tz(schedule.timezone.as_deref()).name().to_owned(),
        system_timezone: system_tz().name().to_owned(),
        is_custom: custom.is_some(),
        scope,
        schedule,
        overrides: db.overrides("default").map_err(err)?,
        availability: db.availability().map_err(err)?,
        mode: db.schedule_mode().map_err(err)?,
        learned: db.learned_schedule().map_err(err)?,
    })
}

/// Switch between the learned (automatic) and manual schedule. Switching to
/// automatic re-learns immediately.
#[tauri::command]
pub fn set_schedule_mode(
    app: AppHandle,
    state: State<'_, Shared>,
    mode: umcore::schedule_learn::ScheduleMode,
) -> CmdResult<()> {
    let now = state.now();
    {
        let db = state.db();
        db.set_schedule_mode(mode).map_err(err)?;
        if mode == umcore::schedule_learn::ScheduleMode::Auto {
            engine::refresh_learned_schedule(&db, now).map_err(err)?;
        }
    }
    changed(&app, &state);
    Ok(())
}

#[tauri::command]
pub fn save_schedule(
    app: AppHandle,
    state: State<'_, Shared>,
    scope: String,
    schedule: WorkSchedule,
) -> CmdResult<()> {
    check_scope(&scope)?;
    state
        .db()
        .set_work_schedule(&scope, &schedule, state.now())
        .map_err(err)?;
    changed(&app, &state);
    Ok(())
}

#[tauri::command]
pub fn clear_schedule(app: AppHandle, state: State<'_, Shared>, scope: String) -> CmdResult<()> {
    check_scope(&scope)?;
    if scope == "default" {
        return Err("The default schedule cannot be removed.".into());
    }
    state.db().clear_work_schedule(&scope).map_err(err)?;
    changed(&app, &state);
    Ok(())
}

#[tauri::command]
pub fn upsert_override(
    app: AppHandle,
    state: State<'_, Shared>,
    item: ScheduleOverride,
) -> CmdResult<()> {
    state.db().upsert_override("default", &item).map_err(err)?;
    changed(&app, &state);
    Ok(())
}

#[tauri::command]
pub fn delete_override(app: AppHandle, state: State<'_, Shared>, date: NaiveDate) -> CmdResult<()> {
    state.db().delete_override("default", date).map_err(err)?;
    changed(&app, &state);
    Ok(())
}

#[tauri::command]
pub fn set_vacation(
    app: AppHandle,
    state: State<'_, Shared>,
    range: Option<(NaiveDate, NaiveDate)>,
) -> CmdResult<()> {
    if let Some((a, b)) = range {
        if a > b {
            return Err("Vacation end must not be before its start.".into());
        }
    }
    let db = state.db();
    let mut a = db.availability().map_err(err)?;
    a.vacation = range;
    db.set_availability(&a).map_err(err)?;
    drop(db);
    changed(&app, &state);
    Ok(())
}

pub fn set_pause_inner(state: &Shared, until: Option<DateTime<Utc>>) -> CmdResult<()> {
    let db = state.db();
    let mut a = db.availability().map_err(err)?;
    a.paused_until = until;
    db.set_availability(&a).map_err(err)
}

pub fn pause_until_tomorrow_inner(state: &Shared) -> CmdResult<DateTime<Utc>> {
    let tz = resolve_tz(
        state
            .db()
            .effective_schedule(None)
            .ok()
            .and_then(|s| s.timezone)
            .as_deref(),
    );
    let tomorrow = state.now().with_timezone(&tz).date_naive() + Duration::days(1);
    let until = local_to_utc(tz, tomorrow.and_time(NaiveTime::MIN));
    set_pause_inner(state, Some(until))?;
    Ok(until)
}

#[tauri::command]
pub fn set_pause(
    app: AppHandle,
    state: State<'_, Shared>,
    until: Option<DateTime<Utc>>,
) -> CmdResult<()> {
    set_pause_inner(&state, until)?;
    changed(&app, &state);
    Ok(())
}

#[tauri::command]
pub fn pause_until_tomorrow(app: AppHandle, state: State<'_, Shared>) -> CmdResult<DateTime<Utc>> {
    let r = pause_until_tomorrow_inner(&state)?;
    changed(&app, &state);
    Ok(r)
}

// ----- tasks --------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskView {
    pub task: TaskDef,
    pub next_at: Option<DateTime<Utc>>,
    pub last_run: Option<TaskRun>,
    pub running: bool,
    pub explanation: String,
    /// Dynamic tasks: the current plan (why it is waiting or idle).
    pub plan: Option<engine::TaskPlan>,
}

fn explain(t: &TaskDef) -> String {
    let days: Vec<&str> = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
        .iter()
        .zip(t.weekdays)
        .filter_map(|(d, on)| on.then_some(*d))
        .collect();
    let what = match t.action {
        umcore::tasks::TaskAction::Run => {
            format!("Runs a read-only {} task", t.provider.display_name())
        }
        umcore::tasks::TaskAction::Remind => "Shows a reminder".to_owned(),
    };
    let mode = match t.mode {
        SchedulingMode::Manual => "at the time you set".to_owned(),
        SchedulingMode::Assisted => {
            "at the time you set; recommendations need your approval".to_owned()
        }
        SchedulingMode::Dynamic => {
            let (a, b) = t.bounds.unwrap_or(umcore::tasks::DEFAULT_DYNAMIC_BOUNDS);
            let days: Vec<&str> = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
                .iter()
                .zip(t.weekdays)
                .filter_map(|(d, on)| on.then_some(*d))
                .collect();
            return format!(
                "{what} whenever starting a usage window then saves working time, between {} and {} on {}, at most {} times a day. Never while a window is already active.",
                umcore::optimizer::fmt_minute(a),
                umcore::optimizer::fmt_minute(b),
                days.join(", "),
                t.max_runs_per_day
            );
        }
        SchedulingMode::Adaptive => match t.bounds {
            Some((a, b)) => format!(
                "and may be moved automatically between {} and {}",
                umcore::optimizer::fmt_minute(a),
                umcore::optimizer::fmt_minute(b)
            ),
            None => "and may be moved automatically within its search range".to_owned(),
        },
    };
    format!(
        "{what} at {} on {} {mode}. Skipped if allowance is low or tasks are paused.",
        umcore::optimizer::fmt_minute(t.time_min),
        days.join(", ")
    )
}

#[tauri::command]
pub fn list_tasks(state: State<'_, Shared>) -> CmdResult<Vec<TaskView>> {
    let now = state.now();
    let running = state
        .running_tasks
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let db = state.db();
    let tasks = db.tasks().map_err(err)?;
    Ok(tasks
        .into_iter()
        .map(|t| {
            let plan = (t.mode == SchedulingMode::Dynamic)
                .then(|| engine::plan_primer(&db, &t, now).ok())
                .flatten();
            TaskView {
                next_at: if t.mode == SchedulingMode::Dynamic {
                    plan.as_ref().and_then(|p| p.next_at)
                } else {
                    t.enabled.then(|| t.next_occurrence(now)).flatten()
                },
                plan,
                last_run: db.runs(Some(t.id), 1).ok().and_then(|mut r| r.pop()),
                running: running.contains(&t.id),
                explanation: explain(&t),
                task: t,
            }
        })
        .collect())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateInfo {
    pub template: TaskTemplate,
    pub label: String,
    pub prompt: String,
}

#[tauri::command]
pub fn task_templates() -> Vec<TemplateInfo> {
    use TaskTemplate::*;
    [
        MorningBriefing,
        CommitSummary,
        TaskReview,
        CiFailures,
        PullRequestReview,
        Custom,
    ]
    .into_iter()
    .map(|t| TemplateInfo {
        template: t,
        label: t.label().into(),
        prompt: t.default_prompt().into(),
    })
    .collect()
}

#[tauri::command]
pub fn save_task(app: AppHandle, state: State<'_, Shared>, task: TaskDef) -> CmdResult<i64> {
    let id = state.db().save_task(&task, state.now()).map_err(err)?;
    changed(&app, &state);
    Ok(id)
}

#[tauri::command]
pub fn delete_task(app: AppHandle, state: State<'_, Shared>, id: i64) -> CmdResult<()> {
    state.db().delete_task(id).map_err(err)?;
    changed(&app, &state);
    Ok(())
}

#[tauri::command]
pub fn set_task_enabled(
    app: AppHandle,
    state: State<'_, Shared>,
    id: i64,
    enabled: bool,
) -> CmdResult<()> {
    state
        .db()
        .set_task_enabled(id, enabled, state.now())
        .map_err(err)?;
    changed(&app, &state);
    Ok(())
}

#[tauri::command]
pub fn run_task_now(app: AppHandle, state: State<'_, Shared>, id: i64) -> CmdResult<()> {
    let task = state.db().task(id).map_err(err)?.ok_or("task not found")?;
    if state
        .running_tasks
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&id)
    {
        return Err("This task is already running.".into());
    }
    // Manual runs are keyed by the current second, so they never collide
    // with (or suppress) a scheduled occurrence.
    let now = state.now();
    crate::tasks_rt::start(&app, &state, task, now, "manual");
    changed(&app, &state);
    Ok(())
}

#[tauri::command]
pub fn task_runs(
    state: State<'_, Shared>,
    task_id: Option<i64>,
    limit: Option<i64>,
) -> CmdResult<Vec<TaskRun>> {
    state
        .db()
        .runs(task_id, limit.unwrap_or(50).clamp(1, 500))
        .map_err(err)
}

#[tauri::command]
pub fn open_report(state: State<'_, Shared>, run_id: i64) -> CmdResult<()> {
    let runs = state.db().runs(None, 500).map_err(err)?;
    let run = runs
        .into_iter()
        .find(|r| r.id == run_id)
        .ok_or("run not found")?;
    let path = std::path::PathBuf::from(run.report_path.ok_or("this run has no report")?);
    let reports = state.paths.reports().canonicalize().map_err(err)?;
    let canon = path.canonicalize().map_err(err)?;
    if !canon.starts_with(&reports) {
        return Err("report is outside the reports folder".into());
    }
    open_with_os(&canon)
}

#[tauri::command]
pub fn open_data_folder(state: State<'_, Shared>) -> CmdResult<()> {
    std::fs::create_dir_all(&state.paths.root).map_err(err)?;
    open_with_os(&state.paths.root)
}

fn open_with_os(p: &std::path::Path) -> CmdResult<()> {
    #[cfg(windows)]
    let mut c = std::process::Command::new("explorer");
    #[cfg(target_os = "macos")]
    let mut c = std::process::Command::new("open");
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut c = std::process::Command::new("xdg-open");
    c.arg(p);
    c.spawn().map(|_| ()).map_err(err)
}

// ----- recommendations ----------------------------------------------------

#[tauri::command]
pub fn get_recommendations(state: State<'_, Shared>) -> CmdResult<Vec<TaskRecommendation>> {
    let now = state.now();
    let settings = state.settings();
    let db = state.db();
    let tasks = db.tasks().map_err(err)?;
    tasks
        .iter()
        .filter(|t| t.enabled && t.mode != SchedulingMode::Dynamic)
        .map(|t| engine::recommend_for_task(&db, t, now, &settings.planner).map_err(err))
        .collect()
}

#[tauri::command]
pub fn apply_recommendation(
    app: AppHandle,
    state: State<'_, Shared>,
    task_id: i64,
    time_min: u16,
) -> CmdResult<()> {
    let now = state.now();
    let db = state.db();
    let mut task = db.task(task_id).map_err(err)?.ok_or("task not found")?;
    let previous = task.time_min;
    task.time_min = time_min;
    if let Some((a, b)) = task.bounds {
        task.bounds = Some((a.min(time_min), b.max(time_min)));
    }
    db.save_task(&task, now).map_err(err)?;
    db.insert_recommendation(
        Some(task_id),
        task.provider,
        "accepted",
        &serde_json::json!({ "from": previous, "to": time_min }),
        now,
    )
    .map_err(err)?;
    drop(db);
    changed(&app, &state);
    Ok(())
}

#[tauri::command]
pub fn recommendation_history(state: State<'_, Shared>) -> CmdResult<Vec<StoredRecommendation>> {
    state.db().recommendations(100).map_err(err)
}

// ----- timeline -----------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineWindow {
    pub provider: ProviderId,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    /// `observed` (reported by the provider) or `projected` (simulated).
    pub kind: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineTask {
    pub task_id: i64,
    pub name: String,
    pub provider: ProviderId,
    pub at: DateTime<Utc>,
    pub recommended_at: Option<DateTime<Utc>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Timeline {
    pub date: NaiveDate,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub timezone: String,
    pub work: Vec<Interval>,
    pub windows: Vec<TimelineWindow>,
    pub tasks: Vec<TimelineTask>,
    pub now: DateTime<Utc>,
}

#[tauri::command]
pub fn get_timeline(state: State<'_, Shared>, date: Option<NaiveDate>) -> CmdResult<Timeline> {
    let now = state.now();
    let settings = state.settings();
    let db = state.db();
    let sched = db.effective_schedule(None).map_err(err)?;
    let tz = resolve_tz(sched.timezone.as_deref());
    let date = date.unwrap_or_else(|| now.with_timezone(&tz).date_naive());
    let start = local_to_utc(tz, date.and_time(NaiveTime::MIN));
    let end = local_to_utc(tz, (date + Duration::days(1)).and_time(NaiveTime::MIN));
    let work = schedule::expand_in(
        tz,
        &sched,
        &db.overrides("default").map_err(err)?,
        &db.availability().map_err(err)?,
        start,
        end,
    );

    let mut windows = Vec::new();
    // Observed window instances overlapping the day.
    let rows = db
        .observations(None, start - Duration::hours(6), end)
        .map_err(err)?;
    let mut seen = std::collections::HashSet::new();
    for r in rows.iter().filter(|r| r.kind == WindowKind::ShortTerm) {
        let (Some(reset), Some(d)) = (r.reset_at, r.duration_minutes) else {
            continue;
        };
        if seen.insert((r.provider, reset.timestamp() / 300)) {
            let s = reset - Duration::minutes(d);
            if reset > start && s < end {
                windows.push(TimelineWindow {
                    provider: r.provider,
                    start: s,
                    end: reset,
                    kind: "observed".into(),
                });
            }
        }
    }
    let mut tasks = Vec::new();
    let recs: Vec<TaskRecommendation> = db
        .tasks()
        .map_err(err)?
        .iter()
        .filter(|t| t.enabled && t.mode != SchedulingMode::Dynamic)
        .filter_map(|t| engine::recommend_for_task(&db, t, now, &settings.planner).ok())
        .collect();
    for t in db.tasks().map_err(err)?.into_iter().filter(|t| t.enabled) {
        let rec = recs
            .iter()
            .find(|r| r.task_id == t.id)
            .and_then(|r| r.recommendation.clone());
        for at in t.occurrences(start, end) {
            let recommended_at = rec
                .as_ref()
                .filter(|r| r.recommended_time_min != t.time_min)
                .map(|r| {
                    local_to_utc(
                        tz,
                        date.and_time(
                            NaiveTime::from_hms_opt(
                                u32::from(r.recommended_time_min / 60),
                                u32::from(r.recommended_time_min % 60),
                                0,
                            )
                            .unwrap_or(NaiveTime::MIN),
                        ),
                    )
                });
            tasks.push(TimelineTask {
                task_id: t.id,
                name: t.name.clone(),
                provider: t.provider,
                at,
                recommended_at,
            });
        }
    }
    Ok(Timeline {
        date,
        start,
        end,
        timezone: tz.name().to_owned(),
        work,
        windows,
        tasks,
        now,
    })
}

// ----- insights -----------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InsightsBundle {
    pub insights: Insights,
    pub daily_tokens: Vec<umcore::db::DailyTokens>,
    pub profiles: Vec<(ProviderId, HourlyProfile)>,
    pub timezone: String,
}

#[tauri::command]
pub fn get_insights(state: State<'_, Shared>, range_days: i64) -> CmdResult<InsightsBundle> {
    let range = range_days.clamp(1, 365);
    let now = state.now();
    let db = state.db();
    let sched = db.effective_schedule(None).map_err(err)?;
    let tz = resolve_tz(sched.timezone.as_deref());
    let from = now - Duration::days(range * 2 + 1);
    let rows = db.observations(None, from, now).map_err(err)?;
    let activity = db.activity(None, from, now).map_err(err)?;
    let forecasts = db.forecasts(from).map_err(err)?;
    let work = schedule::expand_in(
        tz,
        &sched,
        &db.overrides("default").map_err(err)?,
        &db.availability().map_err(err)?,
        from,
        now,
    );
    let insights = analytics::insights(&rows, &activity, &forecasts, &work, tz, now, range);
    let profiles = ProviderId::ALL
        .iter()
        .filter_map(|p| {
            engine::learned_profile(&db, *p, tz, now)
                .ok()
                .map(|pr| (*p, pr))
        })
        .collect();
    let daily_tokens = db
        .daily_tokens(
            (now - Duration::days(range))
                .with_timezone(&tz)
                .date_naive(),
        )
        .map_err(err)?;
    Ok(InsightsBundle {
        insights,
        daily_tokens,
        profiles,
        timezone: tz.name().to_owned(),
    })
}

// ----- settings & data ----------------------------------------------------

#[tauri::command]
pub fn get_settings(state: State<'_, Shared>) -> AppSettings {
    state.settings()
}

#[tauri::command]
pub fn save_settings(
    app: AppHandle,
    state: State<'_, Shared>,
    settings: AppSettings,
) -> CmdResult<()> {
    state.save_settings(settings)?;
    changed(&app, &state);
    Ok(())
}

#[tauri::command]
pub fn get_launch_at_login(app: AppHandle) -> CmdResult<bool> {
    use tauri_plugin_autostart::ManagerExt;
    app.autolaunch().is_enabled().map_err(err)
}

#[tauri::command]
pub fn set_launch_at_login(app: AppHandle, enabled: bool) -> CmdResult<()> {
    use tauri_plugin_autostart::ManagerExt;
    let al = app.autolaunch();
    if enabled { al.enable() } else { al.disable() }.map_err(err)
}

#[tauri::command]
pub fn export_data(state: State<'_, Shared>, path: String) -> CmdResult<u64> {
    let v = state.db().export().map_err(err)?;
    let mut bytes = serde_json::to_vec_pretty(&serde_json::json!({
        "exportedAt": Utc::now(),
        "app": umcore::brand::APP_NAME,
        "version": umcore::brand::VERSION,
        "simulated": state.simulated,
        "data": v,
    }))
    .map_err(err)?;
    bytes.push(b'\n');
    std::fs::write(&path, &bytes).map_err(err)?;
    Ok(bytes.len() as u64)
}

#[tauri::command]
pub fn delete_all_data(app: AppHandle, state: State<'_, Shared>) -> CmdResult<()> {
    state.db().delete_all().map_err(err)?;
    let _ = std::fs::remove_dir_all(state.paths.reports());
    if !state.simulated {
        // Status line observations; the integration itself stays installed.
        let _ = std::fs::remove_dir_all(state.paths.claude_spool());
        let mut rt = state.runtime();
        rt.claude_last_record = None;
        rt.claude_ever_limits = false;
    }
    state.save_settings(AppSettings {
        onboarded: true,
        ..AppSettings::default()
    })?;
    changed(&app, &state);
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub name: String,
    pub version: String,
    pub data_dir: String,
    pub database_bytes: u64,
    pub simulated: bool,
    pub platform: String,
    pub counts: serde_json::Value,
}

#[tauri::command]
pub fn app_info(state: State<'_, Shared>) -> CmdResult<AppInfo> {
    let db_path = state.paths.database(state.simulated);
    let size = ["", "-wal"]
        .iter()
        .filter_map(|s| std::fs::metadata(format!("{}{s}", db_path.display())).ok())
        .map(|m| m.len())
        .sum();
    Ok(AppInfo {
        name: umcore::brand::APP_NAME.into(),
        version: umcore::brand::VERSION.into(),
        data_dir: state.paths.root.display().to_string(),
        database_bytes: size,
        simulated: state.simulated,
        platform: format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
        counts: state.db().counts().map_err(err)?,
    })
}

// ----- windows --------------------------------------------------------------

#[tauri::command]
pub fn open_main(app: AppHandle, section: Option<String>) {
    crate::tray::show_main(&app, section.as_deref());
}

#[tauri::command]
pub fn hide_popover(app: AppHandle) {
    crate::tray::hide_popover(&app);
}

#[tauri::command]
pub fn quit_app(app: AppHandle) {
    app.exit(0);
}

#[tauri::command]
pub fn set_ui_visible(app: AppHandle) {
    crate::tray::update_visibility(&app);
}

// ----- simulation -----------------------------------------------------------

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimInfo {
    pub scenario: Option<Scenario>,
    pub now: DateTime<Utc>,
    pub scenarios: Vec<(Scenario, String)>,
}

#[tauri::command]
pub fn sim_info(state: State<'_, Shared>) -> CmdResult<SimInfo> {
    if !state.simulated {
        return Err("not in simulation mode".into());
    }
    Ok(SimInfo {
        scenario: state
            .sim
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|w| w.scenario),
        now: state.now(),
        scenarios: Scenario::ALL
            .iter()
            .map(|s| (*s, s.label().to_owned()))
            .collect(),
    })
}

#[tauri::command]
pub fn sim_set_scenario(
    app: AppHandle,
    state: State<'_, Shared>,
    scenario: Scenario,
) -> CmdResult<()> {
    state.load_scenario(scenario)?;
    changed(&app, &state);
    Ok(())
}

#[tauri::command]
pub fn sim_advance(
    app: AppHandle,
    state: State<'_, Shared>,
    minutes: i64,
) -> CmdResult<DateTime<Utc>> {
    let clock = state.manual_clock.clone().ok_or("not in simulation mode")?;
    let minutes = minutes.clamp(1, 7 * 24 * 60);
    {
        let mut guard = state.sim.lock().unwrap_or_else(|e| e.into_inner());
        let world = guard.as_mut().ok_or("no scenario loaded")?;
        world
            .advance(Duration::minutes(minutes), &state.db())
            .map_err(err)?;
        clock.set(world.now);
    }
    state.poke();
    changed(&app, &state);
    Ok(state.now())
}

// ----- history import -------------------------------------------------------

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ImportRecord {
    /// When the full (first) import ran.
    pub imported_at: DateTime<Utc>,
    pub duration_ms: u64,
    pub summary: umcore::history_import::ImportSummary,
    /// Last automatic incremental sync (new or changed logs only).
    #[serde(default)]
    pub last_synced_at: Option<DateTime<Utc>>,
}

#[tauri::command]
pub fn history_import_status(state: State<'_, Shared>) -> Option<ImportRecord> {
    state.db().get_pref("history_import").ok().flatten()
}

/// Full import (button) or incremental sync (background, only after a first
/// import). Incremental runs happen once per new local day, re-read only
/// logs modified since the start of the previous sync's day, refresh Codex
/// daily totals, and never duplicate data.
pub async fn run_import(state: &Shared, incremental: bool) -> CmdResult<Option<ImportRecord>> {
    use umcore::history_import as hi;
    if state.simulated {
        return Err("History import is disabled in simulation mode.".into());
    }
    let prev: Option<ImportRecord> = state.db().get_pref("history_import").ok().flatten();
    if incremental && prev.is_none() {
        return Ok(None);
    }
    // Automatic syncs run once per new local day.
    if incremental {
        let tz = resolve_tz(
            state
                .db()
                .effective_schedule(None)
                .ok()
                .and_then(|s| s.timezone)
                .as_deref(),
        );
        let today = state.now().with_timezone(&tz).date_naive();
        let last = prev.as_ref().map(|p| {
            p.last_synced_at
                .unwrap_or(p.imported_at)
                .with_timezone(&tz)
                .date_naive()
        });
        if last.is_some_and(|d| d >= today) {
            return Ok(None);
        }
    }
    let started = std::time::Instant::now();
    let now = state.now();
    let last_tokens: Option<DateTime<Utc>> =
        state.db().get_pref("codex_tokens_synced_at").ok().flatten();
    let want_tokens = !incremental || last_tokens.is_none_or(|t| now - t >= Duration::hours(12));
    let codex_tokens = {
        let exe = state.runtime().codex_exe.clone();
        if want_tokens && exe.is_some() {
            let mut m = state.codex.lock().await;
            m.set_executable(exe);
            m.read_token_usage(now).await.ok()
        } else {
            None
        }
    };
    let shared = state.clone();
    tauri::async_runtime::spawn_blocking(move || -> CmdResult<Option<ImportRecord>> {
        let tz = resolve_tz(
            shared
                .db()
                .effective_schedule(None)
                .ok()
                .and_then(|s| s.timezone)
                .as_deref(),
        );
        // Incremental window: from local midnight of the previous sync, so
        // every day from there on is re-read completely.
        let cutoff_day = prev.as_ref().filter(|_| incremental).map(|p| {
            (p.last_synced_at.unwrap_or(p.imported_at) - Duration::minutes(10))
                .with_timezone(&tz)
                .date_naive()
        });
        let since = cutoff_day.map(|d| {
            let t = local_to_utc(tz, d.and_time(NaiveTime::MIN));
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(t.timestamp().max(0) as u64)
        });
        let codex = hi::scan_codex_files(&hi::files_modified_since(&hi::codex_log_dirs(), since));
        let claude =
            hi::scan_claude_files(&hi::files_modified_since(&hi::claude_log_dirs(), since));
        let tokens_ok = codex_tokens.is_some();
        let mut db = shared.db();
        let summary =
            hi::apply(&mut db, codex, claude, codex_tokens, tz, cutoff_day).map_err(err)?;
        let rec = match (incremental, prev) {
            (true, Some(p)) => ImportRecord {
                last_synced_at: Some(now),
                ..p
            },
            _ => ImportRecord {
                imported_at: now,
                duration_ms: started.elapsed().as_millis() as u64,
                summary,
                last_synced_at: Some(now),
            },
        };
        db.set_pref("history_import", &rec).map_err(err)?;
        if tokens_ok {
            db.set_pref("codex_tokens_synced_at", &now).map_err(err)?;
        }
        // New activity immediately reshapes the learned schedule.
        let _ = engine::refresh_learned_schedule(&db, now);
        Ok(Some(rec))
    })
    .await
    .map_err(err)?
}

/// One click: scan local Codex/Claude logs, fetch Codex's daily totals, and
/// import everything. Afterwards the service keeps it in sync automatically.
#[tauri::command]
pub async fn import_history(app: AppHandle, state: State<'_, Shared>) -> CmdResult<ImportRecord> {
    let rec = run_import(state.inner(), false)
        .await?
        .ok_or("import failed")?;
    changed(&app, &state);
    Ok(rec)
}

// ----- updates --------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub current_version: String,
    /// `None` when already up to date.
    pub available: Option<String>,
    pub notes: Option<String>,
    pub checked_at: DateTime<Utc>,
}

/// Ask GitHub Releases for a newer signed build.
pub async fn check_update_inner(app: &AppHandle) -> CmdResult<UpdateInfo> {
    use tauri_plugin_updater::UpdaterExt;
    let update = app.updater().map_err(err)?.check().await.map_err(err)?;
    let info = UpdateInfo {
        current_version: umcore::brand::VERSION.into(),
        available: update.as_ref().map(|u| u.version.clone()),
        notes: update.as_ref().and_then(|u| u.body.clone()),
        checked_at: Utc::now(),
    };
    let state = app.state::<Shared>();
    let _ = state.db().set_pref("update_info", &info);
    Ok(info)
}

#[tauri::command]
pub async fn check_update(app: AppHandle) -> CmdResult<UpdateInfo> {
    check_update_inner(&app).await
}

/// Download, verify (signature) and install the update, then restart.
#[tauri::command]
pub async fn install_update(app: AppHandle) -> CmdResult<()> {
    use tauri_plugin_updater::UpdaterExt;
    let Some(update) = app.updater().map_err(err)?.check().await.map_err(err)? else {
        return Err("Already up to date.".into());
    };
    update
        .download_and_install(|_, _| {}, || {})
        .await
        .map_err(err)?;
    app.restart();
}
