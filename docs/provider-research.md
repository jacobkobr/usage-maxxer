# Provider research

This file records what usage-maxxer relies on for each provider, where it was
confirmed, and what is **not** available. Research date: December 2026.

Versions checked locally: Claude Code `2.1.353` and codex-cli `0.179.0`, on Windows 11.

## Summary

| | Claude Code | Codex |
|---|---|---|
| How usage is obtained | Passively: Claude Code pipes JSON (including `rate_limits`) to the configured **status line command** | On demand: `account/rateLimits/read` on the **Codex App Server** (`codex app-server`, JSON-RPC over stdio) |
| Costs inference? | No. The docs say the status line "does not consume API tokens" | No. It reads account limits and does not start a thread or turn |
| Needs an active CLI session? | **Yes.** Data only arrives while a Claude Code session is running | No. The app spawns `codex app-server` when it needs a read |
| Short-term window | `rate_limits.five_hour` | `primary` (`windowDurationMins: 300` on Plus) |
| Weekly window | `rate_limits.seven_day` | `secondary` (`windowDurationMins: 10080`) |
| Reset timestamps | `resets_at`, Unix epoch **seconds** | `resetsAt`, Unix epoch **seconds** |
| Used percentage | `used_percentage` (0–100) | `usedPercent` (0–100) |
| Push updates | No. Status line runs on events while a session is active | `account/rateLimits/updated` notifications, but only while connected |
| Headless execution | `claude -p` (print mode) | `codex exec` |
| Native scheduled tasks | Desktop scheduled tasks, cloud routines and `/loop` exist, but there is no documented external API for creating them | "Automations" are managed in the ChatGPT/Codex desktop app; the CLI "doesn't provide the Scheduled management interface" |

## Claude Code

Sources:
- Status line: https://code.claude.com/docs/en/statusline
- Settings and precedence: https://code.claude.com/docs/en/settings
- Headless mode: https://code.claude.com/docs/en/headless
- Scheduled tasks: https://code.claude.com/docs/en/scheduled-tasks
- Plan limits: https://support.claude.com/en/articles/11145838-using-claude-code-with-your-pro-or-max-plan

### Confirmed

- The status line command receives a JSON object on stdin. `rate_limits.five_hour` and `rate_limits.seven_day` each contain `used_percentage` (a number from 0 to 100) and `resets_at` (Unix epoch seconds).
- `rate_limits` "appears only for claude.ai Pro, Max, and Ultra subscribers" (or behind a gateway with a spend limit). It appears "only after the first API response in the session".
- "Each window … may be independently absent, and Claude Code drops a window once its `resets_at` time passes."
- `spend_limit` is a gateway dollar budget, not a subscription window. usage-maxxer ignores it.
- The command runs once at session start, then on new assistant messages, `/compact`, permission-mode changes and similar events. Updates are debounced at 300 ms, and an in-flight run is cancelled when a new update arrives. The script must exit 0 for its output to be shown.
- On Windows, the command runs through **Git Bash if installed, otherwise PowerShell**. Unquoted backslashes break under Git Bash, so commands should use forward slashes.
- The payload also contains `session_id`, `transcript_path`, `cwd`, workspace paths, repository and PR info, and cost. **usage-maxxer stores none of these.** The session id is hashed only to give concurrent sessions separate spool files.
- Settings live in `~/.claude/settings.json` (Windows: `%USERPROFILE%\.claude\settings.json`), or under `$CLAUDE_CONFIG_DIR`. Project `.claude/settings.json` and `.claude/settings.local.json`, plus managed settings, take precedence over user settings.
- Pro and Max have a five-hour session limit and a weekly limit, both "shared across Claude and Claude Code". Verified Ultra accounts have no five-hour limit.
- Headless mode: `claude -p`, `--output-format json` (the result includes `result`, `is_error` and `total_cost_usd`), and `--permission-mode` (choices from the local CLI: `acceptEdits`, `auto`, `bypassPermissions`, `manual`, `dontAsk`, `plan`). `dontAsk` "denies every call that would otherwise prompt". `--allowedTools` is an allow-list, and `--no-session-persistence` is available.

### Not confirmed / not available

- **When exactly the five-hour window starts.** The support article doesn't say. usage-maxxer never assumes it and only uses the provider-reported `resets_at`. The optimizer models "a window starts with the first qualifying activity when none is active", and recommendations are labeled estimates.
- **On-demand usage reads.** There's no documented way to read Claude subscription usage without a running session. When Claude Code is idle, the app shows the last observation with its age and marks it stale.
- **Team, Enterprise and API-key behavior.** API-key users get no `rate_limits`. The app reports this as "has not reported subscription limits" rather than showing 0%.
- **Pinned/managed status lines.** A project-level `statusLine` overrides the user-level helper in that project. The UI says so.

### Integration chosen

The status line command is pointed at our own binary in helper mode (`usage-maxxer statusline`):

