//! Historical analytics derived from stored observations and activity.
//!
//! Providers report percentages, not events, so consumption is reconstructed
//! from *changes* between consecutive observations of the same window
//! instance. When a change spans a long gap, it is distributed over observed
//! activity in that gap (if any) rather than smeared evenly over hours the
//! user may not have been working.

use crate::db::{ActivityEvent, ActivityKind, ForecastRecord, ObservationRow};
use crate::model::{ProviderId, WindowKind};
use crate::schedule::Interval;
use chrono::{DateTime, Datelike, Duration, NaiveDate, Timelike, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

/// Usage that increased by `delta` percentage points within `[start, end]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsumptionSegment {
    pub provider: ProviderId,
    pub kind: WindowKind,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub delta: f64,
}

fn same_instance(a: Option<DateTime<Utc>>, b: Option<DateTime<Utc>>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => (x - y).num_seconds().abs() <= 120,
        (None, None) => true,
        _ => false,
    }
}

pub fn consumption_segments(rows: &[ObservationRow]) -> Vec<ConsumptionSegment> {
    let mut by_window: BTreeMap<(ProviderId, &str), Vec<&ObservationRow>> = BTreeMap::new();
    for r in rows {
        by_window
            .entry((r.provider, r.window_id.as_str()))
            .or_default()
            .push(r);
    }
    let mut out = Vec::new();
    for ((provider, _), mut list) in by_window {
        list.sort_by_key(|r| r.first_seen_at);
        for pair in list.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let (Some(bu), kind) = (b.used_percent, b.kind) else {
                continue;
            };
            let (start, delta) = if same_instance(a.reset_at, b.reset_at) {
                match a.used_percent {
                    Some(au) => (a.last_seen_at, bu - au),
                    None => continue,
                }
            } else {
                // A new window instance began; it started from zero at
                // (reset - duration) when known.
                let started = match (b.reset_at, b.duration_minutes) {
                    (Some(r), Some(d)) => r - Duration::minutes(d),
                    _ => a.last_seen_at,
                };
                (started.max(a.last_seen_at), bu)
            };
            if delta <= 0.0 {
                continue;
            }
            let end = b.first_seen_at.max(start + Duration::minutes(1));
            out.push(ConsumptionSegment {
                provider,
                kind,
                start,
                end,
                delta: delta.min(100.0),
            });
        }
    }
    out.sort_by_key(|s| s.start);
    out
}

/// Split a segment into 1-hour UTC buckets, weighting by activity in the
/// segment when available.
pub fn distribute(
    seg: &ConsumptionSegment,
    activity: &[ActivityEvent],
) -> Vec<(DateTime<Utc>, f64)> {
    let in_seg: Vec<_> = activity
        .iter()
        .filter(|a| {
            a.provider == seg.provider
                && a.at >= seg.start - Duration::minutes(5)
                && a.at <= seg.end
        })
        .collect();
    let mut out: BTreeMap<DateTime<Utc>, f64> = BTreeMap::new();
    let hour_of = |t: DateTime<Utc>| t.with_minute(0).and_then(|t| t.with_second(0)).unwrap_or(t);
    if seg.end - seg.start > Duration::minutes(90) && !in_seg.is_empty() {
        let share = seg.delta / in_seg.len() as f64;
        for a in in_seg {
            *out.entry(hour_of(a.at)).or_default() += share;
        }
    } else {
        let total = (seg.end - seg.start).num_seconds().max(1) as f64;
        let mut t = seg.start;
        while t < seg.end {
            let next = (hour_of(t) + Duration::hours(1)).min(seg.end);
            let frac = (next - t).num_seconds() as f64 / total;
            *out.entry(hour_of(t)).or_default() += seg.delta * frac;
            t = next;
        }
    }
    out.into_iter().collect()
}

