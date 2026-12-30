// Offline IPC test using the transcript produced by either fixture.
import { spawn } from "node:child_process";
import { readFileSync } from "node:fs";
import { resolve, join } from "node:path";
import { once } from "node:events";
import { setTimeout as wait } from "node:timers/promises";
import assert from "node:assert/strict";

const dir = join(
  process.env.LOCALAPPDATA,
  process.argv.includes("--blood")
    ? "dev.prism.bloodtest"
    : "dev.prism.phaseonetest",
);
assert.equal(
  readFileSync(join(dir, "fixture.marker"), "utf8"),
  "Prism live test",
);
const jobs = JSON.parse(readFileSync(join(dir, "state.json"))).jobs.filter(
  (j) => !j.planner,
);
assert.equal(jobs.length, 6);
const rows = jobs.map((j) => {
  assert.match(j.id, /^[a-f0-9]{32}$/);
  const { entries } = JSON.parse(
    readFileSync(join(dir, "chats", j.id + ".json")),
  );
  return [
    j.title,
    j.state,
    "prism/" + j.id,
    ...entries
      .slice(-30)
      .flatMap((e) => [
        e.kind,
        e.text.slice(0, 768),
        e.detail.slice(0, 512),
        e.status,
      ]),
    "",
  ];
});
const cwd = resolve("blood.local/live");
const ui = spawn(join(cwd, "Prism-Live.exe"), [], {
  cwd,
  windowsHide: true,
  stdio: ["pipe", "pipe", "inherit"],
});
const done = once(ui, "exit");
const received = [];
ui.stdout.on("data", (b) => received.push(...b));
async function frame(mode, workers) {
  const body = Buffer.from(
    [
      mode === "capture" ? "6" : "0",
      mode,
      "Saved run    /    Six worker transcripts    /    No active Codex sessions",
      ...workers.flat(),
    ]
      .map((s) => s.replace(/[\x00-\x1f]/g, " "))
      .join("\n") + "\n",
  );
  const header = Buffer.alloc(4);
  header.writeUInt32LE(body.length);
  ui.stdin.write(header);
  ui.stdin.write(body.subarray(0, 14));
  await wait(100);
  ui.stdin.write(body.subarray(14));
}
const timeout = setTimeout(() => ui.kill(), 15000);
try {
  await frame("1", rows.slice(0, 2));
  await wait(1600);
  await frame("1", rows);
  await wait(2400);
  await frame("capture", rows);
  assert.equal((await done)[0], 0);
  assert(received.every((c) => c >= 16 && c <= 21));
  assert(new Set(received).size >= 4);
  console.log(
    "Presented worker indexes",
    received.map((c) => c - 16),
  );
} finally {
  clearTimeout(timeout);
  if (ui.exitCode === null) ui.kill();
}
