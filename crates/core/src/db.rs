//! SQLite persistence with versioned migrations.
//!
//! All timestamps are stored as UTC Unix seconds. Identical consecutive usage
//! observations are collapsed into one row whose `last_seen_at` advances, so
//! the database grows with *changes*, not with polling frequency.
//!
//! Never stored: tokens, credentials, account ids, emails, prompts' outputs,
//! conversation content or raw provider responses.

use crate::model::{DataSource, ProviderId, UsageSnapshot, UsageWindow, WindowKind};
use crate::schedule::{AvailabilityState, ScheduleOverride, WorkSchedule};
use crate::schedule_learn::{LearnedSchedule, ScheduleMode};
use crate::tasks::{SchedulingMode, TaskAction, TaskDef, TaskTemplate};
use chrono::{DateTime, Duration, NaiveDate, TimeZone, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::collections::HashSet;
use std::path::Path;

pub type Result<T> = std::result::Result<T, DbError>;

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Invalid(String),
}

const MIGRATIONS: &[&str] = &[
    // v1
    r#"
    CREATE TABLE preferences (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );
    CREATE TABLE provider_config (
        provider TEXT PRIMARY KEY,
        enabled INTEGER NOT NULL DEFAULT 1,
        settings TEXT NOT NULL DEFAULT '{}'
    );
    CREATE TABLE usage_observations (
        id INTEGER PRIMARY KEY,
        provider TEXT NOT NULL,
        window_id TEXT NOT NULL,
        kind TEXT NOT NULL,
        duration_min INTEGER,
        used_percent REAL,
        reset_at INTEGER,
        first_seen_at INTEGER NOT NULL,
        last_seen_at INTEGER NOT NULL,
        source TEXT NOT NULL
    );
    CREATE INDEX idx_obs_provider_window_time ON usage_observations(provider, window_id, last_seen_at);
    CREATE INDEX idx_obs_time ON usage_observations(last_seen_at);
    CREATE TABLE activity_events (
        provider TEXT NOT NULL,
        bucket INTEGER NOT NULL,
        kind TEXT NOT NULL,
        PRIMARY KEY (provider, bucket)
    ) WITHOUT ROWID;
    CREATE TABLE work_schedules (
        scope TEXT PRIMARY KEY,
        definition TEXT NOT NULL,
        updated_at INTEGER NOT NULL
    );
    CREATE TABLE schedule_overrides (
        id INTEGER PRIMARY KEY,
        scope TEXT NOT NULL,
        date TEXT NOT NULL,
        definition TEXT NOT NULL,
        UNIQUE(scope, date)
    );
    CREATE TABLE scheduled_tasks (
        id INTEGER PRIMARY KEY,
        name TEXT NOT NULL,
        provider TEXT NOT NULL,
        template TEXT NOT NULL,
        prompt TEXT NOT NULL,
        working_dir TEXT,
        time_min INTEGER NOT NULL,
        weekdays INTEGER NOT NULL,
        timezone TEXT,
        mode TEXT NOT NULL,
        bound_start INTEGER,
        bound_end INTEGER,
        estimated_cost REAL,
        action TEXT NOT NULL,
        enabled INTEGER NOT NULL,
        catch_up_min INTEGER NOT NULL,
        timeout_min INTEGER NOT NULL,
        created_at INTEGER NOT NULL,
        updated_at INTEGER NOT NULL
    );
    CREATE TABLE task_runs (
        id INTEGER PRIMARY KEY,
        task_id INTEGER NOT NULL REFERENCES scheduled_tasks(id) ON DELETE CASCADE,
        scheduled_for INTEGER NOT NULL,
        trigger TEXT NOT NULL,
        status TEXT NOT NULL,
        started_at INTEGER,
        finished_at INTEGER,
        exit_code INTEGER,
        usage_before REAL,
        usage_after REAL,
        report_path TEXT,
        message TEXT,
        UNIQUE(task_id, scheduled_for)
    );
    CREATE INDEX idx_runs_time ON task_runs(scheduled_for);
    CREATE TABLE recommendations (
        id INTEGER PRIMARY KEY,
        created_at INTEGER NOT NULL,
        task_id INTEGER REFERENCES scheduled_tasks(id) ON DELETE CASCADE,
        provider TEXT NOT NULL,
        status TEXT NOT NULL,
        payload TEXT NOT NULL
    );
    CREATE TABLE forecasts (
        id INTEGER PRIMARY KEY,
        created_at INTEGER NOT NULL,
        provider TEXT NOT NULL,
        window_id TEXT NOT NULL,
        reset_at INTEGER NOT NULL,
        used_at_prediction REAL NOT NULL,
        predicted_exhaust_at INTEGER,
        outcome TEXT,
        UNIQUE(provider, window_id, reset_at)
    );
    CREATE TABLE notification_log (
        key TEXT PRIMARY KEY,
        kind TEXT NOT NULL,
        sent_at INTEGER NOT NULL
    ) WITHOUT ROWID;
    "#,
    // v2: per-day token totals (provider-reported or estimated from local logs)
    r#"
    CREATE TABLE daily_tokens (
        provider TEXT NOT NULL,
        date TEXT NOT NULL,
        source TEXT NOT NULL,
        tokens INTEGER NOT NULL,
        PRIMARY KEY (provider, date, source)
    ) WITHOUT ROWID;
    "#,
    // v3: dynamic (throughout-the-day) tasks
    r#"
    ALTER TABLE scheduled_tasks ADD COLUMN max_runs INTEGER NOT NULL DEFAULT 3;
    "#,
];

pub struct Db {
    conn: Connection,
}

fn ts(t: DateTime<Utc>) -> i64 {
    t.timestamp()
}

fn from_ts(s: i64) -> DateTime<Utc> {
    Utc.timestamp_opt(s, 0).single().unwrap_or_default()
}

fn kind_str(k: WindowKind) -> &'static str {
    match k {
        WindowKind::ShortTerm => "short_term",
        WindowKind::Weekly => "weekly",
        WindowKind::Other => "other",
    }
}

fn parse_kind(s: &str) -> WindowKind {
    match s {
        "short_term" => WindowKind::ShortTerm,
        "weekly" => WindowKind::Weekly,
        _ => WindowKind::Other,
    }
}

