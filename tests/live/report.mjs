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
  const [processes, app, cli, engine, commit, cpu, gpu, , workers, running, repairs = 0] =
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
    repairs,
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
const uiOnly = process.argv[3] === "--ui-only";
if (uiOnly) {
  assert(
    !samples.some((x) => x.workers || x.running || x.cli || x.engine),
    "UI-only session included worker activity",
  );
  console.log("UI-only idle measurement. No hosted load.");
}
// Preflight can finish after a faster provider has already returned.
// Check that all three jobs were in flight, and report only observed overlaps.
const hosted = process.argv[3] === "--hosted";
const observation = ["--observation", "--cleanup", "--retention", "--project_files", "--ownership", "--sources", "--toolchains", "--auto_files", "--file_expiry"].includes(process.argv[3]);
const panel = process.argv[3] === "--panel_live";
const recovery = process.argv[3] === "--recovery";
const integration = process.argv[3] === "--integration";
if (panel) {
  assert.equal(header[11], "repairs");
  assert(samples.some((x) => x.engine && x.workers), "No local engine observed");
  const fixes = samples.filter((x) => x.repairs === 2 && x.workers === 2 && x.cli);
  assert(fixes.length, "No parallel repairs observed");
  console.table([describe("parallel repairs", fixes)]);
}
const verification = process.argv[3] === "--verification";
if (verification) {
  assert(
    samples.some((x) => x.workers === 1 && x.cli > 0),
    "Missing provider sample",
  );
}
if (observation) {
  assert(
    samples.some((x) => x.workers === 4 && x.cli > 0),
    "Missing four concurrent workers and CLI activity",
  );
}
if (hosted) {
  assert(
    samples.some((x) => x.running === 3),
    "Expected three hosted jobs including preflight",
  );
  assert(
    samples.some((x) => x.workers && x.cli),
    "Missing hosted worker processes",
  );
}
const workloads = uiOnly || integration
  ? []
  : (panel || hosted || observation
      ? [1, 2, 3, 4].filter((n) => samples.some((x) => x.workers === n))
      : process.argv[3] === "--local" || recovery || verification
        ? [1]
        : [1, 2, 4]
    ).map((count) =>
      describe(
        count,
        samples.filter((x) => x.workers === count),
      ),
    );
if (process.argv[3] === "--local" || recovery) {
  assert(
    samples.some((x) => x.engine > 0 && x.workers === 1),
    "No local engine observed",
  );
}
for (const [i, sample] of samples.entries()) {
  assert(
    Object.values(sample).every((v) => Number.isFinite(v) && v >= 0) &&
      sample.app > 0 &&
      sample.processes > 0,
    "Invalid process sample",
  );
  if (i) assert(sample.time > samples[i - 1].time, "Out-of-order samples");
  if (recovery && i)
    assert(sample.time - samples[i - 1].time <= 3000, "Gap in recovery sampling");
  if (integration && i)
    assert(sample.time - samples[i - 1].time <= 3000, "Gap in integration sampling");
}
if (recovery) {
  const peak = Math.max(...samples.map((s) => s.app));
  console.log(`Recovery app peak including restarts: ${peak.toFixed(1)} MiB`);
  assert(peak < 200, "Recovery app reached 200 MiB. Inspect the per-process trace.");
}
const marker = Number(process.argv[4]);
if (integration) {
  assert(
    /^[1-9]\d*$/.test(process.argv[4]) &&
      Number.isSafeInteger(marker) && samples[0]?.time <= marker,
    "Missing or invalid integration idle marker",
  );
  assert(
    !samples.some((x) => x.cli || x.engine || x.workers || x.repairs ||
      (x.time >= marker && x.running)),
    "Unexpected provider or late integration activity",
  );
}
const end = samples.findLastIndex((x) => integration
  ? x.time < marker
  : x.running || x.workers || x.cli || x.engine);
const tail = samples.slice(end + 1);
const start = integration ? marker : tail[0]?.time;
if (end >= 0 && tail.length)
  assert(
    tail[0].time - samples[end].time <= 3000,
    "Missing worker exit samples",
  );
assert(
  tail.length && tail.at(-1).time - start >= 75000,
  "Leave the window open for at least 75 seconds after the last worker.",
);
const idle = tail.filter((x) => {
  const elapsed = x.time - start;
  return elapsed >= 15000 && (integration ? elapsed <= 75000 : elapsed < 75000);
});
assert(idle.length >= 30, "Insufficient idle sampling");
for (
  let i = 1;
  i < tail.length && tail[i - 1].time - start < 75000;
  i++
) {
  assert(tail[i].time - tail[i - 1].time <= 3000, "Gap in idle sampling");
}
const mean = idle.reduce((sum, x) => sum + x.total, 0) / idle.length;

console.table([...workloads, describe("idle", idle)]);
if (integration ? mean >= 100 : mean > 100) {
  console.error(integration
    ? "Idle private working set must average below 100 MiB."
    : "Idle private working set averaged over 100 MiB.");
  process.exitCode = 1;
}
if (idle.some((x) => x.total >= 200)) {
  console.error("Idle working set reached 200 MiB.");
  process.exitCode = 1;
}
