# Security policy

## Reporting a vulnerability

Please report security issues privately through GitHub's "Report a vulnerability" (Security → Advisories) on this repository rather than opening a public issue. Expect an acknowledgement within a week.

## Scope and design

usage-maxxer is designed to minimize risk:

- It never reads, copies or stores provider credentials. Codex usage is read by the user's own Codex CLI; Claude Code usage arrives via its documented status line input.
- It only modifies `~/.claude/settings.json` after an explicit preview and approval. It writes a full backup first and can restore it.
- Scheduled tasks run read-only. Claude Code uses `--permission-mode dontAsk` with an allow-list of read tools; Codex uses `--sandbox read-only`. Prompts are passed on stdin, never interpolated into a shell.
- Child processes are bound to the app's lifetime (a Windows job object, kill-on-drop elsewhere).
- The webview uses a restrictive Content Security Policy and only the dialog permissions it needs.

Issues of particular interest:

- anything that could leak data from the status line payload;
- anything that lets a task write files;
- anything that lets a crafted settings file cause the app to corrupt it.
