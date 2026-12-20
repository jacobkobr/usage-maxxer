import { useEffect, useState } from "react";
import { save as saveDialog, confirm } from "@tauri-apps/plugin-dialog";
import { api } from "../lib/api";
import { useAction, useLive } from "../lib/hooks";
import { bytes } from "../lib/format";
import type { AppSettings, UpdateInfo } from "../lib/types";
import { Advanced, Button, ErrorState, PageTitle, Panel, SectionHeader, Segmented, SettingRow, Skeleton, Toggle, inputClass, cx } from "../components/ui";
import { TimeInput } from "./schedule/WorkHours";
import { brand } from "../brand";

function NumberBox({ value, onChange, min, max, label, suffix }: { value: number; onChange: (n: number) => void; min: number; max: number; label: string; suffix?: string }) {
  return (
    <span className="flex items-center gap-1.5">
      <input
        type="number"
        aria-label={label}
        min={min}
        max={max}
        className={cx(inputClass, "tnum w-20")}
        value={value}
        onChange={(e) => {
          const n = Number(e.target.value);
          if (Number.isFinite(n)) onChange(Math.min(max, Math.max(min, n)));
        }}
      />
      {suffix && <span className="text-xs text-ink-2">{suffix}</span>}
    </span>
  );
}

export function Settings() {
  const settings = useLive(api.settings);
  const info = useLive(api.appInfo);
  const act = useAction();
  const [login, setLogin] = useState<boolean | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  useEffect(() => {
    api.launchAtLogin().then(setLogin).catch(() => setLogin(null));
  }, []);

  if (settings.error) return <ErrorState message={settings.error} onRetry={settings.reload} />;
  const s = settings.data;
  if (!s) return <Skeleton className="h-64 w-full" />;
  const update = (patch: Partial<AppSettings>) => {
    settings.setData({ ...s, ...patch });
    void act.run(() => api.saveSettings({ ...s, ...patch }));
  };
  const n = s.notifications;
  const setN = (patch: Partial<AppSettings["notifications"]>) => update({ notifications: { ...n, ...patch } });

  return (
    <>
      <PageTitle title="Settings" />
      {act.error && <div className="mb-3"><ErrorState message={act.error} /></div>}
      <div className="flex flex-col gap-6">
        <section>
          <SectionHeader title="General" />
          <Panel className="divide-y divide-line px-4">
            <Toggle
              label="Launch at login"
              checked={login ?? false}
              disabled={login === null}
              onChange={(v) => void act.run(async () => { await api.setLaunchAtLogin(v); setLogin(v); })}
            />
            <Toggle label="Start minimized to the tray" checked={s.startMinimized} onChange={(v) => update({ startMinimized: v })} />
            <SettingRow label="Theme">
              <Segmented label="Theme" value={s.theme} onChange={(theme) => update({ theme })} options={[{ value: "system", label: "System" }, { value: "light", label: "Light" }, { value: "dark", label: "Dark" }]} />
            </SettingRow>
          </Panel>
        </section>

        <section>
          <SectionHeader title="Tray icon" description="The icon is a ring showing remaining allowance; it turns amber below 40% and red below 15% (template-tinted on macOS)." />
          <Panel className="divide-y divide-line px-4">
            <SettingRow label="Show">
              <Segmented label="Tray metric" value={s.trayMetric} onChange={(trayMetric) => update({ trayMetric })} options={[{ value: "short_term", label: "Short-term" }, { value: "weekly", label: "Weekly" }, { value: "plain", label: "Plain icon" }]} />
            </SettingRow>
            <SettingRow label="Provider">
              <Segmented label="Tray provider" value={s.trayProvider} onChange={(trayProvider) => update({ trayProvider })} options={[{ value: "auto", label: "Most constrained" }, { value: "claude", label: "Claude Code" }, { value: "codex", label: "Codex" }]} />
            </SettingRow>
          </Panel>
        </section>

        <section>
          <SectionHeader title="Notifications" description="Each event notifies once. Nothing is sent during quiet hours." />
          <Panel className="divide-y divide-line px-4">
            <Toggle label="Enable notifications" checked={n.enabled} onChange={(enabled) => setN({ enabled })} />
            <SettingRow label="Short-term usage thresholds" description="Notify when used percentage crosses these values.">
              <ThresholdInput value={n.thresholds} onChange={(thresholds) => setN({ thresholds })} label="Short-term thresholds" />
            </SettingRow>
            <SettingRow label="Weekly usage thresholds">
              <ThresholdInput value={n.weeklyThresholds} onChange={(weeklyThresholds) => setN({ weeklyThresholds })} label="Weekly thresholds" />
            </SettingRow>
            <Toggle label="Predicted exhaustion" description={`Warn when the current pace runs out within ${n.exhaustionLeadMinutes} minutes.`} checked={n.predictedExhaustion} onChange={(predictedExhaustion) => setN({ predictedExhaustion })} />
            <Toggle label="Allowance reset" description="When a heavily used short-term window resets." checked={n.resets} onChange={(resets) => setN({ resets })} />
            <Toggle label="Upcoming scheduled tasks" checked={n.taskUpcoming} onChange={(taskUpcoming) => setN({ taskUpcoming })} />
            <Toggle label="Failed scheduled tasks" checked={n.taskFailed} onChange={(taskFailed) => setN({ taskFailed })} />
            <Toggle label="Provider disconnected" checked={n.providerDisconnected} onChange={(providerDisconnected) => setN({ providerDisconnected })} />
            <div className="flex items-center justify-between gap-6 py-2">
              <Toggle label="Quiet hours" checked={n.quietHours !== null} onChange={(on) => setN({ quietHours: on ? [22 * 60, 8 * 60] : null })} />
              {n.quietHours && (
                <span className="flex items-center gap-2">
                  <TimeInput label="Quiet hours start" value={n.quietHours[0]} onChange={(m) => setN({ quietHours: [m, n.quietHours![1]] })} />
                  <span className="text-ink-3">–</span>
                  <TimeInput label="Quiet hours end" value={n.quietHours[1]} onChange={(m) => setN({ quietHours: [n.quietHours![0], m] })} />
                </span>
              )}
            </div>
          </Panel>
        </section>

        <Advanced label="Advanced: scheduling and tracking">
        <section className="mt-1">
          <SectionHeader title="Scheduling" />
          <Panel className="divide-y divide-line px-4">
            <SettingRow label="Skip tasks below short-term remaining" description="Protects your working time.">
              <NumberBox label="Minimum short-term remaining" value={s.minShortTermRemaining} min={0} max={90} suffix="%" onChange={(v) => update({ minShortTermRemaining: v })} />
            </SettingRow>
            <SettingRow label="Skip tasks below weekly remaining">
              <NumberBox label="Minimum weekly remaining" value={s.minWeeklyRemaining} min={0} max={90} suffix="%" onChange={(v) => update({ minWeeklyRemaining: v })} />
            </SettingRow>
            <SettingRow label="Codex usage check interval" description="While no window is open. Open windows check every 2 minutes.">
              <NumberBox label="Codex poll interval" value={s.codexIdlePollMinutes} min={5} max={60} suffix="min" onChange={(v) => update({ codexIdlePollMinutes: v })} />
            </SettingRow>
            <Toggle label="Track Claude Code" checked={s.claudeEnabled} onChange={(claudeEnabled) => update({ claudeEnabled })} />
            <Toggle label="Track Codex" checked={s.codexEnabled} onChange={(codexEnabled) => update({ codexEnabled })} />
          </Panel>
        </section>
        </Advanced>

        <section>
          <SectionHeader title="Data" description="Everything is stored locally in a small SQLite database." />
          <Panel className="divide-y divide-line px-4">
            <Advanced label="Retention">
            <SettingRow label="Keep usage history for">
              <NumberBox label="Usage retention" value={s.retention.observationsDays} min={7} max={730} suffix="days" onChange={(v) => update({ retention: { ...s.retention, observationsDays: v } })} />
            </SettingRow>
            <SettingRow label="Keep task history for">
              <NumberBox label="Task retention" value={s.retention.runsDays} min={7} max={1825} suffix="days" onChange={(v) => update({ retention: { ...s.retention, runsDays: v } })} />
            </SettingRow>
            </Advanced>
            <SettingRow label="Export local data" description="All stored data as JSON.">
              <Button
                size="sm"
                onClick={() =>
                  void act.run(async () => {
                    const path = await saveDialog({ defaultPath: `${brand.name}-export.json`, filters: [{ name: "JSON", extensions: ["json"] }] });
                    if (path) {
                      const n = await api.exportData(path);
                      setNotice(`Exported ${bytes(n)} to ${path}`);
                    }
                  })
                }
              >
                Export…
              </Button>
            </SettingRow>
            <SettingRow label="Delete local data" description="Removes history, tasks, schedules and settings. Provider integrations stay installed.">
              <Button
                size="sm"
                variant="danger"
                onClick={() =>
                  void act.run(async () => {
                    if (await confirm("Delete all local data? This cannot be undone.", { title: "Delete local data", kind: "warning" })) {
                      await api.deleteAllData();
                      setNotice("All local data deleted.");
                      settings.reload();
                      info.reload();
                    }
                  })
                }
              >
                Delete…
              </Button>
            </SettingRow>
            {notice && <p className="py-2 text-xs text-ok" data-selectable>{notice}</p>}
          </Panel>
        </section>

        <section>
          <SectionHeader title="Privacy" />
          <Panel className="px-4 py-3 text-xs text-ink-2">
            <ul className="list-disc space-y-1 pl-4">
              <li>No account, telemetry, analytics or ads. The app makes no network requests of its own.</li>
              <li>Codex usage is read by your installed Codex CLI; Claude Code usage arrives from its status line. No credentials are read, copied or stored.</li>
              <li>Stored: usage percentages, reset times, activity timestamps (5-minute buckets), your schedules, tasks and run metadata.</li>
              <li>Never stored: tokens, passwords, conversation content, source code or raw provider responses.</li>
            </ul>
          </Panel>
        </section>

        <section>
          <SectionHeader title="Updates" />
          <Panel className="divide-y divide-line px-4">
            <Toggle label="Check for updates automatically" description="Once a day, from GitHub Releases. Updates are signed and verified before installing." checked={s.autoUpdateCheck} onChange={(autoUpdateCheck) => update({ autoUpdateCheck })} />
            <UpdateRow />
          </Panel>
        </section>

        <section>
          <SectionHeader title="About" />
          <Panel className="px-4 py-3 text-[13px]">
            {info.data ? (
              <dl className="grid grid-cols-[140px_1fr] gap-y-1">
                <dt className="text-ink-2">Version</dt>
                <dd className="tnum">{info.data.version}</dd>
                <dt className="text-ink-2">Platform</dt>
                <dd>{info.data.platform}</dd>
                <dt className="text-ink-2">Data folder</dt>
                <dd className="flex items-center gap-2">
                  <span className="truncate font-mono text-xs" data-selectable>{info.data.dataDir}</span>
                  <Button size="sm" variant="ghost" onClick={() => void api.openDataFolder()}>
                    Open
                  </Button>
                </dd>
                <dt className="text-ink-2">Database size</dt>
                <dd className="tnum">{bytes(info.data.databaseBytes)}</dd>
                <dt className="text-ink-2">Source</dt>
                <dd className="font-mono text-xs" data-selectable>{brand.repository}</dd>
              </dl>
            ) : (
              <Skeleton className="h-16 w-full" />
            )}
            <div className="mt-3">
              <Button size="sm" variant="ghost" onClick={() => void api.quit()}>
                Quit {brand.name}
              </Button>
            </div>
          </Panel>
        </section>
      </div>
    </>
  );
}

