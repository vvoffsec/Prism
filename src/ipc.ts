import { Channel, invoke } from "@tauri-apps/api/core";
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
  | { kind: "later"; name: string };
export type Frame = { id: string; bytes: number[] };
export type Key =
  | { kind: "ack" }
  | { kind: "input"; text: string }
  | { kind: "size"; cols: number; rows: number };
export const action = (action: Action) => invoke<string>("act", { action });
export const terminal = (id: string, key: Key) =>
  invoke<void>("terminal", { id, key });
export const snapshot = () => invoke<Snapshot>("snapshot");
export const memoryHint = (idle: boolean) =>
  invoke<void>("memory_hint", { idle }).catch((error) =>
    console.warn("WebView memory hint unavailable", error),
  );
export async function connect(
  refresh: () => void,
  output: (frame: Frame) => void,
  fault: (s: string) => void,
) {
  const channel = new Channel<Frame>();
  channel.onmessage = output;
  await invoke("connect", { channel });
  await listen("changed", refresh);
  await listen<string>("fault", (e) => fault(e.payload));
  refresh();
}
export const live = (j: Job) =>
  ["Running", "Checking", "Starting"].includes(j.state);
export const waiting = (j: Job) =>
  ["Held", "Failed", "Interrupted", "Proposed", "No changes"].includes(j.state);
export const stamp = (s: number) =>
  new Date(s * 1000).toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    hour: "numeric",
    minute: "2-digit",
  });
