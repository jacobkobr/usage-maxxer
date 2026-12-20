//! Application state shared between commands, the tray and the background
//! service.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use umcore::clock::{Clock, ManualClock, SystemClock};
use umcore::db::{Db, RetentionPolicy};
use umcore::engine::PlannerSettings;
use umcore::model::ProviderId;
use umcore::notify_rules::NotificationPrefs;
use umcore::paths::AppPaths;
use umcore::providers::codex_monitor::CodexMonitor;
use umcore::sim::{Scenario, SimWorld};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrayMetric {
    /// Gauge of the most constrained short-term remaining percentage.
    ShortTerm,
    /// Gauge of the most constrained weekly remaining percentage.
    Weekly,
    /// Static icon.
    Plain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrayProvider {
    /// Whichever provider is most constrained.
    Auto,
    Claude,
    Codex,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    pub start_minimized: bool,
    pub theme: Theme,
    pub tray_metric: TrayMetric,
    pub tray_provider: TrayProvider,
    pub notifications: NotificationPrefs,
    pub retention: RetentionPolicy,
    pub planner: PlannerSettings,
    /// Tasks do not start when less short-term allowance remains (percent).
    pub min_short_term_remaining: f64,
    pub min_weekly_remaining: f64,
    /// Codex usage poll interval while the UI is closed (minutes).
    pub codex_idle_poll_minutes: i64,
    pub claude_enabled: bool,
    pub codex_enabled: bool,
    /// Set once the first-run window has been shown.
    pub onboarded: bool,
    /// Check GitHub Releases for updates once a day.
    pub auto_update_check: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            start_minimized: true,
            theme: Theme::System,
            tray_metric: TrayMetric::ShortTerm,
            tray_provider: TrayProvider::Auto,
            notifications: NotificationPrefs::default(),
            retention: RetentionPolicy::default(),
            planner: PlannerSettings::default(),
            min_short_term_remaining: 15.0,
            min_weekly_remaining: 10.0,
            codex_idle_poll_minutes: 15,
            claude_enabled: true,
            codex_enabled: true,
            onboarded: false,
            auto_update_check: true,
        }
    }
}

/// Live, non-persisted provider information.
#[derive(Debug, Default)]
pub struct ProviderRuntime {
    pub claude_exe: Option<PathBuf>,
    pub claude_version: Option<String>,
    pub codex_exe: Option<PathBuf>,
    pub codex_version: Option<String>,
    pub detected: bool,
    pub codex_plan: Option<String>,
    pub codex_error: Option<String>,
    pub codex_not_authenticated: bool,
    pub codex_ok_at: Option<DateTime<Utc>>,
    pub claude_last_record: Option<DateTime<Utc>>,
    pub claude_ever_limits: bool,
    pub claude_latest_has_limits: bool,
    pub claude_seen_version: Option<String>,
    /// Providers that were connected and now report problems.
    pub disconnected_since: HashMap<ProviderId, DateTime<Utc>>,
}

pub struct AppState {
    pub paths: AppPaths,
    pub simulated: bool,
    pub clock: Arc<dyn Clock>,
    pub manual_clock: Option<Arc<ManualClock>>,
    db: Mutex<Db>,
    pub sim: Mutex<Option<SimWorld>>,
    pub runtime: Mutex<ProviderRuntime>,
    pub codex: tokio::sync::Mutex<CodexMonitor>,
    settings: Mutex<AppSettings>,
    /// Wakes the background service early (refresh, settings change).
    pub wake: tokio::sync::Notify,
    pub force_refresh: AtomicBool,
    /// A window (popover or main) is visible: poll more often, tick countdowns.
    pub ui_visible: AtomicBool,
    pub popover_hidden_at: Mutex<Option<std::time::Instant>>,
    pub running_tasks: Mutex<HashSet<i64>>,
    pub launched_by_autostart: bool,
}

pub type Shared = Arc<AppState>;

impl AppState {
    pub fn new(
        paths: AppPaths,
        simulated: bool,
        launched_by_autostart: bool,
    ) -> Result<Self, String> {
        let db = Db::open(&paths.database(simulated)).map_err(|e| e.to_string())?;
        let settings: AppSettings = db.get_pref("settings").ok().flatten().unwrap_or_default();
        let (clock, manual): (Arc<dyn Clock>, Option<Arc<ManualClock>>) = if simulated {
            let m = Arc::new(ManualClock::new(Utc::now()));
            (m.clone(), Some(m))
        } else {
            (Arc::new(SystemClock), None)
        };
        Ok(Self {
            paths,
            simulated,
            clock,
            manual_clock: manual,
            db: Mutex::new(db),
            sim: Mutex::new(None),
            runtime: Mutex::new(ProviderRuntime::default()),
            codex: tokio::sync::Mutex::new(CodexMonitor::new(None)),
            settings: Mutex::new(settings),
            wake: tokio::sync::Notify::new(),
            force_refresh: AtomicBool::new(false),
            ui_visible: AtomicBool::new(false),
            popover_hidden_at: Mutex::new(None),
            running_tasks: Mutex::new(HashSet::new()),
            launched_by_autostart,
        })
    }

    pub fn now(&self) -> DateTime<Utc> {
        self.clock.now()
    }

    pub fn db(&self) -> MutexGuard<'_, Db> {
        self.db.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn settings(&self) -> AppSettings {
        self.settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn save_settings(&self, s: AppSettings) -> Result<(), String> {
        self.db()
            .set_pref("settings", &s)
            .map_err(|e| e.to_string())?;
        *self.settings.lock().unwrap_or_else(|e| e.into_inner()) = s;
        self.poke();
        Ok(())
    }

    pub fn runtime(&self) -> MutexGuard<'_, ProviderRuntime> {
        self.runtime.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Ask the background service to run a cycle now.
    pub fn poke(&self) {
        self.wake.notify_one();
    }

    pub fn request_refresh(&self) {
        self.force_refresh.store(true, Ordering::SeqCst);
        self.poke();
    }

    /// Initialize (or replace) the simulated world for a scenario.
    pub fn load_scenario(&self, scenario: Scenario) -> Result<(), String> {
        let Some(clock) = &self.manual_clock else {
            return Err("not in simulation mode".into());
        };
        let now = Utc::now();
        clock.set(now);
        let mut world = SimWorld::new(scenario, now);
        {
            let mut db = self.db();
            db.delete_all().map_err(|e| e.to_string())?;
            world.seed_history(&mut db, 30).map_err(|e| e.to_string())?;
            db.set_work_schedule("default", &world.schedule(), now)
                .map_err(|e| e.to_string())?;
            let dir = std::env::temp_dir().display().to_string();
            for t in world.tasks(&dir) {
                db.save_task(&t, now).map_err(|e| e.to_string())?;
            }
            db.set_pref("simulation_scenario", &scenario)
                .map_err(|e| e.to_string())?;
            let last_check = now
                - world
                    .wake_gap()
                    .unwrap_or_else(|| chrono::Duration::minutes(1));
            db.set_pref("scheduler_last_check", &last_check)
                .map_err(|e| e.to_string())?;
            db.set_pref(
                "settings",
                &*self.settings.lock().unwrap_or_else(|e| e.into_inner()),
            )
            .ok();
        }
        *self.sim.lock().unwrap_or_else(|e| e.into_inner()) = Some(world);
        self.request_refresh();
        Ok(())
    }
}
