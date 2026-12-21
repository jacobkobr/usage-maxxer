import type { ProviderDashboard, WindowView } from "../lib/types";
import {
  ago,
  connectionLabel,
  connectionTone,
  countdown,
  formatPercent,
  relativeDayTime,
  remainingTone,
  shortForecastText,
  weeklyForecastText,
  windowLabel,
} from "../lib/format";
import { Badge, StatusDot, cx } from "./ui";

/** Horizontal bar of remaining allowance. Unknown renders hatched, never as 0/100%. */
export function UsageBar({ remaining, label }: { remaining: number | null; label: string }) {
  const tone = remainingTone(remaining);
  const color = tone === "bad" ? "var(--bad)" : tone === "warn" ? "var(--warn)" : "var(--ink-2)";
  return (
    <div
      role="meter"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={remaining === null ? undefined : Math.round(remaining)}
      aria-valuetext={remaining === null ? "Unknown" : `${Math.round(remaining)}% remaining`}
      className={cx("relative h-1.5 w-full overflow-hidden rounded-full bg-[var(--track)]", remaining === null && "bar-unknown")}
    >
      {remaining !== null && (
        <div className="bar-fill absolute inset-y-0 left-0 rounded-full" style={{ width: `${Math.max(0, Math.min(100, remaining))}%`, background: color }} />
      )}
    </div>
  );
}

export function WindowRow({ w, now, name, tz }: { w: WindowView | null; now: Date; name: string; tz?: string }) {
  if (!w) return null;
  const label = windowLabel(w);
  const reset = w.state === "active" ? countdown(w.resetAt, now) : null;
  const stale = w.freshness === "stale";
  let right: string;
  if (w.state === "not_started") right = "Not started · begins with your next request";
  else if (w.state === "reset") right = "Reset — starts with your next request";
  else if (w.state === "no_reset") right = "Reset time not reported";
  else if (reset) right = w.kind === "weekly" ? `resets ${relativeDayTime(w.resetAt, now, tz)}` : `resets in ${reset}`;
  else right = "";
  return (
    <div className="grid grid-cols-[64px_1fr_auto] items-center gap-x-3 gap-y-0.5">
      <span className="text-xs text-ink-2">{label}</span>
      <UsageBar remaining={w.remainingPercent} label={`${name} ${label} remaining`} />
      <span className={cx("tnum w-[68px] text-right text-[13px] font-medium", w.remainingPercent === null && "text-ink-3")}>
        {w.remainingPercent === null ? "Unknown" : `${formatPercent(w.remainingPercent)} left`}
      </span>
      <span />
      <span className={cx("tnum col-span-2 text-2xs", stale ? "text-warn" : "text-ink-3")}>
        {right}
        {stale && ` · last seen ${ago(w.observedAt, now)}`}
      </span>
    </div>
  );
}

export function ProviderUsage({ p, now, compact, tz }: { p: ProviderDashboard; now: Date; compact?: boolean; tz?: string }) {
  const s = p.status;
  const tone = connectionTone(s.connection);
  const accent = s.provider === "claude" ? "var(--claude)" : "var(--codex)";
  const hasWindows = p.shortTerm || p.weekly;
  const shortText = shortForecastText(p.shortForecast);
  const weeklyText = weeklyForecastText(p.weeklyForecast, now, tz);
  return (
    <section aria-label={s.displayName} className="fade-in">
      <div className="mb-2 flex items-center gap-2">
        <span aria-hidden className="h-3 w-[3px] rounded-full" style={{ background: accent }} />
        <h3 className="text-[13px] font-semibold">{s.displayName}</h3>
        {s.plan && <Badge>{s.plan}</Badge>}
        <span className="ml-auto flex items-center gap-1.5 text-2xs text-ink-2">
          <StatusDot tone={tone} />
          {connectionLabel(s.connection)}
          {s.lastObservationAt && <span className="text-ink-3">· {ago(s.lastObservationAt, now)}</span>}
        </span>
      </div>
      {hasWindows ? (
        <div className="flex flex-col gap-2.5">
          <WindowRow w={p.shortTerm} now={now} name={s.displayName} tz={tz} />
          <WindowRow w={p.weekly} now={now} name={s.displayName} tz={tz} />
          {(shortText || (!compact && weeklyText)) && (
            <div className="flex flex-col gap-0.5 pl-[76px]">
              {shortText && (
                <p className="text-2xs text-ink-2">
                  <span className="mr-1 text-ink-3">Estimate</span>
                  {shortText}
                </p>
              )}
              {!compact && weeklyText && (
                <p className="text-2xs text-ink-2">
                  <span className="mr-1 text-ink-3">Estimate</span>
                  {weeklyText}
                </p>
              )}
            </div>
          )}
        </div>
      ) : (
        <p className="text-xs text-ink-2">{emptyText(p)}</p>
      )}
    </section>
  );
}

function emptyText(p: ProviderDashboard): string {
  const c = p.status.connection;
  switch (c.state) {
    case "not_installed":
      return `${p.status.displayName} was not found on this computer.`;
    case "not_configured":
      return "Connect the status line integration in Providers to start tracking.";
    case "not_authenticated":
      return "Sign in with `codex login` (ChatGPT account) to read usage.";
    case "waiting":
      return p.status.provider === "claude"
        ? "Waiting for the next Claude Code response to report usage."
        : "Reading usage…";
    case "unsupported":
    case "error":
      return c.detail;
    default:
      return "No usage reported yet.";
  }
}
