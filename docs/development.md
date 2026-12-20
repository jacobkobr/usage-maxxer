# Development

## Prerequisites (Windows 11)

1. **Rust** (stable, MSVC): https://rustup.rs. Install it with the "Desktop development with C++" workload from the Visual Studio Build Tools.
2. **Node.js 20+** and npm.
3. **WebView2 runtime**: preinstalled on Windows 11.
4. Optional: Claude Code and/or the Codex CLI, for real integrations.

macOS: Xcode Command Line Tools (`xcode-select --install`), Rust and Node.

## Commands (PowerShell)

```powershell
npm install                 # once
npm run dev:mock            # full app in simulation mode (no provider usage)
npm run tauri dev           # full app against real providers
npm run test                # vitest + cargo test --workspace
npm run check               # typecheck, lint, vitest, fmt, clippy, cargo test
npm run build               # release build + installer (NSIS on Windows, DMG on macOS)
```

The installer is written to `target\release\bundle\nsis\`.

`npm run dev` starts only the Vite server. The UI needs the Tauri backend to show data.

## Simulation mode

`npm run dev:mock` passes `--simulate`; setting `USAGE_MAXXER_SIMULATION=1` works too. Simulation:

- uses `simulation.sqlite3` and never touches real provider data or settings;
- never spawns provider CLIs, and simulated tasks don't execute (their estimated cost is applied to the synthetic allowance);
- shows a persistent "Simulation mode" banner, a dot in the tray icon and a "[Simulation]" prefix on notifications;
- adds a **Simulation** section where you can pick a scenario and advance the clock (+15 min … +1 week).

Scenarios:

| Scenario | What it shows |
|---|---|
| both connected | Both providers connected |
| claude only | Only Claude Code installed |
| codex only | Only Codex installed |
| no providers | Neither provider installed |
| active window | Active five-hour windows |
| no active window | No five-hour window currently active |
| weekly-only | A weekly-only subscription |
| nearly exhausted | Allowance almost used up |
| fully exhausted | Allowance used up |
| stale data | Usage data has gone stale |
| disconnected | A provider has disconnected |
| irregular hours | Irregular working hours |
| heavy weekend | Heavy weekend usage |
| woke after task | The machine woke after a scheduled task was due |

Each scenario seeds 30 days of deterministic synthetic history.

## Project layout

```
crates/core/        Rust core library (no Tauri): models, DB, providers, planning
crates/core/tests/  Integration tests (mock Codex app server in tests/support)
src-tauri/          Tauri shell: tray, windows, commands, background service
src/                React + TypeScript UI
docs/               Documentation
scripts/            Icon generation
```

## Data directory

`%LOCALAPPDATA%\usage-maxxer` (Windows) or `~/Library/Application Support/usage-maxxer` (macOS). Override it with `USAGE_MAXXER_DATA_DIR` for isolated testing.

## Claude Code status line during development

The integration points Claude Code at the **current executable**. If you install it from a `tauri dev` build, the command references `target\debug\usage-maxxer.exe`, which disappears when you rebuild or clean. Install the integration from the installed app instead, or disconnect it before deleting the build.

## Tray icon on Windows 11

New tray icons start in the overflow area (^). Drag the icon onto the taskbar, or enable it under Settings → Personalization → Taskbar → Other system tray icons.

## Renaming the application

Branding is centralized in:

- `crates/core/src/brand.rs` (name, data directory, Codex client name, status line marker)
- `src/brand.ts`
- `src-tauri/tauri.conf.json` (`productName`, `identifier`)
- `package.json` and `src-tauri/Cargo.toml` (`name`)
- `index.html` `<title>`

Changing `DATA_DIR_NAME` or `STATUSLINE_MARKER` affects existing installs. Disconnect the Claude integration before renaming, then reconnect afterwards.

## Icons

`npm run icons` regenerates `app-icon.png` procedurally (`scripts/generate-icon.mjs`) and all platform icons via `tauri icon`. The tray icon is drawn at runtime (`src-tauri/src/tray.rs::render_icon`).