/// Recency-weighted expected consumption by local weekday and hour,
/// in percentage points of the short-term window per hour.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HourlyProfile {
    pub rate: Vec<[f64; 24]>,
    /// Distinct days with any data.
    pub days_observed: usize,
    /// Coefficient of variation of daily totals on active days.
    pub daily_cv: f64,
    /// Mean consumption on active days (percentage points of short-term window).
    pub mean_active_day: f64,
    /// Weekly-window points consumed per short-term-window point, if measurable.
    pub weekly_per_short: Option<f64>,
    pub cold_start: bool,
}

pub struct ProfileParams {
    pub lookback_days: i64,
    pub half_life_days: f64,
}

impl Default for ProfileParams {
    fn default() -> Self {
        Self {
            lookback_days: 42,
            half_life_days: 14.0,
        }
    }
}

/// Default assumption with no history: a steady 20 points/hour during work
/// hours (a window lasts ~5 h of continuous use) with high uncertainty.
pub const COLD_START_RATE: f64 = 20.0;
pub const COLD_START_CV: f64 = 0.6;
/// Default weekly-points per short-term point when not measurable.
pub const DEFAULT_WEEKLY_PER_SHORT: f64 = 0.12;

impl HourlyProfile {
    pub fn cold_start(work_hours: &[[bool; 24]; 7]) -> Self {
        let rate = (0..7)
            .map(|d| {
                let mut row = [0.0; 24];
                for (h, r) in row.iter_mut().enumerate() {
                    if work_hours[d][h] {
                        *r = COLD_START_RATE;
                    }
                }
                row
            })
            .collect();
        Self {
            rate,
            days_observed: 0,
            daily_cv: COLD_START_CV,
            mean_active_day: 0.0,
            weekly_per_short: None,
            cold_start: true,
        }
    }

    /// Cold-start profile shaped by *when you actually work*, taken from
    /// activity history (e.g. imported transcripts), instead of a flat rate
    /// over configured hours. Each hour's rate is the cold-start rate scaled
    /// by how often that weekday-hour was active. Needs at least 5 active
    /// days; otherwise `None`.
    pub fn cold_start_from_activity(
        activity: &[ActivityEvent],
        provider: ProviderId,
        tz: Tz,
        now: DateTime<Utc>,
        lookback_days: i64,
    ) -> Option<Self> {
        let since = now - Duration::days(lookback_days);
        let mut active: std::collections::BTreeSet<(NaiveDate, u32)> =
            std::collections::BTreeSet::new();
        for a in activity
            .iter()
            .filter(|a| a.provider == provider && a.at >= since && a.at <= now)
        {
            let l = a.at.with_timezone(&tz);
            active.insert((l.date_naive(), l.hour()));
        }
        let days: std::collections::BTreeSet<NaiveDate> = active.iter().map(|(d, _)| *d).collect();
        if days.len() < 5 {
            return None;
        }
        let first = *days.iter().next()?;
        let today = now.with_timezone(&tz).date_naive();
        let mut weekday_count = [0usize; 7];
        let mut d = first;
        while d < today {
            weekday_count[d.weekday().num_days_from_monday() as usize] += 1;
            d += Duration::days(1);
        }
        let mut hits = vec![[0usize; 24]; 7];
        for (date, hour) in &active {
            if *date < today {
                hits[date.weekday().num_days_from_monday() as usize][*hour as usize] += 1;
            }
        }
        let rate = (0..7)
            .map(|wd| {
                let mut row = [0.0; 24];
                for (h, r) in row.iter_mut().enumerate() {
                    if weekday_count[wd] > 0 {
                        *r = COLD_START_RATE * hits[wd][h] as f64 / weekday_count[wd] as f64;
                    }
                }
                row
            })
            .collect();
        Some(Self {
            rate,
            days_observed: 0,
            daily_cv: COLD_START_CV,
            mean_active_day: 0.0,
            weekly_per_short: None,
            cold_start: true,
        })
    }

