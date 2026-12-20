import { useState } from "react";
import { Check, Minus } from "lucide-react";
import { api } from "../lib/api";
import { useAction, useLive, useNow } from "../lib/hooks";
import { ago, connectionLabel, connectionTone } from "../lib/format";
import type { Capabilities, InstallPreview, ProviderDetail, Support } from "../lib/types";
import { Advanced, Badge, Button, ErrorState, PageTitle, Panel, SectionHeader, Skeleton, StatusDot } from "../components/ui";
import { HistoryImport } from "../components/HistoryImport";

export function Providers() {
  const list = useLive(api.providers);
  const now = useNow(30000);
  return (
    <>
      <PageTitle
        title="Providers"
        description="Each provider is integrated through its documented interface. Nothing here reads credentials or private endpoints."
        actions={
          <Button size="sm" onClick={() => void api.redetect()}>
            Re-detect
          </Button>
        }
      />
      {list.error && <ErrorState message={list.error} onRetry={list.reload} />}
      {!list.data && !list.error && <Skeleton className="h-48 w-full" />}
      <div className="flex flex-col gap-4">
        {list.data && !list.data.some((d) => d.status.simulated) && <HistoryImport />}
        {list.data?.map((d) => (
          <ProviderPanel key={d.status.provider} d={d} now={now} />
        ))}
      </div>
    </>
  );
}

const CAPS: [keyof Capabilities, string][] = [
  ["onDemandUsage", "Read usage on demand"],
  ["passiveUsage", "Passive usage updates while working"],
  ["pushUpdates", "Push updates while connected"],
  ["shortTermWindow", "Short-term (5-hour) window"],
  ["weeklyWindow", "Weekly window"],
  ["headlessTasks", "Headless read-only tasks"],
];

function SupportMark({ s }: { s: Support }) {
  if (s === "supported") return <Check size={13} className="text-ok" aria-label="Supported" />;
  if (s === "conditional") return <span className="text-2xs text-ink-2">depends on plan</span>;
  return <Minus size={13} className="text-ink-3" aria-label="Not supported" />;
}

function ProviderPanel({ d, now }: { d: ProviderDetail; now: Date }) {
  const s = d.status;
  return (
    <Panel>
      <div className="flex items-center gap-2 border-b border-line px-4 py-3">
        <span aria-hidden className="h-3 w-[3px] rounded-full" style={{ background: s.provider === "claude" ? "var(--claude)" : "var(--codex)" }} />
        <h2 className="text-[13px] font-semibold">{s.displayName}</h2>
        {s.simulated && <Badge tone="warn">simulated</Badge>}
        <span className="ml-auto flex items-center gap-1.5 text-xs text-ink-2">
          <StatusDot tone={connectionTone(s.connection)} />
          {connectionLabel(s.connection)}
        </span>
      </div>
      {s.installed && (
        <p className="px-4 pt-3 text-xs text-ink-2">
          {s.version ? `Version ${s.version}` : "Installed"}
          {s.plan ? ` · ${s.plan} plan` : ""} · last update {ago(s.lastObservationAt, now)}
        </p>
      )}
      <Advanced label="Details" className="px-4">
      <div className="grid grid-cols-2 gap-6 pb-3 pt-1">
        <dl className="grid grid-cols-[110px_1fr] gap-x-3 gap-y-1.5 text-[13px]">
          <dt className="text-ink-2">Installed</dt>
          <dd>{s.installed ? "Yes" : "Not found"}</dd>
          <dt className="text-ink-2">Version</dt>
          <dd className="tnum">{s.version ?? "—"}</dd>
          <dt className="text-ink-2">Executable</dt>
          <dd className="truncate font-mono text-xs" title={s.executable ?? ""} data-selectable>
            {s.executable ?? "—"}
          </dd>
          {s.plan && (
            <>
              <dt className="text-ink-2">Plan</dt>
              <dd>{s.plan}</dd>
            </>
          )}
          <dt className="text-ink-2">Last observation</dt>
          <dd>{ago(s.lastObservationAt, now)}</dd>
        </dl>
        <ul className="flex flex-col gap-1 text-[13px]">
          {CAPS.map(([k, label]) => (
            <li key={k} className="flex items-center justify-between gap-3">
              <span className="text-ink-2">{label}</span>
              <SupportMark s={s.capabilities[k] as Support} />
            </li>
          ))}
        </ul>
      </div>
      </Advanced>
      {(s.connection.state === "error" || s.connection.state === "unsupported") && (
        <div className="px-4 pb-3">
          <ErrorState message={s.connection.detail} />
        </div>
      )}
      {d.claudeIntegration && <ClaudeSetup d={d} />}
      <details className="border-t border-line px-4 py-2.5 text-xs">
        <summary className="cursor-pointer text-ink-2">Troubleshooting</summary>
        <ul className="mt-1.5 list-disc pl-5 text-ink-2">
          {d.troubleshooting.map((t) => (
            <li key={t}>{t}</li>
          ))}
        </ul>
      </details>
    </Panel>
  );
}

