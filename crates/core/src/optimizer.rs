//! Schedule simulator and recommendation engine.
//!
//! Model (documented provider behavior):
//! * A short-term window begins with the first qualifying activity when no
//!   window is active, and resets a fixed duration later.
//! * Usage accumulates as work and tasks consume allowance; at 100% further
//!   work is blocked until the reset.
//! * A weekly window caps total consumption; when it is exhausted nothing
//!   helps until the weekly reset.
//!
//! The simulator steps through a day in fixed increments using an expected
//! consumption rate per step (from the learned hourly profile). Uncertainty
//! is handled deterministically: each candidate is simulated under several
//! consumption scenarios (quantiles of a normal approximation with the
//! user's observed day-to-day variation) and the expected lost minutes are
//! averaged. No randomness, no external services.
//!
//! The objective is minutes of *scheduled work* lost to an exhausted
//! allowance, not the number of resets that fall inside work hours.
//!
//! This module has no access to the clock, database, UI or OS.

use crate::schedule::Interval;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

pub const STEP_MINUTES: i64 = 5;

/// One day (or any horizon) to simulate.
#[derive(Debug, Clone)]
pub struct SimContext {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub work: Vec<Interval>,
    /// Expected consumption (points/hour) at each step while working.
    /// Length = number of steps in `[start, end)`.
    pub rate_per_hour: Vec<f64>,
    pub window_minutes: i64,
    /// A window already active at `start`, if any.
    pub initial_window: Option<ActiveWindow>,
    /// Remaining weekly allowance (points of the weekly window) at `start`.
    pub weekly_remaining: Option<f64>,
    /// Weekly points consumed per short-term point.
    pub weekly_per_short: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveWindow {
    pub reset_at: DateTime<Utc>,
    pub used: f64,
}

/// A task occurrence placed in time.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Placement {
    pub start: DateTime<Utc>,
    pub duration_minutes: i64,
    /// Cost in short-term window points.
    pub cost: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimResult {
    pub lost_work_minutes: f64,
    pub weekly_blocked_minutes: f64,
    pub windows: Vec<(DateTime<Utc>, DateTime<Utc>)>,
    pub first_exhaustion: Option<DateTime<Utc>>,
    pub consumed: f64,
    /// A task could not complete because the allowance was exhausted.
    pub task_blocked: bool,
}

impl SimContext {
    pub fn steps(&self) -> usize {
        ((self.end - self.start).num_minutes().max(0) / STEP_MINUTES) as usize
    }

    pub fn step_time(&self, i: usize) -> DateTime<Utc> {
        self.start + Duration::minutes(i as i64 * STEP_MINUTES)
    }