1. Read stdin (at most 1 MB) and extract only `rate_limits` and `version`.
2. Atomically write a per-session spool file. Identical data within a minute is not rewritten.
3. Run the user's previous status line command, if there was one, with the same stdin through the same shell family, and pass its stdout and exit code through. With no previous status line, print a compact `5h 32% (1h23m) · 7d 12%`.

Installation is preview → explicit apply. Apply verifies that the file hash is unchanged since the preview, writes a timestamped full backup, and changes only the `statusLine` key, preserving key order. Removal restores the original `statusLine` object, and only does so if the current value is still ours.

## Codex

Sources:
- App Server: https://developers.openai.com/codex/app-server (now redirects to https://learn.chatgpt.com/docs/app-server)
- Protocol schema generated from the installed CLI: `codex app-server generate-ts --out <dir>` and `generate-json-schema`
- Automations: https://developers.openai.com/codex/app/automations
- CLI reference: https://developers.openai.com/codex/cli/reference
- Pricing and limits: https://developers.openai.com/codex/pricing

### Confirmed

- Wire format: JSON-RPC 2.0 "with the `"jsonrpc":"2.0"` header omitted", newline-delimited over stdio (the default transport).
- Handshake: an `initialize` request with `clientInfo {name, title, version}`, then an `initialized` notification. Requests sent before the handshake are rejected ("Not initialized").
- `account/read` → `{ account: null | {type: "chatgpt", email, planType, …} | {type: "apiKey"} | …, requiresOpenaiAuth }`. A missing sign-in shows up as `account: null`. usage-maxxer keeps only `type` and `planType`.
- `account/rateLimits/read` (params `excludeResetCreditDetails: true` for background polls) returns:
  - `rateLimits`: a single-bucket view with `primary` and `secondary` windows `{usedPercent, windowDurationMins, resetsAt}`, plus `planType` and `rateLimitReachedType`.
  - `rateLimitsByLimitId`: a multi-bucket view keyed by limit id (may be `null`).
  - `ordinaryUsageAllowed`: `null` means unavailable.
  - Verified live on this machine (Plus plan): `primary {usedPercent: 64, windowDurationMins: 300, resetsAt: <unix s>}` and `secondary {usedPercent: 10, windowDurationMins: 10080, …}`. The read took about 650 ms including process start, with no inference.
- `account/rateLimits/updated`: "Sparse rolling rate-limit update. Clients should merge available values into the most recent `account/rateLimits/read` response … Nullable account metadata … does not clear a previously observed value." These only reach the connection that is open, so they do not report usage from your separate interactive Codex sessions.
- Pro plans "currently have no five-hour limit". Usage limits vary by plan and model, and the published numbers are estimates.
- `codex exec` supports `--sandbox read-only`, `--skip-git-repo-check`, `--ephemeral`, `-C <dir>`, `-o/--output-last-message <file>`, and reading the prompt from stdin (`-`).

### Deliberately never called

`account/rateLimitResetCredit/consume`, `account/login/*`, `account/logout`, `getAuthStatus` with `includeToken`, `thread/*`, `turn/*`, `feedback/*`, `fs/*`, `command/exec`.

### Limitations

- Codex automations (scheduled tasks) are only manageable from the desktop app UI. usage-maxxer can't create them, so it runs its own in-process scheduler that calls `codex exec` for user-approved tasks, and offers reminders as an alternative.
- The App Server's stability guarantees are limited ("experimental" appears in `codex app-server --help`). The client handles a missing method (`-32601`) as "update Codex", and treats timeouts and malformed messages as errors with exponential backoff.

## Historical data (import)

| Source | What it contains | Notes |
|---|---|---|
| Codex `account/usage/read` | `dailyUsageBuckets: [{startDate, tokens}]` and a summary | Official; returned 60 active days on this machine |
| Codex `~/.codex/sessions/**/rollout-*.jsonl` | `event_msg` / `token_count` events with `rate_limits {limit_id, primary/secondary {used_percent, window_minutes, resets_at}}` | Local; retained only for recent sessions (5 days here). `premium` buckets may have null windows |
| Claude Code `~/.claude/projects/**/*.jsonl` | Per-message `timestamp`, `type`; assistant `message.usage` token counts | Local; pruned after about 30 days by default. **Contains no rate-limit percentages**: those exist only in the live status line input |

Measured on this machine: 24 files and 153 MB scanned in 210 ms (release build), written in 27 ms.

## Automation policy

Neither provider documents a blanket prohibition on running scheduled, user-defined work through their CLIs with a subscription. Both document headless modes for exactly this. usage-maxxer:

- only runs tasks the user explicitly creates, with read-only permissions;
- never generates filler requests to start or extend windows;
- skips tasks when the allowance is low and shows a reason for every skip;
- never consumes reset credits or buys additional usage.

Claude Code's `--bare` mode bills at API rates and is never used. API-key environments (for example `ANTHROPIC_API_KEY`) switch Claude Code to API billing, as documented by Anthropic. That is the user's own environment, and the app does not change it.
