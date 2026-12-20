import { useState } from "react";
import { FileText, FolderOpen, Play, Plus } from "lucide-react";
import { open as openDialog, confirm } from "@tauri-apps/plugin-dialog";
import { api } from "../../lib/api";
import { useAction, useLive, useNow } from "../../lib/hooks";
import { WEEKDAYS_SHORT, ago, minuteLabel, providerName, relativeDayTime } from "../../lib/format";
import type { RunStatus, SchedulingMode, TaskDef, TaskRun, TaskView } from "../../lib/types";
import { Advanced, Badge, Button, EmptyState, ErrorState, Field, Panel, SectionHeader, Segmented, Skeleton, Toggle, inputClass, cx } from "../../components/ui";
import { TimeInput } from "./WorkHours";

export function newTask(): TaskDef {
  return {
    id: 0,
    name: "Morning briefing",
    provider: "claude",
    template: "morning_briefing",
    prompt: "",
    workingDir: null,
    timeMin: 8 * 60,
    weekdays: [true, true, true, true, true, true, true],
    timezone: null,
    mode: "dynamic",
    bounds: [6 * 60, 23 * 60],
    estimatedCostPercent: 5,
    action: "run",
    enabled: true,
    catchUpMinutes: 60,
    timeoutMinutes: 15,
    maxRunsPerDay: 3,
  };
}

export function validateTask(t: TaskDef): string | null {
  if (!t.name.trim()) return "Give the task a name.";
  if (!t.weekdays.some(Boolean)) return "Choose at least one day.";
  if (t.action === "run") {
    if (!t.prompt.trim()) return "A prompt is required for tasks that run.";
    if (!t.workingDir?.trim()) return "Choose the project folder the task runs in.";
  }
  if (t.bounds) {
    const [a, b] = t.bounds;
    if (a > b) return "The earliest time must be before the latest time.";
    if (t.mode !== "dynamic" && (t.timeMin < a || t.timeMin > b)) return "The task time must be within the adaptive range.";
  }
  return null;
}

const statusTone: Record<RunStatus, "ok" | "warn" | "bad" | "muted" | "accent"> = {
  succeeded: "ok",
  reminded: "ok",
  running: "accent",
  scheduled: "muted",
  skipped: "warn",
  missed: "warn",
  failed: "bad",
  timed_out: "bad",
};

export function RunBadge({ status }: { status: RunStatus }) {
  return <Badge tone={statusTone[status]}>{status.replace("_", " ")}</Badge>;
}

export function Tasks() {
  const tasks = useLive(api.tasks);
  const [editing, setEditing] = useState<TaskDef | null>(null);
  const [historyFor, setHistoryFor] = useState<number | null>(null);
  const now = useNow(30000);

  if (tasks.error) return <ErrorState message={tasks.error} onRetry={tasks.reload} />;
  if (editing) return <TaskEditor initial={editing} onDone={() => setEditing(null)} />;

  return (
    <div className="flex flex-col gap-6">
      <section>
        <SectionHeader
          title="Recurring tasks"
          description="Useful, read-only work you approve. Every task can be paused, disabled or deleted, and every run is recorded below."
          actions={
            <Button size="sm" variant="primary" onClick={() => setEditing(newTask())}>
              <Plus size={12} /> New task
            </Button>
          }
        />
        <Panel>
          {!tasks.data && <div className="p-4"><Skeleton className="h-4 w-60" /></div>}
          {tasks.data?.length === 0 && (
            <EmptyState title="No recurring tasks yet" action={<Button size="sm" onClick={() => setEditing(newTask())}>Create a task</Button>}>
              Tasks run through each provider's documented headless mode in read-only form (or just remind you). The app never sends filler requests to move usage windows.
            </EmptyState>
          )}
          <ul className="divide-y divide-line">
            {tasks.data?.map((t) => (
              <TaskRow key={t.task.id} view={t} now={now} onEdit={() => setEditing(t.task)} onHistory={() => setHistoryFor(historyFor === t.task.id ? null : t.task.id)} />
            ))}
          </ul>
        </Panel>
      </section>
      <RunHistory taskId={historyFor} names={Object.fromEntries((tasks.data ?? []).map((t) => [t.task.id, t.task.name]))} />
    </div>
  );
}

