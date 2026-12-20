import { useEffect, useState, type ComponentType } from "react";
import { BarChart3, CalendarClock, FlaskConical, LayoutGrid, Plug, Settings as SettingsIcon } from "lucide-react";
import { api, onNavigate } from "../lib/api";
import { useLive } from "../lib/hooks";
import { SimulationBanner, cx } from "../components/ui";
import { brand } from "../brand";
import { Overview } from "./Overview";
import { Schedule } from "./Schedule";
import { Insights } from "./Insights";
import { Providers } from "./Providers";
import { Settings } from "./Settings";
import { Simulation } from "./Simulation";

export type Section = "overview" | "schedule" | "insights" | "providers" | "settings" | "simulation";

const NAV: { id: Section; label: string; icon: ComponentType<{ size?: number }> }[] = [
  { id: "overview", label: "Overview", icon: LayoutGrid },
  { id: "schedule", label: "Schedule", icon: CalendarClock },
  { id: "insights", label: "Insights", icon: BarChart3 },
  { id: "providers", label: "Providers", icon: Plug },
  { id: "settings", label: "Settings", icon: SettingsIcon },
];

export function MainWindow() {
  const [section, setSection] = useState<Section>(() => {
    const s = new URLSearchParams(window.location.search).get("section");
    return s && ["overview", "schedule", "insights", "providers", "settings", "simulation"].includes(s) ? (s as Section) : "overview";
  });
  const info = useLive(api.appInfo);
  const simulated = info.data?.simulated ?? false;

  useEffect(() => {
    const p = onNavigate((s) => {
      if (["overview", "schedule", "insights", "providers", "settings", "simulation"].includes(s)) setSection(s as Section);
    });
    return () => {
      void p.then((u) => u());
    };
  }, []);

  const nav = simulated ? [...NAV, { id: "simulation" as Section, label: "Simulation", icon: FlaskConical }] : NAV;

  const onKeyNav = (e: React.KeyboardEvent) => {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    e.preventDefault();
    const i = nav.findIndex((n) => n.id === section);
    const next = nav[(i + (e.key === "ArrowDown" ? 1 : nav.length - 1)) % nav.length];
    if (next) {
      setSection(next.id);
      document.getElementById(`nav-${next.id}`)?.focus();
    }
  };

  return (
    <div className="flex h-full flex-col">
      {simulated && <SimulationBanner />}
      <div className="flex min-h-0 flex-1">
        <nav aria-label="Sections" className="flex w-[196px] shrink-0 flex-col border-r border-line bg-raised px-2 py-3" onKeyDown={onKeyNav}>
          <div className="mb-3 px-2 text-[13px] font-semibold">{brand.name}</div>
          <ul className="flex flex-col gap-px" role="tablist" aria-orientation="vertical">
            {nav.map((n) => {
              const Icon = n.icon;
              const active = n.id === section;
              return (
                <li key={n.id}>
                  <button
                    id={`nav-${n.id}`}
                    role="tab"
                    aria-selected={active}
                    tabIndex={active ? 0 : -1}
                    onClick={() => setSection(n.id)}
                    className={cx(
                      "flex h-7 w-full items-center gap-2 rounded-md px-2 text-[13px] transition-colors",
                      active ? "bg-hover text-ink" : "text-ink-2 hover:bg-hover hover:text-ink",
                    )}
                  >
                    <Icon size={14} />
                    {n.label}
                  </button>
                </li>
              );
            })}
          </ul>
          <div className="mt-auto px-2 text-2xs text-ink-3">v{info.data?.version ?? ""}</div>
        </nav>
        <main role="tabpanel" aria-labelledby={`nav-${section}`} className="min-w-0 flex-1 overflow-y-auto">
          <div className="mx-auto max-w-[920px] px-7 py-6">
            {section === "overview" && <Overview onNavigate={setSection} />}
            {section === "schedule" && <Schedule />}
            {section === "insights" && <Insights />}
            {section === "providers" && <Providers />}
            {section === "settings" && <Settings />}
            {section === "simulation" && simulated && <Simulation />}
          </div>
        </main>
      </div>
    </div>
  );
}
