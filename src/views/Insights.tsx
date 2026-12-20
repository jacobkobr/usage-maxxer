import { useState } from "react";
import { api } from "../lib/api";
import { useLive } from "../lib/hooks";
import { WEEKDAYS_SHORT, minuteLabel, providerName } from "../lib/format";
import type { DailyPoint, HourlyProfile, Insights as InsightsData, ProviderId } from "../lib/types";
import { Button, EmptyState, ErrorState, PageTitle, Panel, SectionHeader, Segmented, Skeleton } from "../components/ui";

// Sequential blue ramp (light→dark on light surfaces; reversed on dark so
// the strongest values stand out from the surface instead of sinking into it).
const SEQ_LIGHT = ["#cce3fd", "#9dc8f7", "#6aabf1", "#338ced", "#2370cd", "#1757ac", "#0e3d7e"];
const seq = () => (document.documentElement.dataset.theme === "dark" ? [...SEQ_LIGHT].reverse() : SEQ_LIGHT);

export function Insights() {
  const [range, setRange] = useState(30);
  const data = useLive(() => api.insights(range), [range]);
  const [table, setTable] = useState(false);
  const i = data.data?.insights;

  return (
    <>
      <PageTitle
        title="Insights"
        description="Consumption reconstructed from changes in provider-reported usage. Values are percentage points of each window."
        actions={
          <>
            <Button size="sm" variant="ghost" aria-pressed={table} onClick={() => setTable(!table)}>
              {table ? "Charts" : "Table view"}
            </Button>
            <Segmented<number>
              label="Range"
              value={range}
              onChange={setRange}
              options={[
                { value: 7, label: "7 days" },
                { value: 30, label: "30 days" },
                { value: 90, label: "90 days" },
              ]}
            />
          </>
        }
      />
      {data.error && <ErrorState message={data.error} onRetry={data.reload} />}
      {!i && !data.error && <Skeleton className="h-64 w-full" />}
      {i && i.daysWithData === 0 && (
        <Panel>
          <EmptyState title="Not enough history yet">
            Insights fill in as usage is observed. Claude Code data arrives while you work in a session; Codex is read every few minutes.
          </EmptyState>
        </Panel>
      )}
      {i && i.daysWithData > 0 && (table ? <InsightsTable i={i} /> : <InsightsCharts i={i} profiles={data.data!.profiles} />)}
    </>
  );
}

function trend(curr: number, prev: number): string {
  if (prev < 1) return "no earlier data";
  const pct = Math.round(((curr - prev) / prev) * 100);
  return `${pct >= 0 ? "+" : ""}${pct}% vs previous period`;
}

function InsightsCharts({ i, profiles }: { i: InsightsData; profiles: [ProviderId, HourlyProfile][] }) {
  const totalInterrupt = i.providers.reduce((a, p) => a + p.interruptionMinutes, 0);
  return (
    <div className="flex flex-col gap-6">
      <div className="grid grid-cols-4 gap-3">
        <Tile label="Estimated interruption" value={`${totalInterrupt} min`} sub={`${i.exhaustions.length} exhaustion${i.exhaustions.length === 1 ? "" : "s"} during work hours`} />
        <Tile
          label="Typical exhaustion time"
          value={i.typicalExhaustionMinute !== null ? minuteLabel(i.typicalExhaustionMinute) : "—"}
          sub={i.typicalExhaustionMinute !== null ? "median across exhaustions" : "no exhaustions in range"}
        />
        <Tile
          label="Before noon"
          value={i.beforeNoonShare !== null ? `${Math.round(i.beforeNoonShare * 100)}%` : "—"}
          sub="typical share of a day's short-term usage"
        />
        <Tile
          label="Forecast accuracy"
          value={i.forecastAccuracy.accuracy !== null ? `${Math.round(i.forecastAccuracy.accuracy * 100)}%` : "—"}
          sub={i.forecastAccuracy.resolved ? `${i.forecastAccuracy.correct} of ${i.forecastAccuracy.resolved} exhaustion forecasts` : "no resolved forecasts yet"}
        />
      </div>

      <section>
        <SectionHeader title="Daily consumption" description="Short-term window points consumed per day." />
        <div className="grid grid-cols-2 gap-3">
          {(["claude", "codex"] as ProviderId[]).map((p) => (
            <Panel key={p} className="p-4">
              <DailyBars provider={p} points={i.daily.filter((d) => d.provider === p)} days={i.rangeDays} />
            </Panel>
          ))}
        </div>
      </section>

      <div className="grid grid-cols-2 gap-3">
        <section>
          <SectionHeader title="Activity by hour" description="Active 5-minute periods, by weekday and hour." />
          <Panel className="p-4">
            <Heatmap data={i.heatmap} />
          </Panel>
        </section>
        <section>
          <SectionHeader title="Typical consumption by hour" description="Learned profile used for forecasts and recommendations (weekday average)." />
          <Panel className="p-4">
            <ProfileChart profiles={profiles} />
          </Panel>
        </section>
      </div>

      <section>
        <SectionHeader title="Provider comparison" />
        <Panel>
          <ProviderTable i={i} />
        </Panel>
      </section>
    </div>
  );
}

