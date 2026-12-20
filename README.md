# usage-maxxer

A small, local-first tray utility for developers on **Claude Code** and **OpenAI Codex** subscriptions. It shows how much of your short-term (five-hour) and weekly allowance is left, predicts when you'll run out, and helps you time legitimate recurring work so allowance resets land inside your working hours instead of after you've hit the wall.

- **Free and open source (MIT).** No account, backend, telemetry or ads.
- **Local-first.** Everything lives in a small SQLite file on your machine.
- **Official interfaces only.** Claude Code's documented status line input and the Codex App Server. It never reads your credentials.
- **Windows and macOS.**

> Status: early (0.1). Windows 11 is tested on real hardware; macOS is built and tested in CI only. See [docs/testing.md](docs/testing.md).

## What it does

- **Tray popover.** Shows remaining short-term and weekly allowance for each provider, exact reset countdowns, an estimate of when you'll run out at your current pace, connection status, your next scheduled task, and pause/refresh controls.
- **Schedule.** Lets you set working hours per weekday, with multiple or overnight sessions, per-provider schedules, date overrides, vacation and pause. A daily timeline shows how usage windows overlap your day.
- **Recurring tasks.** Read-only work you approve, such as a morning briefing, a commit summary or a branch review. Tasks run through `claude -p` or `codex exec`, or just remind you. Missed runs after sleep are reconciled rather than replayed, and every run is logged with its reason.
- **Optimizer.** A deterministic simulator compares candidate task times against your learned consumption profile and recommends the time that minimizes working minutes lost to an exhausted allowance. You can see why, how confident it is, and why other options were rejected. Three modes: manual, assisted (you approve) and adaptive (bounded automatic adjustments).
- **Insights.** Daily consumption, an hour-of-day activity heatmap, typical exhaustion times, interruption minutes, forecast accuracy and a provider comparison.
- **Notifications.** Fire at thresholds, before predicted exhaustion, on resets, for upcoming or failed tasks, and on disconnects. Each event notifies once, and quiet hours are respected.

It never sends filler requests to manipulate usage windows, never consumes reset credits, and never buys usage.

## Install

Download the installer from a release (Windows `.exe`, macOS `.dmg`) and verify it against `SHA256SUMS.txt`. Builds are currently unsigned; see [docs/signing.md](docs/signing.md) for how to open them.

Or build from source (PowerShell):

```powershell
git clone https://github.com/jacobkobr/usage-maxxer
cd usage-maxxer
npm install
npm run build      # installer in target\release\bundle\nsis\
```

Prerequisites: Rust (MSVC), Node 20+ and WebView2, which ships with Windows 11. Details are in [docs/development.md](docs/development.md).

## Connect your providers

**Codex.** Nothing to set up if `codex` is installed and signed in with ChatGPT (`codex login`). The app reads limits through `codex app-server` on demand.

**Claude Code.** Open *Providers → Status line integration → Preview changes*. You'll see exactly what changes in `~/.claude/settings.json` before you apply it. Your existing status line keeps working because the helper runs it, a backup is saved, and *Disconnect and restore* puts everything back. Usage arrives while Claude Code sessions are running; when Claude Code is idle the app shows the last known values with their age.

On Windows 11, drag the tray icon out of the overflow (^) to keep it visible.

## Try it without spending usage

```powershell
npm run dev:mock
```

This runs the full app against a synthetic world, with 14 scenarios and a clock you can fast-forward. It's clearly labeled, and no provider is contacted.

## Documentation

| Topic | Document |
|---|---|
| Architecture and data flow | [docs/architecture.md](docs/architecture.md) |
| What each provider supports, with sources | [docs/provider-research.md](docs/provider-research.md) |
| How recommendations are computed | [docs/optimization.md](docs/optimization.md) |
| What is and isn't stored | [docs/privacy.md](docs/privacy.md) |
| Development and simulation | [docs/development.md](docs/development.md) |
| Tests and verification status | [docs/testing.md](docs/testing.md) |
| Code signing and notarization | [docs/signing.md](docs/signing.md) |

## License

[MIT](LICENSE). Not affiliated with Anthropic or OpenAI. "Claude Code" and "Codex" are trademarks of their respective owners.
