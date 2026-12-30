import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

function check(t, profile, uiOnly = false) {
  const dir = mkdtempSync(join(tmpdir(), "prism-samples-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const file = join(dir, "test.csv");
  const rows = [
    "time,processes,appMiB,cliMiB,engineMiB,privateMiB,cpu,gpuMiB,dedicatedMiB,workers,running",
  ];
  for (let i = uiOnly ? 0 : -3; i <= 75; i++) {
    const active = uiOnly ? 0 : ([1, 2, 4][i + 3] ?? 0);
    const app = i < 15 ? 300 : profile(i);
    if (app === null) continue;
    rows.push(
      [
        new Date((i + 3) * 1000).toISOString(),
        7,
        app,
        active * 100,
        0,
        350,
        0,
        20,
        0,
        active,
        active,
      ].join(","),
    );
  }
  writeFileSync(file, rows.join("\n"));
  return spawnSync(
    process.execPath,
    [
      fileURLToPath(new URL("./report.mjs", import.meta.url)),
      file,
      ...(uiOnly ? ["--ui-only"] : []),
    ],
    { encoding: "utf8" },
  );
}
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
