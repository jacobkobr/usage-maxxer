# Privacy

usage-maxxer is local-first. There is no account, server, telemetry, analytics or advertising, and the app makes no network requests of its own.

## What talks to the network

- **Codex:** your installed Codex CLI (`codex app-server`) contacts OpenAI with your existing sign-in when the app asks for `account/rateLimits/read`. The app never sees the credentials.
- **Tasks you create:** they run `claude -p` or `codex exec`, which contact their providers like any CLI use.

## What is stored (locally, in SQLite)

- **Usage:** used percentage, reset time and window duration per window, with first/last-seen timestamps.
- **Activity:** 5-minute buckets saying a provider was active, marked *observed* or *inferred*.
- **Your configuration:** schedules, overrides, vacation and pause, tasks (name, prompt, folder, timing) and settings.
- **Task run metadata:** status, times, exit code, usage before/after, and the path of a report file.
- **History:** recommendations, forecast outcomes, and notification de-duplication keys.

Task outputs are written as report files in `<data>/reports/`, never into the database. Deleting local data removes them.

## What is never stored

- Authentication tokens, API keys, passwords or OAuth data.
- Email addresses or account ids. Codex `account/read` returns an email; only the plan type is kept.
- Conversation content, prompts' answers in the database, transcripts or source code.
- Raw provider responses.
- From the Claude status line payload: session id (only a hash for a file name), working directories, transcript path, repository names, PRs or costs.

## Files outside the data directory

- `~/.claude/settings.json`: only the `statusLine` key, only after you preview and apply, and always with a full backup in `<data>/claude/backups/`. Disconnecting restores your previous value.

## Controls

Settings → Data offers:

- retention periods;
- **Export** (all stored data as JSON);
- **Delete local data**;
- **Open data folder**.
