import { describe, expect, it, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { HistoryImport } from "../components/HistoryImport";
import { Advanced } from "../components/ui";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...a: unknown[]) => invoke(...a) }));

describe("HistoryImport", () => {
  it("imports with one click and summarizes the result", async () => {
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "history_import_status") return Promise.resolve(null);
      if (cmd === "import_history")
        return Promise.resolve({
          importedAt: "2026-12-20T09:00:00Z",
          durationMs: 240,
          summary: {
            codexReadings: 414, codexRowsAdded: 105, codexActiveDays: 3, codexTokenDays: 60,
            claudeMessages: 11766, claudeActiveDays: 14, claudeTokenDays: 14,
            earliest: "2026-10-14T03:00:00Z", latest: "2026-12-20T08:00:00Z",
            filesScanned: 24, bytesScanned: 152883195, notes: [],
          },
        });
      return Promise.resolve(null);
    });
    render(<HistoryImport />);
    await userEvent.click(await screen.findByRole("button", { name: "Import history" }));
    await waitFor(() => expect(screen.getByText(/60 days of Codex totals/)).toBeInTheDocument());
    expect(screen.getByText(/14 days of Claude Code activity/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Sync now" })).toBeInTheDocument();
    expect(screen.getByText(/Syncs automatically each new day/)).toBeInTheDocument();
  });

  it("shows errors", async () => {
    invoke.mockImplementation((cmd: string) =>
      cmd === "import_history" ? Promise.reject("Codex is not signed in") : Promise.resolve(null),
    );
    render(<HistoryImport />);
    await userEvent.click(await screen.findByRole("button", { name: "Import history" }));
    await waitFor(() => expect(screen.getByText("Codex is not signed in")).toBeInTheDocument());
  });
});

describe("Advanced", () => {
  it("is collapsed by default", () => {
    render(<Advanced label="More detail"><p>hidden detail</p></Advanced>);
    expect(screen.getByText("More detail").closest("details")).not.toHaveAttribute("open");
  });
});
