import { describe, expect, it } from "vitest";
import {
  ago,
  connectionLabel,
  countdown,
  formatApprox,
  formatDuration,
  formatPercent,
  inputToMinute,
  minuteToInput,
  remainingTone,
  shortForecastText,
  windowLabel,
} from "../lib/format";
import { parseThresholds } from "../views/Settings";
import { validateSchedule } from "../views/schedule/WorkHours";
import { newTask, validateTask } from "../views/schedule/Tasks";

describe("durations", () => {
  it("formats exact countdowns with tabular-friendly padding", () => {
    expect(formatDuration(83 * 60000)).toBe("1h 23m");
    expect(formatDuration(5 * 60000)).toBe("5m");
    expect(formatDuration(30000)).toBe("<1m");
    expect(formatDuration(-1)).toBe("0m");
    expect(formatDuration((2 * 1440 + 4 * 60) * 60000)).toBe("2d 4h");
  });

  it("rounds estimates to avoid false precision", () => {
    expect(formatApprox(47)).toBe("45 min");
    expect(formatApprox(8)).toBe("a few minutes");
    expect(formatApprox(97)).toBe("1h 30m");
    expect(formatApprox(400)).toBe("7 hours");
  });

  it("computes countdowns locally from timestamps", () => {
    const now = new Date("2026-06-01T12:00:00Z");
    expect(countdown("2026-06-01T13:23:00Z", now)).toBe("1h 23m");
    expect(countdown(null, now)).toBeNull();
  });

  it("relative ages", () => {
    const now = new Date("2026-06-01T12:00:00Z");
    expect(ago("2026-06-01T11:59:50Z", now)).toBe("just now");
    expect(ago("2026-06-01T11:30:00Z", now)).toBe("30m ago");
    expect(ago(null, now)).toBe("never");
  });
});

describe("percentages and labels", () => {
  it("never renders unknown as a number", () => {
    expect(formatPercent(null)).toBe("—");
    expect(formatPercent(Number.NaN)).toBe("—");
    expect(formatPercent(104)).toBe("100%");
  });

  it("tone thresholds", () => {
    expect(remainingTone(null)).toBe("muted");
    expect(remainingTone(10)).toBe("bad");
    expect(remainingTone(30)).toBe("warn");
    expect(remainingTone(80)).toBe("ok");
  });

  it("window labels come from duration, not provider", () => {
    expect(windowLabel({ kind: "short_term", durationMinutes: 300 })).toBe("5-hour");
    expect(windowLabel({ kind: "weekly", durationMinutes: 10080 })).toBe("Weekly");
    expect(windowLabel({ kind: "short_term", durationMinutes: null })).toBe("Short-term");
  });

  it("connection labels", () => {
    expect(connectionLabel({ state: "not_authenticated" })).toBe("Not signed in");
    expect(connectionLabel({ state: "error", detail: "x" })).toBe("Error");
  });

  it("forecast text distinguishes states and hides insufficient data", () => {
    expect(shortForecastText({ kind: "insufficient_data", reason: "x" })).toBeNull();
    expect(shortForecastText({ kind: "runs_out", at: "", minutes: 48, pace: { perHour: 1, basisMinutes: 1, samples: 2 } })).toContain("about 50 min");
  });
});

describe("inputs and validation", () => {
  it("time inputs round-trip", () => {
    expect(minuteToInput(9 * 60 + 5)).toBe("09:05");
    expect(inputToMinute("09:05")).toBe(545);
    expect(inputToMinute("24:00")).toBeNull();
    expect(inputToMinute("nope")).toBeNull();
  });

  it("threshold parsing", () => {
    expect(parseThresholds("95, 80, 80")).toEqual([80, 95]);
    expect(parseThresholds("0")).toBeNull();
    expect(parseThresholds("abc")).toBeNull();
  });

  it("schedule validation rejects zero-length sessions and accepts overnight", () => {
    const days = Array.from({ length: 7 }, () => ({ enabled: true, sessions: [{ startMin: 22 * 60, endMin: 2 * 60 }] }));
    expect(validateSchedule({ timezone: null, days })).toBeNull();
    days[2]!.sessions.push({ startMin: 600, endMin: 600 });
    expect(validateSchedule({ timezone: null, days })).toMatch(/Wednesday/);
  });

  it("task validation", () => {
    const t = newTask();
    expect(validateTask(t)).toMatch(/prompt/);
    expect(validateTask({ ...t, prompt: "x", workingDir: "C:/repo" })).toBeNull();
    expect(validateTask({ ...t, mode: "assisted", bounds: [5 * 60, 9 * 60], prompt: "x", workingDir: "C:/repo", timeMin: 4 * 60 })).toMatch(/range/);
    expect(validateTask({ ...t, prompt: "x", workingDir: "C:/repo", timeMin: 4 * 60 })).toBeNull();
    expect(validateTask({ ...t, action: "remind" })).toBeNull();
    expect(validateTask({ ...t, action: "remind", weekdays: Array(7).fill(false) })).toMatch(/day/);
  });
});