function TaskRow({ view, now, onEdit, onHistory }: { view: TaskView; now: Date; onEdit: () => void; onHistory: () => void }) {
  const t = view.task;
  const act = useAction();
  return (
    <li className={cx("px-4 py-3", !t.enabled && "opacity-60")}>
      <div className="flex items-center gap-2">
        <span aria-hidden className="h-3 w-[3px] rounded-full" style={{ background: t.provider === "claude" ? "var(--claude)" : "var(--codex)" }} />
        <span className="text-[13px] font-medium">{t.name}</span>
        <Badge>{t.mode === "dynamic" ? "throughout the day" : t.mode === "manual" ? "fixed time" : t.mode}</Badge>
        {t.action === "remind" && <Badge>reminder</Badge>}
        {view.running && <Badge tone="accent">running</Badge>}
        <span className="ml-auto tnum text-xs text-ink-2">
          {t.enabled ? (view.nextAt ? `${t.mode === "dynamic" ? "Planned" : "Next"} ${relativeDayTime(view.nextAt, now)}` : "") : "Disabled"}
        </span>
      </div>
      <p className="mt-1 text-xs text-ink-2">{view.explanation}</p>
      {view.plan && t.enabled && (
        <p className="mt-1 text-xs text-ink">
          {view.plan.decision.kind === "idle" ? view.plan.decision.reason : view.plan.decision.explanation}
          <span className="text-ink-3"> · {view.plan.runsToday}/{view.plan.maxRuns} runs today</span>
        </p>
      )}
      <div className="mt-2 flex items-center gap-1.5">
        {view.lastRun && (
          <span className="mr-2 flex items-center gap-1.5 text-xs text-ink-3">
            Last: <RunBadge status={view.lastRun.status} /> {ago(view.lastRun.finishedAt ?? view.lastRun.scheduledFor, now)}
          </span>
        )}
        <div className="ml-auto flex items-center gap-1.5">
          <Button size="sm" variant="ghost" onClick={onHistory}>
            History
          </Button>
          <Button size="sm" variant="ghost" onClick={onEdit}>
            Edit
          </Button>
          <Button size="sm" variant="ghost" pending={act.pending} onClick={() => void act.run(() => api.setTaskEnabled(t.id, !t.enabled))}>
            {t.enabled ? "Disable" : "Enable"}
          </Button>
          <Button size="sm" disabled={view.running} pending={act.pending} onClick={() => void act.run(() => api.runTaskNow(t.id))}>
            <Play size={11} /> {t.action === "remind" ? "Remind now" : "Run now"}
          </Button>
        </div>
      </div>
      {act.error && <p className="mt-1 text-xs text-bad">{act.error}</p>}
    </li>
  );
}

