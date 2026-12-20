// Typed wrappers around Tauri commands. The UI never computes business
// logic; it asks the Rust core.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  AppInfo,
  AppSettings,
  Dashboard,
  ImportRecord,
  InsightsBundle,
  InstallPreview,
  ProviderDetail,
  Scenario,
  ScheduleBundle,
  ScheduleMode,
  ScheduleOverride,
  SimInfo,
  TaskDef,
  TaskRecommendation,
  TaskRun,
  TaskView,
  TemplateInfo,
  UpdateInfo,
  Timeline,
  WorkSchedule,
} from "./types";

export const api = {
  dashboard: () => invoke<Dashboard>("get_dashboard"),
  refresh: () => invoke<void>("refresh_now"),
  providers: () => invoke<ProviderDetail[]>("get_providers"),
  redetect: () => invoke<void>("redetect_providers"),
  claudePreview: () => invoke<InstallPreview>("claude_preview_install"),
  claudeApply: (preview: InstallPreview) =>
    invoke<{ settingsPath: string; backupPath: string | null }>("claude_apply_install", { preview }),
  claudeRemove: () => invoke<{ settingsChanged: boolean; message: string }>("claude_remove_install"),
  schedule: (scope: string) => invoke<ScheduleBundle>("get_schedule", { scope }),
  saveSchedule: (scope: string, schedule: WorkSchedule) => invoke<void>("save_schedule", { scope, schedule }),
  clearSchedule: (scope: string) => invoke<void>("clear_schedule", { scope }),
  setScheduleMode: (mode: ScheduleMode) => invoke<void>("set_schedule_mode", { mode }),
  upsertOverride: (item: ScheduleOverride) => invoke<void>("upsert_override", { item }),
  deleteOverride: (date: string) => invoke<void>("delete_override", { date }),
  setVacation: (range: [string, string] | null) => invoke<void>("set_vacation", { range }),
  setPause: (until: string | null) => invoke<void>("set_pause", { until }),
  pauseUntilTomorrow: () => invoke<string>("pause_until_tomorrow"),
  tasks: () => invoke<TaskView[]>("list_tasks"),
  templates: () => invoke<TemplateInfo[]>("task_templates"),
  saveTask: (task: TaskDef) => invoke<number>("save_task", { task }),
  deleteTask: (id: number) => invoke<void>("delete_task", { id }),
  setTaskEnabled: (id: number, enabled: boolean) => invoke<void>("set_task_enabled", { id, enabled }),
  runTaskNow: (id: number) => invoke<void>("run_task_now", { id }),
  taskRuns: (taskId: number | null, limit = 50) => invoke<TaskRun[]>("task_runs", { taskId, limit }),
  openReport: (runId: number) => invoke<void>("open_report", { runId }),
  openDataFolder: () => invoke<void>("open_data_folder"),
  recommendations: () => invoke<TaskRecommendation[]>("get_recommendations"),
  applyRecommendation: (taskId: number, timeMin: number) =>
    invoke<void>("apply_recommendation", { taskId, timeMin }),
  timeline: (date: string | null) => invoke<Timeline>("get_timeline", { date }),
  insights: (rangeDays: number) => invoke<InsightsBundle>("get_insights", { rangeDays }),
  settings: () => invoke<AppSettings>("get_settings"),
  saveSettings: (settings: AppSettings) => invoke<void>("save_settings", { settings }),
  launchAtLogin: () => invoke<boolean>("get_launch_at_login"),
  setLaunchAtLogin: (enabled: boolean) => invoke<void>("set_launch_at_login", { enabled }),
  exportData: (path: string) => invoke<number>("export_data", { path }),
  deleteAllData: () => invoke<void>("delete_all_data"),
  appInfo: () => invoke<AppInfo>("app_info"),
  openMain: (section?: string) => invoke<void>("open_main", { section: section ?? null }),
  hidePopover: () => invoke<void>("hide_popover"),
  quit: () => invoke<void>("quit_app"),
  setUiVisible: () => invoke<void>("set_ui_visible"),
  simInfo: () => invoke<SimInfo>("sim_info"),
  simSetScenario: (scenario: Scenario) => invoke<void>("sim_set_scenario", { scenario }),
  simAdvance: (minutes: number) => invoke<string>("sim_advance", { minutes }),
  importHistory: () => invoke<ImportRecord>("import_history"),
  historyImportStatus: () => invoke<ImportRecord | null>("history_import_status"),
  checkUpdate: () => invoke<UpdateInfo>("check_update"),
  installUpdate: () => invoke<void>("install_update"),
};

export function onStateChanged(cb: () => void): Promise<UnlistenFn> {
  return listen("state-changed", () => cb());
}

export function onNavigate(cb: (section: string) => void): Promise<UnlistenFn> {
  return listen<string>("navigate", (e) => cb(e.payload));
}

export function errorMessage(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  return "Something went wrong.";
}
