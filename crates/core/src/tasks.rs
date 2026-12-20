//! User-approved recurring tasks: occurrence generation, duplicate
//! prevention, missed-run reconciliation after sleep or restart, and the
//! pre-flight checks performed before anything runs.

use crate::model::{Freshness, ProviderId, WindowKind, WindowState, WindowView};
use crate::schedule::{local_to_utc, resolve_tz, AvailabilityState};
use chrono::{DateTime, Datelike, Duration, NaiveTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SchedulingMode {
    /// Runs exactly when the user said.
    Manual,
    /// The app recommends times; the user approves each change.
    Assisted,
    /// The app may move the time within `bounds` on its own.
    Adaptive,
    /// No fixed time: re-planned continuously through the day. The task runs
    /// whenever starting a usage window *now* is expected to save working
    /// time (up to `max_runs_per_day`, inside `bounds` on `weekdays`).
    Dynamic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskAction {
    /// Run headlessly through the provider's documented CLI mode.
    Run,
    /// Only show a native reminder.
    Remind,
}

/// What a task asks the provider to do. Templates are read-only by design.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskTemplate {
    CommitSummary,
    TaskReview,
    CiFailures,
    PullRequestReview,
    MorningBriefing,
    Custom,
}

impl TaskTemplate {
    pub fn default_prompt(self) -> &'static str {
        match self {
            TaskTemplate::CommitSummary => "Summarize the commits made in this repository during the last 24 hours. Group them by area, note anything that looks risky or unfinished, and keep it under 300 words. Do not modify any files.",
            TaskTemplate::TaskReview => "Review the outstanding development tasks in this repository (TODO/FIXME comments, open checklists in docs, failing or skipped tests). Produce a short prioritized list. Do not modify any files.",
            TaskTemplate::CiFailures => "Look at the most recent CI configuration and any local test or build logs in this repository and summarize likely causes of recent failures. Do not modify any files.",
            TaskTemplate::PullRequestReview => "Review the changes on the current branch compared with the default branch. Point out bugs, missing tests and unclear code, most important first. Do not modify any files.",
            TaskTemplate::MorningBriefing => "Prepare a short morning development briefing for this repository: what changed recently, what is in progress, and what to look at first today. Do not modify any files.",
            TaskTemplate::Custom => "",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TaskTemplate::CommitSummary => "Summarize recent commits",
            TaskTemplate::TaskReview => "Review outstanding tasks",
            TaskTemplate::CiFailures => "Summarize CI failures",
            TaskTemplate::PullRequestReview => "Review current branch",
            TaskTemplate::MorningBriefing => "Morning briefing",
            TaskTemplate::Custom => "Custom read-only review",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskDef {
    pub id: i64,
    pub name: String,
    pub provider: ProviderId,
    pub template: TaskTemplate,
    pub prompt: String,
    /// Directory the task runs in (a repository).
    pub working_dir: Option<String>,
    /// Local minute of day.
    pub time_min: u16,
    /// Monday-first weekday mask.
    pub weekdays: [bool; 7],
    /// IANA zone; `None` = system.
    pub timezone: Option<String>,
    pub mode: SchedulingMode,
    /// Adaptive boundaries (local minutes, inclusive).
    pub bounds: Option<(u16, u16)>,
    /// Estimated cost as percentage of the short-term window.
    pub estimated_cost_percent: Option<f64>,
    pub action: TaskAction,
    pub enabled: bool,
    /// Missed occurrences within this many minutes are still run on wake.
    pub catch_up_minutes: u16,
    pub timeout_minutes: u16,
    /// Dynamic mode: at most this many runs per local day.
    #[serde(default = "default_max_runs")]
    pub max_runs_per_day: u8,
}

fn default_max_runs() -> u8 {
    3
}

/// Default allowed hours for dynamic tasks when none are set.
pub const DEFAULT_DYNAMIC_BOUNDS: (u16, u16) = (6 * 60, 23 * 60);

impl TaskDef {
    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("name is required".into());
        }
        if self.time_min >= 24 * 60 {
            return Err("time must be within a day".into());
        }
        if !self.weekdays.iter().any(|d| *d) {
            return Err("choose at least one day".into());
        }
        if self.action == TaskAction::Run {
            if self.prompt.trim().is_empty() {
                return Err("a prompt is required for tasks that run".into());
            }
            if self
                .working_dir
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
            {
                return Err("choose the project directory the task runs in".into());
            }
        }
        if self.mode == SchedulingMode::Dynamic && !(1..=6).contains(&self.max_runs_per_day) {
            return Err("runs per day must be between 1 and 6".into());
        }
        if let Some((a, b)) = self.bounds {
            if a > b || b >= 24 * 60 {
                return Err("adaptive boundaries are invalid".into());
            }
            if self.mode != SchedulingMode::Dynamic && (self.time_min < a || self.time_min > b) {
                return Err("the task time must lie within its adaptive boundaries".into());
            }
        }
        if let Some(c) = self.estimated_cost_percent {
            if !(0.0..=100.0).contains(&c) {
                return Err("estimated cost must be between 0 and 100%".into());
            }
        }
        Ok(())
    }

    /// Occurrences in `[from, to)`, in UTC.
    pub fn occurrences(&self, from: DateTime<Utc>, to: DateTime<Utc>) -> Vec<DateTime<Utc>> {
        if self.mode == SchedulingMode::Dynamic {
            return Vec::new();
        }
        let tz = resolve_tz(self.timezone.as_deref());
        let mut out = Vec::new();
        let mut date = from.with_timezone(&tz).date_naive() - Duration::days(1);
        let last = to.with_timezone(&tz).date_naive();
        let t = NaiveTime::from_hms_opt(
            u32::from(self.time_min / 60),
            u32::from(self.time_min % 60),
            0,
        )
        .expect("validated time");
        while date <= last {
            if self.weekdays[date.weekday().num_days_from_monday() as usize] {
                let at = local_to_utc(tz, date.and_time(t));
                if at >= from && at < to {
                    out.push(at);
                }
            }
            date += Duration::days(1);
        }
        out
    }

    pub fn next_occurrence(&self, after: DateTime<Utc>) -> Option<DateTime<Utc>> {
        if self.mode == SchedulingMode::Dynamic {
            return None;
        }
        self.occurrences(after, after + Duration::days(8))
            .into_iter()
            .next()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DueDecision {
    /// Run now.
    Run,
    /// Too late; record as missed and do not run.
    Missed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueOccurrence {
    pub scheduled_for: DateTime<Utc>,
    pub decision: DueDecision,
}

/// Occurrences that became due in `(last_check, now]`.
///
/// After sleep or a restart many occurrences may be overdue. We never run a
/// backlog: only the most recent occurrence is eligible, and only if it is
/// within the task's catch-up window; everything else is recorded as missed.
/// Occurrences already recorded (in `done`) are skipped, which prevents
/// duplicates across restarts.
pub fn due_occurrences(
    task: &TaskDef,
    last_check: DateTime<Utc>,
    now: DateTime<Utc>,
    done: &HashSet<DateTime<Utc>>,
) -> Vec<DueOccurrence> {
    if !task.enabled || task.mode == SchedulingMode::Dynamic || now <= last_check {
        return Vec::new();
    }
    // Look back at most two days; anything older is irrelevant.
    let from = last_check.max(now - Duration::days(2)) + Duration::seconds(1);
    let occ: Vec<_> = task
        .occurrences(from, now + Duration::seconds(1))
        .into_iter()
        .filter(|t| !done.contains(t))
        .collect();
    let Some(&latest) = occ.last() else {
        return Vec::new();
    };
    let grace = Duration::minutes(i64::from(task.catch_up_minutes));
    occ.into_iter()
        .map(|t| DueOccurrence {
            scheduled_for: t,
            decision: if t == latest && now - t <= grace {
                DueDecision::Run
            } else {
                DueDecision::Missed
            },
        })
        .collect()
}

/// Outcome of the checks made right before a task runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Preflight {
    pub proceed: bool,
    pub reasons: Vec<String>,
    pub warnings: Vec<String>,
}

pub struct PreflightInput<'a> {
    pub task: &'a TaskDef,
    pub windows: &'a [WindowView],
    pub availability: &'a AvailabilityState,
    pub provider_installed: bool,
    pub provider_supports_headless: bool,
    pub now: DateTime<Utc>,
    /// Do not start tasks when less than this much short-term allowance remains.
    pub min_short_term_remaining: f64,
    /// Do not start tasks when less than this much weekly allowance remains.
    pub min_weekly_remaining: f64,
}

pub fn preflight(i: &PreflightInput<'_>) -> Preflight {
    let mut reasons = Vec::new();
    let mut warnings = Vec::new();
    if !i.task.enabled {
        reasons.push("The task is disabled.".to_owned());
    }
    if i.availability.is_paused(i.now) {
        reasons.push("Scheduled tasks are paused.".to_owned());
    }
    if i.task.action == TaskAction::Run {
        if !i.provider_installed {
            reasons.push(format!(
                "{} is not installed.",
                i.task.provider.display_name()
            ));
        } else if !i.provider_supports_headless {
            reasons.push(format!(
                "{} cannot run tasks headlessly.",
                i.task.provider.display_name()
            ));
        }
        if let Some(dir) = &i.task.working_dir {
            if !std::path::Path::new(dir).is_dir() {
                reasons.push(format!("The project directory no longer exists: {dir}"));
            }
        }
    }
    let cost = i.task.estimated_cost_percent.unwrap_or(5.0);
    for w in i
        .windows
        .iter()
        .filter(|w| w.window.provider == i.task.provider)
    {
        let stale = matches!(w.freshness, Freshness::Stale | Freshness::Unknown);
        match (w.window.kind, w.state, w.remaining_percent) {
            (WindowKind::ShortTerm, WindowState::Active, Some(rem)) => {
                if rem < i.min_short_term_remaining.max(cost) {
                    reasons.push(format!(
                        "Only {rem:.0}% of the short-term allowance remains; running now could cut into your working time."
                    ));
                } else if stale {
                    warnings.push(
                        "Short-term usage data is stale; actual remaining allowance may be lower."
                            .into(),
                    );
                }
            }
            (WindowKind::Weekly, WindowState::Active, Some(rem))
                if rem < i.min_weekly_remaining =>
            {
                reasons.push(format!("Only {rem:.0}% of the weekly allowance remains."));
            }
            _ => {}
        }
    }
    if i.windows
        .iter()
        .all(|w| w.window.provider != i.task.provider)
    {
        warnings.push(
            "No usage data for this provider yet; the task will run without a usage check.".into(),
        );
    }
    Preflight {
        proceed: reasons.is_empty(),
        reasons,
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{evaluate_window, DataSource, FreshnessPolicy, UsageWindow};
    use chrono::TimeZone;

    pub fn task() -> TaskDef {
        TaskDef {
            id: 1,
            name: "Briefing".into(),
            provider: ProviderId::Claude,
            template: TaskTemplate::MorningBriefing,
            prompt: TaskTemplate::MorningBriefing.default_prompt().into(),
            working_dir: Some(std::env::temp_dir().display().to_string()),
            time_min: 7 * 60,
            weekdays: [true, true, true, true, true, false, false],
            timezone: Some("UTC".into()),
            mode: SchedulingMode::Manual,
            bounds: None,
            estimated_cost_percent: Some(5.0),
            action: TaskAction::Run,
            enabled: true,
            catch_up_minutes: 60,
            timeout_minutes: 15,
            max_runs_per_day: 3,
        }
    }

    #[test]
    fn occurrences_respect_weekdays() {
        let from = Utc.with_ymd_and_hms(2026, 6, 1, 0, 0, 0).unwrap(); // Monday
        let occ = task().occurrences(from, from + Duration::days(7));
        assert_eq!(occ.len(), 5);
        assert_eq!(occ[0], Utc.with_ymd_and_hms(2026, 6, 1, 7, 0, 0).unwrap());
    }

    #[test]
    fn occurrences_follow_local_time_across_dst() {
        let mut t = task();
        t.timezone = Some("America/New_York".into());
        let from = Utc.with_ymd_and_hms(2026, 3, 6, 0, 0, 0).unwrap();
        let occ = t.occurrences(from, from + Duration::days(4));
        assert_eq!(occ[0], Utc.with_ymd_and_hms(2026, 3, 6, 12, 0, 0).unwrap());
        assert_eq!(occ[1], Utc.with_ymd_and_hms(2026, 3, 9, 11, 0, 0).unwrap());
    }

    #[test]
    fn due_runs_once_and_never_duplicates() {
        let t = task();
        let at = Utc.with_ymd_and_hms(2026, 6, 1, 7, 0, 0).unwrap();
        let due = due_occurrences(
            &t,
            at - Duration::minutes(1),
            at + Duration::seconds(30),
            &HashSet::new(),
        );
        assert_eq!(
            due,
            vec![DueOccurrence {
                scheduled_for: at,
                decision: DueDecision::Run
            }]
        );
        let done: HashSet<_> = [at].into_iter().collect();
        assert!(due_occurrences(
            &t,
            at - Duration::minutes(1),
            at + Duration::minutes(1),
            &done
        )
        .is_empty());
    }

    #[test]
    fn wake_after_sleep_runs_only_recent_and_marks_rest_missed() {
        let t = task();
        let mon = Utc.with_ymd_and_hms(2026, 6, 1, 6, 0, 0).unwrap();
        // Machine slept from Monday 06:00 until Tuesday 07:30.
        let due = due_occurrences(
            &t,
            mon,
            mon + Duration::hours(25) + Duration::minutes(30),
            &HashSet::new(),
        );
        assert_eq!(due.len(), 2);
        assert_eq!(due[0].decision, DueDecision::Missed);
        assert_eq!(due[1].decision, DueDecision::Run);
        // Woke too late for the catch-up window.
        let late = due_occurrences(&t, mon, mon + Duration::hours(28), &HashSet::new());
        assert!(late.iter().all(|d| d.decision == DueDecision::Missed));
    }

    #[test]
    fn disabled_tasks_are_never_due() {
        let mut t = task();
        t.enabled = false;
        let at = Utc.with_ymd_and_hms(2026, 6, 1, 7, 0, 0).unwrap();
        assert!(due_occurrences(
            &t,
            at - Duration::hours(1),
            at + Duration::minutes(1),
            &HashSet::new()
        )
        .is_empty());
    }

    #[test]
    fn validation_rules() {
        let mut t = task();
        assert!(t.validate().is_ok());
        t.bounds = Some((6 * 60, 6 * 60 + 30));
        assert!(t.validate().is_err(), "time outside bounds");
        t.bounds = Some((6 * 60, 8 * 60));
        assert!(t.validate().is_ok());
        t.weekdays = [false; 7];
        assert!(t.validate().is_err());
        let mut r = task();
        r.action = TaskAction::Remind;
        r.working_dir = None;
        r.prompt.clear();
        assert!(
            r.validate().is_ok(),
            "reminders need no prompt or directory"
        );
    }

    fn view(kind: WindowKind, used: f64, now: DateTime<Utc>, age_min: i64) -> WindowView {
        let w = UsageWindow {
            provider: ProviderId::Claude,
            window_id: if kind == WindowKind::Weekly {
                "seven_day".into()
            } else {
                "five_hour".into()
            },
            kind,
            duration_minutes: Some(if kind == WindowKind::Weekly {
                10080
            } else {
                300
            }),
            used_percent: Some(used),
            reset_at: Some(now + Duration::hours(2)),
            observed_at: now - Duration::minutes(age_min),
            source: DataSource::ClaudeStatusLine,
        };
        evaluate_window(&w, now, &FreshnessPolicy::default())
    }

    #[test]
    fn preflight_blocks_low_allowance_and_pause() {
        let now = Utc.with_ymd_and_hms(2026, 6, 1, 7, 0, 0).unwrap();
        let t = task();
        let avail = AvailabilityState::default();
        let ok_windows = [
            view(WindowKind::ShortTerm, 20.0, now, 1),
            view(WindowKind::Weekly, 30.0, now, 1),
        ];
        let base = PreflightInput {
            task: &t,
            windows: &ok_windows,
            availability: &avail,
            provider_installed: true,
            provider_supports_headless: true,
            now,
            min_short_term_remaining: 15.0,
            min_weekly_remaining: 10.0,
        };
        assert!(preflight(&base).proceed);

        let low = [view(WindowKind::ShortTerm, 90.0, now, 1)];
        assert!(
            !preflight(&PreflightInput {
                windows: &low,
                ..base
            })
            .proceed
        );

        let weekly = [view(WindowKind::Weekly, 95.0, now, 1)];
        assert!(
            !preflight(&PreflightInput {
                windows: &weekly,
                ..base
            })
            .proceed
        );

        let stale = [view(WindowKind::ShortTerm, 20.0, now, 120)];
        let p = preflight(&PreflightInput {
            windows: &stale,
            ..base
        });
        assert!(p.proceed);
        assert!(!p.warnings.is_empty());

        let paused = AvailabilityState {
            vacation: None,
            paused_until: Some(now + Duration::hours(1)),
        };
        assert!(
            !preflight(&PreflightInput {
                availability: &paused,
                ..base
            })
            .proceed
        );

        assert!(
            !preflight(&PreflightInput {
                provider_installed: false,
                ..base
            })
            .proceed
        );
    }
}
