import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
export type Project = {
  direct?: boolean;
  id: string;
  root: string;
  name: string;
  head: string;
  notes: string;
  seen: number;
  limit: number;
  routing: { revision: number; current: Rules; previous: Rules | null };
};
export type Lane = {
  id: string;
  cli: string;
  label: string;
  model: string;
  unavailable: string | null;
};
export type Rule = { phrases: string; mode: string; enabled: boolean };
export type Rules = {
  rows: Rule[];
  ai_project: boolean;
  local_workers: "off" | "manual" | "rules";
};
export type Decision = {
  target_cli: string;
  mode: string;
  route: Route;
  source: "manual" | "kev" | "rule" | "default";
  revision: number;
  reason: string;
  blocked: string | null;
  risk_level: "low" | "medium" | "high";
  needs_security_audit: boolean;
  confidence: number | null;
};
export const preview = (
  project: string,
  parent: string | null,
  items: Item[],
  choices: (string | null)[],
  draft: Rules | null,
) => invoke<Decision[]>("preview", { project, parent, items, choices, draft });
export type Item = { title: string; prompt: string; after: number[] };
export type Route = {
  model: string;
  local: boolean;
  engine?: string | null;
  weights?: string | null;
};
export type Job = {
  evidence?: { head: string; problem: string; result: string; reviewed_by: string[] };
  observations?: {
    attempt: string;
    scratch: string | null;
    complete: boolean;
    succeeded: boolean;
    added: number;
    changed: number;
    missing: number;
    scratch_files: number;
    scratch_bytes: number;
    output_hints: number;
    skipped: number;
    samples: string[];
  }[];
  reset?: number | null;
  id: string;
  project: string;
  parent: string;
  planner: boolean;
  title: string;
  prompt: string;
  detail: string;
  state: string;
  session?: string | null;
  followup?: string | null;
  route: Route;
  decision?: Decision | null;
  base: string;
  at: number;
  event: number;
  after: string[];
  changes: string;
  archived: boolean;
  approved: boolean;
  removed: boolean;
  plan?: { reply: string; tasks: Item[] };
};
export type Release = {
  name: string;
  installed: string;
  offered: string;
  checked: number;
  url: string;
  status: string;
};
export type DB = {
  profiles?: { name: string; route: Route }[];
  selected_profile?: string | null;
  kev?: string | null;
  kev_generation?: number;
  auto_kev?: boolean;
  auto_resume?: boolean;
  claude_enabled?: boolean;
  allowances?: Record<string, NonNullable<DB["capacity"]>>;
  projects: Project[];
  jobs: Job[];
  theme: string;
  revision: number;
  engine: string | null;
  weights: string | null;
  releases: Release[];
  updates?: Record<string, { version: string; status: string }>;
  installing?: string;
  later: Record<string, string>;
  capacity?: {
    models?: string[];
    checked: number;
    windows: [number, number | null, number | null][];
  };
};
export type Snapshot = {
  defaults: Rules;
  lanes: Lane[];
  db: DB;
  worktrees: string;
};
export type Action =
  | { kind: "providerUsage"; cli: string }
  | { kind: "autoResume" | "autoKev" | "enableClaude"; enabled: boolean }
  | { kind: "installKev"; download: boolean }
  | {
      kind: "askKev";
      project: string;
      parent: string | null;
      items: Item[];
      draft: Rules | null;
    }
  | { kind: "saveProfile"; name: string; approved: boolean }
  | { kind: "selectProfile"; name: string }
  | { kind: "downloadEngine"; backend: string }
  | {
      kind: "proposeRules";
      id: string;
      revision: number;
      rules: Rules;
      text: string;
    }
  | { kind: "add" | "usage" | "updates" | "engine" | "weights" }
  | {
      kind:
        | "open"
        | "pause"
        | "stop"
        | "inspect"
        | "archive"
        | "retry"
        | "remove"
        | "checkPatch"
        | "accept";
      id: string;
    }
  | { kind: "theme"; dark: boolean }
  | { kind: "settings"; id: string; notes: string; limit: number }
  | { kind: "plan"; id: string; prompt: string; model: string; base: string }
  | {
      kind: "approve";
      id: string;
      items: Item[];
      selections: { choice: string | null; expected: Decision }[];
      confirm_risk: boolean;
    }
  | { kind: "saveRules"; id: string; revision: number; rules: Rules }
  | { kind: "reply"; id: string; text: string }
  | { kind: "decide"; id: string; token: string; allow: boolean }
  | { kind: "update"; name: string; version: string; immediate: boolean }
  | { kind: "later"; name: string };
export type Entry = {
  id: string;
  kind:
    "user" | "assistant" | "command" | "edit" | "tool" | "notice" | "decision";
  text: string;
  detail: string;
  status: string;
  at: number;
};
export type Chat = {
  entries: Entry[];
  cut: boolean;
  requests: {
    token: string;
    kind: "command" | "edit";
    action: string;
    reason: string;
    cwd: string;
  }[];
};
export const conversation = (id: string) =>
  invoke<Chat>("conversation", { id });
export const onChat = (id: string, read: () => void) =>
  listen<string>("chat", (e) => {
    if (e.payload === id) read();
  });
export const action = (action: Action) => invoke<string>("act", { action });
export const snapshot = () => invoke<Snapshot>("snapshot");
export const memoryHint = (idle: boolean) =>
  invoke<void>("memory_hint", { idle }).catch((error) =>
    console.warn("WebView memory hint unavailable", error),
  );
export async function connect(refresh: () => void, fault: (s: string) => void) {
  await listen("changed", refresh);
  await listen<string>("fault", (e) => fault(e.payload));
  refresh();
}
export const live = (j: Job) =>
  ["Approval", "Running", "Checking", "Starting", "Testing"].includes(j.state);
export const waiting = (j: Job) =>
  [
    "Approval",
    "Held",
    "Waiting",
    "Failed",
    "Interrupted",
    "Proposed",
    "No changes",
  ].includes(j.state);
export const stamp = (s: number) =>
  new Date(s * 1000).toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    hour: "numeric",
    minute: "2-digit",
  });
