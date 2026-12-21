import { describe, expect, it, vi, beforeEach } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import { axe } from "vitest-axe";
import { ProviderUsage, UsageBar } from "../components/usage";
import { CandidateChart } from "../views/schedule/Recommendations";
import { TimelineChart } from "../views/schedule/TimelineView";
import { Heatmap } from "../views/Insights";
import { NOW, dashboard, provider, status, window as win } from "./fixtures";
import type { Recommendation } from "../lib/types";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...a: unknown[]) => invoke(...a) }));

beforeEach(() => invoke.mockReset());

describe("UsageBar", () => {
  it("exposes remaining as an accessible meter", () => {
    render(<UsageBar remaining={58} label="Claude 5-hour remaining" />);
    const m = screen.getByRole("meter", { name: "Claude 5-hour remaining" });
    expect(m).toHaveAttribute("aria-valuenow", "58");
  });

  it("unknown is hatched and never 0 or 100", () => {
    render(<UsageBar remaining={null} label="x" />);
    const m = screen.getByRole("meter");
    expect(m).not.toHaveAttribute("aria-valuenow");
    expect(m).toHaveAttribute("aria-valuetext", "Unknown");
    expect(m.className).toContain("bar-unknown");
  });
});

describe("ProviderUsage", () => {
  it("renders windows, countdown and an estimate label", () => {
    render(<ProviderUsage p={provider()} now={NOW} />);
    expect(screen.getByText("Claude Code")).toBeInTheDocument();
    expect(screen.getByText("58% left")).toBeInTheDocument();
    expect(screen.getByText("resets in 1h 23m")).toBeInTheDocument();
    expect(screen.getAllByText("Estimate")[0]).toBeInTheDocument();
    expect(screen.getByText(/may run out in about 45 min/)).toBeInTheDocument();
  });

  it("window not started shows full allowance", () => {
    const p = provider({ shortTerm: win({ state: "not_started", remainingPercent: 100, currentUsedPercent: 0 }), shortForecast: null });
    render(<ProviderUsage p={p} now={NOW} />);
    expect(screen.getByText("100% left")).toBeInTheDocument();
    expect(screen.getByText(/Not started/)).toBeInTheDocument();
  });

  it("marks stale data", () => {
    const p = provider({ shortTerm: win({ freshness: "stale", observedAt: "2026-06-01T09:00:00Z" }) });
    render(<ProviderUsage p={p} now={NOW} />);
    expect(screen.getByText(/last seen 3h ago/)).toBeInTheDocument();
  });

  it("expired window says reset rather than showing stale numbers", () => {
    const p = provider({ shortTerm: win({ state: "reset", remainingPercent: null, currentUsedPercent: null }), shortForecast: null });
    render(<ProviderUsage p={p} now={NOW} />);
    expect(screen.getByText(/starts with your next request/)).toBeInTheDocument();
    expect(screen.getAllByText("Unknown").length).toBeGreaterThan(0);
  });

  it.each([
    [{ state: "not_installed" } as const, /was not found/],
    [{ state: "not_configured" } as const, /Connect the status line/],
    [{ state: "not_authenticated" } as const, /codex login/],
    [{ state: "error", detail: "app server exited" } as const, /app server exited/],
  ])("empty/error state %o", (connection, text) => {
    render(<ProviderUsage p={provider({ status: status("codex", connection), shortTerm: null, weekly: null, shortForecast: null })} now={NOW} />);
    expect(screen.getByText(text)).toBeInTheDocument();
  });

  it("has no accessibility violations", async () => {
    const { container } = render(<ProviderUsage p={provider()} now={NOW} />);
    const results = await axe(container);
    expect(results.violations).toEqual([]);
  });
});

describe("Popover", () => {
  it("loads the dashboard and shows next task and controls", async () => {
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "get_dashboard") return Promise.resolve(dashboard());
      return Promise.resolve(null);
    });
    const { Popover } = await import("../views/Popover");
    render(<Popover />);
    await waitFor(() => expect(screen.getByText("Morning briefing")).toBeInTheDocument());
    expect(screen.getByRole("button", { name: /Pause until tomorrow/ })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Refresh usage" })).toBeInTheDocument();
  });

  it("shows an error state when the backend fails", async () => {
    invoke.mockImplementation((cmd: string) => (cmd === "get_dashboard" ? Promise.reject(new Error("database locked")) : Promise.resolve(null)));
    const { Popover } = await import("../views/Popover");
    render(<Popover />);
    await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent("database locked"));
  });

  it("labels simulation mode", async () => {
    invoke.mockResolvedValue(dashboard({ simulated: true }));
    const { Popover } = await import("../views/Popover");
    render(<Popover />);
    await waitFor(() => expect(screen.getByText("Simulation mode")).toBeInTheDocument());
  });
});

describe("visualizations", () => {
  const rec: Recommendation = {
    verdict: "change",
    baselineTimeMin: 540,
    recommendedTimeMin: 480,
    baselineLostMinutes: 300,
    recommendedLostMinutes: 60,
    noTaskLostMinutes: 290,
    improvementMinutes: 240,
    improvementRatio: 0.8,
    confidence: "high",
    weeklyBottleneck: false,
    explanation: "Run at 8:00 AM instead.",
    rejected: [],
    candidates: [480, 495, 510, 525, 540].map((t, i) => ({ timeMin: t, expectedLostMinutes: 60 + i * 60, taskBlocked: false })),
    horizonDays: 7,
  };

  it("candidate chart renders as an image with a legend line", () => {
    render(<CandidateChart rec={rec} />);
    expect(screen.getByRole("img", { name: /Expected lost minutes/ })).toBeInTheDocument();
    expect(screen.getByText(/Hollow marker/)).toBeInTheDocument();
  });

  it("timeline renders work, windows and tasks", () => {
    render(
      <TimelineChart
        t={{
          date: "2026-06-01",
          start: "2026-06-01T00:00:00Z",
          end: "2026-06-02T00:00:00Z",
          timezone: "UTC",
          work: [{ start: "2026-06-01T09:00:00Z", end: "2026-06-01T17:00:00Z" }],
          windows: [{ provider: "claude", start: "2026-06-01T08:00:00Z", end: "2026-06-01T13:00:00Z", kind: "observed" }],
          tasks: [{ taskId: 1, name: "Brief", provider: "claude", at: "2026-06-01T09:00:00Z", recommendedAt: "2026-06-01T08:00:00Z" }],
          now: "2026-06-01T12:00:00Z",
        }}
      />,
    );
    const svg = screen.getByRole("img", { name: /Timeline/ });
    expect(svg.querySelectorAll("circle")).toHaveLength(2);
    expect(svg.querySelectorAll("rect").length).toBe(2);
  });

  it("heatmap renders 168 cells", () => {
    const data = Array.from({ length: 7 }, (_, d) => Array.from({ length: 24 }, (_, h) => (d < 5 && h >= 9 && h < 17 ? 6 : 0)));
    render(<Heatmap data={data} />);
    expect(screen.getByRole("img", { name: "Activity heatmap" }).querySelectorAll("rect")).toHaveLength(168);
  });
});
