import { ArrowRight } from "lucide-react";
import { api } from "../lib/api";
import { useAction, useLive, useNow } from "../lib/hooks";
import { minuteLabel, providerName, relativeDayTime, timeLabel } from "../lib/format";
import type { TaskRecommendation } from "../lib/types";
import { ProviderUsage } from "../components/usage";
import { Badge, Button, EmptyState, ErrorState, PageTitle, Panel, SectionHeader, Skeleton } from "../components/ui";
import type { Section } from "./MainWindow";
import { HistoryImport } from "../components/HistoryImport";

export function Overview({ onNavigate }: { onNavigate: (s: Section) => void }) {
  const dash = useLive(api.dashboard);
  const tasks = useLive(api.tasks);
  const recs = useLive(api.recommendations);
  const now = useNow(1000, dash.data?.simulated ? dash.data.now : null);
  const imported = useLive(api.historyImportStatus);

  if (dash.error) return <ErrorState message={dash.error} onRetry={dash.reload} />;
  const d = dash.data;

  const upcoming = (tasks.data ?? [])
    .filter((t) => t.nextAt)
    .sort((a, b) => (a.nextAt! < b.nextAt! ? -1 : 1))
    .slice(0, 4);
  const actionable = (recs.data ?? []).filter(
    (r) => r.recommendation && (r.recommendation.verdict === "change" || r.recommendation.verdict === "suggestion"),
  );

  return (
    <>
      <PageTitle
        title="Overview"
        description={d ? `Times shown in ${d.timezone}.` : undefined}
        actions={
          <Button size="sm" onClick={() => void api.refresh()}>
            Refresh
          </Button>
        }
      />
      <div className="grid grid-cols-2 gap-3">
        {d
          ? d.providers.map((p) => (
              <Panel key={p.status.provider} className="p-4">
                <ProviderUsage p={p} now={now} tz={d.timezone} />
              </Panel>
            ))
          : [0, 1].map((i) => (
              <Panel key={i} className="flex flex-col gap-2 p-4">
                <Skeleton className="h-3 w-28" />
                <Skeleton className="h-1.5 w-full" />
                <Skeleton className="h-1.5 w-full" />
              </Panel>
            ))}
      </div>

      {d && !d.simulated && !imported.loading && !imported.data && (
        <div className="mt-3">
          <HistoryImport compact />
        </div>
      )}

      <div className="mt-6 grid grid-cols-2 gap-3">
        <div>
          <SectionHeader title="Today" description="Your expected working hours." />
          <Panel className="p-4">
            {!d ? (
              <Skeleton className="h-4 w-40" />
            ) : d.onVacation ? (
              <p className="text-xs text-ink-2">On vacation today. Scheduled tasks that need work hours are not recommended.</p>
            ) : d.todayWork.length === 0 ? (
              <p className="text-xs text-ink-2">
                No work scheduled today.
                {d.nextWork && <> Next: {relativeDayTime(d.nextWork.start, now, d.timezone)}.</>}
              </p>
            ) : (
              <ul className="flex flex-col gap-1 text-[13px]">
                {d.todayWork.map((w) => (
                  <li key={w.start} className="tnum">
                    {timeLabel(w.start, d.timezone)} – {timeLabel(w.end, d.timezone)}
                  </li>
                ))}
              </ul>
            )}
            {d?.pausedUntil && new Date(d.pausedUntil) > now && (
              <p className="mt-2 text-xs text-warn">Scheduled tasks are paused until {relativeDayTime(d.pausedUntil, now, d.timezone)}.</p>
            )}
          </Panel>
        </div>
        <div>
          <SectionHeader
            title="Upcoming tasks"
            actions={
              <Button size="sm" variant="ghost" onClick={() => onNavigate("schedule")}>
                Manage <ArrowRight size={12} />
              </Button>
            }
          />
          <Panel>
            {upcoming.length === 0 ? (
              <EmptyState title="No recurring tasks">
                Add a read-only task (like a morning briefing) and the app can time it so your allowance resets during working hours.
              </EmptyState>
            ) : (
              <ul className="divide-y divide-line">
                {upcoming.map((t) => (
                  <li key={t.task.id} className="flex items-center gap-2 px-4 py-2 text-[13px]">
                    <span className="min-w-0 flex-1 truncate">{t.task.name}</span>
                    <span className="text-xs text-ink-3">{providerName(t.task.provider)}</span>
                    <span className="tnum text-xs text-ink-2">{relativeDayTime(t.nextAt, now, d?.timezone)}</span>
                  </li>
                ))}
              </ul>
            )}
          </Panel>
        </div>
      </div>

      <div className="mt-6">
        <SectionHeader title="Recommendations" description="Based on your working hours, observed usage windows and history." />
        <Panel>
          {recs.error && <div className="p-3"><ErrorState message={recs.error} /></div>}
          {!recs.data && !recs.error && <div className="p-4"><Skeleton className="h-4 w-64" /></div>}
          {recs.data && actionable.length === 0 && (
            <EmptyState title="Nothing to change">
              {recs.data.length === 0
                ? "Recommendations appear once you have at least one recurring task."
                : "Your current task times are already the best available, or the expected improvement is too small to be worth a change."}
            </EmptyState>
          )}
          <ul className="divide-y divide-line">
            {actionable.map((r) => (
              <RecommendationRow key={r.taskId} r={r} />
            ))}
          </ul>
        </Panel>
      </div>
    </>
  );
}

export function RecommendationRow({ r }: { r: TaskRecommendation }) {
  const rec = r.recommendation!;
  const action = useAction();
  return (
    <li className="flex items-start gap-4 px-4 py-3">
      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-2 text-[13px]">
          <span className="font-medium">{r.taskName}</span>
          <span className="tnum text-ink-2">
            {minuteLabel(rec.baselineTimeMin)} → {minuteLabel(rec.recommendedTimeMin)}
          </span>
          {rec.verdict === "suggestion" ? <Badge>Starting point</Badge> : <Badge tone="accent">{rec.confidence} confidence</Badge>}
        </div>
        <p className="mt-1 text-xs text-ink-2">{rec.explanation}</p>
        {action.error && <p className="mt-1 text-xs text-bad">{action.error}</p>}
      </div>
      <Button size="sm" variant="primary" pending={action.pending} onClick={() => void action.run(() => api.applyRecommendation(r.taskId, rec.recommendedTimeMin))}>
        Apply
      </Button>
    </li>
  );
}
