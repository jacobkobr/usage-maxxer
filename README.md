# usage-maxxer

Claude Code and Codex subscriptions limit you in 5-hour windows. A window starts with your first request and resets 5 hours later. If you start coding at 9, the reset doesn't come until 2, and if you run out at noon you're stuck waiting.

usage-maxxer learns when you usually start working and starts the window *before* you sit down, by running a small, useful task (like summarizing yesterday's commits). The window then resets partway through your session instead of at the end.

## Example

You code from 9 AM to 7 PM.

```
Without usage-maxxer (first message at 9 AM)

  9 AM            2 PM            7 PM
  |-- window 1 ---|-- window 2 ---|
  |---------- your day -----------|          2 windows

With a task at 7 AM

  7 AM    9 AM    12 PM           5 PM    7 PM
  |-- window 1 ---|-- window 2 ---|-- window 3 -->
          |---------- your day -----------|  3 windows
```

Same hours, same plan, but three allowances touch your workday instead of two, and the first reset comes at noon instead of 2.

## What it does

- Shows how much of your 5-hour and weekly limits are left for Claude Code and Codex, from the tray.
- Imports your past usage (Codex logs and history, Claude Code transcripts) to learn when you actually work, and keeps learning as you go.
- Picks the best time to run your morning task and explains why. You can approve each change or let it adjust within limits you set.
- Warns you before you run out, and when a window resets.

It only runs tasks you set up, read-only, through the official `claude` and `codex` CLIs. It never sends filler requests and never reads your credentials. Everything stays on your machine: no account and no telemetry.

## Install

Grab the installer from [Releases](https://github.com/jacobkobr/usage-maxxer/releases): `.exe` for Windows, `.dmg` for macOS. The builds aren't code-signed yet; [docs/signing.md](docs/signing.md) explains how to open them.

Build from source:

```powershell
git clone https://github.com/jacobkobr/usage-maxxer
cd usage-maxxer
npm install
npm run build      # installer ends up in target\release\bundle\
```

You need Rust, Node 20+ and, on Windows, WebView2, which comes with Windows 11.

## Setup

1. **Codex:** works out of the box if you're signed in (`codex login`).
2. **Claude Code:** go to *Providers → Status line integration → Preview changes*. You'll see exactly what changes before you apply it, and you can undo it any time.
3. **History:** click *Import past history* once. After that it syncs daily.
4. **Task:** add a task in *Schedule → Tasks*, for example "Morning briefing" in one of your repos. The app suggests when to run it.

On Windows 11, drag the tray icon out of the ^ overflow so it stays visible.

## Try it without using your limits

```powershell
npm run dev:mock
```

This runs the app with fake data and a clock you can fast-forward.

## Docs

- [How it works](docs/architecture.md)
- [How the timing is picked](docs/optimization.md)
- [What each provider supports](docs/provider-research.md)
- [Privacy](docs/privacy.md)
- [Development](docs/development.md) and [testing](docs/testing.md)

## License

[MIT](LICENSE). Not affiliated with Anthropic or OpenAI.
