# Architecture

```
┌──────────────── React UI (src/) ────────────────┐
│ Popover (tray)      Main window (5 sections)     │  presentation only:
│   ↑ invoke / "state-changed" events              │  countdowns from timestamps
└──────────────────────┬───────────────────────────┘
┌──────────── Tauri shell (src-tauri/) ────────────┐
│ commands.rs  tray.rs  service.rs  tasks_rt.rs    │  windows, tray, background
│ providers_rt.rs  state.rs                        │  loop, OS integration
└──────────────────────┬───────────────────────────┘
┌──────────── Core library (crates/core) ──────────┐
│ model  schedule  tasks  forecast  analytics      │  pure, clock-injected,
│ optimizer  notify_rules  engine  sim             │  unit-tested
│ db (SQLite)  providers/{claude_*, codex*,        │
│ discovery}  runner  process  paths  brand        │
└──────────────────────────────────────────────────┘
```

## Principles

- **Business logic lives in Rust.** The UI never computes usage, forecasts or schedules. It only formats what the core returns.
- **The core has no Tauri dependency.** That makes it fast to test and lets it run headless (the status line helper uses it).
- **The optimizer, forecasting, analytics and notification rules are pure.** They take `now` as a parameter and never touch the DB, OS or clock directly.
- **Unknown stays unknown.** `UsageWindow.used_percent: Option<f64>`; remaining is only derived from a known value of a window that hasn't reset.

## Data flow

**Claude Code.** Claude Code runs `usage-maxxer statusline` → the helper writes `<data>/claude/sessions/<hash>.json` → the service lists that directory every 15 s → new records become observations (deduplicated) and *observed* activity.

**Codex.** The service spawns `codex app-server` on demand (every 2 min while a window is visible, every 15 min otherwise) → `initialize` → `account/read` (once per connection) → `account/rateLimits/read` → snapshot → observation. If usage increased, it is recorded as *inferred* activity. The connection stays open for 3 minutes to merge `account/rateLimits/updated` pushes, then the process is shut down by closing stdin. After failures the service backs off exponentially, from 30 s up to 30 min.

**Scheduler.** Every cycle (at most 15 s apart, or immediately when poked), `due_occurrences(task, last_check, now)` returns the occurrences since the previous check. A backlog after sleep is never run. Only the most recent occurrence runs, and only if it's within the task's catch-up window; the rest are recorded as *missed*. Every occurrence is claimed via `UNIQUE(task_id, scheduled_for)`, which prevents duplicates across restarts. Pre-flight checks (paused, allowance low, stale data, provider capability, folder exists) can turn a run into *skipped*, with the reason stored.

**Sleep and wake.** The loop compares wall-clock time against monotonic elapsed time. A forward jump of more than 2 minutes counts as a wake. It forces a provider refresh and lets the scheduler reconcile as described above. The app never wakes the computer.

## Processes and resources

| Situation | Processes |
|---|---|
| Idle, no window open | `usage-maxxer` only (plus a short-lived `codex app-server` for a few minutes each 15-minute cycle) |
| Popover opened at least once | + WebView2/WKWebView for the popover; released after 10 idle minutes |
| Main window open | + main window webview; destroyed on close |

On Windows, every child process is assigned to a job object with `KILL_ON_JOB_CLOSE`, so app-server and task processes (including grandchildren behind npm `.cmd` shims) can't outlive the app, even after a crash.

## Persistence

SQLite (`rusqlite`, bundled) in the per-user local data directory: `%LOCALAPPDATA%\usage-maxxer` on Windows, `~/Library/Application Support/usage-maxxer` on macOS. Migrations are versioned through `PRAGMA user_version`, and a database from a newer app version is refused rather than corrupted.

| Table | Purpose |
|---|---|
| `usage_observations` | One row per *distinct* window value; `last_seen_at` advances while unchanged |
| `activity_events` | 5-minute buckets; `observed` beats `inferred` |
| `work_schedules`, `schedule_overrides` | Weekly schedules (default/claude/codex) and date overrides |
| `scheduled_tasks`, `task_runs` | Approved tasks; run history with status, reason, usage before/after and report path |
| `recommendations` | Pending, accepted and applied recommendations |
| `forecasts` | First exhaustion prediction per window instance, resolved after reset (accuracy) |
| `notification_log` | De-duplication keys |
| `preferences` | Settings, availability (vacation/pause), scheduler bookkeeping |

Retention is configurable (120 days of observations and 365 days of runs by default).

Simulation uses a separate `simulation.sqlite3`.

## Platform-specific code

- `process.rs`: Windows job objects.
- `discovery.rs`: Windows `.exe/.cmd/.bat` lookup, the Git Bash location and 8.3 short paths. macOS/Linux use login-shell `PATH` resolution (GUI apps don't inherit the shell environment) plus Homebrew and `~/.local/bin`.
- `tray.rs`: popover placement from the tray icon rect and the monitor work area. It infers the taskbar edge (bottom/top/left/right, or auto-hide), places the window below the macOS menu bar, works in physical pixels so DPI and multi-monitor setups behave, and clamps to screen bounds. On macOS the tray icon is a template image.
- `lib.rs`: macOS `ActivationPolicy::Accessory` (no Dock icon).

## Renaming

See `docs/development.md` → *Renaming the application*.