fn enum_str<T: Serialize>(v: &T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn enum_parse<T: DeserializeOwned>(s: &str) -> Option<T> {
    serde_json::from_value(serde_json::Value::String(s.to_owned())).ok()
}

/// A stored observation interval: the window had this value from
/// `first_seen_at` until at least `last_seen_at`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObservationRow {
    pub provider: ProviderId,
    pub window_id: String,
    pub kind: WindowKind,
    pub duration_minutes: Option<i64>,
    pub used_percent: Option<f64>,
    pub reset_at: Option<DateTime<Utc>>,
    pub first_seen_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
    pub source: DataSource,
}

impl ObservationRow {
    pub fn to_window(&self) -> UsageWindow {
        UsageWindow {
            provider: self.provider,
            window_id: self.window_id.clone(),
            kind: self.kind,
            duration_minutes: self.duration_minutes,
            used_percent: self.used_percent,
            reset_at: self.reset_at,
            observed_at: self.last_seen_at,
            source: self.source,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityKind {
    /// The provider reported activity directly (e.g. a status line update).
    Observed,
    /// Inferred from usage increasing between two reads.
    Inferred,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityEvent {
    pub provider: ProviderId,
    pub at: DateTime<Utc>,
    pub kind: ActivityKind,
}

/// Activity is bucketed to 5 minutes; one row per provider per bucket.
pub const ACTIVITY_BUCKET_SECS: i64 = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Scheduled,
    Running,
    Succeeded,
    Failed,
    Skipped,
    Missed,
    Reminded,
    TimedOut,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskRun {
    pub id: i64,
    pub task_id: i64,
    pub scheduled_for: DateTime<Utc>,
    pub trigger: String,
    pub status: RunStatus,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub exit_code: Option<i64>,
    pub usage_before: Option<f64>,
    pub usage_after: Option<f64>,
    pub report_path: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredRecommendation {
    pub id: i64,
    pub created_at: DateTime<Utc>,
    pub task_id: Option<i64>,
    pub provider: ProviderId,
    pub status: String,
    pub payload: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForecastRecord {
    pub provider: ProviderId,
    pub window_id: String,
    pub reset_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub used_at_prediction: f64,
    pub predicted_exhaust_at: Option<DateTime<Utc>>,
    /// `exhausted`, `not_exhausted`, or `None` while pending.
    pub outcome: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyTokens {
    pub provider: ProviderId,
    pub date: NaiveDate,
    /// `codex_account` (provider-reported) or `claude_transcripts` (local estimate).
    pub source: String,
    pub tokens: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RetentionPolicy {
    pub observations_days: i64,
    pub runs_days: i64,
}

impl Default for RetentionPolicy {
    fn default() -> Self {
        Self {
            observations_days: 120,
            runs_days: 365,
        }
    }
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| DbError::Invalid(e.to_string()))?;
        }
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "journal_mode", "WAL").ok();
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let mut db = Self { conn };
        db.migrate()?;
        Ok(db)
    }

    pub fn schema_version(&self) -> Result<i64> {
        Ok(self
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))?)
    }

    fn migrate(&mut self) -> Result<()> {
        let current = self.schema_version()? as usize;
        if current > MIGRATIONS.len() {
            return Err(DbError::Invalid(format!(
                "database schema v{current} is newer than this app supports (v{}); update the app",
                MIGRATIONS.len()
            )));
        }
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(current) {
            let tx = self.conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", (i + 1) as i64)?;
            tx.commit()?;
        }
        Ok(())
    }

    // ----- preferences -------------------------------------------------

    pub fn get_pref<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let raw: Option<String> = self
            .conn
            .query_row("SELECT value FROM preferences WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()?;
        Ok(match raw {
            Some(s) => serde_json::from_str(&s).ok(),
            None => None,
        })
    }

    pub fn set_pref<T: Serialize>(&self, key: &str, value: &T) -> Result<()> {
        self.conn.execute(
            "INSERT INTO preferences(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, serde_json::to_string(value)?],
        )?;
        Ok(())
    }

    // ----- observations ------------------------------------------------

    /// Record a snapshot. Returns the number of windows whose value changed.
    pub fn record_snapshot(&self, snap: &UsageSnapshot) -> Result<usize> {
        let mut changed = 0;
        for w in &snap.windows {
            if self.record_window(w)? {
                changed += 1;
            }
        }
        Ok(changed)
    }

    fn record_window(&self, w: &UsageWindow) -> Result<bool> {
        let last: Option<(i64, Option<f64>, Option<i64>, i64)> = self
            .conn
            .query_row(
                "SELECT id, used_percent, reset_at, last_seen_at FROM usage_observations
                 WHERE provider = ?1 AND window_id = ?2 ORDER BY last_seen_at DESC, id DESC LIMIT 1",
                params![w.provider.as_str(), w.window_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let reset = w.reset_at.map(ts);
        if let Some((id, used, prev_reset, last_seen)) = last {
            let same_used = match (used, w.used_percent) {
                (Some(a), Some(b)) => (a - b).abs() < 0.05,
                (None, None) => true,
                _ => false,
            };
            // Providers may jitter reset times by a few seconds.
            let same_reset = match (prev_reset, reset) {
                (Some(a), Some(b)) => (a - b).abs() <= 120,
                (None, None) => true,
                _ => false,
            };
            if same_used && same_reset {
                if ts(w.observed_at) > last_seen {
                    self.conn.execute(
                        "UPDATE usage_observations SET last_seen_at = ?1 WHERE id = ?2",
                        params![ts(w.observed_at), id],
                    )?;
                }
                return Ok(false);
            }
            if ts(w.observed_at) < last_seen {
                // Out-of-order (older) observation: ignore.
                return Ok(false);
            }
        }
        self.conn.execute(
            "INSERT INTO usage_observations(provider, window_id, kind, duration_min, used_percent, reset_at,
                first_seen_at, last_seen_at, source) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8)",
            params![
                w.provider.as_str(),
                w.window_id,
                kind_str(w.kind),
                w.duration_minutes,
                w.used_percent,
                reset,
                ts(w.observed_at),
                w.source.as_str()
            ],
        )?;
        Ok(true)
    }

    fn row_to_obs(r: &rusqlite::Row<'_>) -> rusqlite::Result<ObservationRow> {
        let provider: String = r.get(0)?;
        let kind: String = r.get(2)?;
        let source: String = r.get(8)?;
        Ok(ObservationRow {
            provider: ProviderId::parse(&provider).unwrap_or(ProviderId::Claude),
            window_id: r.get(1)?,
            kind: parse_kind(&kind),
            duration_minutes: r.get(3)?,
            used_percent: r.get(4)?,
            reset_at: r.get::<_, Option<i64>>(5)?.map(from_ts),
            first_seen_at: from_ts(r.get(6)?),
            last_seen_at: from_ts(r.get(7)?),
            source: DataSource::parse(&source).unwrap_or(DataSource::Simulation),
        })
    }

    const OBS_COLS: &'static str =
        "provider, window_id, kind, duration_min, used_percent, reset_at, first_seen_at, last_seen_at, source";

    /// Latest known state of every window of a provider.
    pub fn latest_windows(&self, provider: ProviderId) -> Result<Vec<UsageWindow>> {
        let sql = format!(
            "SELECT {} FROM usage_observations o WHERE provider = ?1 AND id = (
                SELECT id FROM usage_observations i WHERE i.provider = o.provider AND i.window_id = o.window_id
                ORDER BY last_seen_at DESC, id DESC LIMIT 1) ORDER BY window_id",
            Self::OBS_COLS
        );
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map([provider.as_str()], Self::row_to_obs)?;
        Ok(rows.filter_map(|r| r.ok()).map(|o| o.to_window()).collect())
    }

    pub fn observations(
        &self,
        provider: Option<ProviderId>,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<Vec<ObservationRow>> {
        let sql = format!(
            "SELECT {} FROM usage_observations WHERE last_seen_at >= ?1 AND first_seen_at <= ?2
             AND (?3 IS NULL OR provider = ?3) ORDER BY first_seen_at, id",
            Self::OBS_COLS
        );
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map(
            params![ts(from), ts(to), provider.map(|p| p.as_str())],
            Self::row_to_obs,
        )?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    pub fn last_observation_at(&self, provider: ProviderId) -> Result<Option<DateTime<Utc>>> {
        let v: Option<i64> = self.conn.query_row(
            "SELECT MAX(last_seen_at) FROM usage_observations WHERE provider = ?1",
            [provider.as_str()],
            |r| r.get(0),
        )?;
        Ok(v.map(from_ts))
    }

    // ----- activity ----------------------------------------------------

    pub fn record_activity(
        &self,
        provider: ProviderId,
        at: DateTime<Utc>,
        kind: ActivityKind,
    ) -> Result<()> {
        let bucket = ts(at).div_euclid(ACTIVITY_BUCKET_SECS) * ACTIVITY_BUCKET_SECS;
        // Observed beats inferred for the same bucket.
        self.conn
            .prepare_cached(
                "INSERT INTO activity_events(provider, bucket, kind) VALUES (?1, ?2, ?3)
             ON CONFLICT(provider, bucket) DO UPDATE SET kind = CASE WHEN excluded.kind = 'observed' THEN 'observed' ELSE kind END",
            )?
            .execute(params![provider.as_str(), bucket, enum_str(&kind)])?;
        Ok(())
    }

    pub fn activity(
        &self,
        provider: Option<ProviderId>,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<Vec<ActivityEvent>> {
        let mut st = self.conn.prepare(
            "SELECT provider, bucket, kind FROM activity_events WHERE bucket >= ?1 AND bucket < ?2
             AND (?3 IS NULL OR provider = ?3) ORDER BY bucket",
        )?;
        let rows = st.query_map(
            params![ts(from), ts(to), provider.map(|p| p.as_str())],
            |r| {
                let p: String = r.get(0)?;
                let k: String = r.get(2)?;
                Ok(ActivityEvent {
                    provider: ProviderId::parse(&p).unwrap_or(ProviderId::Claude),
                    at: from_ts(r.get(1)?),
                    kind: enum_parse(&k).unwrap_or(ActivityKind::Inferred),
                })
            },
        )?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    // ----- schedules ---------------------------------------------------

    /// `scope` is `default`, `claude` or `codex`.
    pub fn work_schedule(&self, scope: &str) -> Result<Option<WorkSchedule>> {
        let raw: Option<String> = self
            .conn
            .query_row(
                "SELECT definition FROM work_schedules WHERE scope = ?1",
                [scope],
                |r| r.get(0),
            )
            .optional()?;
        Ok(raw.and_then(|s| serde_json::from_str(&s).ok()))
    }

    pub fn set_work_schedule(
        &self,
        scope: &str,
        s: &WorkSchedule,
        now: DateTime<Utc>,
    ) -> Result<()> {
        s.validate().map_err(DbError::Invalid)?;
        self.conn.execute(
            "INSERT INTO work_schedules(scope, definition, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(scope) DO UPDATE SET definition = excluded.definition, updated_at = excluded.updated_at",
            params![scope, serde_json::to_string(s)?, ts(now)],
        )?;
        Ok(())
    }

    pub fn clear_work_schedule(&self, scope: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM work_schedules WHERE scope = ?1", [scope])?;
        Ok(())
    }

    /// Effective schedule for a provider: provider-specific if set, else default.
    /// Effective schedule for a provider: a provider-specific manual
    /// schedule if set; otherwise the learned schedule in automatic mode
    /// (when one exists); otherwise the manual default.
    pub fn effective_schedule(&self, provider: Option<ProviderId>) -> Result<WorkSchedule> {
        if let Some(p) = provider {
            if let Some(s) = self.work_schedule(p.as_str())? {
                return Ok(s);
            }
        }
        if self.schedule_mode()? == ScheduleMode::Auto {
            if let Some(l) = self.learned_schedule()? {
                return Ok(l.schedule);
            }
        }
        Ok(self.work_schedule("default")?.unwrap_or_default())
    }

    pub fn schedule_mode(&self) -> Result<ScheduleMode> {
        Ok(self.get_pref("schedule_mode")?.unwrap_or_default())
    }

    pub fn set_schedule_mode(&self, mode: ScheduleMode) -> Result<()> {
        self.set_pref("schedule_mode", &mode)
    }

    pub fn learned_schedule(&self) -> Result<Option<LearnedSchedule>> {
        self.get_pref("learned_schedule")
    }

    pub fn set_learned_schedule(&self, l: Option<&LearnedSchedule>) -> Result<()> {
        match l {
            Some(l) => self.set_pref("learned_schedule", l),
            None => {
                self.conn
                    .execute("DELETE FROM preferences WHERE key = 'learned_schedule'", [])?;
                Ok(())
            }
        }
    }

    pub fn overrides(&self, scope: &str) -> Result<Vec<ScheduleOverride>> {
        let mut st = self
            .conn
            .prepare("SELECT definition FROM schedule_overrides WHERE scope = ?1 ORDER BY date")?;
        let rows = st.query_map([scope], |r| r.get::<_, String>(0))?;
        Ok(rows
            .filter_map(|r| r.ok())
            .filter_map(|s| serde_json::from_str(&s).ok())
            .collect())
    }

    pub fn upsert_override(&self, scope: &str, o: &ScheduleOverride) -> Result<()> {
        if let crate::schedule::OverrideKind::Custom(sessions) = &o.kind {
            for s in sessions {
                s.validate().map_err(DbError::Invalid)?;
            }
        }
        self.conn.execute(
            "INSERT INTO schedule_overrides(scope, date, definition) VALUES (?1, ?2, ?3)
             ON CONFLICT(scope, date) DO UPDATE SET definition = excluded.definition",
            params![scope, o.date.to_string(), serde_json::to_string(o)?],
        )?;
        Ok(())
    }

    pub fn delete_override(&self, scope: &str, date: NaiveDate) -> Result<()> {
        self.conn.execute(
            "DELETE FROM schedule_overrides WHERE scope = ?1 AND date = ?2",
            params![scope, date.to_string()],
        )?;
        Ok(())
    }

    pub fn availability(&self) -> Result<AvailabilityState> {
        Ok(self.get_pref("availability")?.unwrap_or_default())
    }

    pub fn set_availability(&self, a: &AvailabilityState) -> Result<()> {
        self.set_pref("availability", a)
    }

    // ----- tasks -------------------------------------------------------

    fn row_to_task(r: &rusqlite::Row<'_>) -> rusqlite::Result<TaskDef> {
        let mask: i64 = r.get(7)?;
        let mut weekdays = [false; 7];
        for (i, d) in weekdays.iter_mut().enumerate() {
            *d = mask & (1 << i) != 0;
        }
        let bs: Option<i64> = r.get(10)?;
        let be: Option<i64> = r.get(11)?;
        let provider: String = r.get(2)?;
        let template: String = r.get(3)?;
        let mode: String = r.get(9)?;
        let action: String = r.get(13)?;
        Ok(TaskDef {
            id: r.get(0)?,
            name: r.get(1)?,
            provider: ProviderId::parse(&provider).unwrap_or(ProviderId::Claude),
            template: enum_parse(&template).unwrap_or(TaskTemplate::Custom),
            prompt: r.get(4)?,
            working_dir: r.get(5)?,
            time_min: r.get::<_, i64>(6)? as u16,
            weekdays,
            timezone: r.get(8)?,
            mode: enum_parse(&mode).unwrap_or(SchedulingMode::Manual),
            bounds: bs.zip(be).map(|(a, b)| (a as u16, b as u16)),
            estimated_cost_percent: r.get(12)?,
            action: enum_parse(&action).unwrap_or(TaskAction::Remind),
            enabled: r.get::<_, i64>(14)? != 0,
            catch_up_minutes: r.get::<_, i64>(15)? as u16,
            timeout_minutes: r.get::<_, i64>(16)? as u16,
            max_runs_per_day: r.get::<_, i64>(17)?.clamp(1, 6) as u8,
        })
    }

    const TASK_COLS: &'static str =
        "id, name, provider, template, prompt, working_dir, time_min, weekdays, timezone,
        mode, bound_start, bound_end, estimated_cost, action, enabled, catch_up_min, timeout_min, max_runs";

    pub fn tasks(&self) -> Result<Vec<TaskDef>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {} FROM scheduled_tasks ORDER BY time_min, id",
            Self::TASK_COLS
        ))?;
        let rows = st.query_map([], Self::row_to_task)?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    pub fn task(&self, id: i64) -> Result<Option<TaskDef>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {} FROM scheduled_tasks WHERE id = ?1",
                    Self::TASK_COLS
                ),
                [id],
                Self::row_to_task,
            )
            .optional()?)
    }

    /// Insert (id <= 0) or update a task. Returns its id.
    pub fn save_task(&self, t: &TaskDef, now: DateTime<Utc>) -> Result<i64> {
        t.validate().map_err(DbError::Invalid)?;
        let mask: i64 = t
            .weekdays
            .iter()
            .enumerate()
            .map(|(i, d)| if *d { 1 << i } else { 0 })
            .sum();
        let (bs, be) = match t.bounds {
            Some((a, b)) => (Some(i64::from(a)), Some(i64::from(b))),
            None => (None, None),
        };
        let p = params![
            t.name.trim(),
            t.provider.as_str(),
            enum_str(&t.template),
            t.prompt,
            t.working_dir,
            i64::from(t.time_min),
            mask,
            t.timezone,
            enum_str(&t.mode),
            bs,
            be,
            t.estimated_cost_percent,
            enum_str(&t.action),
            t.enabled as i64,
            i64::from(t.catch_up_minutes),
            i64::from(t.timeout_minutes),
            ts(now)
        ];
        let id = if t.id > 0 {
            let n = self.conn.execute(
                "UPDATE scheduled_tasks SET name=?1, provider=?2, template=?3, prompt=?4, working_dir=?5, time_min=?6,
                 weekdays=?7, timezone=?8, mode=?9, bound_start=?10, bound_end=?11, estimated_cost=?12, action=?13,
                 enabled=?14, catch_up_min=?15, timeout_min=?16, updated_at=?17 WHERE id = ?18",
                rusqlite::params_from_iter(p.iter().copied().chain(std::iter::once(&t.id as &dyn rusqlite::ToSql))),
            )?;
            if n == 0 {
                return Err(DbError::Invalid(format!("task {} not found", t.id)));
            }
            t.id
        } else {
            self.conn.execute(
                "INSERT INTO scheduled_tasks(name, provider, template, prompt, working_dir, time_min, weekdays, timezone,
                 mode, bound_start, bound_end, estimated_cost, action, enabled, catch_up_min, timeout_min, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?17)",
                p,
            )?;
            self.conn.last_insert_rowid()
        };
        self.conn.execute(
            "UPDATE scheduled_tasks SET max_runs = ?1 WHERE id = ?2",
            params![i64::from(t.max_runs_per_day), id],
        )?;
        Ok(id)
    }

    pub fn set_task_time(&self, id: i64, time_min: u16, now: DateTime<Utc>) -> Result<()> {
        self.conn.execute(
            "UPDATE scheduled_tasks SET time_min = ?1, updated_at = ?2 WHERE id = ?3",
            params![i64::from(time_min), ts(now), id],
        )?;
        Ok(())
    }

    pub fn set_task_enabled(&self, id: i64, enabled: bool, now: DateTime<Utc>) -> Result<()> {
        self.conn.execute(
            "UPDATE scheduled_tasks SET enabled = ?1, updated_at = ?2 WHERE id = ?3",
            params![enabled as i64, ts(now), id],
        )?;
        Ok(())
    }

    pub fn delete_task(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM scheduled_tasks WHERE id = ?1", [id])?;
        Ok(())
    }

    // ----- runs --------------------------------------------------------

    /// Claim an occurrence. Returns `None` if it was already recorded, which
    /// is how duplicate execution is prevented (UNIQUE(task_id, scheduled_for)).
    pub fn claim_run(
        &self,
        task_id: i64,
        scheduled_for: DateTime<Utc>,
        trigger: &str,
        status: RunStatus,
    ) -> Result<Option<i64>> {
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO task_runs(task_id, scheduled_for, trigger, status) VALUES (?1, ?2, ?3, ?4)",
            params![task_id, ts(scheduled_for), trigger, enum_str(&status)],
        )?;
        Ok((n == 1).then(|| self.conn.last_insert_rowid()))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_run(
        &self,
        id: i64,
        status: RunStatus,
        started_at: Option<DateTime<Utc>>,
        finished_at: Option<DateTime<Utc>>,
        exit_code: Option<i64>,
        usage_before: Option<f64>,
        usage_after: Option<f64>,
        report_path: Option<&str>,
        message: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE task_runs SET status = ?2, started_at = COALESCE(?3, started_at), finished_at = COALESCE(?4, finished_at),
             exit_code = COALESCE(?5, exit_code), usage_before = COALESCE(?6, usage_before), usage_after = COALESCE(?7, usage_after),
             report_path = COALESCE(?8, report_path), message = COALESCE(?9, message) WHERE id = ?1",
            params![
                id,
                enum_str(&status),
                started_at.map(ts),
                finished_at.map(ts),
                exit_code,
                usage_before,
                usage_after,
                report_path,
                message.map(|m| m.chars().take(500).collect::<String>())
            ],
        )?;
        Ok(())
    }

    /// Runs left `running` by a crash are marked failed on startup.
    pub fn recover_interrupted_runs(&self, now: DateTime<Utc>) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE task_runs SET status = 'failed', finished_at = ?1,
             message = 'Interrupted: the application exited while this task was running.' WHERE status = 'running'",
            [ts(now)],
        )?)
    }

    pub fn recorded_occurrences(
        &self,
        task_id: i64,
        since: DateTime<Utc>,
    ) -> Result<HashSet<DateTime<Utc>>> {
        let mut st = self.conn.prepare(
            "SELECT scheduled_for FROM task_runs WHERE task_id = ?1 AND scheduled_for >= ?2",
        )?;
        let rows = st.query_map(params![task_id, ts(since)], |r| r.get::<_, i64>(0))?;
        Ok(rows.filter_map(|r| r.ok()).map(from_ts).collect())
    }

    pub fn runs(&self, task_id: Option<i64>, limit: i64) -> Result<Vec<TaskRun>> {
        let mut st = self.conn.prepare(
            "SELECT id, task_id, scheduled_for, trigger, status, started_at, finished_at, exit_code, usage_before, usage_after,
             report_path, message FROM task_runs WHERE (?1 IS NULL OR task_id = ?1) ORDER BY scheduled_for DESC, id DESC LIMIT ?2",
        )?;
        let rows = st.query_map(params![task_id, limit], |r| {
            let status: String = r.get(4)?;
            Ok(TaskRun {
                id: r.get(0)?,
                task_id: r.get(1)?,
                scheduled_for: from_ts(r.get(2)?),
                trigger: r.get(3)?,
                status: enum_parse(&status).unwrap_or(RunStatus::Failed),
                started_at: r.get::<_, Option<i64>>(5)?.map(from_ts),
                finished_at: r.get::<_, Option<i64>>(6)?.map(from_ts),
                exit_code: r.get(7)?,
                usage_before: r.get(8)?,
                usage_after: r.get(9)?,
                report_path: r.get(10)?,
                message: r.get(11)?,
            })
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    // ----- recommendations ---------------------------------------------

    pub fn insert_recommendation(
        &self,
        task_id: Option<i64>,
        provider: ProviderId,
        status: &str,
        payload: &serde_json::Value,
        now: DateTime<Utc>,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO recommendations(created_at, task_id, provider, status, payload) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![ts(now), task_id, provider.as_str(), status, serde_json::to_string(payload)?],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn set_recommendation_status(&self, id: i64, status: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE recommendations SET status = ?1 WHERE id = ?2",
            params![status, id],
        )?;
        Ok(())
    }

    pub fn recommendations(&self, limit: i64) -> Result<Vec<StoredRecommendation>> {
        let mut st = self.conn.prepare(
            "SELECT id, created_at, task_id, provider, status, payload FROM recommendations ORDER BY created_at DESC, id DESC LIMIT ?1",
        )?;
        let rows = st.query_map([limit], |r| {
            let p: String = r.get(3)?;
            let payload: String = r.get(5)?;
            Ok(StoredRecommendation {
                id: r.get(0)?,
                created_at: from_ts(r.get(1)?),
                task_id: r.get(2)?,
                provider: ProviderId::parse(&p).unwrap_or(ProviderId::Claude),
                status: r.get(4)?,
                payload: serde_json::from_str(&payload).unwrap_or(serde_json::Value::Null),
            })
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    // ----- forecasts ---------------------------------------------------

    /// Record the first exhaustion prediction made for a window instance;
    /// later predictions for the same window do not overwrite it, so
    /// accuracy is measured against what we told the user first.
    pub fn record_forecast(&self, f: &ForecastRecord) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO forecasts(created_at, provider, window_id, reset_at, used_at_prediction, predicted_exhaust_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                ts(f.created_at),
                f.provider.as_str(),
                f.window_id,
                ts(f.reset_at),
                f.used_at_prediction,
                f.predicted_exhaust_at.map(ts)
            ],
        )?;
        Ok(())
    }

    /// Resolve pending forecasts whose window has reset, using the highest
    /// observed usage of that window instance.
    pub fn resolve_forecasts(&self, now: DateTime<Utc>) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE forecasts SET outcome = CASE WHEN (
                SELECT MAX(used_percent) FROM usage_observations o
                WHERE o.provider = forecasts.provider AND o.window_id = forecasts.window_id
                  AND o.reset_at BETWEEN forecasts.reset_at - 120 AND forecasts.reset_at + 120
             ) >= 99.5 THEN 'exhausted' ELSE 'not_exhausted' END
             WHERE outcome IS NULL AND reset_at <= ?1",
            [ts(now)],
        )?)
    }

    pub fn forecasts(&self, since: DateTime<Utc>) -> Result<Vec<ForecastRecord>> {
        let mut st = self.conn.prepare(
            "SELECT provider, window_id, reset_at, created_at, used_at_prediction, predicted_exhaust_at, outcome
             FROM forecasts WHERE created_at >= ?1 ORDER BY created_at",
        )?;
        let rows = st.query_map([ts(since)], |r| {
            let p: String = r.get(0)?;
            Ok(ForecastRecord {
                provider: ProviderId::parse(&p).unwrap_or(ProviderId::Claude),
                window_id: r.get(1)?,
                reset_at: from_ts(r.get(2)?),
                created_at: from_ts(r.get(3)?),
                used_at_prediction: r.get(4)?,
                predicted_exhaust_at: r.get::<_, Option<i64>>(5)?.map(from_ts),
                outcome: r.get(6)?,
            })
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    // ----- notifications -----------------------------------------------

    /// Returns true if the key was newly recorded (i.e. should be sent).
    pub fn mark_notified(&self, key: &str, kind: &str, now: DateTime<Utc>) -> Result<bool> {
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO notification_log(key, kind, sent_at) VALUES (?1, ?2, ?3)",
            params![key, kind, ts(now)],
        )?;
        Ok(n == 1)
    }

    pub fn was_notified(&self, key: &str) -> Result<bool> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM notification_log WHERE key = ?1",
                [key],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    pub fn recent_notifications(&self, limit: i64) -> Result<Vec<(String, String, DateTime<Utc>)>> {
        let mut st = self.conn.prepare(
            "SELECT key, kind, sent_at FROM notification_log ORDER BY sent_at DESC LIMIT ?1",
        )?;
        let rows = st.query_map([limit], |r| Ok((r.get(0)?, r.get(1)?, from_ts(r.get(2)?))))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    // ----- history import ----------------------------------------------

    /// Insert a historical observation interval unless it overlaps one already
    /// stored for the same window (re-imports are no-ops, live data wins).
    pub fn insert_historical(&self, row: &ObservationRow) -> Result<bool> {
        let overlaps: bool = self
            .conn
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM usage_observations WHERE provider = ?1 AND window_id = ?2
                 AND first_seen_at <= ?4 AND last_seen_at >= ?3)",
            )?
            .query_row(
                params![row.provider.as_str(), row.window_id, ts(row.first_seen_at), ts(row.last_seen_at)],
                |r| r.get(0),
            )?;
        if overlaps {
            return Ok(false);
        }
        self.conn
            .prepare_cached(
                "INSERT INTO usage_observations(provider, window_id, kind, duration_min, used_percent, reset_at,
                    first_seen_at, last_seen_at, source) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )?
            .execute(params![
                row.provider.as_str(),
                row.window_id,
                kind_str(row.kind),
                row.duration_minutes,
                row.used_percent,
                row.reset_at.map(ts),
                ts(row.first_seen_at),
                ts(row.last_seen_at),
                row.source.as_str()
            ])?;
        Ok(true)
    }

    /// Upsert a day's token total for a provider and source.
    pub fn set_daily_tokens(
        &self,
        provider: ProviderId,
        date: NaiveDate,
        source: &str,
        tokens: u64,
    ) -> Result<()> {
        self.conn
            .prepare_cached(
                "INSERT INTO daily_tokens(provider, date, source, tokens) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(provider, date, source) DO UPDATE SET tokens = excluded.tokens",
            )?
            .execute(params![
                provider.as_str(),
                date.to_string(),
                source,
                tokens.min(i64::MAX as u64) as i64
            ])?;
        Ok(())
    }

    pub fn daily_tokens(&self, from: NaiveDate) -> Result<Vec<DailyTokens>> {
        let mut st = self
            .conn
            .prepare("SELECT provider, date, source, tokens FROM daily_tokens WHERE date >= ?1 ORDER BY date")?;
        let rows = st.query_map([from.to_string()], |r| {
            let p: String = r.get(0)?;
            let d: String = r.get(1)?;
            Ok(DailyTokens {
                provider: ProviderId::parse(&p).unwrap_or(ProviderId::Claude),
                date: d.parse().unwrap_or_default(),
                source: r.get(2)?,
                tokens: r.get::<_, i64>(3)?.max(0) as u64,
            })
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    // ----- maintenance -------------------------------------------------

    pub fn apply_retention(&self, policy: &RetentionPolicy, now: DateTime<Utc>) -> Result<usize> {
        let obs_cut = ts(now - Duration::days(policy.observations_days.max(7)));
        let run_cut = ts(now - Duration::days(policy.runs_days.max(7)));
        let mut n = 0;
        n += self.conn.execute(
            "DELETE FROM usage_observations WHERE last_seen_at < ?1",
            [obs_cut],
        )?;
        n += self
            .conn
            .execute("DELETE FROM activity_events WHERE bucket < ?1", [obs_cut])?;
        n += self
            .conn
            .execute("DELETE FROM forecasts WHERE created_at < ?1", [obs_cut])?;
        n += self
            .conn
            .execute("DELETE FROM notification_log WHERE sent_at < ?1", [obs_cut])?;
        n += self.conn.execute(
            "DELETE FROM recommendations WHERE created_at < ?1",
            [run_cut],
        )?;
        n += self
            .conn
            .execute("DELETE FROM task_runs WHERE scheduled_for < ?1", [run_cut])?;
        let token_cut = (now - Duration::days(policy.observations_days.max(7)))
            .date_naive()
            .to_string();
        n += self
            .conn
            .execute("DELETE FROM daily_tokens WHERE date < ?1", [token_cut])?;
        Ok(n)
    }

    pub fn vacuum(&self) -> Result<()> {
        self.conn
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM;")?;
        Ok(())
    }

    pub fn delete_all(&self) -> Result<()> {
        self.conn.execute_batch(
            "DELETE FROM usage_observations; DELETE FROM activity_events; DELETE FROM task_runs;
             DELETE FROM recommendations; DELETE FROM forecasts; DELETE FROM notification_log;
             DELETE FROM scheduled_tasks; DELETE FROM schedule_overrides; DELETE FROM work_schedules;
             DELETE FROM preferences; DELETE FROM provider_config; DELETE FROM daily_tokens;",
        )?;
        self.vacuum()
    }

    pub fn counts(&self) -> Result<serde_json::Value> {
        let c = |t: &str| -> Result<i64> {
            Ok(self
                .conn
                .query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))?)
        };
        Ok(serde_json::json!({
            "observations": c("usage_observations")?,
            "activity": c("activity_events")?,
            "tasks": c("scheduled_tasks")?,
            "runs": c("task_runs")?,
            "recommendations": c("recommendations")?,
            "forecasts": c("forecasts")?,
        }))
    }

    /// Everything we store, as JSON, for the user's own export.
    pub fn export(&self) -> Result<serde_json::Value> {
        let far_past = from_ts(0);
        let far_future = from_ts(i64::from(i32::MAX));
        Ok(serde_json::json!({
            "schemaVersion": self.schema_version()?,
            "schedules": {
                "default": self.work_schedule("default")?,
                "claude": self.work_schedule("claude")?,
                "codex": self.work_schedule("codex")?,
            },
            "overrides": self.overrides("default")?,
            "availability": self.availability()?,
            "tasks": self.tasks()?,
            "runs": self.runs(None, i64::MAX)?,
            "observations": self.observations(None, far_past, far_future)?,
            "activity": self.activity(None, far_past, far_future)?,
            "recommendations": self.recommendations(i64::MAX)?,
            "forecasts": self.forecasts(far_past)?,
            "dailyTokens": self.daily_tokens(NaiveDate::MIN)?,
        }))
    }

    /// Bulk insert used by simulation mode to seed synthetic history.
    pub fn transaction<T>(&mut self, f: impl FnOnce(&Db) -> Result<T>) -> Result<T> {
        self.conn.execute_batch("BEGIN")?;
        match f(self) {
            Ok(v) => {
                self.conn.execute_batch("COMMIT")?;
                Ok(v)
            }
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(e)
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportSummary {
    pub path: String,
    pub bytes: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedule::{OverrideKind, WorkSession};

    fn t0() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 6, 1, 9, 0, 0).unwrap()
    }

    fn win(used: f64, at: DateTime<Utc>, reset: DateTime<Utc>) -> UsageWindow {
        UsageWindow {
            provider: ProviderId::Codex,
            window_id: "codex.primary".into(),
            kind: WindowKind::ShortTerm,
            duration_minutes: Some(300),
            used_percent: Some(used),
            reset_at: Some(reset),
            observed_at: at,
            source: DataSource::CodexAppServer,
        }
    }

    fn snap(w: UsageWindow) -> UsageSnapshot {
        UsageSnapshot {
            provider: w.provider,
            observed_at: w.observed_at,
            windows: vec![w],
            plan: None,
        }
    }

    #[test]
    fn migrations_are_idempotent_and_versioned() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.sqlite3");
        let db = Db::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), MIGRATIONS.len() as i64);
        db.set_pref("x", &1).unwrap();
        drop(db);
        let db = Db::open(&path).unwrap();
        assert_eq!(
            db.get_pref::<i32>("x").unwrap(),
            Some(1),
            "data survives reopen"
        );
    }

    #[test]
    fn refuses_newer_schema() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.sqlite3");
        {
            let c = Connection::open(&path).unwrap();
            c.pragma_update(None, "user_version", 999).unwrap();
        }
        assert!(Db::open(&path).is_err());
    }

    #[test]
    fn identical_observations_are_deduplicated() {
        let db = Db::open_in_memory().unwrap();
        let reset = t0() + Duration::hours(3);
        for i in 0..20 {
            db.record_snapshot(&snap(win(
                40.0,
                t0() + Duration::minutes(i),
                reset + Duration::seconds(i % 3),
            )))
            .unwrap();
        }
        let rows = db
            .observations(None, t0() - Duration::days(1), t0() + Duration::days(1))
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].first_seen_at, t0());
        assert_eq!(rows[0].last_seen_at, t0() + Duration::minutes(19));
        assert_eq!(
            db.record_snapshot(&snap(win(41.0, t0() + Duration::minutes(30), reset)))
                .unwrap(),
            1
        );
        let latest = db.latest_windows(ProviderId::Codex).unwrap();
        assert_eq!(latest.len(), 1);
        assert_eq!(latest[0].used_percent, Some(41.0));
        // Older out-of-order observation is ignored.
        db.record_snapshot(&snap(win(10.0, t0() + Duration::minutes(5), reset)))
            .unwrap();
        assert_eq!(
            db.latest_windows(ProviderId::Codex).unwrap()[0].used_percent,
            Some(41.0)
        );
    }

    #[test]
    fn activity_buckets_and_observed_wins() {
        let db = Db::open_in_memory().unwrap();
        db.record_activity(ProviderId::Claude, t0(), ActivityKind::Inferred)
            .unwrap();
        db.record_activity(
            ProviderId::Claude,
            t0() + Duration::seconds(30),
            ActivityKind::Observed,
        )
        .unwrap();
        db.record_activity(
            ProviderId::Claude,
            t0() + Duration::seconds(60),
            ActivityKind::Inferred,
        )
        .unwrap();
        let a = db
            .activity(None, t0() - Duration::hours(1), t0() + Duration::hours(1))
            .unwrap();
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].kind, ActivityKind::Observed);
    }

    fn sample_task() -> TaskDef {
        TaskDef {
            id: 0,
            name: "Brief".into(),
            provider: ProviderId::Codex,
            template: TaskTemplate::MorningBriefing,
            prompt: "Summarize".into(),
            working_dir: Some("C:/repo with space/ü".into()),
            time_min: 420,
            weekdays: [true, false, true, false, true, false, false],
            timezone: Some("Europe/Berlin".into()),
            mode: SchedulingMode::Adaptive,
            bounds: Some((360, 480)),
            estimated_cost_percent: Some(4.0),
            action: TaskAction::Run,
            enabled: true,
            catch_up_minutes: 45,
            timeout_minutes: 10,
            max_runs_per_day: 3,
        }
    }

    #[test]
    fn task_roundtrip_and_duplicate_prevention() {
        let db = Db::open_in_memory().unwrap();
        let id = db.save_task(&sample_task(), t0()).unwrap();
        let mut t = db.task(id).unwrap().unwrap();
        assert_eq!(
            t,
            TaskDef {
                id,
                ..sample_task()
            }
        );
        t.name = "Renamed".into();
        db.save_task(&t, t0()).unwrap();
        assert_eq!(db.tasks().unwrap()[0].name, "Renamed");

        let occ = t0();
        let run = db
            .claim_run(id, occ, "schedule", RunStatus::Running)
            .unwrap();
        assert!(run.is_some());
        assert!(
            db.claim_run(id, occ, "schedule", RunStatus::Running)
                .unwrap()
                .is_none(),
            "second claim rejected"
        );
        assert!(db
            .recorded_occurrences(id, occ - Duration::days(1))
            .unwrap()
            .contains(&occ));

        // Crash recovery.
        assert_eq!(db.recover_interrupted_runs(t0()).unwrap(), 1);
        assert_eq!(db.runs(Some(id), 10).unwrap()[0].status, RunStatus::Failed);

        db.delete_task(id).unwrap();
        assert!(db.runs(Some(id), 10).unwrap().is_empty(), "runs cascade");
    }

    #[test]
    fn invalid_task_rejected() {
        let db = Db::open_in_memory().unwrap();
        let mut t = sample_task();
        t.weekdays = [false; 7];
        assert!(db.save_task(&t, t0()).is_err());
    }

    #[test]
    fn schedules_and_overrides() {
        let db = Db::open_in_memory().unwrap();
        assert_eq!(
            db.effective_schedule(Some(ProviderId::Claude)).unwrap(),
            WorkSchedule::default()
        );
        let mut s = WorkSchedule::default();
        s.days[2].sessions = vec![WorkSession::hm(12, 0, 20, 0)];
        db.set_work_schedule("claude", &s, t0()).unwrap();
        assert_eq!(db.effective_schedule(Some(ProviderId::Claude)).unwrap(), s);
        assert_eq!(
            db.effective_schedule(Some(ProviderId::Codex)).unwrap(),
            WorkSchedule::default()
        );
        let d = NaiveDate::from_ymd_opt(2026, 6, 3).unwrap();
        db.upsert_override(
            "default",
            &ScheduleOverride {
                date: d,
                kind: OverrideKind::Off,
                note: None,
            },
        )
        .unwrap();
        db.upsert_override(
            "default",
            &ScheduleOverride {
                date: d,
                kind: OverrideKind::Off,
                note: Some("x".into()),
            },
        )
        .unwrap();
        assert_eq!(db.overrides("default").unwrap().len(), 1);
        db.delete_override("default", d).unwrap();
        assert!(db.overrides("default").unwrap().is_empty());
    }

    #[test]
    fn notifications_dedupe() {
        let db = Db::open_in_memory().unwrap();
        assert!(db.mark_notified("k", "threshold", t0()).unwrap());
        assert!(!db.mark_notified("k", "threshold", t0()).unwrap());
        assert!(db.was_notified("k").unwrap());
    }

    #[test]
    fn forecast_resolution() {
        let db = Db::open_in_memory().unwrap();
        let reset = t0() + Duration::hours(2);
        db.record_snapshot(&snap(win(60.0, t0(), reset))).unwrap();
        db.record_forecast(&ForecastRecord {
            provider: ProviderId::Codex,
            window_id: "codex.primary".into(),
            reset_at: reset,
            created_at: t0(),
            used_at_prediction: 60.0,
            predicted_exhaust_at: Some(t0() + Duration::hours(1)),
            outcome: None,
        })
        .unwrap();
        db.record_snapshot(&snap(win(100.0, t0() + Duration::minutes(70), reset)))
            .unwrap();
        assert_eq!(
            db.resolve_forecasts(t0() + Duration::hours(1)).unwrap(),
            0,
            "pending until reset"
        );
        assert_eq!(
            db.resolve_forecasts(reset + Duration::minutes(1)).unwrap(),
            1
        );
        assert_eq!(
            db.forecasts(t0() - Duration::days(1)).unwrap()[0]
                .outcome
                .as_deref(),
            Some("exhausted")
        );
    }

    #[test]
    fn retention_and_delete_all() {
        let db = Db::open_in_memory().unwrap();
        let old = t0() - Duration::days(200);
        db.record_snapshot(&snap(win(10.0, old, old + Duration::hours(1))))
            .unwrap();
        db.record_snapshot(&snap(win(20.0, t0(), t0() + Duration::hours(1))))
            .unwrap();
        db.apply_retention(&RetentionPolicy::default(), t0())
            .unwrap();
        assert_eq!(
            db.observations(None, old - Duration::days(1), t0() + Duration::days(1))
                .unwrap()
                .len(),
            1
        );
        let export = db.export().unwrap();
        assert_eq!(export["observations"].as_array().unwrap().len(), 1);
        db.delete_all().unwrap();
        assert_eq!(db.counts().unwrap()["observations"], 0);
    }
}