    pub fn rate_at(&self, tz: Tz, t: DateTime<Utc>) -> f64 {
        let l = t.with_timezone(&tz);
        self.rate[l.weekday().num_days_from_monday() as usize][l.hour() as usize]
    }
}

pub fn build_profile(
    provider: ProviderId,
    segments: &[ConsumptionSegment],
    activity: &[ActivityEvent],
    tz: Tz,
    now: DateTime<Utc>,
    p: &ProfileParams,
) -> HourlyProfile {
    let since = now - Duration::days(p.lookback_days);
    let short: Vec<_> = segments
        .iter()
        .filter(|s| s.provider == provider && s.kind == WindowKind::ShortTerm && s.end >= since)
        .collect();
    // amounts[date][hour]
    let mut amounts: BTreeMap<NaiveDate, [f64; 24]> = BTreeMap::new();
    for s in &short {
        for (hour, amt) in distribute(s, activity) {
            let l = hour.with_timezone(&tz);
            amounts.entry(l.date_naive()).or_insert([0.0; 24])[l.hour() as usize] += amt;
        }
    }
    let first_day = short
        .first()
        .map(|s| s.start.with_timezone(&tz).date_naive());
    let today = now.with_timezone(&tz).date_naive();
    let mut weighted: Vec<[f64; 24]> = vec![[0.0; 24]; 7];
    let mut weights = [0.0f64; 7];
    let mut all_hours = [0.0f64; 24];
    let mut all_w = 0.0;
    let mut day_count = [0usize; 7];
    if let Some(mut d) = first_day {
        // Today is incomplete; including it would bias rates downward.
        while d < today {
            let age = (today - d).num_days() as f64;
            let w = 0.5f64.powf(age / p.half_life_days);
            let wd = d.weekday().num_days_from_monday() as usize;
            let row = amounts.get(&d).copied().unwrap_or([0.0; 24]);
            for h in 0..24 {
                weighted[wd][h] += w * row[h];
                all_hours[h] += w * row[h];
            }
            weights[wd] += w;
            all_w += w;
            day_count[wd] += 1;
            d += Duration::days(1);
        }
    }
    let mut rate = vec![[0.0; 24]; 7];
    for wd in 0..7 {
        for h in 0..24 {
            let own = if weights[wd] > 0.0 {
                weighted[wd][h] / weights[wd]
            } else {
                0.0
            };
            let pooled = if all_w > 0.0 {
                all_hours[h] / all_w
            } else {
                0.0
            };
            // Few samples of this weekday: blend toward the all-days profile.
            let k = (day_count[wd] as f64 / 3.0).min(1.0);
            rate[wd][h] = k * own + (1.0 - k) * pooled;
        }
    }
    let totals: Vec<f64> = amounts
        .values()
        .map(|r| r.iter().sum::<f64>())
        .filter(|t| *t > 0.5)
        .collect();
    let mean = if totals.is_empty() {
        0.0
    } else {
        totals.iter().sum::<f64>() / totals.len() as f64
    };
    let cv = if totals.len() >= 2 && mean > 0.0 {
        let var =
            totals.iter().map(|t| (t - mean).powi(2)).sum::<f64>() / (totals.len() - 1) as f64;
        (var.sqrt() / mean).min(2.0)
    } else {
        COLD_START_CV
    };
    let short_total: f64 = short.iter().map(|s| s.delta).sum();
    let weekly_total: f64 = segments
        .iter()
        .filter(|s| s.provider == provider && s.kind == WindowKind::Weekly && s.end >= since)
        .map(|s| s.delta)
        .sum();
    let weekly_per_short = (short_total >= 50.0 && weekly_total > 0.0)
        .then(|| (weekly_total / short_total).clamp(0.01, 1.0));
    HourlyProfile {
        rate,
        days_observed: amounts.len(),
        daily_cv: cv,
        mean_active_day: mean,
        weekly_per_short,
        cold_start: totals.len() < 3,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyPoint {
    pub date: NaiveDate,
    pub provider: ProviderId,
    pub short_term: f64,
    pub weekly: f64,
    pub interruption_minutes: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExhaustionEvent {
    pub provider: ProviderId,
    pub window_id: String,
    pub at: DateTime<Utc>,
    pub reset_at: Option<DateTime<Utc>>,
    /// Minutes of scheduled work lost until reset.
    pub work_minutes_lost: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForecastAccuracy {
    pub resolved: usize,
    pub correct: usize,
    /// None when nothing has resolved yet.
    pub accuracy: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DayActivity {
    pub date: NaiveDate,
    pub provider: ProviderId,
    pub first: DateTime<Utc>,
    pub last: DateTime<Utc>,
    pub observed_buckets: usize,
    pub inferred_buckets: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderTotals {
    pub provider: ProviderId,
    pub short_term: f64,
    pub weekly: f64,
    pub exhaustions: usize,
    pub interruption_minutes: i64,
    pub previous_short_term: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Insights {
    pub range_days: i64,
    pub daily: Vec<DailyPoint>,
    /// [weekday][hour] count of active 5-minute buckets.
    pub heatmap: Vec<[u32; 24]>,
    pub exhaustions: Vec<ExhaustionEvent>,
    /// Median local minute-of-day at which allowances ran out.
    pub typical_exhaustion_minute: Option<u32>,
    pub providers: Vec<ProviderTotals>,
    pub forecast_accuracy: ForecastAccuracy,
    pub day_activity: Vec<DayActivity>,
    /// Median share (0..1) of a day's short-term consumption before noon.
    pub before_noon_share: Option<f64>,
    pub days_with_data: usize,
}

fn median(mut v: Vec<f64>) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = v.len();
    Some(if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    })
}

pub fn exhaustion_events(rows: &[ObservationRow], work: &[Interval]) -> Vec<ExhaustionEvent> {
    let mut seen: HashMap<(ProviderId, String, Option<i64>), ()> = HashMap::new();
    let mut out = Vec::new();
    let mut sorted: Vec<_> = rows
        .iter()
        .filter(|r| r.used_percent.is_some_and(|u| u >= 99.5))
        .collect();
    sorted.sort_by_key(|r| r.first_seen_at);
    for r in sorted {
        let key = (
            r.provider,
            r.window_id.clone(),
            r.reset_at.map(|t| t.timestamp() / 300),
        );
        if seen.insert(key, ()).is_some() {
            continue;
        }
        let lost = match r.reset_at {
            Some(reset) if reset > r.first_seen_at => {
                let blocked = Interval::new(r.first_seen_at, reset);
                work.iter().map(|w| w.overlap_minutes(&blocked)).sum()
            }
            _ => 0,
        };
        out.push(ExhaustionEvent {
            provider: r.provider,
            window_id: r.window_id.clone(),
            at: r.first_seen_at,
            reset_at: r.reset_at,
            work_minutes_lost: lost,
        });
    }
    out
}

pub fn forecast_accuracy(f: &[ForecastRecord]) -> ForecastAccuracy {
    let resolved: Vec<_> = f.iter().filter(|r| r.outcome.is_some()).collect();
    let correct = resolved
        .iter()
        .filter(|r| {
            let exhausted = r.outcome.as_deref() == Some("exhausted");
            r.predicted_exhaust_at.is_some() == exhausted
        })
        .count();
    ForecastAccuracy {
        resolved: resolved.len(),
        correct,
        accuracy: (!resolved.is_empty()).then(|| correct as f64 / resolved.len() as f64),
    }
}

fn totals_entry(
    totals: &mut BTreeMap<ProviderId, ProviderTotals>,
    p: ProviderId,
) -> &mut ProviderTotals {
    totals.entry(p).or_insert(ProviderTotals {
        provider: p,
        short_term: 0.0,
        weekly: 0.0,
        exhaustions: 0,
        interruption_minutes: 0,
        previous_short_term: 0.0,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn insights(
    rows: &[ObservationRow],
    activity: &[ActivityEvent],
    forecasts: &[ForecastRecord],
    work: &[Interval],
    tz: Tz,
    now: DateTime<Utc>,
    range_days: i64,
) -> Insights {
    let from = now - Duration::days(range_days);
    let prev_from = from - Duration::days(range_days);
    let segments = consumption_segments(rows);
    let mut daily: BTreeMap<(NaiveDate, ProviderId), DailyPoint> = BTreeMap::new();
    let mut before_noon: BTreeMap<(NaiveDate, ProviderId), (f64, f64)> = BTreeMap::new();
    let mut totals: BTreeMap<ProviderId, ProviderTotals> = BTreeMap::new();
    for s in &segments {
        for (hour, amt) in distribute(s, activity) {
            let l = hour.with_timezone(&tz);
            let date = l.date_naive();
            if hour >= from && hour <= now {
                let e = daily.entry((date, s.provider)).or_insert(DailyPoint {
                    date,
                    provider: s.provider,
                    short_term: 0.0,
                    weekly: 0.0,
                    interruption_minutes: 0,
                });
                let t = totals_entry(&mut totals, s.provider);
                match s.kind {
                    WindowKind::ShortTerm => {
                        e.short_term += amt;
                        t.short_term += amt;
                        let b = before_noon.entry((date, s.provider)).or_default();
                        b.1 += amt;
                        if l.hour() < 12 {
                            b.0 += amt;
                        }
                    }
                    WindowKind::Weekly => {
                        e.weekly += amt;
                        t.weekly += amt;
                    }
                    WindowKind::Other => {}
                }
            } else if hour >= prev_from && hour < from && s.kind == WindowKind::ShortTerm {
                totals_entry(&mut totals, s.provider).previous_short_term += amt;
            }
        }
    }
    let exhaustions: Vec<_> = exhaustion_events(rows, work)
        .into_iter()
        .filter(|e| e.at >= from)
        .collect();
    for e in &exhaustions {
        let date = e.at.with_timezone(&tz).date_naive();
        let d = daily.entry((date, e.provider)).or_insert(DailyPoint {
            date,
            provider: e.provider,
            short_term: 0.0,
            weekly: 0.0,
            interruption_minutes: 0,
        });
        d.interruption_minutes += e.work_minutes_lost;
        let t = totals_entry(&mut totals, e.provider);
        t.exhaustions += 1;
        t.interruption_minutes += e.work_minutes_lost;
    }
    let mut heatmap = vec![[0u32; 24]; 7];
    let mut day_act: BTreeMap<(NaiveDate, ProviderId), DayActivity> = BTreeMap::new();
    for a in activity.iter().filter(|a| a.at >= from && a.at <= now) {
        let l = a.at.with_timezone(&tz);
        heatmap[l.weekday().num_days_from_monday() as usize][l.hour() as usize] += 1;
        let e = day_act
            .entry((l.date_naive(), a.provider))
            .or_insert(DayActivity {
                date: l.date_naive(),
                provider: a.provider,
                first: a.at,
                last: a.at,
                observed_buckets: 0,
                inferred_buckets: 0,
            });
        e.first = e.first.min(a.at);
        e.last = e.last.max(a.at);
        match a.kind {
            ActivityKind::Observed => e.observed_buckets += 1,
            ActivityKind::Inferred => e.inferred_buckets += 1,
        }
    }
    let typical = median(
        exhaustions
            .iter()
            .map(|e| {
                let l = e.at.with_timezone(&tz);
                f64::from(l.hour() * 60 + l.minute())
            })
            .collect(),
    )
    .map(|m| m as u32);
    let before_noon_share = median(
        before_noon
            .values()
            .filter(|(_, total)| *total >= 5.0)
            .map(|(am, total)| am / total)
            .collect(),
    );
    let days_with_data = daily
        .keys()
        .map(|(d, _)| *d)
        .collect::<std::collections::BTreeSet<_>>()
        .len();
    Insights {
        range_days,
        daily: daily.into_values().collect(),
        heatmap,
        exhaustions,
        typical_exhaustion_minute: typical,
        providers: totals.into_values().collect(),
        forecast_accuracy: forecast_accuracy(forecasts),
        day_activity: day_act.into_values().collect(),
        before_noon_share,
        days_with_data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::DataSource;
    use chrono::TimeZone;

    fn row(
        used: f64,
        first: DateTime<Utc>,
        last: DateTime<Utc>,
        reset: DateTime<Utc>,
    ) -> ObservationRow {
        ObservationRow {
            provider: ProviderId::Claude,
            window_id: "five_hour".into(),
            kind: WindowKind::ShortTerm,
            duration_minutes: Some(300),
            used_percent: Some(used),
            reset_at: Some(reset),
            first_seen_at: first,
            last_seen_at: last,
            source: DataSource::ClaudeStatusLine,
        }
    }

    fn t(h: u32, m: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 6, 1, h, m, 0).unwrap()
    }

    #[test]
    fn segments_within_and_across_window_instances() {
        let r1 = t(14, 0);
        let r2 = t(19, 30);
        let rows = vec![
            row(10.0, t(9, 0), t(9, 10), r1),
            row(40.0, t(10, 0), t(10, 0), r1),
            row(35.0, t(10, 30), t(10, 30), r1), // decrease: ignored
            row(15.0, t(15, 0), t(15, 0), r2),   // new window started 14:30
        ];
        let segs = consumption_segments(&rows);
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0].delta, 30.0);
        assert_eq!(segs[0].start, t(9, 10));
        assert_eq!(segs[1].delta, 15.0);
        assert_eq!(
            segs[1].start,
            t(14, 30),
            "new instance consumption starts at window start"
        );
    }

    #[test]
    fn distribute_splits_by_hour_or_activity() {
        let seg = ConsumptionSegment {
            provider: ProviderId::Claude,
            kind: WindowKind::ShortTerm,
            start: t(9, 30),
            end: t(10, 30),
            delta: 10.0,
        };
        let d = distribute(&seg, &[]);
        assert_eq!(d.len(), 2);
        assert!((d[0].1 - 5.0).abs() < 1e-9);
        let long = ConsumptionSegment {
            start: t(1, 0),
            end: t(11, 0),
            ..seg.clone()
        };
        let act = vec![
            ActivityEvent {
                provider: ProviderId::Claude,
                at: t(10, 0),
                kind: ActivityKind::Observed,
            },
            ActivityEvent {
                provider: ProviderId::Claude,
                at: t(10, 20),
                kind: ActivityKind::Observed,
            },
        ];
        let d = distribute(&long, &act);
        assert_eq!(
            d,
            vec![(t(10, 0), 10.0)],
            "long gap attributed to observed activity"
        );
    }

    #[test]
    fn profile_learns_morning_heavy_user() {
        let tz: Tz = "UTC".parse().unwrap();
        let mut rows = Vec::new();
        // 14 days, each with 30 points used between 9 and 10.
        for d in 0..14 {
            let base = Utc.with_ymd_and_hms(2026, 6, 1, 0, 0, 0).unwrap() + Duration::days(d);
            let reset = base + Duration::hours(14);
            rows.push(row(
                0.0,
                base + Duration::hours(9),
                base + Duration::hours(9),
                reset,
            ));
            rows.push(row(
                30.0,
                base + Duration::hours(10),
                base + Duration::hours(10),
                reset,
            ));
        }
        let segs = consumption_segments(&rows);
        let now = Utc.with_ymd_and_hms(2026, 6, 15, 0, 0, 0).unwrap();
        let p = build_profile(
            ProviderId::Claude,
            &segs,
            &[],
            tz,
            now,
            &ProfileParams::default(),
        );
        assert!(!p.cold_start);
        assert_eq!(p.days_observed, 14);
        assert!(p.rate[0][9] > 25.0, "Monday 9h ~30/h, got {}", p.rate[0][9]);
        assert!(p.rate[0][14] < 0.01);
        assert!(p.daily_cv < 0.01, "identical days have no variance");
        assert!((p.mean_active_day - 30.0).abs() < 1e-6);
    }

    #[test]
    fn cold_start_profile() {
        let mut work = [[false; 24]; 7];
        work[0][9] = true;
        let p = HourlyProfile::cold_start(&work);
        assert!(p.cold_start);
        assert_eq!(p.rate[0][9], COLD_START_RATE);
        assert_eq!(p.rate[0][10], 0.0);
    }

    #[test]
    fn activity_shaped_cold_start() {
        let tz: Tz = "UTC".parse().unwrap();
        let now = Utc.with_ymd_and_hms(2026, 6, 29, 0, 0, 0).unwrap(); // Monday
                                                                       // Four weeks of weekday evening work (19:00-21:00), nothing else.
        let mut act = Vec::new();
        for d in 0..28 {
            let day = now - Duration::days(28 - d);
            if day.weekday().num_days_from_monday() < 5 {
                for m in [0, 30, 60, 90] {
                    act.push(ActivityEvent {
                        provider: ProviderId::Claude,
                        at: day + Duration::hours(19) + Duration::minutes(m),
                        kind: ActivityKind::Observed,
                    });
                }
            }
        }
        let p =
            HourlyProfile::cold_start_from_activity(&act, ProviderId::Claude, tz, now, 42).unwrap();
        assert!(p.cold_start);
        assert!(
            (p.rate[0][19] - COLD_START_RATE).abs() < 1e-9,
            "every Monday active at 19h"
        );
        assert_eq!(p.rate[0][9], 0.0, "never active in the morning");
        assert_eq!(p.rate[5][19], 0.0, "weekends idle");
        assert!(
            HourlyProfile::cold_start_from_activity(&act[..8], ProviderId::Claude, tz, now, 42)
                .is_none(),
            "too few days"
        );
    }

    #[test]
    fn exhaustion_and_interruption() {
        let reset = t(14, 0);
        let rows = vec![
            row(80.0, t(10, 0), t(10, 0), reset),
            row(100.0, t(12, 0), t(13, 0), reset),
        ];
        let work = vec![Interval::new(t(9, 0), t(17, 0))];
        let ev = exhaustion_events(&rows, &work);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].work_minutes_lost, 120);
        let ins = insights(&rows, &[], &[], &work, "UTC".parse().unwrap(), t(18, 0), 7);
        assert_eq!(ins.exhaustions.len(), 1);
        assert_eq!(ins.typical_exhaustion_minute, Some(12 * 60));
        assert_eq!(ins.providers[0].interruption_minutes, 120);
        assert!((ins.providers[0].short_term - 20.0).abs() < 1e-9);
    }

    #[test]
    fn accuracy() {
        let mk = |pred: bool, out: &str| ForecastRecord {
            provider: ProviderId::Codex,
            window_id: "w".into(),
            reset_at: t(10, 0),
            created_at: t(9, 0),
            used_at_prediction: 50.0,
            predicted_exhaust_at: pred.then(|| t(9, 30)),
            outcome: Some(out.into()),
        };
        let a = forecast_accuracy(&[
            mk(true, "exhausted"),
            mk(true, "not_exhausted"),
            mk(false, "not_exhausted"),
        ]);
        assert_eq!((a.resolved, a.correct), (3, 2));
        assert_eq!(forecast_accuracy(&[]).accuracy, None);
    }
}
