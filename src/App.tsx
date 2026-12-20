import { useEffect } from "react";
import { api } from "./lib/api";
import { useLive } from "./lib/hooks";
import type { Theme } from "./lib/types";
import { Popover } from "./views/Popover";
import { MainWindow } from "./views/MainWindow";

export function applyTheme(theme: Theme) {
  const dark = theme === "dark" || (theme === "system" && window.matchMedia("(prefers-color-scheme: dark)").matches);
  document.documentElement.dataset.theme = dark ? "dark" : "light";
}

export function App() {
  const view = new URLSearchParams(window.location.search).get("view") ?? "main";
  const settings = useLive(api.settings);
  const theme = settings.data?.theme ?? "system";

  useEffect(() => {
    applyTheme(theme);
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const on = () => applyTheme(theme);
    mq.addEventListener("change", on);
    return () => mq.removeEventListener("change", on);
  }, [theme]);

  useEffect(() => {
    const onVis = () => void api.setUiVisible().catch(() => {});
    document.addEventListener("visibilitychange", onVis);
    return () => document.removeEventListener("visibilitychange", onVis);
  }, []);

  return view === "popover" ? <Popover /> : <MainWindow />;
}
