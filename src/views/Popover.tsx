import { useEffect, useState } from "react";
import { CalendarClock, ExternalLink, Pause, Play, RefreshCw, Settings } from "lucide-react";
import { api } from "../lib/api";
import { useAction, useLive, useNow } from "../lib/hooks";
import { providerName, relativeDayTime } from "../lib/format";
import { ProviderUsage } from "../components/usage";
import { Button, ErrorState, IconButton, SimulationBanner, Skeleton } from "../components/ui";
import { brand } from "../brand";

export function Popover() {
  const { data, error, reload } = useLive(api.dashboard);
  const now = useNow(1000, data?.simulated ? data.now : null);
  const action = useAction();
  const [spinning, setSpinning] = useState(false);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") void api.hidePopover();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const refresh = () => {
    setSpinning(true);
    void api.refresh().finally(() => setTimeout(() => setSpinning(false), 600));
  };

  const paused = data?.pausedUntil ? new Date(data.pausedUntil) > now : false;

  return (
    <div className="flex h-full flex-col overflow-hidden border border-line bg-surface">
      {data?.simulated && <SimulationBanner compact />}
      <header className="flex h-10 items-center gap-1 border-b border-line px-3">
        <span className="text-[13px] font-semibold">{brand.name}</span>
        <div className="ml-auto flex items-center">
          <IconButton label="Refresh usage" onClick={refresh}>
            <RefreshCw size={14} className={spinning ? "animate-spin [animation-duration:600ms]" : ""} />
          </IconButton>
          <IconButton label="Settings" onClick={() => void api.openMain("settings")}>
            <Settings size={14} />
          </IconButton>
        </div>
      </header>

      <main className="flex-1 overflow-y-auto px-3 py-3">
        {error && <ErrorState message={error} onRetry={reload} />}
        {!data && !error && (
          <div className="flex flex-col gap-5" aria-label="Loading">
            {[0, 1].map((i) => (
              <div key={i} className="flex flex-col gap-2">
                <Skeleton className="h-3 w-24" />
                <Skeleton className="h-1.5 w-full" />
                <Skeleton className="h-1.5 w-full" />
              </div>
            ))}
          </div>
        )}
        {data && (
          <div className="flex flex-col gap-5">
            {data.providers.map((p) => (
              <ProviderUsage key={p.status.provider} p={p} now={now} compact tz={data.timezone} />
            ))}
          </div>
        )}
      </main>

      {data && (
        <footer className="border-t border-line px-3 py-2.5">
          <div className="mb-2 flex items-center gap-2 text-xs">
            <CalendarClock size={13} className="shrink-0 text-ink-3" aria-hidden />
            {data.nextTask ? (
              <span className="min-w-0 truncate text-ink-2">
                <span className="text-ink">{data.nextTask.name}</span> · {providerName(data.nextTask.provider)} ·{" "}
                <span className="tnum">{relativeDayTime(data.nextTask.at, now, data.timezone)}</span>
                {paused && <span className="text-warn"> (paused)</span>}
              </span>
            ) : (
              <span className="text-ink-3">No scheduled tasks</span>
            )}
          </div>
          <div className="flex items-center gap-1.5">
            {paused ? (
              <Button size="sm" pending={action.pending} onClick={() => void action.run(() => api.setPause(null))}>
                <Play size={12} aria-hidden />
                Resume tasks
              </Button>
            ) : (
              <Button size="sm" pending={action.pending} onClick={() => void action.run(api.pauseUntilTomorrow)}>
                <Pause size={12} aria-hidden />
                Pause until tomorrow
              </Button>
            )}
            <Button size="sm" variant="ghost" className="ml-auto" onClick={() => void api.openMain()}>
              Open {brand.name}
              <ExternalLink size={12} aria-hidden />
            </Button>
          </div>
          {action.error && <p className="mt-1 text-2xs text-bad">{action.error}</p>}
        </footer>
      )}
    </div>
  );
}
