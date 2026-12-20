import type { Dashboard, ProviderDashboard, ProviderStatus, WindowView } from "../lib/types";

export const NOW = new Date("2026-06-01T12:00:00Z");

export function status(provider: "claude" | "codex", connection: ProviderStatus["connection"] = { state: "connected" }): ProviderStatus {
  return {
    provider,
    displayName: provider === "claude" ? "Claude Code" : "Codex",
    installed: true,
    executable: "/usr/local/bin/x",
    version: "1.0.0",
    connection,
    plan: provider === "codex" ? "plus" : null,
    capabilities: {
      onDemandUsage: "supported",
      passiveUsage: "unsupported",
      pushUpdates: "supported",
      shortTermWindow: "conditional",
      weeklyWindow: "conditional",
      headlessTasks: "supported",
      requiresActiveSession: false,
    },
    lastObservationAt: "2026-06-01T11:58:00Z",
    lastError: null,
    simulated: false,
  };
}

export function window(over: Partial<WindowView> = {}): WindowView {
  return {
    provider: "claude",
    windowId: "five_hour",
    kind: "short_term",
    durationMinutes: 300,
    usedPercent: 42,
    resetAt: "2026-06-01T13:23:00Z",
    observedAt: "2026-06-01T11:58:00Z",
    source: "claude_status_line",
    state: "active",
    freshness: "live",
    remainingPercent: 58,
    currentUsedPercent: 42,
    ageSeconds: 120,
    ...over,
  };
}

export function provider(over: Partial<ProviderDashboard> = {}): ProviderDashboard {
  return {
    status: status("claude"),
    windows: [],
    shortTerm: window(),
    weekly: window({ windowId: "seven_day", kind: "weekly", durationMinutes: 10080, remainingPercent: 70, currentUsedPercent: 30, usedPercent: 30, resetAt: "2026-06-04T09:00:00Z" }),
    shortForecast: { kind: "runs_out", at: "2026-06-01T12:47:00Z", minutes: 47, pace: { perHour: 60, basisMinutes: 60, samples: 6 } },
    weeklyForecast: null,
    ...over,
  };
}

export function dashboard(over: Partial<Dashboard> = {}): Dashboard {
  return {
    now: NOW.toISOString(),
    simulated: false,
    providers: [provider(), provider({ status: status("codex"), shortTerm: null, weekly: null, shortForecast: null })],
    nextTask: { taskId: 1, name: "Morning briefing", provider: "claude", at: "2026-06-02T07:45:00Z", action: "run" },
    pausedUntil: null,
    onVacation: false,
    todayWork: [],
    nextWork: null,
    timezone: "UTC",
    ...over,
  };
}
