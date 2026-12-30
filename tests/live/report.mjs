// Summarize the first uninterrupted idle minute, after allowing 15 s for cleanup.
import { readFileSync } from "node:fs";
import assert from "node:assert/strict";

const [header, ...rows] = readFileSync(process.argv[2], "utf8")
  .trim()
  .replaceAll('"', "")
  .split(/\r?\n/)
  .map((line) => line.split(","));
assert.deepEqual(header.slice(0, 11), [
  "time",
  "processes",
  "appMiB",
  "cliMiB",
  "engineMiB",
  "privateMiB",
  "cpu",
  "gpuMiB",
  "dedicatedMiB",
  "workers",
  "running",
]);
const samples = rows.map(([time, ...counters]) => {
  const [processes, app, cli, engine, commit, cpu, gpu, , workers, running] =
    counters.map(Number);
  return {
    time: Date.parse(time),
    processes,
    app,
    cli,
    engine,
    commit,
    total: app + cli + engine,
    cpu,
    gpu,
    workers,
    running,
  };
});
function describe(label, set) {
  assert(set.length, "Missing samples for " + label);
  const mean = (key) => set.reduce((sum, x) => sum + x[key], 0) / set.length;
  const peak = (key) => Math.max(...set.map((x) => x[key]));
  return {
    label,
    n: set.length,
    app: mean("app").toFixed(1),
    total: mean("total").toFixed(1),
    peak: peak("total").toFixed(1),
    commit: mean("commit").toFixed(1),
    cpu: mean("cpu").toFixed(3),
    gpuPeak: peak("gpu").toFixed(1),
  };
}
const workloads = [1, 2, 4].map((count) =>
  describe(
    count,
    samples.filter((x) => x.workers === count),
  ),
);
const tail = samples.slice(
  1 + samples.findLastIndex((x) => x.running || x.cli || x.engine),
);
assert(
  tail.length && tail.at(-1).time - tail[0].time >= 75000,
  "Leave the window open for at least 75 seconds after the last worker.",
);
const idle = tail.filter((x) => {
  const elapsed = x.time - tail[0].time;
  return elapsed >= 15000 && elapsed < 75000;
});
assert(idle.length >= 30, "Insufficient idle sampling");
console.table([...workloads, describe("idle", idle)]);
if (idle.some((x) => x.total >= 200)) {
  console.error("Idle working set reached 200 MiB.");
  process.exitCode = 1;
}