function UpdateRow() {
  const [info, setInfo] = useState<UpdateInfo | null>(null);
  const act = useAction();
  return (
    <div className="flex items-center justify-between gap-6 py-2">
      <div className="text-[13px]">
        {info?.available ? (
          <>
            Version {info.available} is available <span className="text-ink-3">(you have {info.currentVersion})</span>
          </>
        ) : info ? (
          <>You're on the latest version ({info.currentVersion}).</>
        ) : (
          "Check for a newer version"
        )}
        {act.error && <p className="text-xs text-bad">{act.error}</p>}
      </div>
      {info?.available ? (
        <Button size="sm" variant="primary" pending={act.pending} onClick={() => void act.run(api.installUpdate)}>
          Install and restart
        </Button>
      ) : (
        <Button size="sm" pending={act.pending} onClick={() => void act.run(async () => setInfo(await api.checkUpdate()))}>
          Check now
        </Button>
      )}
    </div>
  );
}

export function parseThresholds(text: string): number[] | null {
  const parts = text.split(",").map((t) => t.trim()).filter(Boolean);
  const nums = parts.map(Number);
  if (nums.some((n) => !Number.isFinite(n) || n <= 0 || n > 100)) return null;
  return [...new Set(nums)].sort((a, b) => a - b);
}

function ThresholdInput({ value, onChange, label }: { value: number[]; onChange: (v: number[]) => void; label: string }) {
  const [text, setText] = useState(value.join(", "));
  const parsed = parseThresholds(text);
  return (
    <input
      aria-label={label}
      aria-invalid={parsed === null}
      className={cx(inputClass, "tnum w-28", parsed === null && "border-bad")}
      value={text}
      onChange={(e) => setText(e.target.value)}
      onBlur={() => parsed && onChange(parsed)}
    />
  );
}
