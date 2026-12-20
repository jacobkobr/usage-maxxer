//! Rolling, all-day window planning for *dynamic* tasks.
//!
//! Instead of a fixed time, a dynamic task asks the same question every few
//! minutes: "if a usage window starts right now, do I lose less working time
//! over the next day than if I wait?" It compares starting now, starting at
//! later 15-minute marks, and not starting at all (you start the window
//! yourself when you begin working). It only answers *run now* when now is
//! the best of those and the gain is meaningful.
//!
//! Because it re-plans continuously, nothing is ever "missed": if the
//! computer was off in the morning or you didn't work, the next evaluation
//! simply plans for your next expected work block. It never fires while a
//! window is already active, since a request then cannot move the reset.
//!
//! Pure: no clock, DB or OS access.

use crate::optimizer::{expected_lost_minutes, fmt_minute, Placement, SimContext};
use crate::schedule::Interval;
use chrono::{DateTime, Duration, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum PrimerDecision {
    /// Start a window now.
    RunNow {
        gain_minutes: f64,
        explanation: String,
    },
    /// A later time is better; re-evaluated until then.
    Wait {
        at: DateTime<Utc>,
        gain_minutes: f64,
        explanation: String,
    },
    /// Nothing to do right now.
    Idle { reason: String },
}

pub struct PrimerInput<'a> {
    pub now: DateTime<Utc>,
    /// Simulation of the next ~24 h starting at `now`, including any window
    /// already active (`initial_window`).
    pub ctx: &'a SimContext,
    pub cv: f64,
    pub cost: f64,
    pub duration_minutes: i64,
    /// When the task is allowed to run (task bounds on allowed days).
    pub allowed: &'a [Interval],
    /// Minimum expected saving (minutes) worth a run.
    pub min_gain_minutes: f64,
    /// Furthest ahead to consider waiting.
    pub max_lookahead: Duration,
    pub tz: Tz,
}

fn local_label(t: DateTime<Utc>, tz: Tz) -> String {
    use chrono::Timelike;
    let l = t.with_timezone(&tz);
    fmt_minute((l.hour() * 60 + l.minute()) as u16)
}

