import { History } from "lucide-react";
import { api } from "../lib/api";
import { useAction, useLive, useNow } from "../lib/hooks";
import { ago, bytes } from "../lib/format";
import type { ImportRecord } from "../lib/types";
import { Advanced, Button, Panel } from "./ui";

function day(ts: string | null): string {
  return ts ? new Date(ts).toLocaleDateString([], { month: "short", day: "numeric", year: "numeric" }) : "—";
}

/** One-click import of usage history from before the app was installed. */
export function HistoryImport({ compact }: { compact?: boolean }) {
  const status = useLive(api.historyImportStatus);
  const act = useAction();
  const last = status.data;
  const run = () =>
    void act.run(async () => {
      const r = await api.importHistory();
      status.setData(r);
    });

  return (
    <Panel className="px-4 py-3">
      <div className="flex items-start gap-3">
        <History size={16} className="mt-0.5 shrink-0 text-ink-3" aria-hidden />
        <div className="min-w-0 flex-1">
          <div className="text-[13px] font-medium">Import past history</div>
          <p className="mt-0.5 text-xs text-ink-2">
            Fills in usage from before you installed the app: Codex's daily totals and recent usage levels, and when you worked in Claude Code.
            Only times, percentages and token counts are kept.
          </p>
          {last && <ImportResult r={last} />}
          {last && <SyncStatus at={last.lastSyncedAt ?? last.importedAt} />}
          {act.error && <p className="mt-1 text-xs text-bad">{act.error}</p>}
          {!compact && (
            <Advanced label="What is read" className="mt-1">
              <ul className="list-disc pl-4 text-xs text-ink-2">
                <li>Codex account usage (official app server): tokens per day.</li>
                <li>Codex session logs (~/.codex/sessions): the usage-limit readings recorded with each response.</li>
                <li>Claude Code transcripts (~/.claude/projects): message times and token counts. Claude Code never saves its usage percentages, so those can't be recovered.</li>
                <li>These files also contain your conversations. Only the fields above are parsed; everything else is skipped and nothing else is stored. Importing again never duplicates data.</li>
              </ul>
            </Advanced>
          )}
        </div>
        <Button size="sm" variant={last ? "secondary" : "primary"} pending={act.pending} onClick={run}>
          {act.pending ? "Importing…" : last ? "Sync now" : "Import history"}
        </Button>
      </div>
    </Panel>
  );
}

function SyncStatus({ at }: { at: string }) {
  const now = useNow(60000);
  return <p className="mt-1 text-xs text-ink-2">Syncs automatically each new day · last synced {ago(at, now)}.</p>;
}

function ImportResult({ r }: { r: ImportRecord }) {
  const s = r.summary;
  const parts = [
    s.codexTokenDays ? `${s.codexTokenDays} days of Codex totals` : null,
    s.codexReadings ? `${s.codexReadings} Codex usage readings` : null,
    s.claudeActiveDays ? `${s.claudeActiveDays} days of Claude Code activity` : null,
  ].filter(Boolean);
  return (
    <div className="mt-2 text-xs">
      <p className="text-ok">
        Imported {parts.length ? parts.join(", ") : "no new history"} ({day(s.earliest)} – {day(s.latest)}).
      </p>
      <Advanced label="Details">
        <ul className="text-ink-2 tnum">
          <li>
            Scanned {s.filesScanned} files ({bytes(s.bytesScanned)}) in {(r.durationMs / 1000).toFixed(1)} s on {new Date(r.importedAt).toLocaleString()}.
          </li>
          <li>{s.codexRowsAdded} new Codex usage intervals; {s.claudeMessages} Claude Code messages; {s.claudeTokenDays} days of Claude token estimates.</li>
          {s.notes.map((n) => (
            <li key={n}>{n}</li>
          ))}
        </ul>
      </Advanced>
    </div>
  );
}