function Tile({ label, value, sub }: { label: string; value: string; sub: string }) {
  return (
    <Panel className="px-4 py-3">
      <div className="text-2xs text-ink-2">{label}</div>
      <div className="tnum mt-0.5 text-lg font-semibold tracking-tight">{value}</div>
      <div className="text-2xs text-ink-3">{sub}</div>
    </Panel>
  );
}

export function DailyBars({ provider, points, days }: { provider: ProviderId; points: DailyPoint[]; days: number }) {
  const [hover, setHover] = useState<number | null>(null);
  const end = new Date();
  const series = Array.from({ length: days }, (_, k) => {
    const d = new Date(end.getTime() - (days - 1 - k) * 86400000).toLocaleDateString("en-CA");
    return { date: d, value: points.find((p) => p.date === d)?.shortTerm ?? 0, lost: points.find((p) => p.date === d)?.interruptionMinutes ?? 0 };
  });
  const max = Math.max(50, ...series.map((s) => s.value));
  const W = 400;
  const H = 126;
  const L = 28;
  const B = 16;
  const T = 8;
  const bw = (W - L) / days;
  const color = provider === "claude" ? "var(--claude)" : "var(--codex)";
  const total = series.reduce((a, s) => a + s.value, 0);
  const h = hover !== null ? series[hover] : null;
  return (
    <div>
      <div className="mb-1 flex items-baseline justify-between">
        <span className="flex items-center gap-1.5 text-[13px] font-medium">
          <span aria-hidden className="h-2 w-2 rounded-sm" style={{ background: color }} />
          {providerName(provider)}
        </span>
        <span className="tnum text-xs text-ink-2">{Math.round(total)} pts total</span>
      </div>
      <svg viewBox={`0 0 ${W} ${H}`} className="w-full" role="img" aria-label={`${providerName(provider)} daily consumption`} onMouseLeave={() => setHover(null)}>
        {[0, 0.5, 1].map((f) => (
          <g key={f}>
            <line x1={L} x2={W} y1={T + (H - B - T) * (1 - f) + 2} y2={T + (H - B - T) * (1 - f) + 2} stroke="var(--line)" strokeWidth={0.5} />
            <text x={L - 4} y={T + (H - B - T) * (1 - f) + 5} fontSize={9} textAnchor="end" fill="var(--ink-3)" className="tnum">
              {Math.round(max * f)}
            </text>
          </g>
        ))}
        {series.map((s, k) => {
          const bh = (s.value / max) * (H - B - T);
          return (
            <g key={s.date} onMouseEnter={() => setHover(k)}>
              <rect x={L + k * bw} y={0} width={bw} height={H - B} fill="transparent" />
              {s.value > 0 && (
                <rect x={L + k * bw + 1} y={H - B + 2 - bh} width={Math.max(1, bw - 2)} height={bh} rx={Math.min(2, bw / 4)} fill={color} opacity={hover === null || hover === k ? 1 : 0.55} />
              )}
            </g>
          );
        })}
        <text x={L} y={H - 3} fontSize={9} fill="var(--ink-3)">
          {series[0]?.date.slice(5)}
        </text>
        <text x={W} y={H - 3} fontSize={9} fill="var(--ink-3)" textAnchor="end">
          {series[series.length - 1]?.date.slice(5)}
        </text>
      </svg>
      <div className="h-4 text-2xs text-ink-2" aria-live="polite">
        {h ? `${h.date}: ${Math.round(h.value)} pts${h.lost ? ` · ${h.lost} min interrupted` : ""}` : points.length === 0 ? "No data in this range." : ""}
      </div>
    </div>
  );
}

export function Heatmap({ data }: { data: number[][] }) {
  const [hover, setHover] = useState<string | null>(null);
  const max = Math.max(1, ...data.flat());
  const SEQ = seq();
  const cell = 14;
  const L = 30;
  return (
    <div>
      <svg viewBox={`0 0 ${L + 24 * cell} ${7 * cell + 16}`} className="w-full" role="img" aria-label="Activity heatmap" onMouseLeave={() => setHover(null)}>
        {data.map((row, d) =>
          row.map((v, h) => {
            const idx = v === 0 ? -1 : Math.min(SEQ.length - 1, Math.floor((v / max) * SEQ.length));
            return (
              <rect
                key={`${d}-${h}`}
                x={L + h * cell + 1}
                y={d * cell + 1}
                width={cell - 2}
                height={cell - 2}
                rx={2}
                fill={idx < 0 ? "var(--hover)" : SEQ[idx]}
                onMouseEnter={() => setHover(`${WEEKDAYS_SHORT[d]} ${minuteLabel(h * 60)}: ${v} active periods`)}
              />
            );
          }),
        )}
        {WEEKDAYS_SHORT.map((w, d) => (
          <text key={w} x={0} y={d * cell + 11} fontSize={9} fill="var(--ink-3)">
            {w}
          </text>
        ))}
        {[0, 6, 12, 18].map((h) => (
          <text key={h} x={L + h * cell} y={7 * cell + 12} fontSize={9} fill="var(--ink-3)">
            {minuteLabel(h * 60)}
          </text>
        ))}
      </svg>
      <div className="h-4 text-2xs text-ink-2" aria-live="polite">
        {hover ?? "Stronger color means more active periods."}
      </div>
    </div>
  );
}

