//! Notification decisions. Pure: given state and preferences, produce
//! candidate notifications with stable de-duplication keys. The caller
//! records keys so the same event never notifies twice.

use crate::forecast::ShortTermForecast;
use crate::model::{ProviderId, WindowKind, WindowState, WindowView};
use chrono::{DateTime, Duration, Timelike, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NotificationPrefs {
    pub enabled: bool,
    /// Short-term used-percentage thresholds.
    pub thresholds: Vec<f64>,
    pub weekly_thresholds: Vec<f64>,
    pub predicted_exhaustion: bool,
    /// Warn when exhaustion is predicted within this many minutes.
    pub exhaustion_lead_minutes: i64,
    pub resets: bool,
    pub task_upcoming: bool,
    pub task_upcoming_minutes: i64,
    pub task_failed: bool,
    pub provider_disconnected: bool,
    /// Local minutes `[start, end)`; may wrap midnight.
    pub quiet_hours: Option<(u16, u16)>,
}

impl Default for NotificationPrefs {
    fn default() -> Self {
        Self {
            enabled: true,
            thresholds: vec![80.0, 95.0],
            weekly_thresholds: vec![75.0, 90.0],
            predicted_exhaustion: true,
            exhaustion_lead_minutes: 45,
            resets: true,
            task_upcoming: true,
            task_upcoming_minutes: 10,
            task_failed: true,
            provider_disconnected: true,
            quiet_hours: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationCandidate {
    pub key: String,
    pub kind: String,
    pub title: String,
    pub body: String,
}

pub struct UpcomingTask {
    pub task_id: i64,
    pub name: String,
    pub at: DateTime<Utc>,
    pub remind_only: bool,
}

pub struct FailedRun {
    pub run_id: i64,
    pub task_name: String,
    pub message: Option<String>,
}

pub struct NotifyInput<'a> {
    pub views: &'a [WindowView],
    pub forecasts: &'a [(ProviderId, ShortTermForecast)],
    pub upcoming: &'a [UpcomingTask],
    pub failed: &'a [FailedRun],
    /// Providers that were connected and now report an error, with the time
    /// the problem was first seen.
    pub disconnected: &'a [(ProviderId, DateTime<Utc>)],
    pub prefs: &'a NotificationPrefs,
    pub tz: Tz,
    pub now: DateTime<Utc>,
}

pub fn in_quiet_hours(prefs: &NotificationPrefs, tz: Tz, now: DateTime<Utc>) -> bool {
    let Some((a, b)) = prefs.quiet_hours else {
        return false;
    };
    let l = now.with_timezone(&tz);
    let m = (l.hour() * 60 + l.minute()) as u16;
    if a == b {
        false
    } else if a < b {
        m >= a && m < b
    } else {
        m >= a || m < b
    }
}

fn label(v: &WindowView) -> &'static str {
    match v.window.kind {
        WindowKind::ShortTerm => "short-term",
        WindowKind::Weekly => "weekly",
        WindowKind::Other => "usage",
    }
}

fn duration_text(mins: i64) -> String {
    if mins < 60 {
        format!("{mins} min")
    } else {
        format!("{}h {:02}m", mins / 60, mins % 60)
    }
}

pub fn evaluate(i: &NotifyInput<'_>) -> Vec<NotificationCandidate> {
    let p = i.prefs;
    if !p.enabled || in_quiet_hours(p, i.tz, i.now) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for v in i.views {
        let name = v.window.provider.display_name();
        let reset_key = v.window.reset_at.map(|r| r.timestamp()).unwrap_or(0);
        match (v.state, v.current_used_percent) {
            (WindowState::Active, Some(used)) => {
                let thresholds = if v.window.kind == WindowKind::Weekly {
                    &p.weekly_thresholds
                } else {
                    &p.thresholds
                };
                // Only the highest crossed threshold notifies.
                if let Some(t) = thresholds
                    .iter()
                    .copied()
                    .filter(|t| used >= *t)
                    .fold(None, |a: Option<f64>, t| Some(a.map_or(t, |x| x.max(t))))
                {
                    let reset_in = v.window.reset_at.map(|r| (r - i.now).num_minutes().max(0));
                    out.push(NotificationCandidate {
                        key: format!(
                            "threshold:{}:{}:{}:{}",
                            v.window.provider, v.window.window_id, reset_key, t as i64
                        ),
                        kind: if v.window.kind == WindowKind::Weekly {
                            "weekly".into()
                        } else {
                            "threshold".into()
                        },
                        title: format!("{name}: {used:.0}% of {} allowance used", label(v)),
                        body: match reset_in {
                            Some(m) => format!("Resets in {}.", duration_text(m)),
                            None => "Reset time not reported.".into(),
                        },
                    });
                }
            }
            (WindowState::Reset | WindowState::NotStarted, _)
                if p.resets && v.window.kind == WindowKind::ShortTerm =>
            {
                let Some(reset) = v.window.reset_at else {
                    continue;
                };
                let was_high = v.window.used_percent.is_some_and(|u| u >= 80.0);
                if was_high && i.now - reset <= Duration::minutes(30) {
                    out.push(NotificationCandidate {
                        key: format!(
                            "reset:{}:{}:{}",
                            v.window.provider, v.window.window_id, reset_key
                        ),
                        kind: "reset".into(),
                        title: format!("{name} allowance has reset"),
                        body: "A fresh short-term window starts with your next request.".into(),
                    });
                }
            }
            _ => {}
        }
    }
    if p.predicted_exhaustion {
        for (provider, f) in i.forecasts {
            if let ShortTermForecast::RunsOut { at, minutes, .. } = f {
                if *minutes <= p.exhaustion_lead_minutes {
                    out.push(NotificationCandidate {
                        // One warning per provider per 30-minute bucket of the projected time.
                        key: format!("exhaust:{}:{}", provider, at.timestamp() / 1800),
                        kind: "exhaustion".into(),
                        title: format!(
                            "{} may run out in about {}",
                            provider.display_name(),
                            duration_text((*minutes / 5 * 5).max(5))
                        ),
                        body: "Estimate based on your pace over the last hour.".into(),
                    });
                }
            }
        }
    }
    if p.task_upcoming {
        for t in i.upcoming {
            let mins = (t.at - i.now).num_minutes();
            if (0..=p.task_upcoming_minutes).contains(&mins) {
                out.push(NotificationCandidate {
                    key: format!("upcoming:{}:{}", t.task_id, t.at.timestamp()),
                    kind: "task_upcoming".into(),
                    title: if t.remind_only {
                        format!("Reminder: {}", t.name)
                    } else {
                        format!("Scheduled task in {} min: {}", mins.max(1), t.name)
                    },
                    body: if t.remind_only {
                        "Time to run this task.".into()
                    } else {
                        "Pause from the tray menu to skip it.".into()
                    },
                });
            }
        }
    }
    if p.task_failed {
        for f in i.failed {
            out.push(NotificationCandidate {
                key: format!("failed:{}", f.run_id),
                kind: "task_failed".into(),
                title: format!("Scheduled task failed: {}", f.task_name),
                body: f
                    .message
                    .clone()
                    .unwrap_or_else(|| "Open the app for details.".into()),
            });
        }
    }
    if p.provider_disconnected {
        for (provider, since) in i.disconnected {
            if i.now - *since >= Duration::minutes(10) {
                out.push(NotificationCandidate {
                    key: format!("disconnected:{}:{}", provider, since.timestamp() / 86400),
                    kind: "disconnected".into(),
                    title: format!("{} is disconnected", provider.display_name()),
                    body: "Usage data is no longer updating. Open Providers to troubleshoot."
                        .into(),
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forecast::Pace;
    use crate::model::{evaluate_window, DataSource, FreshnessPolicy, UsageWindow};
    use chrono::TimeZone;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 6, 1, 15, 0, 0).unwrap()
    }

    fn view(used: f64, reset: DateTime<Utc>, kind: WindowKind) -> WindowView {
        evaluate_window(
            &UsageWindow {
                provider: ProviderId::Claude,
                window_id: "five_hour".into(),
                kind,
                duration_minutes: Some(300),
                used_percent: Some(used),
                reset_at: Some(reset),
                observed_at: now() - Duration::minutes(40),
                source: DataSource::ClaudeStatusLine,
            },
            now(),
            &FreshnessPolicy::default(),
        )
    }

    fn input<'a>(views: &'a [WindowView], prefs: &'a NotificationPrefs) -> NotifyInput<'a> {
        NotifyInput {
            views,
            forecasts: &[],
            upcoming: &[],
            failed: &[],
            disconnected: &[],
            prefs,
            tz: Tz::UTC,
            now: now(),
        }
    }

    #[test]
    fn highest_threshold_only_with_stable_key() {
        let prefs = NotificationPrefs::default();
        let v = [view(
            96.0,
            now() + Duration::hours(1),
            WindowKind::ShortTerm,
        )];
        let out = evaluate(&input(&v, &prefs));
        assert_eq!(out.len(), 1);
        assert!(out[0].key.ends_with(":95"));
        assert_eq!(
            evaluate(&input(&v, &prefs))[0].key,
            out[0].key,
            "same event -> same key"
        );
    }

    #[test]
    fn reset_notification_only_when_recent_and_relevant() {
        let prefs = NotificationPrefs::default();
        let v = [view(
            90.0,
            now() - Duration::minutes(10),
            WindowKind::ShortTerm,
        )];
        assert_eq!(evaluate(&input(&v, &prefs))[0].kind, "reset");
        let old = [view(
            90.0,
            now() - Duration::hours(2),
            WindowKind::ShortTerm,
        )];
        assert!(evaluate(&input(&old, &prefs)).is_empty());
        let low = [view(
            20.0,
            now() - Duration::minutes(10),
            WindowKind::ShortTerm,
        )];
        assert!(evaluate(&input(&low, &prefs)).is_empty());
    }

    #[test]
    fn quiet_hours_wrap_midnight() {
        let prefs = NotificationPrefs {
            quiet_hours: Some((22 * 60, 7 * 60)),
            ..Default::default()
        };
        assert!(in_quiet_hours(
            &prefs,
            Tz::UTC,
            Utc.with_ymd_and_hms(2026, 6, 1, 23, 0, 0).unwrap()
        ));
        assert!(in_quiet_hours(
            &prefs,
            Tz::UTC,
            Utc.with_ymd_and_hms(2026, 6, 1, 6, 59, 0).unwrap()
        ));
        assert!(!in_quiet_hours(
            &prefs,
            Tz::UTC,
            Utc.with_ymd_and_hms(2026, 6, 1, 7, 0, 0).unwrap()
        ));
        let v = [view(
            96.0,
            now() + Duration::hours(1),
            WindowKind::ShortTerm,
        )];
        let quiet = NotificationPrefs {
            quiet_hours: Some((14 * 60, 16 * 60)),
            ..Default::default()
        };
        assert!(evaluate(&input(&v, &quiet)).is_empty());
    }

    #[test]
    fn exhaustion_tasks_and_disconnect() {
        let prefs = NotificationPrefs::default();
        let pace = Pace {
            per_hour: 40.0,
            basis_minutes: 60,
            samples: 5,
        };
        let f = [(
            ProviderId::Codex,
            ShortTermForecast::RunsOut {
                at: now() + Duration::minutes(30),
                minutes: 30,
                pace,
            },
        )];
        let up = [UpcomingTask {
            task_id: 3,
            name: "Brief".into(),
            at: now() + Duration::minutes(5),
            remind_only: false,
        }];
        let failed = [FailedRun {
            run_id: 9,
            task_name: "Brief".into(),
            message: None,
        }];
        let disc = [
            (ProviderId::Codex, now() - Duration::minutes(15)),
            (ProviderId::Claude, now() - Duration::minutes(2)),
        ];
        let i = NotifyInput {
            forecasts: &f,
            upcoming: &up,
            failed: &failed,
            disconnected: &disc,
            ..input(&[], &prefs)
        };
        let kinds: Vec<_> = evaluate(&i).into_iter().map(|c| c.kind).collect();
        assert_eq!(
            kinds,
            vec!["exhaustion", "task_upcoming", "task_failed", "disconnected"]
        );
    }

    #[test]
    fn disabled_means_silent() {
        let prefs = NotificationPrefs {
            enabled: false,
            ..Default::default()
        };
        let v = [view(
            99.0,
            now() + Duration::hours(1),
            WindowKind::ShortTerm,
        )];
        assert!(evaluate(&input(&v, &prefs)).is_empty());
    }
}
