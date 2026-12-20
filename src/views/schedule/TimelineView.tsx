import { useState } from "react";
import { ChevronLeft, ChevronRight } from "lucide-react";
import { api } from "../../lib/api";
import { useLive } from "../../lib/hooks";
import { providerName, timeLabel } from "../../lib/format";
import type { Timeline } from "../../lib/types";
import { Button, ErrorState, IconButton, Panel, SectionHeader, Skeleton } from "../../components/ui";

function shiftDate(d: string, days: number): string {
  const dt = new Date(`${d}T12:00:00Z`);
  dt.setUTCDate(dt.getUTCDate() + days);
  return dt.toISOString().slice(0, 10);
}

const ROWS = ["Work hours", "Claude Code windows", "Codex windows", "Tasks"] as const;

export function TimelineView() {
  const [date, setDate] = useState<string | null>(null);
  const tl = useLive(() => api.timeline(date), [date]);
  const [table, setTable] = useState(false);

  if (tl.error) return <ErrorState message={tl.error} onRetry={tl.reload} />;
  const t = tl.data;
  return (
    <section>
      <SectionHeader
        title="Daily timeline"
        description="How working hours, usage windows (start → reset) and scheduled tasks overlap. Hollow markers show recommended task times."
        actions={
          <>
            <IconButton label="Previous day" onClick={() => t && setDate(shiftDate(t.date, -1))}>
              <ChevronLeft size={14} />
            </IconButton>
            <span className="tnum w-24 text-center text-xs">{t?.date ?? ""}</span>
            <IconButton label="Next day" onClick={() => t && setDate(shiftDate(t.date, 1))}>
              <ChevronRight size={14} />
            </IconButton>
            <Button size="sm" variant="ghost" onClick={() => setDate(null)}>
              Today
            </Button>
            <Button size="sm" variant="ghost" aria-pressed={table} onClick={() => setTable(!table)}>
              {table ? "Chart" : "Table"}
            </Button>
          </>
        }
      />
      <Panel className="p-4">
        {!t ? <Skeleton className="h-40 w-full" /> : table ? <TimelineTable t={t} /> : <TimelineChart t={t} />}
      </Panel>
    </section>
  );
}