export function ProfileChart({ profiles }: { profiles: [ProviderId, HourlyProfile][] }) {
  const W = 400;
  const H = 130;
  const L = 28;
  const B = 16;
  const lines = profiles.map(([p, prof]) => {
    const avg = Array.from({ length: 24 }, (_, h) => prof.rate.slice(0, 5).reduce((a, r) => a + (r[h] ?? 0), 0) / 5);
    return { p, avg, prof };
  });
  const max = Math.max(10, ...lines.flatMap((l) => l.avg));
  const x = (h: number) => L + (h / 23) * (W - L - 8);
  const y = (v: number) => 8 + (1 - v / max) * (H - B - 8);
  return (
    <div>
      <svg viewBox={`0 0 ${W} ${H}`} className="w-full" role="img" aria-label="Typical consumption by hour of day">
        {[0, 0.5, 1].map((f) => (
          <g key={f}>
            <line x1={L} x2={W - 8} y1={y(max * f)} y2={y(max * f)} stroke="var(--line)" strokeWidth={0.5} />
            <text x={L - 4} y={y(max * f) + 3} fontSize={9} textAnchor="end" fill="var(--ink-3)" className="tnum">
              {Math.round(max * f)}
            </text>
          </g>
        ))}
        {lines.map(({ p, avg }) => {
          const color = p === "claude" ? "var(--claude)" : "var(--codex)";
          const d = avg.map((v, h) => `${h ? "L" : "M"}${x(h).toFixed(1)},${y(v).toFixed(1)}`).join(" ");
          return <path key={p} d={d} fill="none" stroke={color} strokeWidth={2} strokeLinejoin="round" />;
        })}
        {[0, 6, 12, 18].map((h) => (
          <text key={h} x={x(h)} y={H - 3} fontSize={9} fill="var(--ink-3)">
            {minuteLabel(h * 60)}
          </text>
        ))}
      </svg>
      <ul className="mt-1 flex gap-4 text-2xs text-ink-2">
        {lines.map(({ p, prof }) => (
          <li key={p} className="flex items-center gap-1.5">
            <span aria-hidden className="h-[2px] w-3" style={{ background: p === "claude" ? "var(--claude)" : "var(--codex)" }} />
            {providerName(p)}: {prof.coldStart ? "default assumption" : `${prof.daysObserved} days observed`}
          </li>
        ))}
      </ul>
    </div>
  );
}

function ProviderTable({ i }: { i: InsightsData }) {
  return (
    <table className="w-full text-[13px]">
      <thead>
        <tr className="text-left text-xs text-ink-2">
          <th className="px-4 py-2 font-medium">Provider</th>
          <th className="py-2 font-medium">Short-term pts</th>
          <th className="py-2 font-medium">Weekly pts</th>
          <th className="py-2 font-medium">Exhaustions</th>
          <th className="py-2 font-medium">Interrupted</th>
          <th className="px-4 py-2 font-medium">Trend</th>
        </tr>
      </thead>
      <tbody className="tnum">
        {i.providers.map((p) => (
          <tr key={p.provider} className="border-t border-line">
            <td className="px-4 py-2">{providerName(p.provider)}</td>
            <td className="py-2">{Math.round(p.shortTerm)}</td>
            <td className="py-2">{Math.round(p.weekly)}</td>
            <td className="py-2">{p.exhaustions}</td>
            <td className="py-2">{p.interruptionMinutes} min</td>
            <td className="px-4 py-2 text-ink-2">{trend(p.shortTerm, p.previousShortTerm)}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

function InsightsTable({ i }: { i: InsightsData }) {
  const rows = [...i.daily].sort((a, b) => (a.date < b.date ? 1 : -1));
  return (
    <div className="flex flex-col gap-6">
      <Panel>
        <ProviderTable i={i} />
      </Panel>
      <Panel>
        <table className="w-full text-[13px]">
          <thead>
            <tr className="text-left text-xs text-ink-2">
              <th className="px-4 py-2 font-medium">Date</th>
              <th className="py-2 font-medium">Provider</th>
              <th className="py-2 font-medium">Short-term pts</th>
              <th className="py-2 font-medium">Weekly pts</th>
              <th className="px-4 py-2 font-medium">Interrupted</th>
            </tr>
          </thead>
          <tbody className="tnum">
            {rows.map((d) => (
              <tr key={`${d.date}-${d.provider}`} className="border-t border-line">
                <td className="px-4 py-1.5">{d.date}</td>
                <td className="py-1.5">{providerName(d.provider)}</td>
                <td className="py-1.5">{d.shortTerm.toFixed(1)}</td>
                <td className="py-1.5">{d.weekly.toFixed(1)}</td>
                <td className="px-4 py-1.5">{d.interruptionMinutes} min</td>
              </tr>
            ))}
          </tbody>
        </table>
      </Panel>
    </div>
  );
}