pub fn decide(i: &PrimerInput<'_>) -> PrimerDecision {
    if let Some(w) = i.ctx.initial_window.filter(|w| w.reset_at > i.now) {
        return PrimerDecision::Idle {
            reason: format!(
                "A window is already active (resets at {}).",
                local_label(w.reset_at, i.tz)
            ),
        };
    }
    // Candidate start times: now, then every 15 minutes, up to the start of
    // the next work block (starting later than that is just "you start it").
    let next_work = i.ctx.work.iter().find(|w| w.end > i.now).copied();
    let horizon_end = match next_work {
        Some(w) if w.start <= i.now => i.now,
        Some(w) => w.start.min(i.now + i.max_lookahead),
        None => {
            return PrimerDecision::Idle {
                reason: "No expected work in the next day.".into(),
            }
        }
    };
    let mut candidates = Vec::new();
    let mut t = i.now;
    while t <= horizon_end {
        if i.allowed.iter().any(|a| a.contains(t)) {
            candidates.push(t);
        }
        t += Duration::minutes(15);
    }
    if candidates.is_empty() {
        return PrimerDecision::Idle {
            reason: "Outside this task's allowed hours until your next work block.".into(),
        };
    }
    let none: Vec<Vec<Placement>> = vec![Vec::new()];
    let (baseline, _, _) = expected_lost_minutes(std::slice::from_ref(i.ctx), &none, i.cv);
    let mut best: Option<(DateTime<Utc>, f64)> = None;
    for c in &candidates {
        let pl = vec![vec![Placement {
            start: *c,
            duration_minutes: i.duration_minutes,
            cost: i.cost,
        }]];
        let (lost, blocked, _) = expected_lost_minutes(std::slice::from_ref(i.ctx), &pl, i.cv);
        if blocked {
            continue;
        }
        // Earliest among equals: take the benefit while the machine is on.
        if best.is_none_or(|(_, b)| lost < b - 0.5) {
            best = Some((*c, lost));
        }
    }
    let Some((at, lost)) = best else {
        return PrimerDecision::Idle {
            reason: "Every start time would run into an exhausted allowance.".into(),
        };
    };
    let gain = baseline - lost;
    if gain < i.min_gain_minutes {
        return PrimerDecision::Idle {
            reason: if baseline < 1.0 {
                "Your next work block is unlikely to hit the limit; no early start needed.".into()
            } else {
                format!("Starting early would save only about {gain:.0} minutes right now.")
            },
        };
    }
    let work_label = next_work
        .map(|w| local_label(w.start, i.tz))
        .unwrap_or_default();
    if at <= i.now {
        PrimerDecision::RunNow {
            gain_minutes: gain,
            explanation: format!(
                "Starting a window now makes it reset during your work block starting {work_label}, saving about {gain:.0} minutes of waiting."
            ),
        }
    } else {
        PrimerDecision::Wait {
            at,
            gain_minutes: gain,
            explanation: format!(
                "Planned for {} so the window resets during your work block starting {work_label} (saves about {gain:.0} minutes).",
                local_label(at, i.tz)
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::optimizer::{ActiveWindow, STEP_MINUTES};
    use chrono::TimeZone;

    fn ctx(now: DateTime<Utc>, work: Vec<Interval>, rate: f64) -> SimContext {
        let end = now + Duration::hours(24);
        let steps = ((end - now).num_minutes() / STEP_MINUTES) as usize;
        SimContext {
            start: now,
            end,
            work,
            rate_per_hour: vec![rate; steps],
            window_minutes: 300,
            initial_window: None,
            weekly_remaining: None,
            weekly_per_short: 0.1,
        }
    }

    fn day(h: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 6, 1, h, 0, 0).unwrap()
    }

    fn input<'a>(
        now: DateTime<Utc>,
        c: &'a SimContext,
        allowed: &'a [Interval],
    ) -> PrimerInput<'a> {
        PrimerInput {
            now,
            ctx: c,
            cv: 0.2,
            cost: 5.0,
            duration_minutes: 10,
            allowed,
            min_gain_minutes: 10.0,
            max_lookahead: Duration::hours(8),
            tz: Tz::UTC,
        }
    }

    fn all_day() -> Vec<Interval> {
        vec![Interval::new(day(0), day(0) + Duration::days(2))]
    }

    #[test]
    fn waits_then_runs_at_the_right_time() {
        // Heavy user, work 9:00-19:00. At 5:00 the best start is later (~7:45-8:00).
        let work = vec![Interval::new(day(9), day(19))];
        let allowed = all_day();
        let c5 = ctx(day(5), work.clone(), 25.0);
        match decide(&input(day(5), &c5, &allowed)) {
            PrimerDecision::Wait {
                at, gain_minutes, ..
            } => {
                assert!(at > day(5) && at < day(9), "{at}");
                assert!(gain_minutes > 10.0);
                // When that time arrives, it runs.
                let c = ctx(at, work, 25.0);
                assert!(matches!(
                    decide(&input(at, &c, &allowed)),
                    PrimerDecision::RunNow { .. }
                ));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn never_runs_while_a_window_is_active() {
        let mut c = ctx(day(8), vec![Interval::new(day(9), day(19))], 25.0);
        c.initial_window = Some(ActiveWindow {
            reset_at: day(10),
            used: 20.0,
        });
        assert!(matches!(
            decide(&input(day(8), &c, &all_day())),
            PrimerDecision::Idle { .. }
        ));
    }

    #[test]
    fn plans_for_the_evening_after_a_missed_morning() {
        // Work blocks 12:30-14:00 and 20:00-22:30; it's 15:00, morning passed, no window.
        let work = vec![
            Interval::new(day(12) + Duration::minutes(30), day(14)),
            Interval::new(day(20), day(22) + Duration::minutes(30)),
            Interval::new(
                day(12) + Duration::minutes(30) + Duration::days(1),
                day(14) + Duration::days(1),
            ),
        ];
        let c = ctx(day(15), work, 45.0);
        let at = match decide(&input(day(15), &c, &all_day())) {
            PrimerDecision::Wait { at, .. } => at,
            PrimerDecision::RunNow { .. } => day(15),
            other => panic!("expected a plan for the evening, got {other:?}"),
        };
        assert!(
            at >= day(15) && at < day(20),
            "plans before the 20:00 block: {at}"
        );
    }

    #[test]
    fn light_usage_needs_no_early_start() {
        let c = ctx(day(6), vec![Interval::new(day(9), day(17))], 8.0);
        assert!(matches!(
            decide(&input(day(6), &c, &all_day())),
            PrimerDecision::Idle { .. }
        ));
    }

    #[test]
    fn respects_allowed_hours() {
        let c = ctx(day(3), vec![Interval::new(day(9), day(19))], 25.0);
        let allowed = vec![Interval::new(day(8) + Duration::minutes(30), day(23))];
        match decide(&input(day(3), &c, &allowed)) {
            PrimerDecision::Wait { at, .. } => assert!(at >= day(8) + Duration::minutes(30)),
            PrimerDecision::Idle { .. } => {}
            other => panic!("unexpected {other:?}"),
        }
    }
}
