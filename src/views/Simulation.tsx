import { api } from "../lib/api";
import { useAction, useLive } from "../lib/hooks";
import type { Scenario } from "../lib/types";
import { Button, ErrorState, PageTitle, Panel, SectionHeader, SettingRow, Skeleton, inputClass } from "../components/ui";

const STEPS: [number, string][] = [
  [15, "+15 min"],
  [60, "+1 hour"],
  [300, "+5 hours"],
  [1440, "+1 day"],
  [10080, "+1 week"],
];

export function Simulation() {
  const info = useLive(api.simInfo);
  const act = useAction();
  if (info.error) return <ErrorState message={info.error} />;
  const d = info.data;
  return (
    <>
      <PageTitle title="Simulation" description="Development mode with synthetic providers and a controllable clock. Real providers are never contacted and tasks never execute." />
      {!d ? (
        <Skeleton className="h-32 w-full" />
      ) : (
        <div className="flex flex-col gap-6">
          <section>
            <SectionHeader title="Scenario" description="Loading a scenario replaces simulation data with 30 days of synthetic history." />
            <Panel className="divide-y divide-line px-4">
              <SettingRow label="Current scenario">
                <select
                  aria-label="Scenario"
                  className={inputClass}
                  value={d.scenario ?? ""}
                  onChange={(e) => void act.run(async () => { await api.simSetScenario(e.target.value as Scenario); info.reload(); })}
                >
                  {d.scenarios.map(([id, label]) => (
                    <option key={id} value={id}>
                      {label}
                    </option>
                  ))}
                </select>
              </SettingRow>
            </Panel>
          </section>
          <section>
            <SectionHeader title="Clock" description="Advancing time steps the synthetic world: usage accrues during simulated working hours, windows reset, and the scheduler runs." />
            <Panel className="px-4 py-3">
              <div className="tnum mb-3 text-[13px]">
                Simulated time: <span className="font-medium">{new Date(d.now).toLocaleString()}</span>
              </div>
              <div className="flex flex-wrap gap-1.5">
                {STEPS.map(([m, label]) => (
                  <Button key={m} size="sm" pending={act.pending} onClick={() => void act.run(async () => { await api.simAdvance(m); info.reload(); })}>
                    {label}
                  </Button>
                ))}
              </div>
              {act.error && <p className="mt-2 text-xs text-bad">{act.error}</p>}
            </Panel>
          </section>
        </div>
      )}
    </>
  );
}
