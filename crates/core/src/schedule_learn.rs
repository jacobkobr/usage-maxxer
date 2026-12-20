//! Learns a weekly work schedule from activity (observed live or imported
//! from history), so the planner works from when you actually code rather
//! than a guess. Re-run as activity accumulates; recent weeks count more.

use crate::db::ActivityEvent;
use crate::schedule::{DaySchedule, WorkSchedule, WorkSession};
use chrono::{DateTime, Duration, NaiveDate, Timelike, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleMode {
    /// Use the schedule learned from activity (falls back to manual until
    /// there is enough data).
    #[default]
    Auto,
    /// Use the schedule the user edited.
    Manual,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LearnedSchedule {
    pub schedule: WorkSchedule,
    /// Distinct days with activity that the schedule is based on.
    pub active_days: usize,
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub generated_at: DateTime<Utc>,
}

pub struct LearnParams {
    pub lookback_days: i64,
    /// Recency half-life for day weights.
    pub half_life_days: f64,
    /// A half-hour slot is work time if active on at least this (weighted)
    /// share of the days you were active at all.
    pub slot_threshold: f64,
    /// Gaps up to this many slots inside a session are bridged (breaks).
    pub max_gap_slots: usize,
    /// Sessions shorter than this many slots are dropped.
    pub min_session_slots: usize,
    pub min_active_days: usize,
}

impl Default for LearnParams {
    fn default() -> Self {
        Self {
            lookback_days: 42,
            half_life_days: 21.0,
            slot_threshold: 0.3,
            max_gap_slots: 2,
            min_session_slots: 2,
            min_active_days: 5,
        }
    }
}

const SLOTS: usize = 48;
const SLOT_MIN: u16 = 30;

/// Learn *when in the day* you work, pooled across every day you were
/// active, and apply it to all seven days. Which days you work is not
/// assumed: you might start on any day, so windows should be primed every
/// day. Idle days don't dilute the times (only active days are averaged).
pub fn learn_schedule(
    activity: &[ActivityEvent],
    tz: Tz,
    timezone_name: Option<String>,
    now: DateTime<Utc>,
    p: &LearnParams,
) -> Option<LearnedSchedule> {
    let today = now.with_timezone(&tz).date_naive();
    let since = today - Duration::days(p.lookback_days);
    let mut by_date: BTreeMap<NaiveDate, [bool; SLOTS]> = BTreeMap::new();
    for a in activity {
        let l = a.at.with_timezone(&tz);
        let d = l.date_naive();
        if d < since || d >= today {
            continue;
        }
        let slot = (l.hour() * 2 + l.minute() / 30) as usize;
        by_date.entry(d).or_insert([false; SLOTS])[slot] = true;
    }
    if by_date.len() < p.min_active_days {
        return None;
    }
    let mut total_w = 0.0;
    let mut slot_w = [0.0f64; SLOTS];
    for (d, slots) in &by_date {
        let w = 0.5f64.powf((today - *d).num_days() as f64 / p.half_life_days);
        total_w += w;
        for (s, on) in slots.iter().enumerate() {
            if *on {
                slot_w[s] += w;
            }
        }
    }
    let on: Vec<bool> = slot_w
        .iter()
        .map(|w| w / total_w >= p.slot_threshold)
        .collect();
    let mut runs = merge_runs(&on, p.max_gap_slots, p.min_session_slots);
    // A session reaching midnight joins one starting at midnight (overnight).
    if runs.len() > 1 && runs.last().is_some_and(|r| r.1 == SLOTS) && runs[0].0 == 0 {
        let first = runs.remove(0);
        if let Some(last) = runs.last_mut() {
            last.1 = SLOTS + first.1;
        }
    }
    let sessions: Vec<WorkSession> = runs
        .iter()
        .map(|(a, b)| WorkSession::new(*a as u16 * SLOT_MIN, (*b as u16 * SLOT_MIN) % (24 * 60)))
        .filter(|s| s.start_min != s.end_min)
        .collect();
    if sessions.is_empty() {
        return None;
    }
    let day = DaySchedule {
        enabled: true,
        sessions,
    };
    Some(LearnedSchedule {
        schedule: WorkSchedule {
            timezone: timezone_name,
            days: std::array::from_fn(|_| day.clone()),
        },
        active_days: by_date.len(),
        from: *by_date.keys().next()?,
        to: *by_date.keys().next_back()?,
        generated_at: now,
    })
}

/// Contiguous `true` runs as `[start, end)` slot ranges, bridging short gaps
/// and dropping short runs.
fn merge_runs(on: &[bool], max_gap: usize, min_len: usize) -> Vec<(usize, usize)> {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut s = 0;
    while s < on.len() {
        if on[s] {
            let start = s;
            while s < on.len() && on[s] {
                s += 1;
            }
            match runs.last_mut() {
                Some(last) if start - last.1 <= max_gap => last.1 = s,
                _ => runs.push((start, s)),
            }
        } else {
            s += 1;
        }
    }
    runs.retain(|(a, b)| b - a >= min_len);
    runs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::ActivityKind;
    use crate::model::ProviderId;
    use chrono::{Datelike, TimeZone};

    fn ev(t: DateTime<Utc>) -> ActivityEvent {
        ActivityEvent {
            provider: ProviderId::Claude,
            at: t,
            kind: ActivityKind::Observed,
        }
    }

    /// Weekdays 9:00–12:00 and 13:00–17:30 (lunch gap of 1h), every 5 minutes.
    fn regular(weeks: i64, now: DateTime<Utc>) -> Vec<ActivityEvent> {
        let mut v = Vec::new();
        for d in 1..=weeks * 7 {
            let day = (now - Duration::days(d))
                .date_naive()
                .and_hms_opt(0, 0, 0)
                .unwrap()
                .and_utc();
            if day.weekday().num_days_from_monday() >= 5 {
                continue;
            }
            for m in (9 * 60..12 * 60).chain(13 * 60..17 * 60 + 30).step_by(5) {
                v.push(ev(day + Duration::minutes(m)));
            }
        }
        v
    }

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 6, 29, 8, 0, 0).unwrap() // Monday
    }

    #[test]
    fn learns_regular_weekdays_and_bridges_lunch() {
        let l = learn_schedule(
            &regular(4, now()),
            Tz::UTC,
            None,
            now(),
            &LearnParams::default(),
        )
        .unwrap();
        let mon = &l.schedule.days[0];
        assert!(mon.enabled);
        assert_eq!(
            mon.sessions,
            vec![WorkSession::hm(9, 0, 17, 30)],
            "1h lunch gap bridged"
        );
        assert!(
            l.schedule
                .days
                .iter()
                .all(|d| d.enabled && d.sessions == mon.sessions),
            "same hours every day, including weekends"
        );
        assert_eq!(l.active_days, 20);
    }

    #[test]
    fn long_breaks_split_sessions_and_noise_is_ignored() {
        let mut v = Vec::new();
        for d in 1..=28 {
            let day = (now() - Duration::days(d))
                .date_naive()
                .and_hms_opt(0, 0, 0)
                .unwrap()
                .and_utc();
            for m in (8 * 60..11 * 60).chain(19 * 60..22 * 60).step_by(10) {
                v.push(ev(day + Duration::minutes(m)));
            }
        }
        // One-off 3 AM activity on a single day.
        v.push(ev(now() - Duration::days(3) + Duration::hours(-5)));
        let l = learn_schedule(&v, Tz::UTC, None, now(), &LearnParams::default()).unwrap();
        assert_eq!(
            l.schedule.days[2].sessions,
            vec![WorkSession::hm(8, 0, 11, 0), WorkSession::hm(19, 0, 22, 0)]
        );
        assert!(
            l.schedule.days.iter().all(|d| d.enabled),
            "every day active"
        );
    }

    #[test]
    fn overnight_sessions_merge_across_midnight() {
        let mut v = Vec::new();
        for d in 1..=28 {
            let day = (now() - Duration::days(d))
                .date_naive()
                .and_hms_opt(0, 0, 0)
                .unwrap()
                .and_utc();
            for m in (22 * 60..26 * 60).step_by(10) {
                v.push(ev(day + Duration::minutes(m)));
            }
        }
        let l = learn_schedule(&v, Tz::UTC, None, now(), &LearnParams::default()).unwrap();
        let s = &l.schedule.days[2].sessions;
        assert!(s.contains(&WorkSession::hm(22, 0, 2, 0)), "{s:?}");
        assert!(l.schedule.validate().is_ok());
    }

    #[test]
    fn needs_enough_days() {
        assert!(learn_schedule(
            &regular(4, now())[..100],
            Tz::UTC,
            None,
            now(),
            &LearnParams::default()
        )
        .is_none());
        assert!(learn_schedule(&[], Tz::UTC, None, now(), &LearnParams::default()).is_none());
    }

    #[test]
    fn recent_change_in_habits_wins() {
        // Six weeks ago mornings; last three weeks evenings.
        let mut v = Vec::new();
        for d in 1..=42 {
            let day = (now() - Duration::days(d))
                .date_naive()
                .and_hms_opt(0, 0, 0)
                .unwrap()
                .and_utc();
            let range = if d > 21 {
                8 * 60..12 * 60
            } else {
                18 * 60..22 * 60
            };
            for m in range.step_by(10) {
                v.push(ev(day + Duration::minutes(m)));
            }
        }
        let p = LearnParams {
            slot_threshold: 0.55,
            ..Default::default()
        };
        let l = learn_schedule(&v, Tz::UTC, None, now(), &p).unwrap();
        assert_eq!(
            l.schedule.days[0].sessions,
            vec![WorkSession::hm(18, 0, 22, 0)]
        );
    }

    #[test]
    fn idle_days_do_not_dilute_times() {
        // Active only 6 scattered days in six weeks, always 14:00-18:00.
        let mut v = Vec::new();
        for d in [2, 9, 15, 23, 30, 38] {
            let day = (now() - Duration::days(d))
                .date_naive()
                .and_hms_opt(0, 0, 0)
                .unwrap()
                .and_utc();
            for m in (14 * 60..18 * 60).step_by(10) {
                v.push(ev(day + Duration::minutes(m)));
            }
        }
        let l = learn_schedule(&v, Tz::UTC, None, now(), &LearnParams::default()).unwrap();
        assert_eq!(
            l.schedule.days[3].sessions,
            vec![WorkSession::hm(14, 0, 18, 0)]
        );
    }
}
