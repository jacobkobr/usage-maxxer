//! Short-term and weekly usage forecasts.
//!
//! Forecasts are *estimates* and are labeled as such; provider-reported
//! values (used percentage, reset time) are kept separate. When the data is
//! insufficient the forecast says so instead of guessing.

use crate::analytics::ConsumptionSegment;
use crate::db::ObservationRow;
use crate::model::{WindowKind, WindowState, WindowView};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pace {
    /// Percentage points per hour.
    pub per_hour: f64,
    /// How much history the pace is based on.
    pub basis_minutes: i64,
    pub samples: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum ShortTermForecast {
    /// Not enough recent observations to estimate a pace.
    InsufficientData { reason: String },
    /// No usage growth recently.
    Idle,
    /// Already exhausted; waiting for reset.
    Exhausted { reset_at: Option<DateTime<Utc>> },
    /// Projected to run out before the window resets.
    RunsOut {
        at: DateTime<Utc>,
        minutes: i64,
        pace: Pace,
    },
    /// Projected to last until the reset.
    LastsUntilReset {
        projected_used_at_reset: f64,
        pace: Pace,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum WeeklyForecast {
    InsufficientData {
        reason: String,
    },
    /// Projected to run out before the weekly reset.
    RunsOut {
        at: DateTime<Utc>,
        per_day: f64,
    },
    LastsUntilReset {
        projected_used_at_reset: f64,
        per_day: f64,
    },
    Exhausted {
        reset_at: Option<DateTime<Utc>>,
    },
}

/// Least-squares slope over recent points of the *current* window instance.
pub fn recent_pace(
    points: &[(DateTime<Utc>, f64)],
    now: DateTime<Utc>,
    lookback: Duration,
) -> Option<Pace> {
    let pts: Vec<_> = points
        .iter()
        .filter(|(t, _)| *t >= now - lookback && *t <= now)
        .collect();
    if pts.len() < 2 {
        return None;
    }
    let t0 = pts[0].0;
    let span = (pts[pts.len() - 1].0 - t0).num_minutes();
    if span < 10 {
        return None;
    }
    let xs: Vec<f64> = pts
        .iter()
        .map(|(t, _)| (*t - t0).num_seconds() as f64 / 3600.0)
        .collect();
    let ys: Vec<f64> = pts.iter().map(|(_, y)| *y).collect();
    let n = xs.len() as f64;
    let mx = xs.iter().sum::<f64>() / n;
    let my = ys.iter().sum::<f64>() / n;
    let sxx: f64 = xs.iter().map(|x| (x - mx).powi(2)).sum();
    if sxx <= f64::EPSILON {
        return None;
    }
    let sxy: f64 = xs.iter().zip(&ys).map(|(x, y)| (x - mx) * (y - my)).sum();
    Some(Pace {
        per_hour: sxy / sxx,
        basis_minutes: span,
        samples: pts.len(),
    })
}

/// Points for the current instance of a window, from stored observations.
/// Each row contributes its first and last sighting.
pub fn instance_points(rows: &[ObservationRow], view: &WindowView) -> Vec<(DateTime<Utc>, f64)> {
    let Some(reset) = view.window.reset_at else {
        return Vec::new();
    };
    let mut pts: Vec<(DateTime<Utc>, f64)> = rows
        .iter()
        .filter(|r| {
            r.provider == view.window.provider
                && r.window_id == view.window.window_id
                && r.reset_at
                    .is_some_and(|x| (x - reset).num_seconds().abs() <= 120)
        })
        .flat_map(|r| {
            let u = r.used_percent.unwrap_or(0.0);
            if r.last_seen_at > r.first_seen_at {
                vec![(r.first_seen_at, u), (r.last_seen_at, u)]
            } else {
                vec![(r.first_seen_at, u)]
            }
        })
        .collect();
    pts.sort_by_key(|p| p.0);
    pts.dedup_by_key(|p| p.0);
    pts
}

pub const PACE_LOOKBACK: Duration = Duration::minutes(90);
/// Below this pace a window is considered idle.
pub const IDLE_PACE: f64 = 0.5;

pub fn short_term(
    view: &WindowView,
    points: &[(DateTime<Utc>, f64)],
    now: DateTime<Utc>,
) -> ShortTermForecast {
    if view.state != WindowState::Active {
        return ShortTermForecast::InsufficientData {
            reason: "No active window".into(),
        };
    }
    let Some(used) = view.current_used_percent else {
        return ShortTermForecast::InsufficientData {
            reason: "Usage unknown".into(),
        };
    };
    if used >= 99.5 {
        return ShortTermForecast::Exhausted {
            reset_at: view.window.reset_at,
        };
    }
    let Some(pace) = recent_pace(points, now, PACE_LOOKBACK) else {
        return ShortTermForecast::InsufficientData {
            reason: "Need at least 10 minutes of recent observations".into(),
        };
    };
    // Quiet for a while: the user stopped working.
    let last_change = points
        .windows(2)
        .rev()
        .find(|w| w[1].1 > w[0].1 + 0.05)
        .map(|w| w[1].0);
    if pace.per_hour < IDLE_PACE || last_change.is_some_and(|t| now - t > Duration::minutes(30)) {
        return ShortTermForecast::Idle;
    }
    let reset = view.window.reset_at.expect("active window has reset");
    let hours_to_empty = (100.0 - used) / pace.per_hour;
    let at = now + Duration::seconds((hours_to_empty * 3600.0) as i64);
    if at < reset {
        ShortTermForecast::RunsOut {
            at,
            minutes: (at - now).num_minutes(),
            pace,
        }
    } else {
        let hours_left = (reset - now).num_seconds() as f64 / 3600.0;
        ShortTermForecast::LastsUntilReset {
            projected_used_at_reset: (used + pace.per_hour * hours_left).min(100.0),
            pace,
        }
    }
}

/// Weekly projection from recency-weighted daily consumption of the weekly
/// window over the past two weeks.
pub fn weekly(
    view: &WindowView,
    segments: &[ConsumptionSegment],
    now: DateTime<Utc>,
) -> WeeklyForecast {
    if view.state != WindowState::Active {
        return WeeklyForecast::InsufficientData {
            reason: "No active weekly window".into(),
        };
    }
    let Some(used) = view.current_used_percent else {
        return WeeklyForecast::InsufficientData {
            reason: "Usage unknown".into(),
        };
    };
    if used >= 99.5 {
        return WeeklyForecast::Exhausted {
            reset_at: view.window.reset_at,
        };
    }
    let reset = view.window.reset_at.expect("active");
    let since = now - Duration::days(14);
    let relevant: Vec<_> = segments
        .iter()
        .filter(|s| {
            s.provider == view.window.provider && s.kind == WindowKind::Weekly && s.end > since
        })
        .collect();
    let Some(first) = relevant.iter().map(|s| s.start).min() else {
        return WeeklyForecast::InsufficientData {
            reason: "Not enough weekly history yet".into(),
        };
    };
    let span_days = ((now - first.max(since)).num_minutes() as f64 / 1440.0).max(0.0);
    if span_days < 2.0 {
        return WeeklyForecast::InsufficientData {
            reason: "Need at least two days of weekly history".into(),
        };
    }
    // Exponential weights by age (half-life 4 days).
    let (mut num, mut den) = (0.0, 0.0);
    for d in 0..span_days.ceil() as i64 {
        let day_end = now - Duration::days(d);
        let day_start = day_end - Duration::days(1);
        let amt: f64 = relevant
            .iter()
            .map(|s| {
                let overlap = (s.end.min(day_end) - s.start.max(day_start))
                    .num_seconds()
                    .max(0) as f64;
                let len = (s.end - s.start).num_seconds().max(1) as f64;
                s.delta * overlap / len
            })
            .sum();
        let w = 0.5f64.powf(d as f64 / 4.0);
        num += w * amt;
        den += w;
    }
    let per_day = if den > 0.0 { num / den } else { 0.0 };
    let days_left = (reset - now).num_seconds() as f64 / 86400.0;
    if per_day <= 0.01 {
        return WeeklyForecast::LastsUntilReset {
            projected_used_at_reset: used,
            per_day,
        };
    }
    let days_to_empty = (100.0 - used) / per_day;
    if days_to_empty < days_left {
        WeeklyForecast::RunsOut {
            at: now + Duration::seconds((days_to_empty * 86400.0) as i64),
            per_day,
        }
    } else {
        WeeklyForecast::LastsUntilReset {
            projected_used_at_reset: (used + per_day * days_left).min(100.0),
            per_day,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{evaluate_window, DataSource, FreshnessPolicy, ProviderId, UsageWindow};
    use chrono::TimeZone;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 6, 1, 12, 0, 0).unwrap()
    }

    fn view(used: f64, reset_in: Duration, kind: WindowKind) -> WindowView {
        let w = UsageWindow {
            provider: ProviderId::Codex,
            window_id: "w".into(),
            kind,
            duration_minutes: Some(300),
            used_percent: Some(used),
            reset_at: Some(now() + reset_in),
            observed_at: now(),
            source: DataSource::CodexAppServer,
        };
        evaluate_window(&w, now(), &FreshnessPolicy::default())
    }

    #[test]
    fn pace_is_least_squares_slope() {
        let pts: Vec<_> = (0..7)
            .map(|i| {
                (
                    now() - Duration::minutes(60 - i * 10),
                    40.0 + i as f64 * 5.0,
                )
            })
            .collect();
        let p = recent_pace(&pts, now(), PACE_LOOKBACK).unwrap();
        assert!((p.per_hour - 30.0).abs() < 1e-6);
        assert_eq!(p.basis_minutes, 60);
        assert!(recent_pace(&pts[..1], now(), PACE_LOOKBACK).is_none());
        let short = [(now() - Duration::minutes(5), 10.0), (now(), 12.0)];
        assert!(
            recent_pace(&short, now(), PACE_LOOKBACK).is_none(),
            "needs 10 minutes"
        );
    }

    #[test]
    fn runs_out_before_reset() {
        let pts: Vec<_> = (0..7)
            .map(|i| {
                (
                    now() - Duration::minutes(60 - i * 10),
                    40.0 + i as f64 * 5.0,
                )
            })
            .collect();
        let v = view(70.0, Duration::hours(3), WindowKind::ShortTerm);
        match short_term(&v, &pts, now()) {
            ShortTermForecast::RunsOut { minutes, .. } => assert_eq!(minutes, 60),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn lasts_until_reset() {
        let pts: Vec<_> = (0..7)
            .map(|i| {
                (
                    now() - Duration::minutes(60 - i * 10),
                    40.0 + i as f64 * 5.0,
                )
            })
            .collect();
        let v = view(70.0, Duration::minutes(30), WindowKind::ShortTerm);
        match short_term(&v, &pts, now()) {
            ShortTermForecast::LastsUntilReset {
                projected_used_at_reset,
                ..
            } => {
                assert!((projected_used_at_reset - 85.0).abs() < 1e-6)
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn idle_and_insufficient_and_exhausted() {
        let flat = [(now() - Duration::minutes(60), 50.0), (now(), 50.0)];
        assert_eq!(
            short_term(
                &view(50.0, Duration::hours(1), WindowKind::ShortTerm),
                &flat,
                now()
            ),
            ShortTermForecast::Idle
        );
        assert!(matches!(
            short_term(
                &view(50.0, Duration::hours(1), WindowKind::ShortTerm),
                &[],
                now()
            ),
            ShortTermForecast::InsufficientData { .. }
        ));
        assert!(matches!(
            short_term(
                &view(100.0, Duration::hours(1), WindowKind::ShortTerm),
                &[],
                now()
            ),
            ShortTermForecast::Exhausted { .. }
        ));
        // Expired window.
        let mut v = view(50.0, Duration::hours(1), WindowKind::ShortTerm);
        v.state = WindowState::Reset;
        assert!(matches!(
            short_term(&v, &flat, now()),
            ShortTermForecast::InsufficientData { .. }
        ));
    }

    #[test]
    fn weekly_projection() {
        let segs: Vec<_> = (0..7)
            .map(|d| ConsumptionSegment {
                provider: ProviderId::Codex,
                kind: WindowKind::Weekly,
                start: now() - Duration::days(d + 1) + Duration::hours(1),
                end: now() - Duration::days(d + 1) + Duration::hours(2),
                delta: 10.0,
            })
            .collect();
        let v = view(60.0, Duration::days(5), WindowKind::Weekly);
        match weekly(&v, &segs, now()) {
            WeeklyForecast::RunsOut { at, per_day } => {
                assert!((per_day - 10.0).abs() < 1.5, "{per_day}");
                assert!(at < now() + Duration::days(5));
            }
            other => panic!("unexpected {other:?}"),
        }
        let v2 = view(10.0, Duration::days(2), WindowKind::Weekly);
        assert!(matches!(
            weekly(&v2, &segs, now()),
            WeeklyForecast::LastsUntilReset { .. }
        ));
        assert!(matches!(
            weekly(&v2, &[], now()),
            WeeklyForecast::InsufficientData { .. }
        ));
    }
}
