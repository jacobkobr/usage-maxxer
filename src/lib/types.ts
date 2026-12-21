// Mirrors of the Rust types serialized by the backend (see crates/core).
// Field names follow serde's camelCase / snake_case renames exactly.

export type ProviderId = "claude" | "codex";
export type WindowKind = "short_term" | "weekly" | "other";
export type WindowState = "active" | "reset" | "no_reset" | "not_started" | "unknown";
export type Freshness = "live" | "recent" | "stale" | "unknown";
export type DataSource = "claude_status_line" | "codex_app_server" | "codex_notification" | "simulation" | "codex_session_log";
export type Support = "supported" | "unsupported" | "conditional";

export type ConnectionState =
  | { state: "not_installed" }
  | { state: "not_configured" }
  | { state: "not_authenticated" }
  | { state: "waiting" }
  | { state: "connected" }
  | { state: "unsupported"; detail: string }
  | { state: "error"; detail: string };

export interface Capabilities {
  onDemandUsage: Support;
  passiveUsage: Support;
  pushUpdates: Support;
  shortTermWindow: Support;
  weeklyWindow: Support;
  headlessTasks: Support;
  requiresActiveSession: boolean;
}

export interface ProviderStatus {
  provider: ProviderId;
  displayName: string;
  installed: boolean;
  executable: string | null;
  version: string | null;
  connection: ConnectionState;
  plan: string | null;
  capabilities: Capabilities;
  lastObservationAt: string | null;
  lastError: string | null;
  simulated: boolean;
}

export interface WindowView {
  provider: ProviderId;
  windowId: string;
  kind: WindowKind;
  durationMinutes: number | null;
  usedPercent: number | null;
  resetAt: string | null;
  observedAt: string;
  source: DataSource;
  state: WindowState;
  freshness: Freshness;
  remainingPercent: number | null;
  currentUsedPercent: number | null;
  ageSeconds: number;
}

export interface Pace {
  perHour: number;
  basisMinutes: number;
  samples: number;
}

export type ShortTermForecast =
  | { kind: "insufficient_data"; reason: string }
  | { kind: "idle" }
  | { kind: "exhausted"; reset_at: string | null }
  | { kind: "runs_out"; at: string; minutes: number; pace: Pace }
  | { kind: "lasts_until_reset"; projected_used_at_reset: number; pace: Pace };

export type WeeklyForecast =
  | { kind: "insufficient_data"; reason: string }
  | { kind: "runs_out"; at: string; per_day: number }
  | { kind: "lasts_until_reset"; projected_used_at_reset: number; per_day: number }
  | { kind: "exhausted"; reset_at: string | null };

export interface ProviderDashboard {
  status: ProviderStatus;
  windows: WindowView[];
  shortTerm: WindowView | null;
  weekly: WindowView | null;
  shortForecast: ShortTermForecast | null;
  weeklyForecast: WeeklyForecast | null;
}

export interface Interval {
  start: string;
  end: string;
}

export type TaskAction = "run" | "remind";
export type SchedulingMode = "manual" | "assisted" | "adaptive" | "dynamic";
export type TaskTemplate =
  | "commit_summary"
  | "task_review"
  | "ci_failures"
  | "pull_request_review"
  | "morning_briefing"
  | "custom";

export interface NextTask {
  taskId: number;
  name: string;
  provider: ProviderId;
  at: string;
  action: TaskAction;
}

export interface Dashboard {
  now: string;
  simulated: boolean;
  providers: ProviderDashboard[];
  nextTask: NextTask | null;
  pausedUntil: string | null;
  onVacation: boolean;
  todayWork: Interval[];
  nextWork: Interval | null;
  timezone: string;
}

export interface WorkSession {
  startMin: number;
  endMin: number;
}

export interface DaySchedule {
  enabled: boolean;
  sessions: WorkSession[];
}

export interface WorkSchedule {
  timezone: string | null;
  days: DaySchedule[];
}

export type OverrideKind = { kind: "off" } | { kind: "custom"; sessions: WorkSession[] };

export interface ScheduleOverride {
  date: string;
  kind: OverrideKind;
  note: string | null;
}

export interface AvailabilityState {
  vacation: [string, string] | null;
  pausedUntil: string | null;
}

