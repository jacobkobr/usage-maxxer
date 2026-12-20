# Changelog

All notable changes to this project are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- Tray/menu-bar popover with Claude Code and Codex short-term and weekly usage, reset countdowns, estimates, the next task, pause and refresh.
- Claude Code integration through the documented status line, with preview, backup, chaining to the existing status line, and restore.
- Codex integration through the App Server's `account/rateLimits/read`, with push-update merging, an idle shutdown, exponential backoff and Windows job-object process cleanup.
- Weekly work schedules with multiple and overnight sessions, per-provider schedules, date overrides, vacation, pause, time zones and DST handling.
- Recurring read-only tasks (run headlessly or remind only), with missed-run reconciliation after sleep, duplicate prevention, pre-flight checks and run history with reports.
- A deterministic schedule simulator and optimizer with manual, assisted and adaptive modes, confidence levels and explanations for rejected options.
- Forecasts (time to exhaustion, weekly projection), insights (daily consumption, activity heatmap, learned profile, exhaustion times, forecast accuracy) and native notifications with quiet hours.
- Simulation mode with 14 scenarios, 30 days of synthetic history and a controllable clock.
- CI for Windows, macOS Apple Silicon and macOS Intel, plus a draft-release workflow with checksums.