function RunHistory({ taskId, names }: { taskId: number | null; names: Record<number, string> }) {
  const runs = useLive(() => api.taskRuns(taskId, 50), [taskId]);
  const act = useAction();
  const now = useNow(30000);
  return (
    <section>
      <SectionHeader title={taskId ? `History: ${names[taskId] ?? ""}` : "Execution history"} description="Every scheduled, skipped, missed and manual run." />
      <Panel>
        {runs.data?.length === 0 && <EmptyState title="No runs yet" />}
        {runs.data && runs.data.length > 0 && (
          <table className="w-full text-[13px]">
            <thead>
              <tr className="text-left text-xs text-ink-2">
                <th className="px-4 py-2 font-medium">Task</th>
                <th className="py-2 font-medium">Scheduled</th>
                <th className="py-2 font-medium">Status</th>
                <th className="py-2 font-medium">Details</th>
                <th className="px-4 py-2" />
              </tr>
            </thead>
            <tbody>
              {runs.data.map((r: TaskRun) => (
                <tr key={r.id} className="border-t border-line align-top">
                  <td className="px-4 py-2">{names[r.taskId] ?? `#${r.taskId}`}</td>
                  <td className="tnum py-2 text-ink-2">
                    {relativeDayTime(r.scheduledFor, now)}
                    {r.trigger === "manual" && <span className="text-ink-3"> · manual</span>}
                  </td>
                  <td className="py-2">
                    <RunBadge status={r.status} />
                  </td>
                  <td className="max-w-[320px] py-2 text-xs text-ink-2" data-selectable>
                    {r.message}
                    {r.usageBefore !== null && r.usageAfter !== null && (
                      <span className="tnum block text-ink-3">
                        Short-term usage {Math.round(r.usageBefore)}% → {Math.round(r.usageAfter)}%
                      </span>
                    )}
                  </td>
                  <td className="px-4 py-2 text-right">
                    {r.reportPath && (
                      <Button size="sm" variant="ghost" onClick={() => void act.run(() => api.openReport(r.id))}>
                        <FileText size={12} /> Report
                      </Button>
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
        {act.error && <p className="px-4 py-2 text-xs text-bad">{act.error}</p>}
      </Panel>
    </section>
  );
}

export function TaskEditor({ initial, onDone }: { initial: TaskDef; onDone: () => void }) {
  const templates = useLive(api.templates);
  const [t, setT] = useState<TaskDef>(() => ({ ...initial }));
  const save = useAction();
  const set = (patch: Partial<TaskDef>) => setT((x) => ({ ...x, ...patch }));

  const pickFolder = async () => {
    const dir = await openDialog({ directory: true, multiple: false, title: "Choose the project folder" });
    if (typeof dir === "string") set({ workingDir: dir });
  };

  const prompt = t.prompt || templates.data?.find((x) => x.template === t.template)?.prompt || "";
  const invalid = validateTask({ ...t, prompt });

  return (
    <section>
      <SectionHeader title={t.id ? "Edit task" : "New task"} description="Tasks run read-only: Claude Code with an allow-list of read tools, Codex in its read-only sandbox." />
      <Panel className="flex flex-col gap-4 p-4">
        <div className="grid grid-cols-2 gap-4">
          <Field label="Name" htmlFor="t-name">
            <input id="t-name" className={inputClass} value={t.name} onChange={(e) => set({ name: e.target.value })} />
          </Field>
          <Field label="Provider" htmlFor="t-provider">
            <select id="t-provider" className={inputClass} value={t.provider} onChange={(e) => set({ provider: e.target.value as TaskDef["provider"] })}>
              <option value="claude">Claude Code</option>
              <option value="codex">Codex</option>
            </select>
          </Field>
          <Field label="Action" htmlFor="t-action" hint="Reminders never contact a provider.">
            <select id="t-action" className={inputClass} value={t.action} onChange={(e) => set({ action: e.target.value as TaskDef["action"] })}>
              <option value="run">Run headlessly (read-only)</option>
              <option value="remind">Remind me only</option>
            </select>
          </Field>
          <Field label="Template" htmlFor="t-template">
            <select
              id="t-template"
              className={inputClass}
              value={t.template}
              onChange={(e) => {
                const tpl = templates.data?.find((x) => x.template === e.target.value);
                set({ template: e.target.value as TaskDef["template"], prompt: tpl?.prompt ?? "", name: t.id ? t.name : tpl?.label ?? t.name });
              }}
            >
              {templates.data?.map((x) => (
                <option key={x.template} value={x.template}>
                  {x.label}
                </option>
              ))}
            </select>
          </Field>
        </div>
        {t.action === "run" && (
          <>
            <Field label="Prompt" htmlFor="t-prompt" hint="Sent on stdin. Keep it read-only and useful.">
              <textarea id="t-prompt" rows={3} className={cx(inputClass, "h-auto py-1.5")} value={prompt} onChange={(e) => set({ prompt: e.target.value })} />
            </Field>
            <Field label="Project folder" htmlFor="t-dir">
              <div className="flex gap-1.5">
                <input id="t-dir" className={cx(inputClass, "flex-1")} value={t.workingDir ?? ""} onChange={(e) => set({ workingDir: e.target.value || null })} placeholder="Choose a repository…" />
                <Button size="md" onClick={() => void pickFolder()}>
                  <FolderOpen size={13} /> Browse
                </Button>
              </div>
            </Field>
          </>
        )}
        <div className="grid grid-cols-2 gap-4">
          {t.mode === "dynamic" ? (
            <Field label="Runs per day (max)" htmlFor="t-maxruns">
              <input id="t-maxruns" type="number" min={1} max={6} className={cx(inputClass, "w-20")} value={t.maxRunsPerDay} onChange={(e) => set({ maxRunsPerDay: Math.min(6, Math.max(1, Number(e.target.value) || 1)) })} />
            </Field>
          ) : (
            <Field label="Time" htmlFor="t-time">
              <TimeInput label="Task time" value={t.timeMin} onChange={(m) => set({ timeMin: m })} />
            </Field>
          )}
          <Field label="Days" htmlFor="t-days">
            <div id="t-days" className="flex gap-1">
              {WEEKDAYS_SHORT.map((d, i) => (
                <button
                  key={d}
                  type="button"
                  aria-pressed={t.weekdays[i]}
                  onClick={() => set({ weekdays: t.weekdays.map((v, j) => (j === i ? !v : v)) })}
                  className={cx("h-7 w-9 rounded-md border text-xs", t.weekdays[i] ? "border-accent bg-accent/10 text-ink" : "border-line text-ink-3")}
                >
                  {d}
                </button>
              ))}
            </div>
          </Field>
        </div>
        <Field label="Scheduling mode" htmlFor="t-mode">
          <Segmented<SchedulingMode>
            label="Scheduling mode"
            value={t.mode}
            onChange={(mode) => set({ mode })}
            options={[
              { value: "dynamic", label: "Throughout the day" },
              { value: "manual", label: "Fixed time" },
              { value: "assisted", label: "Assisted" },
              { value: "adaptive", label: "Adaptive" },
            ]}
          />
        </Field>
        <p className="-mt-2 text-xs text-ink-2">
          {t.mode === "dynamic" &&
            "No fixed time. The app keeps re-planning and runs the task whenever starting a usage window then saves you waiting later, e.g. before your morning block, and again before your evening block. If the computer was off or you didn't work, it just plans for your next block. Never runs while a window is already active."}
          {t.mode === "manual" && "Runs exactly at the time you set."}
          {t.mode === "assisted" && "The app recommends better times; you approve each change."}
          {t.mode === "adaptive" &&
            "The app may move this task by up to an hour per day within the range below, only when it is confident the change reduces interruptions. You are notified of every change."}
        </p>
        {t.mode !== "manual" && (
          <div className="flex items-end gap-3">
            <Field label={t.mode === "dynamic" ? "Allowed from" : "Earliest"} htmlFor="t-b0">
              <TimeInput label="Earliest time" value={t.bounds?.[0] ?? 5 * 60} onChange={(m) => set({ bounds: [m, t.bounds?.[1] ?? 9 * 60] })} />
            </Field>
            <Field label={t.mode === "dynamic" ? "Allowed until" : "Latest"} htmlFor="t-b1">
              <TimeInput label="Latest time" value={t.bounds?.[1] ?? 9 * 60} onChange={(m) => set({ bounds: [t.bounds?.[0] ?? 5 * 60, m] })} />
            </Field>
            <span className="pb-1.5 text-xs text-ink-3">
              Range {minuteLabel(t.bounds?.[0] ?? 300)} – {minuteLabel(t.bounds?.[1] ?? 540)}
            </span>
          </div>
        )}
        <Advanced>
        <div className="grid grid-cols-3 gap-4 pt-1">
          <Field label="Estimated cost (% of window)" htmlFor="t-cost" hint="Measured runs refine this.">
            <input
              id="t-cost"
              type="number"
              min={0}
              max={100}
              step={1}
              className={inputClass}
              value={t.estimatedCostPercent ?? ""}
              onChange={(e) => set({ estimatedCostPercent: e.target.value === "" ? null : Number(e.target.value) })}
            />
          </Field>
          <Field label="Catch-up window (min)" htmlFor="t-catch" hint="After sleep, run only if this recent.">
            <input id="t-catch" type="number" min={0} max={720} className={inputClass} value={t.catchUpMinutes} onChange={(e) => set({ catchUpMinutes: Number(e.target.value) })} />
          </Field>
          <Field label="Timeout (min)" htmlFor="t-timeout">
            <input id="t-timeout" type="number" min={1} max={120} className={inputClass} value={t.timeoutMinutes} onChange={(e) => set({ timeoutMinutes: Number(e.target.value) })} />
          </Field>
        </div>
        </Advanced>
        <Toggle label="Enabled" checked={t.enabled} onChange={(enabled) => set({ enabled })} />
        <div className="flex items-center gap-2 border-t border-line pt-3">
          {(invalid || save.error) && <span className="text-xs text-bad">{save.error ?? invalid}</span>}
          <div className="ml-auto flex gap-1.5">
            {t.id > 0 && (
              <Button
                size="sm"
                variant="danger"
                onClick={async () => {
                  if (await confirm(`Delete "${t.name}" and its history?`, { title: "Delete task", kind: "warning" })) {
                    const ok = await save.run(() => api.deleteTask(t.id));
                    if (ok !== undefined) onDone();
                  }
                }}
              >
                Delete
              </Button>
            )}
            <Button size="sm" onClick={onDone}>
              Cancel
            </Button>
            <Button
              size="sm"
              variant="primary"
              disabled={!!invalid}
              pending={save.pending}
              onClick={async () => {
                const id = await save.run(() => api.saveTask({ ...t, prompt, bounds: t.mode === "manual" ? null : t.bounds }));
                if (id !== undefined) onDone();
              }}
            >
              Save task
            </Button>
          </div>
        </div>
        <p className="text-2xs text-ink-3">
          Runs with {providerName(t.provider)} use your existing CLI sign-in. Outputs are saved as local report files; only run metadata is stored in the database.
        </p>
      </Panel>
    </section>
  );
}
