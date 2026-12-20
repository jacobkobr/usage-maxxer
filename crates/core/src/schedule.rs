//! Weekly work schedules: multiple sessions per day, overnight sessions,
//! date overrides, vacation and pause, expanded into concrete UTC intervals
//! with correct time zone and daylight-saving handling.

use chrono::{
    DateTime, Datelike, Duration, LocalResult, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc,
    Weekday,
};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};

/// A session in local wall-clock minutes from midnight. If `end_min <=
/// start_min` the session runs overnight into the next day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkSession {
    pub start_min: u16,
    pub end_min: u16,
}

impl WorkSession {
    pub fn new(start_min: u16, end_min: u16) -> Self {
        Self { start_min, end_min }
    }

    pub fn hm(sh: u16, sm: u16, eh: u16, em: u16) -> Self {
        Self::new(sh * 60 + sm, eh * 60 + em)
    }

    pub fn is_overnight(&self) -> bool {
        self.end_min <= self.start_min
    }

    pub fn length_minutes(&self) -> i64 {
        if self.is_overnight() {
            i64::from(24 * 60 - self.start_min + self.end_min)
        } else {
            i64::from(self.end_min - self.start_min)
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.start_min >= 24 * 60 || self.end_min > 24 * 60 {
            return Err("times must be within a day".into());
        }
        if self.start_min == self.end_min {
            return Err("a session cannot start and end at the same time".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DaySchedule {
    pub enabled: bool,
    pub sessions: Vec<WorkSession>,
}

/// Weekly schedule. `days[0]` is Monday.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkSchedule {
    /// IANA time zone; `None` means the system time zone.
    pub timezone: Option<String>,
    pub days: [DaySchedule; 7],
}

impl Default for WorkSchedule {
    /// Monday–Friday 9:00–17:00.
    fn default() -> Self {
        let work = DaySchedule {
            enabled: true,
            sessions: vec![WorkSession::hm(9, 0, 17, 0)],
        };
        let off = DaySchedule {
            enabled: false,
            sessions: vec![WorkSession::hm(9, 0, 17, 0)],
        };
        Self {
            timezone: None,
            days: [
                work.clone(),
                work.clone(),
                work.clone(),
                work.clone(),
                work,
                off.clone(),
                off,
            ],
        }
    }
}

impl WorkSchedule {
    pub fn day(&self, wd: Weekday) -> &DaySchedule {
        &self.days[wd.num_days_from_monday() as usize]
    }

    pub fn validate(&self) -> Result<(), String> {
        if let Some(tz) = &self.timezone {
            tz.parse::<Tz>()
                .map_err(|_| format!("unknown time zone: {tz}"))?;
        }
        for (i, d) in self.days.iter().enumerate() {
            for s in &d.sessions {
                s.validate()
                    .map_err(|e| format!("{}: {e}", weekday_name(i)))?;
            }
        }
        Ok(())
    }

    pub fn weekly_minutes(&self) -> i64 {
        self.days
            .iter()
            .filter(|d| d.enabled)
            .flat_map(|d| &d.sessions)
            .map(WorkSession::length_minutes)
            .sum()
    }
}

pub fn weekday_name(i: usize) -> &'static str {
    [
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
        "Sunday",
    ][i % 7]
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "sessions")]
pub enum OverrideKind {
    /// Not working that day.
    Off,
    /// Replace the day's sessions.
    Custom(Vec<WorkSession>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleOverride {
    pub date: NaiveDate,
    pub kind: OverrideKind,
    pub note: Option<String>,
}

/// Global availability switches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AvailabilityState {
    /// Inclusive start/end of vacation (local dates).
    pub vacation: Option<(NaiveDate, NaiveDate)>,
    /// Scheduled tasks are paused until this instant.
    pub paused_until: Option<DateTime<Utc>>,
}

impl AvailabilityState {
    pub fn on_vacation(&self, date: NaiveDate) -> bool {
        self.vacation.is_some_and(|(a, b)| date >= a && date <= b)
    }

    pub fn is_paused(&self, now: DateTime<Utc>) -> bool {
        self.paused_until.is_some_and(|p| p > now)
    }
}

/// Half-open UTC interval `[start, end)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Interval {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
}

impl Interval {
    pub fn new(start: DateTime<Utc>, end: DateTime<Utc>) -> Self {
        Self { start, end }
    }

    pub fn contains(&self, t: DateTime<Utc>) -> bool {
        t >= self.start && t < self.end
    }

    pub fn minutes(&self) -> i64 {
        (self.end - self.start).num_minutes().max(0)
    }

    pub fn overlap_minutes(&self, other: &Interval) -> i64 {
        let s = self.start.max(other.start);
        let e = self.end.min(other.end);
        (e - s).num_minutes().max(0)
    }
}

/// Resolve a configured zone name (or the system zone) to a `Tz`.
pub fn resolve_tz(name: Option<&str>) -> Tz {
    if let Some(tz) = name.and_then(|n| n.parse::<Tz>().ok()) {
        return tz;
    }
    system_tz()
}

pub fn system_tz() -> Tz {
    iana_time_zone::get_timezone()
        .ok()
        .and_then(|n| n.parse::<Tz>().ok())
        .unwrap_or(Tz::UTC)
}

/// Convert local wall time to UTC. Times inside a DST gap move forward to
/// the first valid instant; ambiguous times (DST fold) use the earlier one.
pub fn local_to_utc(tz: Tz, local: NaiveDateTime) -> DateTime<Utc> {
    match tz.from_local_datetime(&local) {
        LocalResult::Single(t) => t.with_timezone(&Utc),
        LocalResult::Ambiguous(a, b) => a.min(b).with_timezone(&Utc),
        LocalResult::None => {
            let mut probe = local;
            for _ in 0..(4 * 60) {
                probe += Duration::minutes(1);
                if let LocalResult::Single(t) | LocalResult::Ambiguous(t, _) =
                    tz.from_local_datetime(&probe)
                {
                    return t.with_timezone(&Utc);
                }
            }
            Utc.from_utc_datetime(&local)
        }
    }
}

pub fn local_date(tz: Tz, t: DateTime<Utc>) -> NaiveDate {
    t.with_timezone(&tz).date_naive()
}

fn at_minute(date: NaiveDate, minute: u16) -> NaiveDateTime {
    let day_offset = i64::from(minute / (24 * 60));
    let m = u32::from(minute % (24 * 60));
    (date + Duration::days(day_offset))
        .and_time(NaiveTime::from_hms_opt(m / 60, m % 60, 0).expect("valid time"))
}

/// Sessions that start on `date` after applying overrides and vacation.
pub fn sessions_for_date(
    schedule: &WorkSchedule,
    overrides: &[ScheduleOverride],
    availability: &AvailabilityState,
    date: NaiveDate,
) -> Vec<WorkSession> {
    if availability.on_vacation(date) {
        return Vec::new();
    }
    if let Some(o) = overrides.iter().find(|o| o.date == date) {
        return match &o.kind {
            OverrideKind::Off => Vec::new(),
            OverrideKind::Custom(s) => s.clone(),
        };
    }
    let d = schedule.day(date.weekday());
    if d.enabled {
        d.sessions.clone()
    } else {
        Vec::new()
    }
}

/// Expand to UTC intervals overlapping `[from, to)`, merged and sorted.
pub fn expand(
    schedule: &WorkSchedule,
    overrides: &[ScheduleOverride],
    availability: &AvailabilityState,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Vec<Interval> {
    let tz = resolve_tz(schedule.timezone.as_deref());
    expand_in(tz, schedule, overrides, availability, from, to)
}

pub fn expand_in(
    tz: Tz,
    schedule: &WorkSchedule,
    overrides: &[ScheduleOverride],
    availability: &AvailabilityState,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Vec<Interval> {
    if to <= from {
        return Vec::new();
    }
    // Start a day early to catch overnight sessions spilling into `from`.
    let mut date = local_date(tz, from) - Duration::days(1);
    let last = local_date(tz, to);
    let mut out: Vec<Interval> = Vec::new();
    while date <= last {
        for s in sessions_for_date(schedule, overrides, availability, date) {
            if s.validate().is_err() {
                continue;
            }
            let start = local_to_utc(tz, at_minute(date, s.start_min));
            let end_minute = if s.is_overnight() {
                s.end_min + 24 * 60
            } else {
                s.end_min
            };
            let end = local_to_utc(tz, at_minute(date, end_minute));
            let iv = Interval::new(start.max(from), end.min(to));
            if iv.end > iv.start {
                out.push(iv);
            }
        }
        date += Duration::days(1);
    }
    out.sort_by_key(|i| i.start);
    merge(out)
}

fn merge(sorted: Vec<Interval>) -> Vec<Interval> {
    let mut out: Vec<Interval> = Vec::with_capacity(sorted.len());
    for iv in sorted {
        match out.last_mut() {
            Some(last) if iv.start <= last.end => last.end = last.end.max(iv.end),
            _ => out.push(iv),
        }
    }
    out
}

/// The next work interval that contains or follows `now`.
pub fn next_work_interval(
    schedule: &WorkSchedule,
    overrides: &[ScheduleOverride],
    availability: &AvailabilityState,
    now: DateTime<Utc>,
) -> Option<Interval> {
    expand(
        schedule,
        overrides,
        availability,
        now,
        now + Duration::days(14),
    )
    .into_iter()
    .next()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn ny() -> Tz {
        "America/New_York".parse().unwrap()
    }

    #[test]
    fn default_schedule_weekdays() {
        let s = WorkSchedule::default();
        assert_eq!(s.weekly_minutes(), 5 * 8 * 60);
        let from = Utc.with_ymd_and_hms(2026, 6, 1, 0, 0, 0).unwrap(); // Monday
        let ivs = expand_in(
            Tz::UTC,
            &s,
            &[],
            &AvailabilityState::default(),
            from,
            from + Duration::days(7),
        );
        assert_eq!(ivs.len(), 5);
        assert_eq!(
            ivs[0].start,
            Utc.with_ymd_and_hms(2026, 6, 1, 9, 0, 0).unwrap()
        );
        assert_eq!(ivs[0].minutes(), 480);
    }

    #[test]
    fn overnight_session_crosses_midnight_and_week_boundary() {
        let mut s = WorkSchedule::default();
        for d in s.days.iter_mut() {
            d.enabled = false;
        }
        s.days[6] = DaySchedule {
            enabled: true,
            sessions: vec![WorkSession::hm(22, 0, 2, 0)],
        }; // Sunday
        let from = Utc.with_ymd_and_hms(2026, 6, 8, 0, 0, 0).unwrap(); // Monday 00:00
        let ivs = expand_in(
            Tz::UTC,
            &s,
            &[],
            &AvailabilityState::default(),
            from,
            from + Duration::days(1),
        );
        assert_eq!(
            ivs,
            vec![Interval::new(from, from + Duration::hours(2))],
            "Sunday's session spills into Monday"
        );
        assert_eq!(s.days[6].sessions[0].length_minutes(), 240);
    }

    #[test]
    fn multiple_sessions_and_merge() {
        let mut s = WorkSchedule::default();
        s.days[0].sessions = vec![
            WorkSession::hm(9, 0, 12, 0),
            WorkSession::hm(13, 0, 17, 0),
            WorkSession::hm(11, 0, 12, 30),
        ];
        let from = Utc.with_ymd_and_hms(2026, 6, 1, 0, 0, 0).unwrap();
        let ivs = expand_in(
            Tz::UTC,
            &s,
            &[],
            &AvailabilityState::default(),
            from,
            from + Duration::days(1),
        );
        assert_eq!(ivs.len(), 2);
        assert_eq!(
            ivs[0].end,
            Utc.with_ymd_and_hms(2026, 6, 1, 12, 30, 0).unwrap()
        );
    }

    #[test]
    fn dst_spring_forward_keeps_wall_clock_hours() {
        // 2026-03-08 is the US spring-forward Sunday; Monday 9:00 EDT = 13:00 UTC.
        let s = WorkSchedule {
            timezone: Some("America/New_York".into()),
            ..Default::default()
        };
        let fri = Utc.with_ymd_and_hms(2026, 3, 6, 0, 0, 0).unwrap();
        let ivs = expand(
            &s,
            &[],
            &AvailabilityState::default(),
            fri,
            fri + Duration::days(4),
        );
        assert_eq!(
            ivs[0].start,
            Utc.with_ymd_and_hms(2026, 3, 6, 14, 0, 0).unwrap(),
            "EST before"
        );
        assert_eq!(
            ivs[1].start,
            Utc.with_ymd_and_hms(2026, 3, 9, 13, 0, 0).unwrap(),
            "EDT after"
        );
        assert_eq!(ivs[1].minutes(), 480);
    }

    #[test]
    fn dst_gap_and_fold() {
        // 02:30 does not exist on 2026-03-08 in New York; moves to 03:00 EDT (07:00 UTC).
        let gap = local_to_utc(
            ny(),
            NaiveDate::from_ymd_opt(2026, 3, 8)
                .unwrap()
                .and_hms_opt(2, 30, 0)
                .unwrap(),
        );
        assert_eq!(gap, Utc.with_ymd_and_hms(2026, 3, 8, 7, 0, 0).unwrap());
        // 01:30 happens twice on 2026-11-01; the earlier (EDT, 05:30 UTC) wins.
        let fold = local_to_utc(
            ny(),
            NaiveDate::from_ymd_opt(2026, 11, 1)
                .unwrap()
                .and_hms_opt(1, 30, 0)
                .unwrap(),
        );
        assert_eq!(fold, Utc.with_ymd_and_hms(2026, 11, 1, 5, 30, 0).unwrap());
    }

    #[test]
    fn overnight_session_over_fall_back_is_an_hour_longer() {
        let mut s = WorkSchedule {
            timezone: Some("America/New_York".into()),
            ..Default::default()
        };
        s.days[5] = DaySchedule {
            enabled: true,
            sessions: vec![WorkSession::hm(22, 0, 6, 0)],
        }; // Saturday
        let from = Utc.with_ymd_and_hms(2026, 10, 31, 12, 0, 0).unwrap();
        let ivs = expand(
            &s,
            &[],
            &AvailabilityState::default(),
            from,
            from + Duration::days(1),
        );
        assert_eq!(
            ivs[0].minutes(),
            9 * 60,
            "8 wall-clock hours span 9 real hours across fall-back"
        );
    }

    #[test]
    fn overrides_and_vacation() {
        let s = WorkSchedule::default();
        let mon = NaiveDate::from_ymd_opt(2026, 6, 1).unwrap();
        let overrides = vec![
            ScheduleOverride {
                date: mon,
                kind: OverrideKind::Off,
                note: None,
            },
            ScheduleOverride {
                date: mon + Duration::days(5),
                kind: OverrideKind::Custom(vec![WorkSession::hm(10, 0, 12, 0)]),
                note: Some("Saturday push".into()),
            },
        ];
        let vac = AvailabilityState {
            vacation: Some((mon + Duration::days(2), mon + Duration::days(3))),
            paused_until: None,
        };
        let from = Utc.with_ymd_and_hms(2026, 6, 1, 0, 0, 0).unwrap();
        let ivs = expand_in(
            Tz::UTC,
            &s,
            &overrides,
            &vac,
            from,
            from + Duration::days(7),
        );
        let starts: Vec<_> = ivs
            .iter()
            .map(|i| i.start.with_timezone(&Tz::UTC).weekday())
            .collect();
        assert_eq!(starts, vec![Weekday::Tue, Weekday::Fri, Weekday::Sat]);
    }

    #[test]
    fn validation() {
        let mut s = WorkSchedule::default();
        assert!(s.validate().is_ok());
        s.days[0].sessions.push(WorkSession::new(600, 600));
        assert!(s.validate().is_err());
        let s2 = WorkSchedule {
            timezone: Some("Mars/Olympus".into()),
            ..Default::default()
        };
        assert!(s2.validate().is_err());
    }

    #[test]
    fn time_zone_change_moves_intervals() {
        let mut s = WorkSchedule {
            timezone: Some("Europe/London".into()),
            ..Default::default()
        };
        let from = Utc.with_ymd_and_hms(2026, 1, 5, 0, 0, 0).unwrap();
        let london = expand(
            &s,
            &[],
            &AvailabilityState::default(),
            from,
            from + Duration::days(1),
        );
        s.timezone = Some("Asia/Tokyo".into());
        let tokyo = expand(
            &s,
            &[],
            &AvailabilityState::default(),
            from,
            from + Duration::days(1),
        );
        assert_eq!(
            london[0].start,
            Utc.with_ymd_and_hms(2026, 1, 5, 9, 0, 0).unwrap()
        );
        assert_eq!(
            tokyo[0].start,
            Utc.with_ymd_and_hms(2026, 1, 5, 0, 0, 0).unwrap()
        );
    }

    #[test]
    fn pause_and_next_interval() {
        let now = Utc.with_ymd_and_hms(2026, 6, 6, 12, 0, 0).unwrap(); // Saturday
        let a = AvailabilityState {
            vacation: None,
            paused_until: Some(now + Duration::hours(1)),
        };
        assert!(a.is_paused(now));
        assert!(!a.is_paused(now + Duration::hours(2)));
        let s = WorkSchedule {
            timezone: Some("UTC".into()),
            ..Default::default()
        };
        let next = next_work_interval(&s, &[], &AvailabilityState::default(), now).unwrap();
        assert_eq!(
            next.start,
            Utc.with_ymd_and_hms(2026, 6, 8, 9, 0, 0).unwrap()
        );
    }
}