export interface ScheduleBundle {
  scope: string;
  schedule: WorkSchedule;
  isCustom: boolean;
  overrides: ScheduleOverride[];
  availability: AvailabilityState;
  effectiveTimezone: string;
  systemTimezone: string;
  mode: ScheduleMode;
  learned: LearnedSchedule | null;
}

export type ScheduleMode = "auto" | "manual";

export interface LearnedSchedule {
  schedule: WorkSchedule;
  activeDays: number;
  from: string;
  to: string;
  generatedAt: string;
}

export interface TaskDef {
  id: number;
  name: string;
  provider: ProviderId;
  template: TaskTemplate;
  prompt: string;
  workingDir: string | null;
  timeMin: number;
  weekdays: boolean[];
  timezone: string | null;
  mode: SchedulingMode;
  bounds: [number, number] | null;
  estimatedCostPercent: number | null;
  action: TaskAction;
  enabled: boolean;
  catchUpMinutes: number;
  timeoutMinutes: number;
  maxRunsPerDay: number;
}

export type PrimerDecision =
  | { kind: "runNow"; gainMinutes: number; explanation: string }
  | { kind: "wait"; at: string; gainMinutes: number; explanation: string }
  | { kind: "idle"; reason: string };

export interface TaskPlan {
  taskId: number;
  decision: PrimerDecision;
  nextAt: string | null;
  runsToday: number;
  maxRuns: number;
}

export type RunStatus =
  | "scheduled"
  | "running"
  | "succeeded"
  | "failed"
  | "skipped"
  | "missed"
  | "reminded"
  | "timed_out";

export interface TaskRun {
  id: number;
  taskId: number;
  scheduledFor: string;
  trigger: string;
  status: RunStatus;
  startedAt: string | null;
  finishedAt: string | null;
  exitCode: number | null;
  usageBefore: number | null;
  usageAfter: number | null;
  reportPath: string | null;
  message: string | null;
}

export interface TaskView {
  task: TaskDef;
  nextAt: string | null;
  lastRun: TaskRun | null;
  running: boolean;
  explanation: string;
  plan: TaskPlan | null;
}

export interface TemplateInfo {
  template: TaskTemplate;
  label: string;
  prompt: string;
}

export type Confidence = "low" | "medium" | "high";
export type Verdict = "change" | "keep" | "suggestion";

export interface CandidateEval {
  timeMin: number;
  expectedLostMinutes: number;
  taskBlocked: boolean;
}

export interface Rejection {
  timeMin: number | null;
  reason: string;
}

export interface Recommendation {
  verdict: Verdict;
  baselineTimeMin: number;
  recommendedTimeMin: number;
  baselineLostMinutes: number;
  recommendedLostMinutes: number;
  noTaskLostMinutes: number;
  improvementMinutes: number;
  improvementRatio: number;
  confidence: Confidence;
  weeklyBottleneck: boolean;
  explanation: string;
  rejected: Rejection[];
  candidates: CandidateEval[];
  horizonDays: number;
}

export interface TaskRecommendation {
  taskId: number;
  taskName: string;
  provider: ProviderId;
  recommendation: Recommendation | null;
  unavailableReason: string | null;
  bounds: [number, number];
  profileDays: number;
  coldStart: boolean;
}

export interface TimelineWindow {
  provider: ProviderId;
  start: string;
  end: string;
  kind: string;
}

export interface TimelineTask {
  taskId: number;
  name: string;
  provider: ProviderId;
  at: string;
  recommendedAt: string | null;
}

export interface Timeline {
  date: string;
  start: string;
  end: string;
  timezone: string;
  work: Interval[];
  windows: TimelineWindow[];
  tasks: TimelineTask[];
  now: string;
}

export interface DailyPoint {
  date: string;
  provider: ProviderId;
  shortTerm: number;
  weekly: number;
  interruptionMinutes: number;
}

export interface ExhaustionEvent {
  provider: ProviderId;
  windowId: string;
  at: string;
  resetAt: string | null;
  workMinutesLost: number;
}

export interface ProviderTotals {
  provider: ProviderId;
  shortTerm: number;
  weekly: number;
  exhaustions: number;
  interruptionMinutes: number;
  previousShortTerm: number;
}