    pub fn is_work(&self, t: DateTime<Utc>) -> bool {
        self.work.iter().any(|w| w.contains(t))
    }
}

/// Simulate with consumption multiplied by `scale`.
pub fn simulate(ctx: &SimContext, placements: &[Placement], scale: f64) -> SimResult {
    let step_h = STEP_MINUTES as f64 / 60.0;
    let mut window: Option<ActiveWindow> = ctx.initial_window.filter(|w| w.reset_at > ctx.start);
    let mut weekly_left = ctx.weekly_remaining;
    let mut res = SimResult {
        lost_work_minutes: 0.0,
        weekly_blocked_minutes: 0.0,
        windows: Vec::new(),
        first_exhaustion: None,
        consumed: 0.0,
        task_blocked: false,
    };
    if let Some(w) = window {
        res.windows.push((
            w.reset_at - Duration::minutes(ctx.window_minutes),
            w.reset_at,
        ));
    }
    for i in 0..ctx.steps() {
        let t = ctx.step_time(i);
        if window.is_some_and(|w| t >= w.reset_at) {
            window = None;
        }
        let working = ctx.is_work(t);
        let work_demand = if working {
            ctx.rate_per_hour.get(i).copied().unwrap_or(0.0) * scale * step_h
        } else {
            0.0
        };
        let task_demand: f64 = placements
            .iter()
            .filter(|p| {
                t >= p.start
                    && t < p.start + Duration::minutes(p.duration_minutes.max(STEP_MINUTES))
            })
            .map(|p| p.cost / (p.duration_minutes.max(STEP_MINUTES) as f64 / STEP_MINUTES as f64))
            .sum();
        let demand = work_demand + task_demand;
        if demand <= 0.0 {
            continue;
        }
        if weekly_left.is_some_and(|w| w <= 0.0) {
            if working {
                res.weekly_blocked_minutes += STEP_MINUTES as f64;
                res.lost_work_minutes += STEP_MINUTES as f64;
            }
            if task_demand > 0.0 {
                res.task_blocked = true;
            }
            continue;
        }
        let w = window.get_or_insert_with(|| {
            let reset = t + Duration::minutes(ctx.window_minutes);
            res.windows.push((t, reset));
            ActiveWindow {
                reset_at: reset,
                used: 0.0,
            }
        });
        if w.used >= 100.0 - 1e-9 {
            if working {
                res.lost_work_minutes += STEP_MINUTES as f64;
            }
            if task_demand > 0.0 {
                res.task_blocked = true;
            }
            continue;
        }
        let take = demand.min(100.0 - w.used);
        // Partial step: the fraction of demand that could not be served is lost time.
        if take < demand && working && work_demand > 0.0 {
            let unmet = (demand - take).min(work_demand) / work_demand;
            res.lost_work_minutes += unmet * STEP_MINUTES as f64;
        }
        w.used += take;
        res.consumed += take;
        if let Some(wl) = weekly_left.as_mut() {
            *wl -= take * ctx.weekly_per_short;
        }
        if w.used >= 100.0 - 1e-9 && res.first_exhaustion.is_none() {
            res.first_exhaustion = Some(t + Duration::minutes(STEP_MINUTES));
        }
    }
    res
}

/// Deterministic scenario multipliers: midpoints of five equal-probability
/// bins of a normal distribution (z = ±1.28, ±0.52, 0) scaled by the
/// coefficient of variation.
pub fn scenarios(cv: f64) -> [(f64, f64); 5] {
    let z = [-1.2816, -0.5244, 0.0, 0.5244, 1.2816];
    let mut out = [(0.0, 0.2); 5];
    for (i, zi) in z.iter().enumerate() {
        out[i].0 = (1.0 + zi * cv).max(0.1);
    }
    out
}

pub fn expected_lost_minutes(
    ctxs: &[SimContext],
    placements_per_ctx: &[Vec<Placement>],
    cv: f64,
) -> (f64, bool, f64) {
    let mut total = 0.0;
    let mut blocked = false;
    let mut weekly = 0.0;
    for (ctx, pl) in ctxs.iter().zip(placements_per_ctx) {
        for (scale, weight) in scenarios(cv) {
            let r = simulate(ctx, pl, scale);
            total += weight * r.lost_work_minutes;
            weekly += weight * r.weekly_blocked_minutes;
            // A task blocked in the median scenario is a real problem.
            if (scale - 1.0).abs() < 1e-9 && r.task_blocked {
                blocked = true;
            }
        }
    }
    (total, blocked, weekly)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    Low,
    Medium,
    High,
}

/// Confidence from history depth and day-to-day variability.
pub fn confidence(days_observed: usize, cv: f64, cold_start: bool) -> Confidence {
    if cold_start || days_observed < 7 {
        Confidence::Low
    } else if days_observed >= 21 && cv < 0.5 {
        Confidence::High
    } else if cv < 0.9 {
        Confidence::Medium
    } else {
        Confidence::Low
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CandidateEval {
    /// Local minute of day.
    pub time_min: u16,
    pub expected_lost_minutes: f64,
    pub task_blocked: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rejection {
    pub time_min: Option<u16>,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// Move the task to `recommended_time_min`.
    Change,
    /// Keep the current time.
    Keep,
    /// A cold-start starting point derived from defaults, not history.
    Suggestion,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Recommendation {
    pub verdict: Verdict,
    pub baseline_time_min: u16,
    pub recommended_time_min: u16,
    pub baseline_lost_minutes: f64,
    pub recommended_lost_minutes: f64,
    /// Without any task at all, for reference.
    pub no_task_lost_minutes: f64,
    pub improvement_minutes: f64,
    pub improvement_ratio: f64,
    pub confidence: Confidence,
    pub weekly_bottleneck: bool,
    pub explanation: String,
    pub rejected: Vec<Rejection>,
    pub candidates: Vec<CandidateEval>,
    pub horizon_days: usize,
}

pub struct RecommendInput<'a> {
    /// One context per day in the horizon (e.g. the next 7 days).
    pub days: &'a [SimContext],
    /// Local midnight of each day in `days`, used to convert minutes of day.
    pub day_midnights: &'a [DateTime<Utc>],
    /// Which days the task runs on (parallel to `days`).
    pub runs_on: &'a [bool],
    pub baseline_time_min: u16,
    pub bounds: (u16, u16),
    pub duration_minutes: i64,
    pub cost: f64,
    pub cv: f64,
    pub days_observed: usize,
    pub cold_start: bool,
    /// Minimum improvement (expected minutes per horizon) worth a change.
    pub min_improvement_minutes: f64,
    /// Minimum relative improvement worth a change.
    pub min_improvement_ratio: f64,
    /// Lowest confidence at which a change may be recommended.
    pub min_confidence: Confidence,
}

fn placements(input: &RecommendInput<'_>, time_min: u16) -> Vec<Vec<Placement>> {
    input
        .day_midnights
        .iter()
        .zip(input.runs_on)
        .map(|(mid, runs)| {
            if *runs {
                vec![Placement {
                    start: *mid + Duration::minutes(i64::from(time_min)),
                    duration_minutes: input.duration_minutes,
                    cost: input.cost,
                }]
            } else {
                Vec::new()
            }
        })
        .collect()
}

pub fn fmt_minute(m: u16) -> String {
    let h = m / 60;
    let mm = m % 60;
    let (h12, ampm) = match h {
        0 => (12, "AM"),
        1..=11 => (h, "AM"),
        12 => (12, "PM"),
        _ => (h - 12, "PM"),
    };
    format!("{h12}:{mm:02} {ampm}")
}

/// Evaluate candidate times every 15 minutes within `bounds` and compare
/// each with the baseline (the task's current time).
pub fn recommend(input: &RecommendInput<'_>) -> Recommendation {
    let conf = confidence(input.days_observed, input.cv, input.cold_start);
    let no_task: Vec<Vec<Placement>> = input.days.iter().map(|_| Vec::new()).collect();
    let (no_task_lost, _, _) = expected_lost_minutes(input.days, &no_task, input.cv);
    let (base_lost, base_blocked, base_weekly) = expected_lost_minutes(
        input.days,
        &placements(input, input.baseline_time_min),
        input.cv,
    );

    let mut candidates = Vec::new();
    let mut rejected = Vec::new();
    let (lo, hi) = input.bounds;
    let mut m = lo - lo % 15;
    if m < lo {
        m += 15;
    }
    while m <= hi {
        let (lost, blocked, _) = expected_lost_minutes(input.days, &placements(input, m), input.cv);
        if blocked {
            rejected.push(Rejection {
                time_min: Some(m),
                reason: format!(
                    "At {} the task would likely run into an exhausted allowance.",
                    fmt_minute(m)
                ),
            });
        }
        candidates.push(CandidateEval {
            time_min: m,
            expected_lost_minutes: lost,
            task_blocked: blocked,
        });
        m += 15;
    }
    // Best: lowest expected loss; ties go to the time closest to baseline.
    let best = candidates
        .iter()
        .filter(|c| !c.task_blocked)
        .min_by(|a, b| {
            a.expected_lost_minutes
                .partial_cmp(&b.expected_lost_minutes)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| {
                    let da = (i32::from(a.time_min) - i32::from(input.baseline_time_min)).abs();
                    let db = (i32::from(b.time_min) - i32::from(input.baseline_time_min)).abs();
                    da.cmp(&db)
                })
        })
        .cloned();

    let total_work: f64 = input
        .days
        .iter()
        .flat_map(|d| &d.work)
        .map(|w| w.minutes() as f64)
        .sum();
    let weekly_bottleneck =
        total_work > 0.0 && base_weekly >= 0.5 * base_lost.max(1.0) && base_weekly > 15.0;

    let (rec_time, rec_lost) = best
        .as_ref()
        .map(|b| (b.time_min, b.expected_lost_minutes))
        .unwrap_or((input.baseline_time_min, base_lost));
    let improvement = base_lost - rec_lost;
    let ratio = if base_lost > 0.0 {
        improvement / base_lost
    } else {
        0.0
    };

    let mut verdict = Verdict::Keep;
    let explanation;
    if weekly_bottleneck {
        rejected.push(Rejection {
            time_min: None,
            reason: "The weekly allowance is the bottleneck: it is projected to run out regardless of when tasks run, so moving tasks cannot recover that time.".into(),
        });
        explanation = format!(
            "Your weekly allowance is expected to run out before it resets (about {:.0} minutes of work affected). Changing the task time won't help; consider lighter usage or rescheduling heavier work after the weekly reset.",
            base_weekly
        );
    } else if best.is_none() {
        explanation = "Every candidate time would run into an exhausted allowance; keep the current time and consider lowering the task's cost.".into();
    } else if rec_time == input.baseline_time_min || improvement <= 0.0 {
        explanation = if base_lost < 1.0 {
            format!(
                "Your current time ({}) is unlikely to cause an interruption.",
                fmt_minute(input.baseline_time_min)
            )
        } else {
            format!(
                "No other time between {} and {} does better than {} (about {:.0} min of expected interruption over {} days).",
                fmt_minute(lo), fmt_minute(hi), fmt_minute(input.baseline_time_min), base_lost, input.days.len()
            )
        };
    } else if improvement < input.min_improvement_minutes || ratio < input.min_improvement_ratio {
        rejected.push(Rejection {
            time_min: Some(rec_time),
            reason: format!(
                "Moving to {} would save only about {:.0} minutes over {} days, below the threshold of {:.0} minutes.",
                fmt_minute(rec_time), improvement, input.days.len(), input.min_improvement_minutes
            ),
        });
        explanation = format!(
            "The improvement from moving the task is negligible; keeping {}.",
            fmt_minute(input.baseline_time_min)
        );
    } else if conf < input.min_confidence {
        verdict = if input.cold_start {
            Verdict::Suggestion
        } else {
            Verdict::Keep
        };
        rejected.push(Rejection {
            time_min: Some(rec_time),
            reason: format!(
                "Confidence is {} ({} days of history); a change needs {} confidence.",
                conf_label(conf),
                input.days_observed,
                conf_label(input.min_confidence)
            ),
        });
        explanation = if input.cold_start {
            format!(
                "Starting point based on your working hours and default usage assumptions: running at {} starts a window early so it resets during your workday. Approve it to try it; recommendations improve as history accumulates.",
                fmt_minute(rec_time)
            )
        } else {
            format!(
                "{} looks better, but there is not enough consistent history to be confident yet.",
                fmt_minute(rec_time)
            )
        };
    } else {
        verdict = Verdict::Change;
        explanation = format!(
            "Run at {} instead of {}: the task starts a usage window earlier, so its reset lands inside your working hours. Expected interruption drops from about {:.0} to {:.0} minutes over the next {} days.",
            fmt_minute(rec_time), fmt_minute(input.baseline_time_min), base_lost, rec_lost, input.days.len()
        );
    }
    if base_blocked {
        rejected.push(Rejection {
            time_min: Some(input.baseline_time_min),
            reason: "At its current time the task itself is likely to be blocked by an exhausted allowance.".into(),
        });
    }
    Recommendation {
        verdict,
        baseline_time_min: input.baseline_time_min,
        recommended_time_min: if verdict == Verdict::Keep {
            input.baseline_time_min
        } else {
            rec_time
        },
        baseline_lost_minutes: base_lost,
        recommended_lost_minutes: if verdict == Verdict::Keep {
            base_lost
        } else {
            rec_lost
        },
        no_task_lost_minutes: no_task_lost,
        improvement_minutes: if verdict == Verdict::Keep {
            0.0
        } else {
            improvement
        },
        improvement_ratio: if verdict == Verdict::Keep { 0.0 } else { ratio },
        confidence: conf,
        weekly_bottleneck,
        explanation,
        rejected,
        candidates,
        horizon_days: input.days.len(),
    }
}

pub fn conf_label(c: Confidence) -> &'static str {
    match c {
        Confidence::Low => "low",
        Confidence::Medium => "medium",
        Confidence::High => "high",
    }
}

/// Adaptive mode guardrail: limit how far a single automatic adjustment may
/// move a task and keep it inside the user's boundaries.
pub fn adaptive_step(current: u16, recommended: u16, bounds: (u16, u16), max_shift: u16) -> u16 {
    let target = recommended.clamp(bounds.0, bounds.1);
    if target > current {
        current.saturating_add(max_shift).min(target)
    } else {
        current.saturating_sub(max_shift).max(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn midnight(d: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 6, d, 0, 0, 0).unwrap()
    }

    /// Work 9–17, steady `rate` points/hour while working.
    fn day(d: u32, rate: f64) -> SimContext {
        let start = midnight(d);
        let end = start + Duration::days(1);
        let work = vec![Interval::new(
            start + Duration::hours(9),
            start + Duration::hours(17),
        )];
        let steps = ((end - start).num_minutes() / STEP_MINUTES) as usize;
        SimContext {
            start,
            end,
            work,
            rate_per_hour: vec![rate; steps],
            window_minutes: 300,
            initial_window: None,
            weekly_remaining: None,
            weekly_per_short: 0.1,
        }
    }

    #[test]
    fn baseline_heavy_user_loses_time_mid_morning() {
        // 25 pts/h: a window starting at 9:00 is exhausted at 13:00 and resets
        // at 14:00 -> 60 minutes lost; the second window lasts until 17:00.
        let r = simulate(&day(1, 25.0), &[], 1.0);
        assert!(
            (r.lost_work_minutes - 60.0).abs() < 0.01,
            "{}",
            r.lost_work_minutes
        );
        assert_eq!(r.windows.len(), 2);
        assert_eq!(r.first_exhaustion, Some(midnight(1) + Duration::hours(13)));
    }

    #[test]
    fn early_task_shifts_reset_into_workday() {
        // A 5-point task at 6:00 starts the window at 6:00 -> resets at 11:00.
        // 9–11 uses 50 (+5) = 55 points, then a fresh window 11:00–16:00
        // covers 11–15 (100 pts) -> exhausted 15:00, reset 16:00 -> 60 lost.
        // At 7:00: window 7–12, 9–12 = 75+5=80 -> fresh 12–17 covers 12–16 (100), lost 16–17 = 60.
        // At 8:00: window 8–13, 9–13 = 100 -> exhausts ~12:48; lost until 13:00 then 13–18 window covers 13-17 = 100: lost ~12 min.
        let ctx = day(1, 25.0);
        let pl = |h: i64| {
            vec![Placement {
                start: midnight(1) + Duration::hours(h),
                duration_minutes: 10,
                cost: 5.0,
            }]
        };
        let at8 = simulate(&ctx, &pl(8), 1.0).lost_work_minutes;
        let none = simulate(&ctx, &[], 1.0).lost_work_minutes;
        assert!(at8 < none, "8:00 task ({at8}) beats no task ({none})");
        assert!(at8 <= 15.0, "{at8}");
    }

    #[test]
    fn light_user_never_interrupted() {
        let r = simulate(&day(1, 10.0), &[], 1.0);
        assert_eq!(r.lost_work_minutes, 0.0);
        assert_eq!(r.first_exhaustion, None);
    }

    #[test]
    fn initial_active_window_is_respected() {
        let mut ctx = day(1, 25.0);
        ctx.initial_window = Some(ActiveWindow {
            reset_at: midnight(1) + Duration::hours(10),
            used: 100.0,
        });
        let r = simulate(&ctx, &[], 1.0);
        // Blocked 9–10, then fresh window from 10.
        assert!(r.lost_work_minutes >= 60.0);
    }

    #[test]
    fn weekly_limit_blocks_everything() {
        let mut ctx = day(1, 25.0);
        ctx.weekly_remaining = Some(2.0);
        ctx.weekly_per_short = 0.2;
        let r = simulate(&ctx, &[], 1.0);
        // 2 weekly points = 10 short points = 24 minutes of work, then blocked.
        assert!(
            r.weekly_blocked_minutes > 400.0,
            "{}",
            r.weekly_blocked_minutes
        );
    }

    fn input<'a>(
        days: &'a [SimContext],
        mids: &'a [DateTime<Utc>],
        runs: &'a [bool],
        days_observed: usize,
        cold: bool,
    ) -> RecommendInput<'a> {
        RecommendInput {
            days,
            day_midnights: mids,
            runs_on: runs,
            baseline_time_min: 9 * 60,
            bounds: (5 * 60, 9 * 60),
            duration_minutes: 10,
            cost: 5.0,
            cv: 0.2,
            days_observed,
            cold_start: cold,
            min_improvement_minutes: 10.0,
            min_improvement_ratio: 0.1,
            min_confidence: Confidence::Medium,
        }
    }

    #[test]
    fn recommends_earlier_time_with_history() {
        let days: Vec<_> = (1..=5).map(|d| day(d, 25.0)).collect();
        let mids: Vec<_> = (1..=5).map(midnight).collect();
        let runs = vec![true; 5];
        let rec = recommend(&input(&days, &mids, &runs, 30, false));
        assert_eq!(rec.verdict, Verdict::Change, "{}", rec.explanation);
        assert!(rec.recommended_time_min < 9 * 60);
        assert!(rec.improvement_minutes > 10.0);
        assert!(rec.recommended_lost_minutes < rec.baseline_lost_minutes);
        assert_eq!(rec.candidates.len(), 17, "5:00..9:00 every 15 min");
        assert!(rec.explanation.contains("instead of"));
    }

    #[test]
    fn cold_start_yields_labeled_suggestion_not_change() {
        let days: Vec<_> = (1..=5).map(|d| day(d, 25.0)).collect();
        let mids: Vec<_> = (1..=5).map(midnight).collect();
        let runs = vec![true; 5];
        let rec = recommend(&input(&days, &mids, &runs, 0, true));
        assert_eq!(rec.verdict, Verdict::Suggestion);
        assert_eq!(rec.confidence, Confidence::Low);
        assert!(rec.rejected.iter().any(|r| r.reason.contains("Confidence")));
    }

    #[test]
    fn negligible_improvement_keeps_current() {
        let days: Vec<_> = (1..=5).map(|d| day(d, 10.0)).collect();
        let mids: Vec<_> = (1..=5).map(midnight).collect();
        let runs = vec![true; 5];
        let rec = recommend(&input(&days, &mids, &runs, 30, false));
        assert_eq!(rec.verdict, Verdict::Keep);
        assert_eq!(rec.recommended_time_min, 9 * 60);
        assert!(rec
            .explanation
            .contains("unlikely to cause an interruption"));
    }

    #[test]
    fn weekly_bottleneck_detected() {
        let days: Vec<_> = (1..=5)
            .map(|d| {
                let mut c = day(d, 25.0);
                c.weekly_remaining = Some(3.0);
                c.weekly_per_short = 0.2;
                c
            })
            .collect();
        let mids: Vec<_> = (1..=5).map(midnight).collect();
        let runs = vec![true; 5];
        let rec = recommend(&input(&days, &mids, &runs, 30, false));
        assert!(rec.weekly_bottleneck);
        assert_eq!(rec.verdict, Verdict::Keep);
        assert!(rec.rejected.iter().any(|r| r.reason.contains("weekly")));
    }

    #[test]
    fn scenarios_are_symmetric_and_weighted() {
        let s = scenarios(0.5);
        assert!((s.iter().map(|x| x.1).sum::<f64>() - 1.0).abs() < 1e-9);
        assert!((s[2].0 - 1.0).abs() < 1e-9);
        assert!((s[0].0 + s[4].0 - 2.0).abs() < 1e-9);
        assert!(scenarios(5.0)[0].0 >= 0.1);
    }

    #[test]
    fn confidence_levels() {
        assert_eq!(confidence(3, 0.1, false), Confidence::Low);
        assert_eq!(confidence(10, 0.3, false), Confidence::Medium);
        assert_eq!(confidence(30, 0.3, false), Confidence::High);
        assert_eq!(confidence(30, 1.2, false), Confidence::Low);
        assert_eq!(confidence(30, 0.1, true), Confidence::Low);
    }

    #[test]
    fn adaptive_step_is_bounded() {
        assert_eq!(adaptive_step(540, 420, (360, 600), 30), 510);
        assert_eq!(adaptive_step(540, 300, (480, 600), 120), 480);
        assert_eq!(adaptive_step(400, 420, (360, 600), 60), 420);
    }

    #[test]
    fn minute_formatting() {
        assert_eq!(fmt_minute(0), "12:00 AM");
        assert_eq!(fmt_minute(7 * 60 + 5), "7:05 AM");
        assert_eq!(fmt_minute(12 * 60), "12:00 PM");
        assert_eq!(fmt_minute(23 * 60 + 59), "11:59 PM");
    }
}
