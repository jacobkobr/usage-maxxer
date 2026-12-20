//! Simulation mode: a deterministic synthetic world for developing and
//! evaluating the application without spending real usage.
//!
//! Everything produced here is tagged `DataSource::Simulation` and
//! `ProviderStatus::simulated = true`, and simulation uses its own database
//! file. It is never substituted for unavailable real data.

use crate::db::{ActivityKind, Db};
use crate::model::{
    Capabilities, ConnectionState, DataSource, ProviderId, ProviderStatus, Support, UsageSnapshot,
    UsageWindow, WindowKind,
};
use crate::providers::capabilities;
use crate::schedule::{DaySchedule, WorkSchedule, WorkSession};
use crate::tasks::{SchedulingMode, TaskAction, TaskDef, TaskTemplate};
use chrono::{DateTime, Datelike, Duration, Timelike, Utc, Weekday};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scenario {
    BothConnected,
    ClaudeOnly,
    CodexOnly,
    NoProviders,
    ActiveWindow,
    NoActiveWindow,
    WeeklyOnly,
    NearlyExhausted,
    FullyExhausted,
    StaleData,
    Disconnected,
    IrregularHours,
    HeavyWeekend,
    WokeAfterTask,
}

impl Scenario {
    pub const ALL: [Scenario; 14] = [
        Scenario::BothConnected,
        Scenario::ClaudeOnly,
        Scenario::CodexOnly,
        Scenario::NoProviders,
        Scenario::ActiveWindow,
        Scenario::NoActiveWindow,
        Scenario::WeeklyOnly,
        Scenario::NearlyExhausted,
        Scenario::FullyExhausted,
        Scenario::StaleData,
        Scenario::Disconnected,
        Scenario::IrregularHours,
        Scenario::HeavyWeekend,
        Scenario::WokeAfterTask,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Scenario::BothConnected => "Both providers connected",
            Scenario::ClaudeOnly => "Only Claude Code installed",
            Scenario::CodexOnly => "Only Codex installed",
            Scenario::NoProviders => "No providers installed",
            Scenario::ActiveWindow => "Active five-hour windows",
            Scenario::NoActiveWindow => "No active window",
            Scenario::WeeklyOnly => "Weekly-only subscription",
            Scenario::NearlyExhausted => "Nearly exhausted allowance",
            Scenario::FullyExhausted => "Fully exhausted allowance",
            Scenario::StaleData => "Stale usage information",
            Scenario::Disconnected => "Disconnected provider",
            Scenario::IrregularHours => "Irregular working hours",
            Scenario::HeavyWeekend => "Heavy weekend usage",
            Scenario::WokeAfterTask => "Machine woke after a scheduled task",
        }
    }

    fn installed(self, p: ProviderId) -> bool {
        match self {
            Scenario::NoProviders => false,
            Scenario::ClaudeOnly => p == ProviderId::Claude,
            Scenario::CodexOnly => p == ProviderId::Codex,
            _ => true,
        }
    }

    fn pattern(self) -> Pattern {
        match self {
            Scenario::IrregularHours => Pattern::Irregular,
            Scenario::HeavyWeekend => Pattern::Weekend,
            _ => Pattern::Regular,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pattern {
    Regular,
    Irregular,
    Weekend,
}

/// Small deterministic PRNG (SplitMix64) for synthetic data only.
#[derive(Debug, Clone)]
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^ (z >> 31)
    }

    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    fn day_seed(day: i64, salt: u64) -> Self {
        Rng((day as u64).wrapping_mul(0x2545F4914F6CDD1D) ^ salt)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimWindow {
    pub used: f64,
    pub reset_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimProvider {
    pub provider: ProviderId,
    pub installed: bool,
    pub connection: ConnectionState,
    pub has_short_window: bool,
    pub short: SimWindow,
    pub weekly: SimWindow,
    /// When observations stop flowing (stale/disconnected scenarios).
    pub frozen_at: Option<DateTime<Utc>>,
    pub last_observation: Option<DateTime<Utc>>,
    /// Consumption multiplier relative to the base user.
    pub intensity: f64,
}

/// The simulated world. Time only moves via `advance`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimWorld {
    pub scenario: Scenario,
    pub now: DateTime<Utc>,
    pub providers: Vec<SimProvider>,
}

pub const SHORT_MINUTES: i64 = 300;
pub const WEEK_MINUTES: i64 = 7 * 24 * 60;
const WEEKLY_PER_SHORT: f64 = 0.12;

impl SimWorld {
    pub fn new(scenario: Scenario, now: DateTime<Utc>) -> Self {
        let providers = ProviderId::ALL
            .iter()
            .map(|&p| {
                let installed = scenario.installed(p);
                let connection = if !installed {
                    ConnectionState::NotInstalled
                } else if scenario == Scenario::Disconnected && p == ProviderId::Codex {
                    ConnectionState::Error(
                        "The Codex app server exited unexpectedly (simulated)".into(),
                    )
                } else if scenario == Scenario::Disconnected && p == ProviderId::Claude {
                    ConnectionState::NotConfigured
                } else {
                    ConnectionState::Connected
                };
                let weekly_reset = now + Duration::hours(80);
                let (short, weekly) = match scenario {
                    Scenario::NoActiveWindow => (
                        SimWindow {
                            used: 0.0,
                            reset_at: None,
                        },
                        SimWindow {
                            used: 34.0,
                            reset_at: Some(weekly_reset),
                        },
                    ),
                    Scenario::NearlyExhausted => (
                        SimWindow {
                            used: 91.0,
                            reset_at: Some(now + Duration::minutes(105)),
                        },
                        SimWindow {
                            used: 62.0,
                            reset_at: Some(weekly_reset),
                        },
                    ),
                    Scenario::FullyExhausted => (
                        SimWindow {
                            used: 100.0,
                            reset_at: Some(now + Duration::minutes(47)),
                        },
                        SimWindow {
                            used: 71.0,
                            reset_at: Some(weekly_reset),
                        },
                    ),
                    _ => (
                        SimWindow {
                            used: if p == ProviderId::Claude { 42.0 } else { 28.0 },
                            reset_at: Some(
                                now + Duration::minutes(if p == ProviderId::Claude {
                                    143
                                } else {
                                    211
                                }),
                            ),
                        },
                        SimWindow {
                            used: if p == ProviderId::Claude { 38.0 } else { 22.0 },
                            reset_at: Some(weekly_reset),
                        },
                    ),
                };
                let frozen_at = match scenario {
                    Scenario::StaleData => Some(now - Duration::hours(3)),
                    Scenario::Disconnected => Some(now - Duration::minutes(40)),
                    _ => None,
                };
                SimProvider {
                    provider: p,
                    installed,
                    connection,
                    has_short_window: scenario != Scenario::WeeklyOnly,
                    short,
                    weekly,
                    frozen_at,
                    last_observation: None,
                    intensity: if p == ProviderId::Claude { 1.0 } else { 0.7 },
                }
            })
            .collect();
        Self {
            scenario,
            now,
            providers,
        }
    }

    /// Expected points/hour at `t` for the base user (deterministic per day).
    pub fn base_rate(&self, t: DateTime<Utc>) -> f64 {
        rate_for(self.scenario.pattern(), t)
    }

    /// Advance the world, recording observations and activity in `db`.
    pub fn advance(&mut self, by: Duration, db: &Db) -> crate::db::Result<()> {
        let end = self.now + by;
        let step = Duration::minutes(5);
        while self.now < end {
            let t = self.now;
            let rate = self.base_rate(t);
            for p in self.providers.iter_mut().filter(|p| p.installed) {
                step_provider(p, t, rate * p.intensity, step);
                let flowing = p.frozen_at.is_none_or(|f| t < f);
                let working = rate > 0.0;
                // Claude observations arrive only while working (status line);
                // Codex is polled every 10 minutes regardless.
                let observe = flowing
                    && match p.provider {
                        ProviderId::Claude => working,
                        ProviderId::Codex => t.minute() % 10 == 0,
                    };
                if observe {
                    db.record_snapshot(&snapshot_of(p, t + step))?;
                    p.last_observation = Some(t + step);
                }
                if flowing && working {
                    let kind = if p.provider == ProviderId::Claude {
                        ActivityKind::Observed
                    } else {
                        ActivityKind::Inferred
                    };
                    db.record_activity(p.provider, t, kind)?;
                }
            }
            self.now = t + step;
        }
        Ok(())
    }

    pub fn statuses(&self) -> Vec<ProviderStatus> {
        self.providers
            .iter()
            .map(|p| ProviderStatus {
                provider: p.provider,
                display_name: p.provider.display_name().into(),
                installed: p.installed,
                executable: p
                    .installed
                    .then(|| format!("(simulated) {}", crate::providers::cli_name(p.provider))),
                version: p.installed.then(|| "0.0.0-sim".into()),
                connection: p.connection.clone(),
                plan: p
                    .installed
                    .then(|| if p.has_short_window { "plus" } else { "pro" }.into()),
                capabilities: sim_caps(p.provider),
                last_observation_at: p.last_observation,
                last_error: match &p.connection {
                    ConnectionState::Error(e) => Some(e.clone()),
                    _ => None,
                },
                simulated: true,
            })
            .collect()
    }

    /// Generate `days` of synthetic history ending at `self.now`, then
    /// restore the scenario's present-moment state.
    pub fn seed_history(&mut self, db: &mut Db, days: i64) -> crate::db::Result<()> {
        let present = self.clone();
        let start = self.now - Duration::days(days);
        let mut past = SimWorld::new(Scenario::BothConnected, start);
        past.scenario = match self.scenario {
            Scenario::IrregularHours | Scenario::HeavyWeekend => self.scenario,
            _ => Scenario::BothConnected,
        };
        for (pp, cur) in past.providers.iter_mut().zip(&present.providers) {
            pp.installed = cur.installed;
            pp.has_short_window = cur.has_short_window;
            pp.short = SimWindow {
                used: 0.0,
                reset_at: None,
            };
            pp.weekly = SimWindow {
                used: 0.0,
                reset_at: None,
            };
            pp.frozen_at = cur.frozen_at;
        }
        db.transaction(|db| past.advance(Duration::days(days), db))?;
        // Present-moment state from the scenario, observed now (unless frozen).
        *self = present;
        for p in self.providers.iter_mut().filter(|p| p.installed) {
            let at = p.frozen_at.unwrap_or(self.now).min(self.now);
            if p.frozen_at.is_some() || p.connection == ConnectionState::Connected {
                db.record_snapshot(&snapshot_of(p, at))?;
                p.last_observation = Some(at);
            }
        }
        Ok(())
    }

    /// A sensible default schedule for the scenario's synthetic user.
    pub fn schedule(&self) -> WorkSchedule {
        let wk = DaySchedule {
            enabled: true,
            sessions: vec![WorkSession::hm(9, 0, 17, 0)],
        };
        let off = DaySchedule {
            enabled: false,
            sessions: vec![WorkSession::hm(9, 0, 17, 0)],
        };
        let mut s = WorkSchedule {
            timezone: Some("UTC".into()),
            days: [
                wk.clone(),
                wk.clone(),
                wk.clone(),
                wk.clone(),
                wk.clone(),
                off.clone(),
                off,
            ],
        };
        match self.scenario {
            Scenario::IrregularHours => {
                s.days[2] = DaySchedule {
                    enabled: true,
                    sessions: vec![WorkSession::hm(12, 0, 20, 0)],
                };
                s.days[4] = DaySchedule {
                    enabled: true,
                    sessions: vec![WorkSession::hm(9, 0, 15, 0)],
                };
                s.days[3] = DaySchedule {
                    enabled: true,
                    sessions: vec![WorkSession::hm(9, 0, 12, 0), WorkSession::hm(20, 0, 1, 0)],
                };
            }
            Scenario::HeavyWeekend => {
                s.days[5] = DaySchedule {
                    enabled: true,
                    sessions: vec![WorkSession::hm(10, 0, 18, 0)],
                };
                s.days[6] = DaySchedule {
                    enabled: true,
                    sessions: vec![WorkSession::hm(10, 0, 18, 0)],
                };
            }
            _ => {}
        }
        s
    }

    /// Example approved tasks for the scenario.
    pub fn tasks(&self, working_dir: &str) -> Vec<TaskDef> {
        let mut v = Vec::new();
        if self
            .providers
            .iter()
            .any(|p| p.provider == ProviderId::Claude && p.installed)
        {
            v.push(TaskDef {
                id: 0,
                name: "Morning briefing".into(),
                provider: ProviderId::Claude,
                template: TaskTemplate::MorningBriefing,
                prompt: TaskTemplate::MorningBriefing.default_prompt().into(),
                working_dir: Some(working_dir.into()),
                time_min: if self.scenario == Scenario::WokeAfterTask {
                    7 * 60
                } else {
                    8 * 60 + 45
                },
                weekdays: [true, true, true, true, true, false, false],
                timezone: Some("UTC".into()),
                mode: SchedulingMode::Assisted,
                bounds: Some((5 * 60, 9 * 60)),
                estimated_cost_percent: Some(5.0),
                action: TaskAction::Run,
                enabled: true,
                catch_up_minutes: 120,
                timeout_minutes: 15,
                max_runs_per_day: 3,
            });
        }
        if self
            .providers
            .iter()
            .any(|p| p.provider == ProviderId::Codex && p.installed)
        {
            v.push(TaskDef {
                id: 0,
                name: "Summarize overnight commits".into(),
                provider: ProviderId::Codex,
                template: TaskTemplate::CommitSummary,
                prompt: TaskTemplate::CommitSummary.default_prompt().into(),
                working_dir: Some(working_dir.into()),
                time_min: 8 * 60,
                weekdays: [true, true, true, true, true, false, false],
                timezone: Some("UTC".into()),
                mode: SchedulingMode::Manual,
                bounds: None,
                estimated_cost_percent: Some(4.0),
                action: TaskAction::Remind,
                enabled: true,
                catch_up_minutes: 60,
                timeout_minutes: 15,
                max_runs_per_day: 3,
            });
        }
        v
    }

    /// For `WokeAfterTask`: the scheduler should behave as if it last ran
    /// this long ago.
    pub fn wake_gap(&self) -> Option<Duration> {
        (self.scenario == Scenario::WokeAfterTask).then(|| Duration::minutes(150))
    }
}

fn sim_caps(p: ProviderId) -> Capabilities {
    let mut c = capabilities(p);
    // Simulated providers never execute real tasks.
    c.headless_tasks = Support::Unsupported;
    c
}

fn rate_for(pattern: Pattern, t: DateTime<Utc>) -> f64 {
    let day = t.timestamp().div_euclid(86400);
    let mut rng = Rng::day_seed(day, 0xC0FFEE);
    let wd = t.weekday();
    let minute = t.hour() * 60 + t.minute();
    let weekend = matches!(wd, Weekday::Sat | Weekday::Sun);
    let (start, end, rate) = match pattern {
        Pattern::Regular => {
            if weekend {
                return 0.0;
            }
            let s = 9 * 60 + (rng.unit() * 40.0) as u32;
            let e = 16 * 60 + 30 + (rng.unit() * 90.0) as u32;
            (s, e, 18.0 + rng.unit() * 12.0)
        }
        Pattern::Irregular => {
            if wd == Weekday::Sun {
                return 0.0;
            }
            let s = 8 * 60 + (rng.unit() * 300.0) as u32;
            let len = 240 + (rng.unit() * 360.0) as u32;
            (s, (s + len).min(24 * 60), 12.0 + rng.unit() * 25.0)
        }
        Pattern::Weekend => {
            if weekend {
                (10 * 60, 18 * 60, 30.0 + rng.unit() * 8.0)
            } else {
                (10 * 60, 15 * 60, 8.0 + rng.unit() * 6.0)
            }
        }
    };
    if minute < start || minute >= end {
        return 0.0;
    }
    // Lunch dip.
    if (12 * 60..12 * 60 + 45).contains(&minute) {
        return rate * 0.2;
    }
    rate
}

fn step_provider(p: &mut SimProvider, t: DateTime<Utc>, rate: f64, step: Duration) {
    if p.short.reset_at.is_some_and(|r| t >= r) {
        p.short = SimWindow {
            used: 0.0,
            reset_at: None,
        };
    }
    if p.weekly.reset_at.is_some_and(|r| t >= r) {
        p.weekly = SimWindow {
            used: 0.0,
            reset_at: None,
        };
    }
    let demand = rate * step.num_minutes() as f64 / 60.0;
    if demand <= 0.0 || p.weekly.used >= 100.0 {
        return;
    }
    if p.weekly.reset_at.is_none() {
        p.weekly.reset_at = Some(t + Duration::minutes(WEEK_MINUTES));
    }
    if p.has_short_window {
        if p.short.reset_at.is_none() {
            p.short.reset_at = Some(t + Duration::minutes(SHORT_MINUTES));
        }
        let take = demand.min(100.0 - p.short.used);
        p.short.used += take;
        p.weekly.used = (p.weekly.used + take * WEEKLY_PER_SHORT).min(100.0);
    } else {
        // Weekly-only plans burn the weekly window directly (more slowly).
        p.weekly.used = (p.weekly.used + demand * WEEKLY_PER_SHORT * 0.6).min(100.0);
    }
}

fn snapshot_of(p: &SimProvider, at: DateTime<Utc>) -> UsageSnapshot {
    let (short_id, weekly_id) = match p.provider {
        ProviderId::Claude => ("five_hour", "seven_day"),
        ProviderId::Codex => ("codex.primary", "codex.secondary"),
    };
    let mut windows = Vec::new();
    if p.has_short_window && p.short.reset_at.is_some() {
        windows.push(UsageWindow {
            provider: p.provider,
            window_id: short_id.into(),
            kind: WindowKind::ShortTerm,
            duration_minutes: Some(SHORT_MINUTES),
            used_percent: Some((p.short.used * 10.0).round() / 10.0),
            reset_at: p.short.reset_at,
            observed_at: at,
            source: DataSource::Simulation,
        });
    }
    if p.weekly.reset_at.is_some() {
        windows.push(UsageWindow {
            provider: p.provider,
            window_id: weekly_id.into(),
            kind: WindowKind::Weekly,
            duration_minutes: Some(WEEK_MINUTES),
            used_percent: Some((p.weekly.used * 10.0).round() / 10.0),
            reset_at: p.weekly.reset_at,
            observed_at: at,
            source: DataSource::Simulation,
        });
    }
    UsageSnapshot {
        provider: p.provider,
        observed_at: at,
        windows,
        plan: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine;
    use crate::model::{evaluate_window, FreshnessPolicy, WindowState};
    use chrono::TimeZone;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 6, 3, 10, 0, 0).unwrap() // Wednesday
    }

    #[test]
    fn every_scenario_builds_and_seeds() {
        for s in Scenario::ALL {
            let mut db = Db::open_in_memory().unwrap();
            let mut w = SimWorld::new(s, now());
            w.seed_history(&mut db, 30).unwrap();
            let statuses = w.statuses();
            assert!(statuses.iter().all(|st| st.simulated), "{s:?}");
            let d = engine::dashboard(&db, statuses, w.now, true).unwrap();
            assert_eq!(d.providers.len(), 2);
            if s == Scenario::NoProviders {
                assert!(d.providers.iter().all(|p| p.windows.is_empty()));
            }
        }
    }

    #[test]
    fn deterministic_history() {
        let mut a = Db::open_in_memory().unwrap();
        let mut b = Db::open_in_memory().unwrap();
        SimWorld::new(Scenario::BothConnected, now())
            .seed_history(&mut a, 14)
            .unwrap();
        SimWorld::new(Scenario::BothConnected, now())
            .seed_history(&mut b, 14)
            .unwrap();
        assert_eq!(a.counts().unwrap(), b.counts().unwrap());
    }

    #[test]
    fn advancing_time_resets_windows_without_waiting() {
        let db = Db::open_in_memory().unwrap();
        let mut w = SimWorld::new(Scenario::FullyExhausted, now());
        let reset = w.providers[0].short.reset_at.unwrap();
        w.advance(Duration::hours(1), &db).unwrap();
        assert!(w.now > reset);
        assert!(
            w.providers[0].short.used < 100.0,
            "window reset after advancing"
        );
    }

    #[test]
    fn stale_scenario_is_stale() {
        let mut db = Db::open_in_memory().unwrap();
        let mut w = SimWorld::new(Scenario::StaleData, now());
        w.seed_history(&mut db, 7).unwrap();
        let latest = db.latest_windows(ProviderId::Claude).unwrap();
        let v = evaluate_window(&latest[0], w.now, &FreshnessPolicy::default());
        assert_eq!(v.freshness, crate::model::Freshness::Stale);
    }

    #[test]
    fn weekly_only_has_no_short_window() {
        let mut db = Db::open_in_memory().unwrap();
        let mut w = SimWorld::new(Scenario::WeeklyOnly, now());
        w.seed_history(&mut db, 7).unwrap();
        let latest = db.latest_windows(ProviderId::Codex).unwrap();
        assert!(latest.iter().all(|x| x.kind == WindowKind::Weekly));
    }

    #[test]
    fn exhausted_scenario_reports_zero_remaining() {
        let mut db = Db::open_in_memory().unwrap();
        let mut w = SimWorld::new(Scenario::FullyExhausted, now());
        w.seed_history(&mut db, 3).unwrap();
        let v = engine::provider_views(&db, ProviderId::Claude, w.now).unwrap();
        let short = v
            .iter()
            .find(|x| x.window.kind == WindowKind::ShortTerm)
            .unwrap();
        assert_eq!(short.state, WindowState::Active);
        assert_eq!(short.remaining_percent, Some(0.0));
    }

    #[test]
    fn learned_profile_from_synthetic_history_supports_recommendation() {
        let mut db = Db::open_in_memory().unwrap();
        let mut w = SimWorld::new(Scenario::BothConnected, now());
        w.seed_history(&mut db, 30).unwrap();
        db.set_work_schedule("default", &w.schedule(), now())
            .unwrap();
        let tz = chrono_tz::Tz::UTC;
        let p = engine::learned_profile(&db, ProviderId::Claude, tz, w.now).unwrap();
        assert!(!p.cold_start);
        assert!(p.days_observed >= 15, "{}", p.days_observed);
        assert!(
            p.rate[0][10] > 5.0,
            "weekday mid-morning consumption learned: {}",
            p.rate[0][10]
        );
        assert!(p.rate[5][10] < 1.0, "weekends idle");
        let mut task = w.tasks(".")[0].clone();
        task.id = db.save_task(&task, now()).unwrap();
        let r = engine::recommend_for_task(&db, &task, w.now, &engine::PlannerSettings::default())
            .unwrap();
        let rec = r.recommendation.expect("recommendation");
        assert!(rec.candidates.len() > 10);
        assert!(!rec.explanation.is_empty());
    }
}
