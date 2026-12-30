import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
export type Project = {
  id: string;
  root: string;
  name: string;
  head: string;
  notes: string;
  seen: number;
  limit: number;
};
export type Item = { title: string; prompt: string; after: number[] };
export type Route = {
  model: string;
  local: boolean;
  engine?: string | null;
  weights?: string | null;
};
export type Job = {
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
  projects: Project[];
  jobs: Job[];
  theme: string;
  revision: number;
  engine: string | null;
  weights: string | null;
  releases: Release[];
  later: Record<string, string>;
  capacity?: {
    models?: string[];
    checked: number;
    windows: [number, number | null, number | null][];
  };
};
export type Snapshot = { db: DB; worktrees: string };
export type Action =
  | { kind: "add" | "usage" | "updates" | "engine" | "weights" }
  | {
      kind:
        "open" | "stop" | "inspect" | "archive" | "retry" | "remove" | "accept";
      id: string;
    }
  | { kind: "theme"; dark: boolean }
  | { kind: "settings"; id: string; notes: string; limit: number }
  | { kind: "plan"; id: string; prompt: string; model: string; base: string }
  | { kind: "approve"; id: string; items: Item[]; route: Route }
  | { kind: "reply"; id: string; text: string }
  | { kind: "decide"; id: string; token: string; allow: boolean }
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
  ["Approval", "Running", "Checking", "Starting"].includes(j.state);
export const waiting = (j: Job) =>
  [
    "Approval",
    "Held",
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
