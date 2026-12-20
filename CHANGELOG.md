# Changelog

All notable changes to this project are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- One-click **Import past history**: Codex daily token totals (official), Codex usage readings from local session logs, and Claude Code activity and token estimates from local transcripts. Parsing is streaming and parallel; content fields are never read into memory as data, and re-imports are idempotent.
- Activity-shaped cold-start profile: until enough usage percentages exist, recommendations follow the hours you actually work, taken from imported or observed activity.
- Insights: tokens per day and recent exhaustion times.
- "Advanced" disclosures for detail-heavy settings, provider details, recommendation math and task options.

- **History stays in sync:** after the first import, new and changed Codex and Claude Code logs, plus Codex daily totals, are pulled in automatically once per new day. Only modified files are re-read.
- **Automatic work schedule:** learned from the times of day you actually work, applied to every day and updated as you use the tools. Switch to Manual at any time.

### Changed

- New tasks default to every day, so short-term windows are primed even on days with no planned work.
- The main window is created off the main thread, which fixes buttons that didn't open it.
- The toggle switch knob now stays inside its track.

### Added (initial)

- Tray/menu-bar popover with Claude Code and Codex short-term and weekly usage, reset countdowns, estimates, the next task, pause and refresh.
- Claude Code integration through the documented status line, with preview, backup, chaining to the existing status line, and restore.
- Codex integration through the App Server's `account/rateLimits/read`, with push-update merging, an idle shutdown, exponential backoff and Windows job-object process cleanup.
- Weekly work schedules with multiple and overnight sessions, per-provider schedules, date overrides, vacation, pause, time zones and DST handling.
- Recurring read-only tasks (run headlessly or remind only), with missed-run reconciliation after sleep, duplicate prevention, pre-flight checks and run history with reports.
- A deterministic schedule simulator and optimizer with manual, assisted and adaptive modes, confidence levels and explanations for rejected options.
- Forecasts (time to exhaustion, weekly projection), insights (daily consumption, activity heatmap, learned profile, exhaustion times, forecast accuracy) and native notifications with quiet hours.
- Simulation mode with 14 scenarios, 30 days of synthetic history and a controllable clock.
- CI for Windows, macOS Apple Silicon and macOS Intel, plus a draft-release workflow with checksums.
