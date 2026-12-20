import { useState } from "react";
import { api } from "../../lib/api";
import { useAction, useLive } from "../../lib/hooks";
import { minuteLabel, providerName } from "../../lib/format";
import type { AppSettings, Recommendation, TaskRecommendation } from "../../lib/types";
import { Advanced, Badge, Button, EmptyState, ErrorState, Field, Panel, SectionHeader, Skeleton, inputClass } from "../../components/ui";

export function Recommendations() {
  const recs = useLive(api.recommendations);
  if (recs.error) return <ErrorState message={recs.error} onRetry={recs.reload} />;
  return (
    <div className="flex flex-col gap-6">
      <section>
        <SectionHeader
          title="Current vs recommended"
          description="Each approved task is simulated at every 15-minute time in its range against your working hours and expected consumption. The goal is fewer working minutes lost to an exhausted allowance."
        />
        {!recs.data && <Skeleton className="h-32 w-full" />}
        {recs.data?.length === 0 && (
          <Panel>
            <EmptyState title="No tasks to optimize">Create a recurring task under Tasks to get recommendations.</EmptyState>
          </Panel>
        )}
        <div className="flex flex-col gap-3">
          {recs.data?.map((r) => <RecommendationCard key={r.taskId} r={r} />)}
        </div>
      </section>
      <PlannerSettingsPanel />
    </div>
  );
}

function RecommendationCard({ r }: { r: TaskRecommendation }) {
  const act = useAction();
  const rec = r.recommendation;
  return (
    <Panel className="p-4">
      <div className="flex items-center gap-2">
        <span className="text-[13px] font-medium">{r.taskName}</span>
        <span className="text-xs text-ink-3">{providerName(r.provider)}</span>
        {rec && <VerdictBadge rec={rec} />}
        <span className="ml-auto text-2xs text-ink-3">
          {r.coldStart ? "Default assumptions (not enough history yet)" : `Learned from ${r.profileDays} days of history`}
        </span>
      </div>
      {!rec ? (
        <p className="mt-2 text-xs text-ink-2">{r.unavailableReason}</p>
      ) : (
        <>
          <p className="mt-2 text-xs text-ink-2">{rec.explanation}</p>
          <div className="mt-3 grid grid-cols-2 gap-3 text-[13px]">
            <Stat label={`Current (${minuteLabel(rec.baselineTimeMin)})`} value={`${Math.round(rec.baselineLostMinutes)} min`} />
            <Stat label={`Recommended (${minuteLabel(rec.recommendedTimeMin)})`} value={`${Math.round(rec.recommendedLostMinutes)} min`} />
          </div>
          <p className="mt-1 text-2xs text-ink-3">Expected working minutes lost over the next {rec.horizonDays} days (estimate).</p>
          <Advanced label="How this was calculated" className="mt-1">
            <p className="text-xs text-ink-2">
              Without this task: about {Math.round(rec.noTaskLostMinutes)} min. Confidence: {rec.confidence}.
            </p>
            <CandidateChart rec={rec} />
            {rec.rejected.length > 0 && (
              <>
                <p className="mt-1 text-xs font-medium text-ink-2">Why other options were rejected</p>
                <ul className="mt-1 list-disc pl-5 text-xs text-ink-2">
                  {rec.rejected.slice(0, 8).map((x, i) => (
                    <li key={i}>{x.reason}</li>
                  ))}
                </ul>
              </>
            )}
          </Advanced>
          {(rec.verdict === "change" || rec.verdict === "suggestion") && (
            <div className="mt-3 flex items-center gap-2">
              <Button size="sm" variant="primary" pending={act.pending} onClick={() => void act.run(() => api.applyRecommendation(r.taskId, rec.recommendedTimeMin))}>
                Move to {minuteLabel(rec.recommendedTimeMin)}
              </Button>
              {act.error && <span className="text-xs text-bad">{act.error}</span>}
            </div>
          )}
        </>
      )}
    </Panel>
  );
}

function VerdictBadge({ rec }: { rec: Recommendation }) {
  if (rec.verdict === "change") return <Badge tone="accent">Recommended change · {rec.confidence} confidence</Badge>;
  if (rec.verdict === "suggestion") return <Badge>Starting point · low confidence</Badge>;
  if (rec.weeklyBottleneck) return <Badge tone="warn">Weekly limit is the bottleneck</Badge>;
  return <Badge tone="ok">Keep current time</Badge>;
}

function Stat({ label, value }: { label: string; value: string }) {
  return (
    <div className="rounded-md border border-line bg-raised px-3 py-2">
      <div className="text-2xs text-ink-2">{label}</div>
      <div className="tnum text-sm font-medium">{value}</div>
    </div>
  );
}