export function TimelineChart({ t }: { t: Timeline }) {
  const [hover, setHover] = useState<string | null>(null);
  const start = new Date(t.start).getTime();
  const end = new Date(t.end).getTime();
  const W = 800;
  const LABEL = 132;
  const ROW_H = 30;
  const plotW = W - LABEL - 8;
  const x = (ts: string | number) => LABEL + ((Math.min(Math.max(new Date(ts).getTime(), start), end) - start) / (end - start)) * plotW;
  const H = ROWS.length * ROW_H + 24;
  const hours = Math.round((end - start) / 3600000);
  const nowX = new Date(t.now).getTime() >= start && new Date(t.now).getTime() <= end ? x(t.now) : null;
  const rowY = (i: number) => i * ROW_H + 6;
  const color = (p: string) => (p === "claude" ? "var(--claude)" : "var(--codex)");

  return (
    <div className="relative">
      <svg viewBox={`0 0 ${W} ${H}`} className="w-full" role="img" aria-label={`Timeline for ${t.date}`}>
        {ROWS.map((r, i) => (
          <text key={r} x={0} y={rowY(i) + 14} fontSize={11} fill="var(--ink-2)">
            {r}
          </text>
        ))}
        {Array.from({ length: hours + 1 }, (_, h) => {
          const hx = LABEL + (h / hours) * plotW;
          return (
            <g key={h}>
              <line x1={hx} x2={hx} y1={0} y2={ROWS.length * ROW_H} stroke="var(--line)" strokeWidth={h % 6 === 0 ? 1 : 0.5} />
              {h % 3 === 0 && h < hours && (
                <text x={hx + 2} y={H - 6} fontSize={10} fill="var(--ink-3)" className="tnum">
                  {timeLabel(new Date(start + h * 3600000).toISOString(), t.timezone)}
                </text>
              )}
            </g>
          );
        })}
        {t.work.map((w) => (
          <rect
            key={w.start}
            x={x(w.start)}
            y={rowY(0) + 4}
            width={Math.max(2, x(w.end) - x(w.start))}
            height={12}
            rx={3}
            fill="var(--ink-3)"
            opacity={0.35}
            onMouseEnter={() => setHover(`Work ${timeLabel(w.start, t.timezone)} – ${timeLabel(w.end, t.timezone)}`)}
            onMouseLeave={() => setHover(null)}
          />
        ))}
        {t.windows.map((w, i) => {
          const row = w.provider === "claude" ? 1 : 2;
          return (
            <rect
              key={`${w.provider}-${i}`}
              x={x(w.start) + 1}
              y={rowY(row) + 4}
              width={Math.max(2, x(w.end) - x(w.start) - 2)}
              height={12}
              rx={3}
              fill={color(w.provider)}
              opacity={0.8}
              onMouseEnter={() =>
                setHover(`${providerName(w.provider)} window ${timeLabel(w.start, t.timezone)} → resets ${timeLabel(w.end, t.timezone)}`)
              }
              onMouseLeave={() => setHover(null)}
            />
          );
        })}
        {t.tasks.map((task) => (
          <g key={`${task.taskId}-${task.at}`}>
            <circle
              cx={x(task.at)}
              cy={rowY(3) + 10}
              r={5}
              fill={color(task.provider)}
              stroke="var(--surface)"
              strokeWidth={2}
              onMouseEnter={() => setHover(`${task.name} at ${timeLabel(task.at, t.timezone)}`)}
              onMouseLeave={() => setHover(null)}
            />
            {task.recommendedAt && (
              <circle
                cx={x(task.recommendedAt)}
                cy={rowY(3) + 10}
                r={5}
                fill="none"
                stroke={color(task.provider)}
                strokeWidth={2}
                strokeDasharray="2 2"
                onMouseEnter={() => setHover(`Recommended: ${task.name} at ${timeLabel(task.recommendedAt, t.timezone)}`)}
                onMouseLeave={() => setHover(null)}
              />
            )}
          </g>
        ))}
        {nowX !== null && <line x1={nowX} x2={nowX} y1={0} y2={ROWS.length * ROW_H} stroke="var(--bad)" strokeWidth={1.5} />}
      </svg>
      <div className="mt-1 h-4 text-xs text-ink-2" aria-live="polite">
        {hover ?? (t.windows.length === 0 ? "No usage windows observed on this day." : "")}
      </div>
    </div>
  );
}

function TimelineTable({ t }: { t: Timeline }) {
  const rows: [string, string, string][] = [
    ...t.work.map((w) => ["Work hours", timeLabel(w.start, t.timezone), timeLabel(w.end, t.timezone)] as [string, string, string]),
    ...t.windows.map((w) => [`${providerName(w.provider)} window`, timeLabel(w.start, t.timezone), `resets ${timeLabel(w.end, t.timezone)}`] as [string, string, string]),
    ...t.tasks.map((k) => [k.name, timeLabel(k.at, t.timezone), k.recommendedAt ? `recommended ${timeLabel(k.recommendedAt, t.timezone)}` : ""] as [string, string, string]),
  ];
  return (
    <table className="w-full text-[13px]">
      <thead>
        <tr className="text-left text-xs text-ink-2">
          <th className="pb-1 font-medium">Item</th>
          <th className="pb-1 font-medium">Start</th>
          <th className="pb-1 font-medium">End / note</th>
        </tr>
      </thead>
      <tbody className="tnum">
        {rows.map((r, i) => (
          <tr key={i} className="border-t border-line">
            <td className="py-1">{r[0]}</td>
            <td className="py-1">{r[1]}</td>
            <td className="py-1 text-ink-2">{r[2]}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}