function ClaudeSetup({ d }: { d: ProviderDetail }) {
  const integ = d.claudeIntegration!;
  const [preview, setPreview] = useState<InstallPreview | null>(null);
  const [result, setResult] = useState<string | null>(null);
  const act = useAction();
  const installed = integ.state === "installed";
  return (
    <div className="border-t border-line px-4 py-3">
      <SectionHeader
        title="Status line integration"
        description="Claude Code passes usage limits to its status line command. A small helper (this app's binary) records only those numbers and then runs your existing status line, so nothing you see in Claude Code changes."
      />
      <div className="mb-2 text-xs text-ink-2">
        {integ.state === "installed" && "Installed. Usage updates whenever Claude Code refreshes its status line."}
        {integ.state === "not_installed" && "Not installed."}
        {integ.state === "replaced" && "Your status line was changed after installation; the integration is inactive and was left alone."}
        {integ.state === "settings_unreadable" && "Your settings.json is not valid JSON, so it will not be modified."}
        {integ.settingsPath && <span className="block font-mono text-2xs text-ink-3" data-selectable>{integ.settingsPath}</span>}
        {integ.chainedCommand && (
          <span className="block">
            Chained to your status line: <code className="font-mono text-2xs" data-selectable>{integ.chainedCommand}</code>
          </span>
        )}
      </div>
      {!preview && (
        <div className="flex gap-1.5">
          {!installed && integ.state !== "settings_unreadable" && (
            <Button size="sm" variant="primary" pending={act.pending} onClick={() => void act.run(async () => setPreview(await api.claudePreview()))}>
              Preview changes
            </Button>
          )}
          {(installed || integ.state === "replaced") && (
            <Button
              size="sm"
              pending={act.pending}
              onClick={() =>
                void act.run(async () => {
                  const r = await api.claudeRemove();
                  setResult(r.message);
                })
              }
            >
              Disconnect and restore
            </Button>
          )}
        </div>
      )}
      {preview && (
        <div className="fade-in rounded-md border border-line bg-raised p-3">
          <p className="mb-2 text-xs font-medium">Review the change to {preview.settingsPath}</p>
          <div className="grid grid-cols-2 gap-3">
            <JsonBlock title="Current statusLine" value={preview.currentStatusLine} />
            <JsonBlock title="New statusLine" value={preview.newStatusLine} />
          </div>
          <ul className="mt-2 list-disc pl-5 text-xs text-ink-2">
            {preview.notes.map((n) => (
              <li key={n}>{n}</li>
            ))}
          </ul>
          <div className="mt-3 flex gap-1.5">
            <Button
              size="sm"
              variant="primary"
              pending={act.pending}
              onClick={() =>
                void act.run(async () => {
                  const r = await api.claudeApply(preview);
                  setPreview(null);
                  setResult(r.backupPath ? `Installed. Backup saved to ${r.backupPath}` : "Installed. (No existing settings file to back up.)");
                })
              }
            >
              Apply
            </Button>
            <Button size="sm" onClick={() => setPreview(null)}>
              Cancel
            </Button>
          </div>
        </div>
      )}
      {result && <p className="mt-2 text-xs text-ok" data-selectable>{result}</p>}
      {act.error && <p className="mt-2 text-xs text-bad" data-selectable>{act.error}</p>}
    </div>
  );
}

function JsonBlock({ title, value }: { title: string; value: unknown }) {
  return (
    <div>
      <div className="mb-1 text-2xs text-ink-2">{title}</div>
      <pre className="max-h-40 overflow-auto rounded border border-line bg-surface p-2 font-mono text-2xs" data-selectable>
        {value === null || value === undefined ? "(none)" : JSON.stringify(value, null, 2)}
      </pre>
    </div>
  );
}
