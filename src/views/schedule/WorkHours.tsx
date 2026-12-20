import { useEffect, useMemo, useState } from "react";
import { Moon, Plus, X } from "lucide-react";
import { api } from "../../lib/api";
import { useAction, useLive } from "../../lib/hooks";
import { WEEKDAYS, inputToMinute, minuteLabel, minuteToInput } from "../../lib/format";
import type { LearnedSchedule, ScheduleMode, ScheduleOverride, WorkSchedule, WorkSession } from "../../lib/types";
import { Button, ErrorState, Field, IconButton, Panel, SectionHeader, Segmented, Skeleton, inputClass, cx } from "../../components/ui";

type Scope = "default" | "claude" | "codex";

export function validateSchedule(s: WorkSchedule): string | null {
  for (let i = 0; i < 7; i++) {
    for (const sess of s.days[i]?.sessions ?? []) {
      if (sess.startMin === sess.endMin) return `${WEEKDAYS[i]}: a session cannot start and end at the same time.`;
    }
  }
  return null;
}

export function TimeInput({ value, onChange, label }: { value: number; onChange: (m: number) => void; label: string }) {
  return (
    <input
      type="time"
      aria-label={label}
      className={cx(inputClass, "tnum w-[104px]")}
      value={minuteToInput(value)}
      onChange={(e) => {
        const m = inputToMinute(e.target.value);
        if (m !== null) onChange(m);
      }}
    />
  );
}

function timezones(): string[] {
  try {
    return (Intl as unknown as { supportedValuesOf: (k: string) => string[] }).supportedValuesOf("timeZone");
  } catch {
    return ["UTC"];
  }
}

