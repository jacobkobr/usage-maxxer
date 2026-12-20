// Presentation helpers. Countdowns are computed locally from timestamps;
// estimates are rounded to avoid false precision.
import type { ConnectionState, ProviderId, ShortTermForecast, WeeklyForecast, WindowView } from "./types";

export function parse(ts: string | null | undefined): Date | null {
  if (!ts) return null;
  const d = new Date(ts);
  return Number.isNaN(d.getTime()) ? null : d;
}

/** "1h 23m", "45m", "2d 4h". Exact (used for provider-reported resets). */
export function formatDuration(ms: number): string {
  if (ms <= 0) return "0m";
  const totalMin = Math.floor(ms / 60000);
  const d = Math.floor(totalMin / 1440);
  const h = Math.floor((totalMin % 1440) / 60);
  const m = totalMin % 60;
  if (d > 0) return `${d}d ${h}h`;
  if (h > 0) return `${h}h ${String(m).padStart(2, "0")}m`;
  if (totalMin === 0) return "<1m";
  return `${m}m`;
}

/** Approximate durations for estimates: rounded to 5/15/60 minutes. */
export function formatApprox(minutes: number): string {
  if (minutes < 10) return "a few minutes";
  if (minutes < 60) return `${Math.round(minutes / 5) * 5} min`;
  if (minutes < 180) {
    const q = Math.round(minutes / 15) * 15;
    const h = Math.floor(q / 60);
    const m = q % 60;
    return m ? `${h}h ${m}m` : `${h}h`;
  }
  return `${Math.round(minutes / 60)} hours`;
}

export function countdown(target: string | null, now: Date): string | null {
  const t = parse(target);
  if (!t) return null;
  return formatDuration(t.getTime() - now.getTime());
}

export function formatPercent(p: number | null | undefined): string {
  if (p === null || p === undefined || !Number.isFinite(p)) return "—";
  return `${Math.round(Math.max(0, Math.min(100, p)))}%`;
}

export function minuteLabel(m: number): string {
  const h = Math.floor(m / 60) % 24;
  const mm = m % 60;
  const d = new Date(2000, 0, 1, h, mm);
  return d.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
}

export function minuteToInput(m: number): string {
  const h = Math.floor(m / 60) % 24;
  return `${String(h).padStart(2, "0")}:${String(m % 60).padStart(2, "0")}`;
}

export function inputToMinute(v: string): number | null {
  const match = /^(\d{1,2}):(\d{2})$/.exec(v);
  if (!match) return null;
  const h = Number(match[1]);
  const m = Number(match[2]);
  if (h > 23 || m > 59) return null;
  return h * 60 + m;
}

export function timeLabel(ts: string | null, tz?: string): string {
  const d = parse(ts);
  if (!d) return "—";
  return d.toLocaleTimeString([], { hour: "numeric", minute: "2-digit", timeZone: tz });
}

/** "Today 2:14 PM", "Tomorrow 7:45 AM", "Thu 9:00 AM". */
export function relativeDayTime(ts: string | null, now: Date, tz?: string): string {
  const d = parse(ts);
  if (!d) return "—";
  const fmtDay = (x: Date) => x.toLocaleDateString("en-CA", { timeZone: tz });
  const today = fmtDay(now);
  const tomorrow = fmtDay(new Date(now.getTime() + 86400000));
  const day = fmtDay(d);
  const time = d.toLocaleTimeString([], { hour: "numeric", minute: "2-digit", timeZone: tz });
  if (day === today) return `today ${time}`;
  if (day === tomorrow) return `tomorrow ${time}`;
  const diff = d.getTime() - now.getTime();
  if (diff > 0 && diff < 6 * 86400000) {
    return `${d.toLocaleDateString([], { weekday: "short", timeZone: tz })} ${time}`;
  }
  return `${d.toLocaleDateString([], { month: "short", day: "numeric", timeZone: tz })} ${time}`;
}

export function ago(ts: string | null, now: Date): string {
  const d = parse(ts);
  if (!d) return "never";
  const s = Math.max(0, (now.getTime() - d.getTime()) / 1000);
  if (s < 45) return "just now";
  if (s < 3600) return `${Math.round(s / 60)}m ago`;
  if (s < 86400) return `${Math.round(s / 3600)}h ago`;
  return `${Math.round(s / 86400)}d ago`;
}

export function windowLabel(w: Pick<WindowView, "kind" | "durationMinutes">): string {
  if (w.kind === "weekly") return "Weekly";
  if (w.durationMinutes && w.durationMinutes % 60 === 0) return `${w.durationMinutes / 60}-hour`;
  if (w.kind === "short_term") return "Short-term";
  return "Usage";
}

export function providerName(p: ProviderId): string {
  return p === "claude" ? "Claude Code" : "Codex";
}

export function connectionLabel(c: ConnectionState): string {
  switch (c.state) {
    case "connected":
      return "Connected";
    case "not_installed":
      return "Not installed";
    case "not_configured":
      return "Setup needed";
    case "not_authenticated":
      return "Not signed in";
    case "waiting":
      return "Waiting for data";
    case "unsupported":
      return "Unavailable";
    case "error":
      return "Error";
  }
}

export type Tone = "ok" | "warn" | "bad" | "muted";

export function connectionTone(c: ConnectionState): Tone {
  switch (c.state) {
    case "connected":
      return "ok";
    case "waiting":
    case "not_configured":
      return "warn";
    case "error":
    case "not_authenticated":
      return "bad";
    default:
      return "muted";
  }
}

export function remainingTone(remaining: number | null): Tone {
  if (remaining === null) return "muted";
  if (remaining < 15) return "bad";
  if (remaining < 40) return "warn";
  return "ok";
}

/** One-line plain-English short-term forecast; null when nothing useful to say. */
export function shortForecastText(f: ShortTermForecast | null): string | null {
  if (!f) return null;
  switch (f.kind) {
    case "runs_out":
      return `At your current pace, you may run out in about ${formatApprox(f.minutes)}.`;
    case "lasts_until_reset":
      return "At your current pace, this window should last until it resets.";
    case "exhausted":
      return "Allowance used up until the reset.";
    case "idle":
      return "No recent activity in this window.";
    case "insufficient_data":
      return null;
  }
}

export function weeklyForecastText(f: WeeklyForecast | null, now: Date, tz?: string): string | null {
  if (!f) return null;
  switch (f.kind) {
    case "runs_out": {
      const d = parse(f.at);
      const day = d ? d.toLocaleDateString([], { weekday: "long", timeZone: tz }) : "";
      return `Your weekly allowance is projected to last until ${day}${d && d.getTime() - now.getTime() < 86400000 ? " (within a day)" : ""}.`;
    }
    case "lasts_until_reset":
      return "Your weekly allowance is projected to last until it resets.";
    case "exhausted":
      return "Weekly allowance used up until the reset.";
    case "insufficient_data":
      return null;
  }
}

export function bytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / 1024 / 1024).toFixed(1)} MB`;
}

export const WEEKDAYS = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
export const WEEKDAYS_SHORT = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