/** Expected lost minutes per candidate time (single series, so no legend). */
export function CandidateChart({ rec }: { rec: Recommendation }) {
  const [hover, setHover] = useState<number | null>(null);
  const c = rec.candidates;
  if (c.length < 2) return null;
  const W = 640;
  const H = 120;
  const L = 36;
  const B = 18;
  const max = Math.max(5, ...c.map((x) => x.expectedLostMinutes));
  const xs = (i: number) => L + (i / (c.length - 1)) * (W - L - 8);
  const ys = (v: number) => 6 + (1 - v / max) * (H - B - 6);
  const path = c.map((p, i) => `${i ? "L" : "M"}${xs(i).toFixed(1)},${ys(p.expectedLostMinutes).toFixed(1)}`).join(" ");
  const hi = hover !== null ? c[hover] : null;
  return (
    <div className="mt-3">
      <svg
        viewBox={`0 0 ${W} ${H}`}
        className="w-full"
        role="img"
        aria-label="Expected lost minutes by task time"
        onMouseLeave={() => setHover(null)}
        onMouseMove={(e) => {
          const rect = (e.currentTarget as SVGSVGElement).getBoundingClientRect();
          const px = ((e.clientX - rect.left) / rect.width) * W;
          const i = Math.round(((px - L) / (W - L - 8)) * (c.length - 1));
          setHover(Math.max(0, Math.min(c.length - 1, i)));
        }}
      >
        {[0, 0.5, 1].map((f) => (
          <g key={f}>
            <line x1={L} x2={W - 8} y1={ys(max * f)} y2={ys(max * f)} stroke="var(--line)" strokeWidth={0.5} />
            <text x={L - 4} y={ys(max * f) + 3} fontSize={9} textAnchor="end" fill="var(--ink-3)" className="tnum">
              {Math.round(max * f)}
            </text>
          </g>
        ))}
        <path d={path} fill="none" stroke="var(--accent)" strokeWidth={2} strokeLinejoin="round" />
        {c.map((p, i) => {
          const isBase = p.timeMin === rec.baselineTimeMin;
          const isRec = p.timeMin === rec.recommendedTimeMin && rec.verdict !== "keep";
          if (!isBase && !isRec && !p.taskBlocked) return null;
          return (
            <circle
              key={p.timeMin}
              cx={xs(i)}
              cy={ys(p.expectedLostMinutes)}
              r={4}
              fill={isRec ? "var(--accent)" : p.taskBlocked ? "var(--bad)" : "var(--surface)"}
              stroke={isRec ? "var(--surface)" : p.taskBlocked ? "var(--surface)" : "var(--ink-2)"}
              strokeWidth={2}
            />
          );
        })}
        {c.map((p, i) =>
          i % Math.max(1, Math.ceil(c.length / 6)) === 0 ? (
            <text key={p.timeMin} x={xs(i)} y={H - 4} fontSize={9} textAnchor="middle" fill="var(--ink-3)" className="tnum">
              {minuteLabel(p.timeMin)}
            </text>
          ) : null,
        )}
        {hi && hover !== null && <line x1={xs(hover)} x2={xs(hover)} y1={4} y2={H - B} stroke="var(--ink-3)" strokeWidth={1} strokeDasharray="2 2" />}
      </svg>
      <div className="h-4 text-2xs text-ink-2" aria-live="polite">
        {hi
          ? `${minuteLabel(hi.timeMin)}: about ${Math.round(hi.expectedLostMinutes)} min expected lost${hi.taskBlocked ? " · task likely blocked" : ""}${hi.timeMin === rec.baselineTimeMin ? " · current" : ""}`
          : "Hollow marker: current time. Filled: recommended. Red: the task itself would likely be blocked."}
      </div>
    </div>
  );
}

function PlannerSettingsPanel() {
  const settings = useLive(api.settings);
  const act = useAction();
  const s = settings.data;
  if (!s) return null;
  const update = (patch: Partial<AppSettings["planner"]>) => void act.run(() => api.saveSettings({ ...s, planner: { ...s.planner, ...patch } }));
  return (
    <Advanced label="Optimization settings">
    <section className="mt-1">
      <SectionHeader title="Optimization settings" description="Recommendations below these thresholds are not shown as changes." />
      <Panel className="grid grid-cols-4 gap-4 p-4">
        <Field label="Minimum improvement (min / horizon)" htmlFor="p-min">
          <input id="p-min" type="number" min={0} className={inputClass} value={s.planner.minImprovementMinutes} onChange={(e) => update({ minImprovementMinutes: Number(e.target.value) })} />
        </Field>
        <Field label="Minimum relative improvement (%)" htmlFor="p-ratio">
          <input id="p-ratio" type="number" min={0} max={100} className={inputClass} value={Math.round(s.planner.minImprovementRatio * 100)} onChange={(e) => update({ minImprovementRatio: Number(e.target.value) / 100 })} />
        </Field>
        <Field label="Required confidence" htmlFor="p-conf">
          <select id="p-conf" className={inputClass} value={s.planner.minConfidence} onChange={(e) => update({ minConfidence: e.target.value as AppSettings["planner"]["minConfidence"] })}>
            <option value="low">Low</option>
            <option value="medium">Medium</option>
            <option value="high">High</option>
          </select>
        </Field>
        <Field label="Adaptive max shift per day (min)" htmlFor="p-shift">
          <input id="p-shift" type="number" min={5} max={240} className={inputClass} value={s.planner.adaptiveMaxShift} onChange={(e) => update({ adaptiveMaxShift: Number(e.target.value) })} />
        </Field>
        {act.error && <p className="col-span-4 text-xs text-bad">{act.error}</p>}
      </Panel>
    </section>
    </Advanced>
  );
}
