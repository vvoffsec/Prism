import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

function check(
  t, profile, uiOnly = false, mode = "", engine = 0, overlap = 2, trace = {},
) {
  const dir = mkdtempSync(join(tmpdir(), "prism-samples-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const file = join(dir, "test.csv");
  const rows = [
    "time,processes,appMiB,cliMiB,engineMiB,privateMiB,cpu,gpuMiB,dedicatedMiB,workers,running,repairs",
  ];
  for (let i = uiOnly ? 0 : -3; i <= 75; i++) {
    const active =
      uiOnly || mode === "--integration"
        ? 0
        : ((mode === "--hosted" ? [1, 2, 3] : [1, 2, 4])[i + 3] ?? 0);
    const app = i < 15 && mode !== "--recovery" ? 300 : profile(i);
    if (app === null) continue;
    const row = [
      new Date((i + 3) * 1000).toISOString(),
      7,
      app,
      active * 100,
      active ? engine : 0,
      350,
      0,
      20,
      0,
      mode === "--hosted" ? Math.min(active, 2) : active,
      active,
      mode === "--panel_live" && active === 2 ? overlap : 0,
    ];
    trace.edit?.(i, row);
    rows.push(row.join(","));
  }
  writeFileSync(file, rows.join("\n"));
  return spawnSync(
    process.execPath,
    [
      fileURLToPath(new URL("./report.mjs", import.meta.url)),
      file,
      ...(uiOnly ? ["--ui-only"] : mode ? [mode] : []),
      ...(trace.marker === undefined ? [] : [String(trace.marker)]),
    ],
    { encoding: "utf8" },
  );
}
test("integration measures the minute after the marker and rejects late or provider activity", (t) => {
  const run = (profile = () => 64.2, trace = {}) =>
    check(t, profile, false, "--integration", 0, 0, { marker: 3000, ...trace });
  const valid = run(undefined, {
    edit(i, row) {
      if (i < 0) row[10] = 1; // Git active until the completion marker.
    },
  });
  assert.equal(valid.status, 0, valid.stderr);
  assert.match(valid.stdout, /64\.2/);
  const atLimit = run(() => 100);
  assert.notEqual(atLimit.status, 0);
  assert.notEqual(run((i) => (i === 15 ? 200 : 50)).status, 0);
  assert.notEqual(run((i) => (i === 75 ? 200 : 50)).status, 0);
  assert.notEqual(run((i) => (i % 3 === 0 ? 64 : null)).status, 0);
  assert.notEqual(run((i) => (i > 20 && i < 24 ? null : 55)).status, 0);
  for (const marker of [undefined, "NaN", "3e3", 4000])
    assert.notEqual(run(undefined, { marker }).status, 0);
  for (const [when, column] of [[-1, 3], [-1, 4], [1, 9], [0, 10], [75, 10]]) {
    const result = run(undefined, {
      edit(i, row) {
        if (i === when) row[column] = 1;
      },
    });
    assert.notEqual(result.status, 0);
  }
});
test("100 MiB mean allows short excursions and ignores warm-up and commit", (t) => {
  const r = check(t, (i) => (i % 2 ? 130 : 70));
  assert.equal(r.status, 0, r.stderr);
});
test("use the unrounded mean even when displayed as 100.0", (t) => {
  const r = check(t, () => 100.01);
  assert.equal(r.status, 1);
  assert.match(r.stderr, /averaged over 100/);
});
test("a 200 MiB spike still fails a passing mean", (t) => {
  const r = check(t, (i) => (i === 15 ? 200 : 60));
  assert.equal(r.status, 1);
  assert.match(r.stderr, /reached 200/);
});
test("recovery checks app peaks between workers without counting local weights", (t) => {
  const recovery = (f) => check(t, f, false, "--recovery", 5300);
  const pass = recovery(() => 64);
  assert.equal(pass.status, 0, pass.stderr);
  assert.match(pass.stdout, /Recovery app peak/);
  const spike = recovery((i) => (i === 2 ? 2038 : 64));
  assert.equal(spike.status, 1);
  assert.match(spike.stderr, /Recovery app reached 200/);
  assert.match(
    recovery((i) => (i > 0 && i < 6 ? null : 64)).stderr,
    /Gap in recovery sampling/,
  );
  assert.match(recovery(() => 101).stderr, /averaged over 100/);
});
test("missing idle samples cannot hide a spike", (t) => {
  const r = check(t, (i) => (i > 22 && i < 31 ? null : 60));
  assert.equal(r.status, 1);
  assert.match(r.stderr, /Gap in idle/);
});
test("UI-only mode labels samples and still enforces the mean", (t) => {
  const pass = check(t, () => 90, true);
  assert.equal(pass.status, 0, pass.stderr);
  assert.match(pass.stdout, /UI-only/);
  assert.equal(check(t, () => 105, true).status, 1);
});
test("provider and GGUF profiles enforce the same idle gates", (t) => {
  for (const mode of ["--hosted", "--local", "--observation", "--cleanup", "--retention", "--project_files", "--ownership", "--sources", "--toolchains", "--auto_files", "--file_expiry", "--verification"]) {
    const engine = mode === "--local" ? 4100 : 0;
    const result = check(t, () => 68, false, mode, engine);
    assert.equal(result.status, 0, result.stderr);
    assert.equal(check(t, () => 101, false, mode, engine).status, 1);
  }
  assert.match(check(t, () => 68, false, "--local").stderr, /No local engine/);
});
test("review load needs local inference, two concurrent repairs and a passing idle minute", (t) => {
  const panel = (idle, engine, overlap) =>
    check(t, () => idle, false, "--panel_live", engine, overlap);
  const pass = panel(66, 3800, 2);
  assert.equal(pass.status, 0, pass.stderr);
  assert.match(panel(66, 3800, 1).stderr, /parallel repairs/);
  assert.match(panel(66, 0, 2).stderr, /local engine/);
  assert.match(panel(101, 3800, 2).stderr, /averaged over 100/);
});
