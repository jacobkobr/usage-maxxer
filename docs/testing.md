# Testing

No automated test spends real Claude or Codex usage. Provider behavior is exercised with recorded payload shapes, a mock app server and simulation.

```powershell
npm run test        # everything
cargo test --workspace
npx vitest run
```

## Rust unit tests (`crates/core`)

| Area | Module |
|---|---|
| Usage normalization, unknown-vs-zero, percentages, expiry, freshness | `model` |
| Status line parsing, sensitive-field exclusion, spool dedupe, concurrent sessions | `providers::claude_statusline` |
| Settings preview/apply/backup/restore, key-order preservation, refusing changed or invalid files | `providers::claude_settings` |
| Codex response parsing (captured from codex-cli 0.179.0), weekly-only plans, multi-bucket responses, sparse-update merge, email dropping | `providers::codex` |
| Backoff | `providers::codex_monitor` |
| Executable discovery with spaces/Unicode, version parsing | `providers::discovery` |
| Overnight sessions, DST gaps/folds, time zone changes, overrides, vacation, pause | `schedule` |
| Occurrences across DST, duplicate prevention, sleep/wake reconciliation, pre-flight | `tasks` |
| Consumption reconstruction, activity-weighted attribution, learned profile, exhaustion/interruption, accuracy | `analytics` |
| Pace regression, exhaustion before/after reset, idle, weekly projection | `forecast` |
| Window simulation, early-task benefit, weekly limit, recommendations (change/keep/suggestion/bottleneck), confidence, adaptive bounds | `optimizer` |
| Thresholds, resets, quiet hours across midnight, de-duplication keys | `notify_rules` |
| Read-only command construction, prompt on stdin, Claude JSON parsing | `runner` |
| Migrations, newer-schema refusal, dedupe, crash recovery, cascade, retention, export | `db` |
| Every simulation scenario, determinism, clock advancement, learned profile → recommendation | `sim` |

## Integration tests

| What | Where |
|---|---|
| Mock Codex App Server process: handshake, timeouts, crashes, malformed and unsupported responses, missing auth, notification merge, idle shutdown and respawn | `crates/core/tests/codex_app_server.rs` with `tests/support/mock_codex.rs` |
| The real binary as Claude Code's status line command: recording, no leaks, chaining to the original status line | `src-tauri/tests/statusline_helper.rs` |
| Restart recovery: data survives reopening; runs left `running` by a crash are marked failed | `db` tests |

## Frontend tests (`src/test`)

- Formatting: countdowns, rounded estimates, unknown percentages and validation.
- Provider cards: stale data, reset windows, all empty and error states.
- Accessibility: meters and an axe audit.
- Popover: loading, error and simulation states.
- Charts: candidate curve, timeline, heatmap.

## Manual verification log (Windows 11, this machine)

| Check | Result |
|---|---|
| Codex `account/rateLimits/read` via the app (real account, Plus) | ✅ windows, reset times and plan shown; no inference |
| Claude integration preview against real `~/.claude/settings.json` | ✅ preview correct; **apply not run** (left to the user) |
| Status line helper with real binary and isolated data dir | ✅ ~145 ms in a debug build |
| Popover and main window rendering (simulation and real) | ✅ |
| Force-killing the app leaves no `codex app-server` | ✅ |
| Idle footprint (debug build, no windows open) | 1 process, 6.3 MB private memory, 0.013% of one core over 2 min |
| Main window open (debug, dev server) | ~290 MB private memory including WebView2 processes |
| One-click history import against real local logs and Codex account (debug build) | ✅ 60 days of Codex totals, 446 Codex readings → 115 intervals, 14 days of Claude Code activity; 1.45 s including app-server start |
| Windows installer build (`npm run build`) | ✅ `usage-maxxer_0.1.0_x64-setup.exe`, 2.2 MB; release binary 6.9 MB |
| Status line helper, release build | ✅ 114–186 ms per invocation (includes process start) |

Not verified on hardware: macOS (CI only), multi-monitor and left/top taskbar placement, sleep/wake on real hardware, and notifications appearing in Action Center.