export interface Insights {
  rangeDays: number;
  daily: DailyPoint[];
  heatmap: number[][];
  exhaustions: ExhaustionEvent[];
  typicalExhaustionMinute: number | null;
  providers: ProviderTotals[];
  forecastAccuracy: { resolved: number; correct: number; accuracy: number | null };
  dayActivity: {
    date: string;
    provider: ProviderId;
    first: string;
    last: string;
    observedBuckets: number;
    inferredBuckets: number;
  }[];
  beforeNoonShare: number | null;
  daysWithData: number;
}

export interface HourlyProfile {
  rate: number[][];
  daysObserved: number;
  dailyCv: number;
  meanActiveDay: number;
  weeklyPerShort: number | null;
  coldStart: boolean;
}

export interface DailyTokens {
  provider: ProviderId;
  date: string;
  source: "codex_account" | "claude_transcripts" | string;
  tokens: number;
}

export interface ImportSummary {
  codexReadings: number;
  codexRowsAdded: number;
  codexActiveDays: number;
  codexTokenDays: number;
  claudeMessages: number;
  claudeActiveDays: number;
  claudeTokenDays: number;
  earliest: string | null;
  latest: string | null;
  filesScanned: number;
  bytesScanned: number;
  notes: string[];
}

export interface ImportRecord {
  importedAt: string;
  durationMs: number;
  summary: ImportSummary;
  lastSyncedAt: string | null;
}

export interface InsightsBundle {
  insights: Insights;
  dailyTokens: DailyTokens[];
  profiles: [ProviderId, HourlyProfile][];
  timezone: string;
}

export type IntegrationStateName = "installed" | "not_installed" | "replaced" | "settings_unreadable";

export interface IntegrationStatus {
  state: IntegrationStateName;
  settingsPath: string | null;
  currentStatusLine: unknown;
  chainedCommand: string | null;
}

export interface InstallPreview {
  settingsPath: string;
  settingsExists: boolean;
  settingsHash: string;
  currentStatusLine: unknown;
  newStatusLine: unknown;
  chainedCommand: string | null;
  notes: string[];
}

export interface ProviderDetail {
  status: ProviderStatus;
  claudeIntegration: IntegrationStatus | null;
  helperCommand: string | null;
  troubleshooting: string[];
}

export interface NotificationPrefs {
  enabled: boolean;
  thresholds: number[];
  weeklyThresholds: number[];
  predictedExhaustion: boolean;
  exhaustionLeadMinutes: number;
  resets: boolean;
  taskUpcoming: boolean;
  taskUpcomingMinutes: number;
  taskFailed: boolean;
  providerDisconnected: boolean;
  quietHours: [number, number] | null;
}

export interface PlannerSettings {
  horizonDays: number;
  minImprovementMinutes: number;
  minImprovementRatio: number;
  minConfidence: Confidence;
  defaultLeadMinutes: number;
  adaptiveMaxShift: number;
}

export type Theme = "system" | "light" | "dark";

export interface AppSettings {
  startMinimized: boolean;
  theme: Theme;
  trayMetric: "short_term" | "weekly" | "plain";
  trayProvider: "auto" | ProviderId;
  notifications: NotificationPrefs;
  retention: { observationsDays: number; runsDays: number };
  planner: PlannerSettings;
  minShortTermRemaining: number;
  minWeeklyRemaining: number;
  codexIdlePollMinutes: number;
  claudeEnabled: boolean;
  codexEnabled: boolean;
  onboarded: boolean;
  autoUpdateCheck: boolean;
}

export interface UpdateInfo {
  currentVersion: string;
  available: string | null;
  notes: string | null;
  checkedAt: string;
}

export interface AppInfo {
  name: string;
  version: string;
  dataDir: string;
  databaseBytes: number;
  simulated: boolean;
  platform: string;
  counts: Record<string, number>;
}

export type Scenario =
  | "both_connected"
  | "claude_only"
  | "codex_only"
  | "no_providers"
  | "active_window"
  | "no_active_window"
  | "weekly_only"
  | "nearly_exhausted"
  | "fully_exhausted"
  | "stale_data"
  | "disconnected"
  | "irregular_hours"
  | "heavy_weekend"
  | "woke_after_task";

export interface SimInfo {
  scenario: Scenario | null;
  now: string;
  scenarios: [Scenario, string][];
}
