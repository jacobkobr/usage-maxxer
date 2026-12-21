# Changelog

All notable changes to this project are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.1.2] - 2026-12-20

### Fixed

- A 5-hour window that has reset and hasn't restarted now shows as 100% left ("Not started") instead of "Unknown". Claude Code drops a window from its report after it resets, and the app now reads a newer report without it as "no window running".

## [0.1.1] - 2026-12-20

### Added

- **Automatic updates:** the app checks GitHub Releases once a day and can install a verified, signed update with one click (Settings → Updates).

- **Throughout-the-day tasks** (now the default): no fixed time. The task is re-planned every few minutes and runs whenever starting a usage window then saves working time, for example before both a morning and an evening block. It adapts when the computer was off or you didn't work, never runs while a window is active, and has a daily run limit.

## [0.1.0] - 2026-12-20

### Added

- **Tray/menu-bar popover:** short-term and weekly usage for Claude Code and Codex, reset countdowns, exhaustion estimates, the next task, pause and refresh.
- **Claude Code integration** through the documented status line: preview, backup, chaining to your existing status line, and one-click restore.
- **Codex integration** through the App Server's `account/rateLimits/read`, with push-update merging, idle shutdown, exponential backoff and Windows job-object process cleanup.
- **One-click history import:**
  - Codex daily token totals, Codex usage readings from local session logs, and Claude Code activity and token estimates from local transcripts.
  - Content is never read into memory as data, and re-imports never duplicate anything.
  - After the first import, it syncs automatically once per day.
- **Automatic work schedule:** learned from the times of day you actually work, applied to every day and refined as you keep working. A manual schedule is available any time, along with per-provider schedules, date overrides, vacation, pause, time zones and DST handling.
- **Recurring read-only tasks** that run headlessly or just remind you. They include missed-run reconciliation after sleep, duplicate prevention, pre-flight checks, and run history with reports. New tasks default to every day.
- **Schedule simulator and optimizer:** deterministic, with manual, assisted and adaptive modes, confidence levels, and explanations for rejected options. It uses your activity-shaped profile before enough usage data exists.
- **Forecasts:** time to exhaustion and weekly projection.
- **Insights:** daily consumption, tokens per day, an activity heatmap, exhaustion times, the learned profile and forecast accuracy.
- **Native notifications** with quiet hours and de-duplication.
- **Simulation mode** with 14 scenarios, 30 days of synthetic history and a controllable clock.
- **Releases:** CI for Windows, macOS Apple Silicon and macOS Intel, and a release workflow with checksums.

[Unreleased]: https://github.com/jacobkobr/usage-maxxer/compare/v0.1.2...HEAD
[0.1.2]: https://github.com/jacobkobr/usage-maxxer/releases/tag/v0.1.2
[0.1.1]: https://github.com/jacobkobr/usage-maxxer/releases/tag/v0.1.1
[0.1.0]: https://github.com/jacobkobr/usage-maxxer/releases/tag/v0.1.0