export function WorkHours() {
  const [scope, setScope] = useState<Scope>("default");
  const bundle = useLive(() => api.schedule(scope), [scope]);
  const [draft, setDraft] = useState<WorkSchedule | null>(null);
  const save = useAction();
  const zones = useMemo(timezones, []);

  useEffect(() => {
    if (bundle.data) setDraft(structuredClone(bundle.data.schedule));
  }, [bundle.data]);

  if (bundle.error) return <ErrorState message={bundle.error} onRetry={bundle.reload} />;
  if (!bundle.data || !draft) return <Skeleton className="h-40 w-full" />;

  const dirty = JSON.stringify(draft) !== JSON.stringify(bundle.data.schedule) || (scope !== "default" && !bundle.data.isCustom);
  const invalid = validateSchedule(draft);

  const updateDay = (i: number, fn: (d: WorkSchedule["days"][number]) => void) => {
    const next = structuredClone(draft);
    const day = next.days[i];
    if (day) fn(day);
    setDraft(next);
  };

  return (
    <div className="flex flex-col gap-6">
      <section>
        <SectionHeader
          title="Working hours"
          description="Used to judge when an exhausted allowance would interrupt you. Sessions that end before they start run overnight."
          actions={
            <Segmented<Scope>
              label="Schedule applies to"
              value={scope}
              onChange={setScope}
              options={[
                { value: "default", label: "All providers" },
                { value: "claude", label: "Claude Code" },
                { value: "codex", label: "Codex" },
              ]}
            />
          }
        />
        {scope !== "default" && !bundle.data.isCustom && (
          <p className="mb-2 text-xs text-ink-2">Using the shared schedule. Save to give this provider its own hours.</p>
        )}
        {scope === "default" && (
          <ModeSwitch
            mode={bundle.data.mode}
            learned={bundle.data.learned}
            onEditManually={(sched) => {
              setDraft(structuredClone(sched));
              void save.run(async () => {
                await api.saveSchedule("default", sched);
                await api.setScheduleMode("manual");
              });
            }}
          />
        )}
        {(scope !== "default" || bundle.data.mode === "manual" || !bundle.data.learned) && (
        <Panel>
          <div className="flex items-center gap-3 border-b border-line px-4 py-2.5">
            <label htmlFor="tz" className="text-xs text-ink-2">
              Time zone
            </label>
            <select
              id="tz"
              className={cx(inputClass, "w-64")}
              value={draft.timezone ?? ""}
              onChange={(e) => setDraft({ ...draft, timezone: e.target.value || null })}
            >
              <option value="">System ({bundle.data.systemTimezone})</option>
              {zones.map((z) => (
                <option key={z} value={z}>
                  {z}
                </option>
              ))}
            </select>
          </div>
          <ul className="divide-y divide-line">
            {draft.days.map((day, i) => (
              <li key={i} className="flex items-start gap-4 px-4 py-2">
                <label className="flex w-28 items-center gap-2 pt-1 text-[13px]">
                  <input
                    type="checkbox"
                    checked={day.enabled}
                    onChange={(e) => updateDay(i, (d) => void (d.enabled = e.target.checked))}
                    className="accent-[var(--accent)]"
                  />
                  {WEEKDAYS[i]}
                </label>
                <div className={cx("flex flex-1 flex-col gap-1.5", !day.enabled && "opacity-40")}>
                  {day.sessions.map((s, j) => (
                    <SessionRow
                      key={j}
                      s={s}
                      day={WEEKDAYS[i]!}
                      disabled={!day.enabled}
                      onChange={(ns) => updateDay(i, (d) => void (d.sessions[j] = ns))}
                      onRemove={() => updateDay(i, (d) => void d.sessions.splice(j, 1))}
                    />
                  ))}
                  {day.enabled && day.sessions.length === 0 && <span className="pt-1 text-xs text-ink-3">No sessions</span>}
                </div>
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={!day.enabled}
                  onClick={() => updateDay(i, (d) => void d.sessions.push(nextSession(d.sessions)))}
                >
                  <Plus size={12} /> Session
                </Button>
              </li>
            ))}
          </ul>
          <div className="flex items-center gap-2 border-t border-line px-4 py-2.5">
            {invalid && <span className="text-xs text-bad">{invalid}</span>}
            {save.error && <span className="text-xs text-bad">{save.error}</span>}
            <div className="ml-auto flex gap-1.5">
              {scope !== "default" && bundle.data.isCustom && (
                <Button size="sm" variant="ghost" onClick={() => void save.run(() => api.clearSchedule(scope))}>
                  Use shared schedule
                </Button>
              )}
              <Button size="sm" disabled={!dirty} onClick={() => setDraft(structuredClone(bundle.data!.schedule))}>
                Revert
              </Button>
              <Button size="sm" variant="primary" disabled={!dirty || !!invalid} pending={save.pending} onClick={() => void save.run(() => api.saveSchedule(scope, draft))}>
                Save
              </Button>
            </div>
          </div>
        </Panel>
        )}
      </section>
      <Availability />
      <Overrides overrides={bundle.data.overrides} />
    </div>
  );
}

function sessionText(sessions: WorkSession[]): string {
  return sessions.map((x) => `${minuteLabel(x.startMin)} – ${minuteLabel(x.endMin)}`).join(", ");
}

