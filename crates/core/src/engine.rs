//! Glue between persistence and the pure planning modules: builds
//! dashboards, forecasts and recommendations from stored data. Contains no
//! UI, OS or provider-process code.

use crate::analytics::{self, build_profile, HourlyProfile, ProfileParams};
use crate::db::{Db, ForecastRecord};
use crate::forecast::{self, ShortTermForecast, WeeklyForecast};
use crate::model::{
    evaluate_window, FreshnessPolicy, ProviderId, ProviderStatus, WindowKind, WindowState,
    WindowView,
};
use crate::optimizer::{
    self, ActiveWindow, Confidence, RecommendInput, Recommendation, SimContext, STEP_MINUTES,
};
use crate::schedule::{self, local_to_utc, resolve_tz, Interval};
use crate::tasks::{TaskAction, TaskDef};
use chrono::{DateTime, Datelike, Duration, NaiveTime, Timelike, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderDashboard {
    pub status: ProviderStatus,
    pub windows: Vec<WindowView>,
    pub short_term: Option<WindowView>,
    pub weekly: Option<WindowView>,
    pub short_forecast: Option<ShortTermForecast>,
    pub weekly_forecast: Option<WeeklyForecast>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NextTask {
    pub task_id: i64,
    pub name: String,
    pub provider: ProviderId,
    pub at: DateTime<Utc>,
    pub action: TaskAction,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dashboard {
    pub now: DateTime<Utc>,
    pub simulated: bool,
    pub providers: Vec<ProviderDashboard>,
    pub next_task: Option<NextTask>,
    pub paused_until: Option<DateTime<Utc>>,
    pub on_vacation: bool,
    pub today_work: Vec<Interval>,
    pub next_work: Option<Interval>,
    pub timezone: String,
}

/// The most constraining active window of a kind (highest usage), falling
/// back to the most recent observation of that kind.
pub fn primary_window(views: &[WindowView], kind: WindowKind) -> Option<WindowView> {
    let of_kind: Vec<_> = views.iter().filter(|v| v.window.kind == kind).collect();
    of_kind
        .iter()
        .filter(|v| v.state == WindowState::Active)
        .max_by(|a, b| {
            a.current_used_percent
                .unwrap_or(0.0)
                .partial_cmp(&b.current_used_percent.unwrap_or(0.0))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .or_else(|| of_kind.iter().max_by_key(|v| v.window.observed_at))
        .map(|v| (*v).clone())
}

pub fn provider_views(
    db: &Db,
    provider: ProviderId,
    now: DateTime<Utc>,
) -> crate::db::Result<Vec<WindowView>> {
    let policy = FreshnessPolicy::default();
    let windows = db.latest_windows(provider)?;
    let newest_report = windows.iter().map(|w| w.observed_at).max();
    Ok(windows
        .iter()
        .map(|w| {
            let mut v = evaluate_window(w, now, &policy);
            // A report newer than this window's reset that omitted the window
            // means the provider has no active window of this kind.
            let reported_after_reset = matches!((w.reset_at, newest_report), (Some(r), Some(n)) if n > r && n > w.observed_at);
            if v.state == WindowState::Reset && reported_after_reset {
                v.state = WindowState::NotStarted;
                v.current_used_percent = Some(0.0);
                v.remaining_percent = Some(100.0);
                v.freshness = policy.classify(newest_report.unwrap_or(w.observed_at), now);
            }
            v
        })
        .collect())
}

pub fn provider_dashboard(
    db: &Db,
    status: ProviderStatus,
    now: DateTime<Utc>,
) -> crate::db::Result<ProviderDashboard> {
    let views = provider_views(db, status.provider, now)?;
    let short = primary_window(&views, WindowKind::ShortTerm);
    let weekly = primary_window(&views, WindowKind::Weekly);
    let rows = db.observations(Some(status.provider), now - Duration::days(15), now)?;
    let short_forecast = short
        .as_ref()
        .map(|v| forecast::short_term(v, &forecast::instance_points(&rows, v), now));
    let segments = analytics::consumption_segments(&rows);
    let weekly_forecast = weekly.as_ref().map(|v| forecast::weekly(v, &segments, now));
    // Remember the first exhaustion prediction per window instance so the
    // accuracy of what we told the user can be measured later.
    if let (Some(v), Some(f)) = (&short, &short_forecast) {
        if let (Some(reset), Some(used)) = (v.window.reset_at, v.current_used_percent) {
            let predicted = match f {
                ShortTermForecast::RunsOut { at, .. } => Some(Some(*at)),
                ShortTermForecast::LastsUntilReset { .. } => Some(None),
                _ => None,
            };
            if let Some(p) = predicted {
                db.record_forecast(&ForecastRecord {
                    provider: status.provider,
                    window_id: v.window.window_id.clone(),
                    reset_at: reset,
                    created_at: now,
                    used_at_prediction: used,
                    predicted_exhaust_at: p,
                    outcome: None,
                })?;
            }
        }
    }
    Ok(ProviderDashboard {
        status,
        windows: views,
        short_term: short,
        weekly,
        short_forecast,
        weekly_forecast,
    })
}

pub fn dashboard(
    db: &Db,
    statuses: Vec<ProviderStatus>,
    now: DateTime<Utc>,
    simulated: bool,
) -> crate::db::Result<Dashboard> {
    let mut providers = Vec::new();
    for s in statuses {
        providers.push(provider_dashboard(db, s, now)?);
    }
    let sched = db.effective_schedule(None)?;
    let overrides = db.overrides("default")?;
    let avail = db.availability()?;
    let tz = resolve_tz(sched.timezone.as_deref());
    let local_today = now.with_timezone(&tz).date_naive();
    let day_start = local_to_utc(tz, local_today.and_time(NaiveTime::MIN));
    let today_work = schedule::expand_in(
        tz,
        &sched,
        &overrides,
        &avail,
        day_start,
        day_start + Duration::days(1),
    );
    let next_work = schedule::expand_in(
        tz,
        &sched,
        &overrides,
        &avail,
        now,
        now + Duration::days(14),
    )
    .into_iter()
    .next();
    let next_task = db
        .tasks()?
        .into_iter()
        .filter(|t| t.enabled)
        .filter_map(|t| {
            let at = if t.mode == crate::tasks::SchedulingMode::Dynamic {
                plan_primer(db, &t, now).ok().and_then(|p| p.next_at)
            } else {
                t.next_occurrence(now)
            };
            at.map(|at| (t, at))
        })
        .min_by_key(|(_, at)| *at)
        .map(|(t, at)| NextTask {
            task_id: t.id,
            name: t.name,
            provider: t.provider,
            at,
            action: t.action,
        });
    Ok(Dashboard {
        now,
        simulated,
        providers,
        next_task,
        paused_until: avail.paused_until.filter(|p| *p > now),
        on_vacation: avail.on_vacation(local_today),
        today_work,
        next_work,
        timezone: tz.name().to_owned(),
    })
}

/// Re-learn the work schedule from the last six weeks of activity and store
/// it. Returns the new schedule, or `None` if there isn't enough activity.
pub fn refresh_learned_schedule(
    db: &Db,
    now: DateTime<Utc>,
) -> crate::db::Result<Option<crate::schedule_learn::LearnedSchedule>> {
    use crate::schedule_learn::{learn_schedule, LearnParams};
    let params = LearnParams::default();
    let manual_tz = db.work_schedule("default")?.and_then(|s| s.timezone);
    let tz = resolve_tz(manual_tz.as_deref());
    let activity = db.activity(None, now - Duration::days(params.lookback_days + 2), now)?;
    let learned = learn_schedule(&activity, tz, manual_tz, now, &params);
    if learned.is_some() {
        db.set_learned_schedule(learned.as_ref())?;
    }
    Ok(learned)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskPlan {
    pub task_id: i64,
    pub decision: crate::primer::PrimerDecision,
    /// When the task is expected to run next (now, a planned time, or none).
    pub next_at: Option<DateTime<Utc>>,
    pub runs_today: usize,
    pub max_runs: u8,
}

/// Plan a *dynamic* task right now: run, wait for a better time, or idle.
pub fn plan_primer(db: &Db, task: &TaskDef, now: DateTime<Utc>) -> crate::db::Result<TaskPlan> {
    use crate::db::RunStatus;
    use crate::primer::{decide, PrimerDecision, PrimerInput};
    let sched = db.effective_schedule(Some(task.provider))?;
    let tz = resolve_tz(task.timezone.as_deref().or(sched.timezone.as_deref()));
    let today = now.with_timezone(&tz).date_naive();
    let tasks = db.tasks()?;
    let provider_of = |id: i64| tasks.iter().find(|t| t.id == id).map(|t| t.provider);
    let recent_runs = db.runs(None, 100)?;
    let runs_today = recent_runs
        .iter()
        .filter(|r| r.task_id == task.id && r.trigger == "dynamic")
        .filter(|r| {
            matches!(
                r.status,
                RunStatus::Succeeded | RunStatus::Running | RunStatus::Reminded
            )
        })
        .filter(|r| r.scheduled_for.with_timezone(&tz).date_naive() == today)
        .count();
    let mut plan = TaskPlan {
        task_id: task.id,
        decision: PrimerDecision::Idle {
            reason: String::new(),
        },
        next_at: None,
        runs_today,
        max_runs: task.max_runs_per_day,
    };
    let idle = |plan: &mut TaskPlan, reason: &str| {
        plan.decision = PrimerDecision::Idle {
            reason: reason.to_owned(),
        }
    };
    let avail = db.availability()?;
    if !task.enabled {
        idle(&mut plan, "Disabled.");
        return Ok(plan);
    }
    if avail.is_paused(now) {
        idle(&mut plan, "Scheduled tasks are paused.");
        return Ok(plan);
    }
    if runs_today >= usize::from(task.max_runs_per_day) {
        idle(
            &mut plan,
            &format!(
                "Already ran {runs_today} times today (limit {}).",
                task.max_runs_per_day
            ),
        );
        return Ok(plan);
    }
    let views = provider_views(db, task.provider, now)?;
    let short = primary_window(&views, WindowKind::ShortTerm);
    let weekly = primary_window(&views, WindowKind::Weekly);
    if !views.is_empty() && short.is_none() {
        idle(
            &mut plan,
            "Your plan reports no short-term window, so starting one early doesn't help.",
        );
        return Ok(plan);
    }
    let window_minutes = short
        .as_ref()
        .and_then(|v| v.window.duration_minutes)
        .unwrap_or(300);
    // Active window: observed, or inferred from one of our own recent runs
    // (headless runs don't update Claude Code's status line).
    let observed = short
        .as_ref()
        .filter(|v| v.state == WindowState::Active)
        .and_then(|v| {
            Some(ActiveWindow {
                reset_at: v.window.reset_at?,
                used: v.current_used_percent.unwrap_or(0.0),
            })
        });
    let inferred = recent_runs
        .iter()
        .filter(|r| provider_of(r.task_id) == Some(task.provider))
        .filter(|r| matches!(r.status, RunStatus::Succeeded | RunStatus::Running))
        .filter_map(|r| r.started_at)
        .filter(|s| *s + Duration::minutes(window_minutes) > now)
        .max()
        .map(|s| ActiveWindow {
            reset_at: s + Duration::minutes(window_minutes),
            used: task.estimated_cost_percent.unwrap_or(5.0),
        });
    let initial_window = observed.or(inferred);

    let profile = learned_profile(db, task.provider, tz, now)?;
    let start = now - Duration::seconds(now.timestamp().rem_euclid(STEP_MINUTES * 60));
    let end = start + Duration::hours(24);
    let overrides = db.overrides("default")?;
    let work = schedule::expand_in(tz, &sched, &overrides, &avail, start, end);
    let steps = ((end - start).num_minutes() / STEP_MINUTES) as usize;
    let rate = (0..steps)
        .map(|i| profile.rate_at(tz, start + Duration::minutes(i as i64 * STEP_MINUTES)))
        .collect();
    let weekly_per_short = profile
        .weekly_per_short
        .unwrap_or(analytics::DEFAULT_WEEKLY_PER_SHORT);
    let ctx = SimContext {
        start,
        end,
        work,
        rate_per_hour: rate,
        window_minutes,
        initial_window,
        weekly_remaining: weekly.and_then(|v| v.remaining_percent),
        weekly_per_short,
    };
    let (lo, hi) = task.bounds.unwrap_or(crate::tasks::DEFAULT_DYNAMIC_BOUNDS);
    let allowed_sched = schedule::WorkSchedule {
        timezone: Some(tz.name().to_owned()),
        days: std::array::from_fn(|i| schedule::DaySchedule {
            enabled: task.weekdays[i],
            sessions: vec![schedule::WorkSession::new(lo, hi.max(lo + 1))],
        }),
    };
    let allowed = schedule::expand_in(tz, &allowed_sched, &[], &Default::default(), start, end);
    plan.decision = decide(&PrimerInput {
        now,
        ctx: &ctx,
        cv: profile.daily_cv,
        cost: task.estimated_cost_percent.unwrap_or(5.0),
        duration_minutes: 10,
        allowed: &allowed,
        min_gain_minutes: 10.0,
        max_lookahead: Duration::hours(12),
        tz,
    });
    plan.next_at = match &plan.decision {
        PrimerDecision::RunNow { .. } => Some(now),
        PrimerDecision::Wait { at, .. } => Some(*at),
        PrimerDecision::Idle { .. } => None,
    };
    Ok(plan)
}

pub fn work_hour_matrix(sched: &schedule::WorkSchedule) -> [[bool; 24]; 7] {
    let mut m = [[false; 24]; 7];
    for (d, day) in sched.days.iter().enumerate() {
        if !day.enabled {
            continue;
        }
        for s in &day.sessions {
            let len = s.length_minutes();
            let mut minute = i64::from(s.start_min);
            while minute < i64::from(s.start_min) + len {
                let dd = (d + (minute / 1440) as usize) % 7;
                m[dd][((minute % 1440) / 60) as usize] = true;
                minute += 30;
            }
        }
    }
    m
}

pub fn learned_profile(
    db: &Db,
    provider: ProviderId,
    tz: Tz,
    now: DateTime<Utc>,
) -> crate::db::Result<HourlyProfile> {
    let params = ProfileParams::default();
    let rows = db.observations(
        Some(provider),
        now - Duration::days(params.lookback_days + 1),
        now,
    )?;
    let activity = db.activity(
        Some(provider),
        now - Duration::days(params.lookback_days + 1),
        now,
    )?;
    let segs = analytics::consumption_segments(&rows);
    let p = build_profile(provider, &segs, &activity, tz, now, &params);
    if p.cold_start {
        let sched = db.effective_schedule(Some(provider))?;
        // Prefer when you actually worked (e.g. imported history) over the
        // configured schedule.
        let mut cold = HourlyProfile::cold_start_from_activity(
            &activity,
            provider,
            tz,
            now,
            params.lookback_days,
        )
        .unwrap_or_else(|| HourlyProfile::cold_start(&work_hour_matrix(&sched)));
        cold.days_observed = p.days_observed;
        cold.weekly_per_short = p.weekly_per_short;
        return Ok(cold);
    }
    Ok(p)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannerSettings {
    pub horizon_days: usize,
    pub min_improvement_minutes: f64,
    pub min_improvement_ratio: f64,
    pub min_confidence: Confidence,
    /// Default search range before the first work session when a task has
    /// no explicit boundaries (minutes).
    pub default_lead_minutes: u16,
    /// Max shift per automatic adjustment in adaptive mode (minutes).
    pub adaptive_max_shift: u16,
}

impl Default for PlannerSettings {
    fn default() -> Self {
        Self {
            horizon_days: 7,
            min_improvement_minutes: 15.0,
            min_improvement_ratio: 0.15,
            min_confidence: Confidence::Medium,
            default_lead_minutes: 4 * 60,
            adaptive_max_shift: 60,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskRecommendation {
    pub task_id: i64,
    pub task_name: String,
    pub provider: ProviderId,
    pub recommendation: Option<Recommendation>,
    /// Why no recommendation could be computed.
    pub unavailable_reason: Option<String>,
    pub bounds: (u16, u16),
    pub profile_days: usize,
    pub cold_start: bool,
}

/// Build per-day simulation contexts for the next `horizon` days starting at
/// tomorrow's local midnight (today is already in progress and its active
/// window is handled by the live forecast).
#[allow(clippy::too_many_arguments)]
pub fn build_contexts(
    db: &Db,
    provider: ProviderId,
    profile: &HourlyProfile,
    tz: Tz,
    now: DateTime<Utc>,
    horizon: usize,
    window_minutes: i64,
    weekly_view: Option<&WindowView>,
) -> crate::db::Result<(Vec<SimContext>, Vec<DateTime<Utc>>)> {
    let sched = db.effective_schedule(Some(provider))?;
    let overrides = db.overrides("default")?;
    let avail = db.availability()?;
    let tomorrow = now.with_timezone(&tz).date_naive() + Duration::days(1);
    let weekly_per_short = profile
        .weekly_per_short
        .unwrap_or(analytics::DEFAULT_WEEKLY_PER_SHORT);
    let mut ctxs = Vec::new();
    let mut mids = Vec::new();
    for d in 0..horizon {
        let date = tomorrow + Duration::days(d as i64);
        let start = local_to_utc(tz, date.and_time(NaiveTime::MIN));
        let end = local_to_utc(tz, (date + Duration::days(1)).and_time(NaiveTime::MIN));
        let work = schedule::expand_in(tz, &sched, &overrides, &avail, start, end);
        let steps = ((end - start).num_minutes() / STEP_MINUTES) as usize;
        let rate = (0..steps)
            .map(|i| profile.rate_at(tz, start + Duration::minutes(i as i64 * STEP_MINUTES)))
            .collect();
        // Weekly allowance only constrains days before the weekly reset.
        let weekly_remaining = weekly_view.and_then(|v| {
            let reset = v.window.reset_at?;
            if start >= reset {
                return None;
            }
            v.remaining_percent.map(|rem| {
                // Approximate: spread expected consumption before this day.
                let prior_days = d as f64;
                let expected_daily = profile.mean_active_day.max(0.0) * weekly_per_short;
                (rem - prior_days * expected_daily).max(0.0)
            })
        });
        ctxs.push(SimContext {
            start,
            end,
            work,
            rate_per_hour: rate,
            window_minutes,
            initial_window: None::<ActiveWindow>,
            weekly_remaining,
            weekly_per_short,
        });
        mids.push(start);
    }
    Ok((ctxs, mids))
}

pub fn recommend_for_task(
    db: &Db,
    task: &TaskDef,
    now: DateTime<Utc>,
    settings: &PlannerSettings,
) -> crate::db::Result<TaskRecommendation> {
    let sched = db.effective_schedule(Some(task.provider))?;
    let tz = resolve_tz(task.timezone.as_deref().or(sched.timezone.as_deref()));
    let views = provider_views(db, task.provider, now)?;
    let short = primary_window(&views, WindowKind::ShortTerm);
    let weekly = primary_window(&views, WindowKind::Weekly);
    let has_any_data = !views.is_empty();
    let profile = learned_profile(db, task.provider, tz, now)?;
    let bounds = task
        .bounds
        .unwrap_or_else(|| default_bounds(&sched, task.time_min, settings.default_lead_minutes));
    let mut out = TaskRecommendation {
        task_id: task.id,
        task_name: task.name.clone(),
        provider: task.provider,
        recommendation: None,
        unavailable_reason: None,
        bounds,
        profile_days: profile.days_observed,
        cold_start: profile.cold_start,
    };
    if has_any_data && short.is_none() {
        out.unavailable_reason = Some(format!(
            "Your {} plan reports no short-term window, so task timing does not affect interruptions; only the weekly budget matters.",
            task.provider.display_name()
        ));
        return Ok(out);
    }
    let window_minutes = short
        .as_ref()
        .and_then(|v| v.window.duration_minutes)
        .unwrap_or(300);
    let (ctxs, mids) = build_contexts(
        db,
        task.provider,
        &profile,
        tz,
        now,
        settings.horizon_days,
        window_minutes,
        weekly.as_ref(),
    )?;
    let runs_on: Vec<bool> = mids
        .iter()
        .map(|m| {
            task.weekdays[m
                .with_timezone(&tz)
                .date_naive()
                .weekday()
                .num_days_from_monday() as usize]
        })
        .collect();
    if !runs_on.iter().any(|r| *r) {
        out.unavailable_reason = Some("The task does not run in the next week.".into());
        return Ok(out);
    }
    let input = RecommendInput {
        days: &ctxs,
        day_midnights: &mids,
        runs_on: &runs_on,
        baseline_time_min: task.time_min,
        bounds,
        duration_minutes: 10,
        cost: task.estimated_cost_percent.unwrap_or(5.0),
        cv: profile.daily_cv,
        days_observed: profile.days_observed,
        cold_start: profile.cold_start,
        min_improvement_minutes: settings.min_improvement_minutes,
        min_improvement_ratio: settings.min_improvement_ratio,
        min_confidence: settings.min_confidence,
    };
    out.recommendation = Some(optimizer::recommend(&input));
    Ok(out)
}

/// Without explicit boundaries, search from `lead` minutes before the
/// earliest work start up to the later of that start and the current time.
pub fn default_bounds(sched: &schedule::WorkSchedule, current: u16, lead: u16) -> (u16, u16) {
    let earliest = sched
        .days
        .iter()
        .filter(|d| d.enabled)
        .flat_map(|d| d.sessions.iter().map(|s| s.start_min))
        .min()
        .unwrap_or(9 * 60);
    let lo = earliest.saturating_sub(lead).min(current);
    let hi = earliest.max(current).min(24 * 60 - 1);
    (lo, hi)
}

/// Local minute-of-day of a UTC time.
pub fn local_minute(tz: Tz, t: DateTime<Utc>) -> u16 {
    let l = t.with_timezone(&tz);
    (l.hour() * 60 + l.minute()) as u16
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ConnectionState, DataSource, UsageSnapshot, UsageWindow};
    use crate::providers::capabilities;
    use crate::tasks::{SchedulingMode, TaskTemplate};
    use chrono::TimeZone;

    fn status(p: ProviderId) -> ProviderStatus {
        ProviderStatus {
            provider: p,
            display_name: p.display_name().into(),
            installed: true,
            executable: None,
            version: None,
            connection: ConnectionState::Connected,
            plan: None,
            capabilities: capabilities(p),
            last_observation_at: None,
            last_error: None,
            simulated: false,
        }
    }

    #[test]
    fn dashboard_without_data_is_unknown_not_zero() {
        let db = Db::open_in_memory().unwrap();
        let now = Utc.with_ymd_and_hms(2026, 6, 1, 10, 0, 0).unwrap();
        let d = dashboard(&db, vec![status(ProviderId::Claude)], now, false).unwrap();
        assert!(d.providers[0].short_term.is_none());
        assert!(d.providers[0].short_forecast.is_none());
    }

    #[test]
    fn dashboard_picks_most_constrained_window() {
        let db = Db::open_in_memory().unwrap();
        let now = Utc.with_ymd_and_hms(2026, 6, 1, 10, 0, 0).unwrap();
        let mk = |id: &str, used: f64| UsageWindow {
            provider: ProviderId::Codex,
            window_id: id.into(),
            kind: WindowKind::ShortTerm,
            duration_minutes: Some(300),
            used_percent: Some(used),
            reset_at: Some(now + Duration::hours(2)),
            observed_at: now,
            source: DataSource::CodexAppServer,
        };
        db.record_snapshot(&UsageSnapshot {
            provider: ProviderId::Codex,
            observed_at: now,
            windows: vec![mk("a.primary", 20.0), mk("b.primary", 70.0)],
            plan: None,
        })
        .unwrap();
        let d = dashboard(&db, vec![status(ProviderId::Codex)], now, false).unwrap();
        assert_eq!(
            d.providers[0].short_term.as_ref().unwrap().window.window_id,
            "b.primary"
        );
    }

    #[test]
    fn cold_start_recommendation_for_task() {
        let db = Db::open_in_memory().unwrap();
        let now = Utc.with_ymd_and_hms(2026, 6, 1, 10, 0, 0).unwrap(); // Monday
        let task = TaskDef {
            id: 1,
            name: "Brief".into(),
            provider: ProviderId::Claude,
            template: TaskTemplate::MorningBriefing,
            prompt: "x".into(),
            working_dir: Some(".".into()),
            time_min: 9 * 60,
            weekdays: [true, true, true, true, true, false, false],
            timezone: Some("UTC".into()),
            mode: SchedulingMode::Assisted,
            bounds: None,
            estimated_cost_percent: Some(5.0),
            action: TaskAction::Run,
            enabled: true,
            catch_up_minutes: 60,
            timeout_minutes: 15,
            max_runs_per_day: 3,
        };
        let mut s = schedule::WorkSchedule {
            timezone: Some("UTC".into()),
            ..Default::default()
        };
        s.days[0].sessions = vec![schedule::WorkSession::hm(9, 0, 17, 0)];
        db.set_work_schedule("default", &s, now).unwrap();
        let r = recommend_for_task(&db, &task, now, &PlannerSettings::default()).unwrap();
        assert!(r.cold_start);
        let rec = r.recommendation.unwrap();
        assert_eq!(
            rec.verdict,
            optimizer::Verdict::Suggestion,
            "{}",
            rec.explanation
        );
        assert!(rec.recommended_time_min < 9 * 60);
        assert_eq!(r.bounds, (5 * 60, 9 * 60));
    }

    #[test]
    fn dynamic_task_plans_and_respects_daily_cap() {
        use crate::db::RunStatus;
        let mut db = Db::open_in_memory().unwrap();
        let now = Utc.with_ymd_and_hms(2026, 6, 3, 5, 0, 0).unwrap();
        let mut world = crate::sim::SimWorld::new(crate::sim::Scenario::NoActiveWindow, now);
        world.seed_history(&mut db, 30).unwrap();
        db.set_work_schedule("default", &world.schedule(), now)
            .unwrap();
        let mut task = world.tasks(".")[0].clone();
        task.mode = SchedulingMode::Dynamic;
        task.weekdays = [true; 7];
        task.bounds = None;
        task.id = db.save_task(&task, now).unwrap();
        let plan = plan_primer(&db, &task, now).unwrap();
        assert_eq!(plan.max_runs, 3);
        assert_eq!(plan.runs_today, 0);
        // Hit the cap: three dynamic runs today.
        for m in 0..3 {
            let id = db
                .claim_run(
                    task.id,
                    now - Duration::minutes(10 + m),
                    "dynamic",
                    RunStatus::Succeeded,
                )
                .unwrap()
                .unwrap();
            db.update_run(
                id,
                RunStatus::Succeeded,
                Some(now - Duration::hours(6)),
                None,
                None,
                None,
                None,
                None,
                None,
            )
            .unwrap();
        }
        let capped = plan_primer(&db, &task, now).unwrap();
        assert_eq!(capped.runs_today, 3);
        assert!(matches!(
            capped.decision,
            crate::primer::PrimerDecision::Idle { .. }
        ));
        assert!(capped.next_at.is_none());
    }

    #[test]
    fn recent_own_run_counts_as_active_window() {
        use crate::db::RunStatus;
        let db = Db::open_in_memory().unwrap();
        let now = Utc.with_ymd_and_hms(2026, 6, 3, 8, 0, 0).unwrap();
        let mut task = TaskDef {
            id: 0,
            name: "Brief".into(),
            provider: ProviderId::Claude,
            template: TaskTemplate::MorningBriefing,
            prompt: "x".into(),
            working_dir: Some(".".into()),
            time_min: 0,
            weekdays: [true; 7],
            timezone: Some("UTC".into()),
            mode: SchedulingMode::Dynamic,
            bounds: None,
            estimated_cost_percent: Some(5.0),
            action: TaskAction::Run,
            enabled: true,
            catch_up_minutes: 60,
            timeout_minutes: 15,
            max_runs_per_day: 3,
        };
        task.id = db.save_task(&task, now).unwrap();
        let id = db
            .claim_run(
                task.id,
                now - Duration::hours(1),
                "dynamic",
                RunStatus::Running,
            )
            .unwrap()
            .unwrap();
        db.update_run(
            id,
            RunStatus::Succeeded,
            Some(now - Duration::hours(1)),
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let plan = plan_primer(&db, &task, now).unwrap();
        match plan.decision {
            crate::primer::PrimerDecision::Idle { reason } => {
                assert!(reason.contains("already active"), "{reason}")
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn window_dropped_after_reset_means_not_started() {
        let db = Db::open_in_memory().unwrap();
        let t0 = Utc.with_ymd_and_hms(2026, 6, 1, 8, 0, 0).unwrap();
        let w = |id: &str, kind, dur, used, reset, at| UsageWindow {
            provider: ProviderId::Claude,
            window_id: id.into(),
            kind,
            duration_minutes: Some(dur),
            used_percent: Some(used),
            reset_at: Some(reset),
            observed_at: at,
            source: DataSource::ClaudeStatusLine,
        };
        let five = w(
            "five_hour",
            WindowKind::ShortTerm,
            300,
            60.0,
            t0 + Duration::hours(2),
            t0,
        );
        let week = w(
            "seven_day",
            WindowKind::Weekly,
            10080,
            20.0,
            t0 + Duration::days(3),
            t0,
        );
        db.record_snapshot(&UsageSnapshot {
            provider: ProviderId::Claude,
            observed_at: t0,
            windows: vec![five, week.clone()],
            plan: None,
        })
        .unwrap();
        // Before any newer report: reset passed, state unknown.
        let later = t0 + Duration::hours(10);
        let v = provider_views(&db, ProviderId::Claude, later).unwrap();
        assert_eq!(
            v.iter()
                .find(|x| x.window.window_id == "five_hour")
                .unwrap()
                .state,
            WindowState::Reset
        );
        // A newer report without five_hour: no window running, full allowance.
        let week2 = UsageWindow {
            used_percent: Some(29.0),
            observed_at: later - Duration::minutes(11),
            ..week
        };
        db.record_snapshot(&UsageSnapshot {
            provider: ProviderId::Claude,
            observed_at: week2.observed_at,
            windows: vec![week2],
            plan: None,
        })
        .unwrap();
        let v = provider_views(&db, ProviderId::Claude, later).unwrap();
        let f = v
            .iter()
            .find(|x| x.window.window_id == "five_hour")
            .unwrap();
        assert_eq!(f.state, WindowState::NotStarted);
        assert_eq!(f.remaining_percent, Some(100.0));
    }

    #[test]
    fn work_matrix_handles_overnight() {
        let mut s = schedule::WorkSchedule::default();
        for d in s.days.iter_mut() {
            d.enabled = false;
        }
        s.days[6] = schedule::DaySchedule {
            enabled: true,
            sessions: vec![schedule::WorkSession::hm(23, 0, 1, 0)],
        };
        let m = work_hour_matrix(&s);
        assert!(m[6][23]);
        assert!(m[0][0], "Sunday overnight spills into Monday 00:00");
        assert!(!m[0][1]);
    }
}