/** Automatic (learned from activity) vs manual schedule for all providers. */
function ModeSwitch({
  mode,
  learned,
  onEditManually,
}: {
  mode: ScheduleMode;
  learned: LearnedSchedule | null;
  onEditManually: (s: WorkSchedule) => void;
}) {
  const act = useAction();
  const fmt = (d: string) => new Date(`${d}T12:00:00`).toLocaleDateString([], { month: "short", day: "numeric" });
  return (
    <div className="mb-3 flex flex-col gap-2">
      <div className="flex items-center gap-3">
        <Segmented<ScheduleMode>
          label="Schedule source"
          value={mode}
          onChange={(m) => void act.run(() => api.setScheduleMode(m))}
          options={[
            { value: "auto", label: "Automatic" },
            { value: "manual", label: "Manual" },
          ]}
        />
        <span className="text-xs text-ink-2">
          {mode === "auto"
            ? "Learned from the times of day you actually use Claude Code and Codex, and updated as you keep working. It applies to every day, since you might start on any day."
            : "You set the hours yourself."}
        </span>
      </div>
      {act.error && <p className="text-xs text-bad">{act.error}</p>}
      {mode === "auto" && !learned && (
        <p className="text-xs text-warn">
          Not enough activity yet to learn your hours (needs about 5 active days). Using the manual schedule below until then. Importing
          past history in Providers usually fixes this right away.
        </p>
      )}
      {mode === "auto" && learned && (
        <Panel>
          <div className="flex items-center gap-4 px-4 py-3 text-[13px]">
            <span className="w-28 text-ink-2">Every day</span>
            <span className="tnum flex-1 font-medium">{sessionText(learned.schedule.days[0]?.sessions ?? [])}</span>
          </div>
          <div className="flex items-center gap-2 border-t border-line px-4 py-2.5">
            <span className="text-xs text-ink-2">
              Based on {learned.activeDays} active days ({fmt(learned.from)} – {fmt(learned.to)}), weighted toward recent weeks. Last updated{" "}
              {new Date(learned.generatedAt).toLocaleString([], { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" })}.
            </span>
            <Button size="sm" className="ml-auto" onClick={() => onEditManually(learned.schedule)}>
              Edit manually
            </Button>
          </div>
        </Panel>
      )}
    </div>
  );
}

function nextSession(existing: WorkSession[]): WorkSession {
  const last = existing[existing.length - 1];
  if (!last) return { startMin: 9 * 60, endMin: 17 * 60 };
  const start = (last.endMin + 60) % 1440;
  return { startMin: start, endMin: (start + 120) % 1440 };
}

function SessionRow({
  s,
  day,
  disabled,
  onChange,
  onRemove,
}: {
  s: WorkSession;
  day: string;
  disabled: boolean;
  onChange: (s: WorkSession) => void;
  onRemove: () => void;
}) {
  const overnight = s.endMin <= s.startMin;
  return (
    <div className="flex items-center gap-2">
      <fieldset disabled={disabled} className="contents">
        <TimeInput label={`${day} start`} value={s.startMin} onChange={(m) => onChange({ ...s, startMin: m })} />
        <span className="text-ink-3">–</span>
        <TimeInput label={`${day} end`} value={s.endMin} onChange={(m) => onChange({ ...s, endMin: m })} />
      </fieldset>
      {overnight && s.endMin !== s.startMin && (
        <span className="flex items-center gap-1 text-2xs text-ink-2">
          <Moon size={11} aria-hidden /> overnight
        </span>
      )}
      <IconButton label={`Remove ${day} session`} onClick={onRemove} disabled={disabled}>
        <X size={13} />
      </IconButton>
    </div>
  );
}

function Availability() {
  const bundle = useLive(() => api.schedule("default"));
  const act = useAction();
  const [from, setFrom] = useState("");
  const [to, setTo] = useState("");
  const a = bundle.data?.availability;
  const pausedUntil = a?.pausedUntil ? new Date(a.pausedUntil) : null;
  const paused = pausedUntil && pausedUntil > new Date();
  return (
    <section>
      <SectionHeader title="Availability" description="Pause scheduled tasks or mark time away. Paused tasks are recorded as skipped." />
      <Panel className="flex flex-col divide-y divide-line">
        <div className="flex items-center gap-3 px-4 py-2.5">
          <span className="flex-1 text-[13px]">
            {paused ? `Tasks paused until ${pausedUntil!.toLocaleString([], { weekday: "short", hour: "numeric", minute: "2-digit" })}` : "Scheduled tasks are active"}
          </span>
          {paused ? (
            <Button size="sm" onClick={() => void act.run(() => api.setPause(null))}>
              Resume
            </Button>
          ) : (
            <Button size="sm" onClick={() => void act.run(api.pauseUntilTomorrow)}>
              Pause until tomorrow
            </Button>
          )}
        </div>
        <div className="flex flex-wrap items-end gap-3 px-4 py-2.5">
          <div className="flex-1 text-[13px]">
            {a?.vacation ? `Vacation ${a.vacation[0]} – ${a.vacation[1]}` : "Vacation mode"}
            <p className="text-xs text-ink-2">No work hours and no scheduled tasks during these dates.</p>
          </div>
          {a?.vacation ? (
            <Button size="sm" onClick={() => void act.run(() => api.setVacation(null))}>
              End vacation
            </Button>
          ) : (
            <>
              <Field label="From" htmlFor="vac-from">
                <input id="vac-from" type="date" className={inputClass} value={from} onChange={(e) => setFrom(e.target.value)} />
              </Field>
              <Field label="To" htmlFor="vac-to">
                <input id="vac-to" type="date" className={inputClass} value={to} onChange={(e) => setTo(e.target.value)} />
              </Field>
              <Button size="sm" disabled={!from || !to} onClick={() => void act.run(() => api.setVacation([from, to]))}>
                Set vacation
              </Button>
            </>
          )}
        </div>
        {act.error && <p className="px-4 py-2 text-xs text-bad">{act.error}</p>}
      </Panel>
    </section>
  );
}

function Overrides({ overrides }: { overrides: ScheduleOverride[] }) {
  const act = useAction();
  const [date, setDate] = useState("");
  const [kind, setKind] = useState<"off" | "custom">("off");
  const [start, setStart] = useState(10 * 60);
  const [end, setEnd] = useState(14 * 60);
  const add = () =>
    act.run(() =>
      api.upsertOverride({
        date,
        kind: kind === "off" ? { kind: "off" } : { kind: "custom", sessions: [{ startMin: start, endMin: end }] },
        note: null,
      }),
    );
  return (
    <section>
      <SectionHeader title="Date overrides" description="Temporary changes for specific dates. They take precedence over the weekly schedule." />
      <Panel>
        {overrides.length > 0 && (
          <ul className="divide-y divide-line border-b border-line">
            {overrides.map((o) => (
              <li key={o.date} className="flex items-center gap-3 px-4 py-2 text-[13px]">
                <span className="tnum w-24">{o.date}</span>
                <span className="flex-1 text-ink-2">
                  {o.kind.kind === "off"
                    ? "Day off"
                    : o.kind.sessions.map((s) => `${minuteToInput(s.startMin)}–${minuteToInput(s.endMin)}`).join(", ")}
                </span>
                <IconButton label={`Remove override for ${o.date}`} onClick={() => void act.run(() => api.deleteOverride(o.date))}>
                  <X size={13} />
                </IconButton>
              </li>
            ))}
          </ul>
        )}
        <div className="flex flex-wrap items-end gap-3 px-4 py-2.5">
          <Field label="Date" htmlFor="ov-date">
            <input id="ov-date" type="date" className={inputClass} value={date} onChange={(e) => setDate(e.target.value)} />
          </Field>
          <Field label="Change" htmlFor="ov-kind">
            <select id="ov-kind" className={inputClass} value={kind} onChange={(e) => setKind(e.target.value as "off" | "custom")}>
              <option value="off">Day off</option>
              <option value="custom">Custom hours</option>
            </select>
          </Field>
          {kind === "custom" && (
            <div className="flex items-center gap-2">
              <TimeInput label="Override start" value={start} onChange={setStart} />
              <span className="text-ink-3">–</span>
              <TimeInput label="Override end" value={end} onChange={setEnd} />
            </div>
          )}
          <Button size="sm" disabled={!date || (kind === "custom" && start === end)} pending={act.pending} onClick={() => void add()}>
            Add override
          </Button>
          {act.error && <span className="text-xs text-bad">{act.error}</span>}
        </div>
      </Panel>
    </section>
  );
}
