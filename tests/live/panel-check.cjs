// Inspect every diff first. Supply the author, packing repair, scheduling
// repair and optionally the combined checkout, in that order.
const assert = require("node:assert/strict");
const path = require("node:path");
const { readFileSync, realpathSync } = require("node:fs");

const roots = process.argv.slice(2).map((arg) => realpathSync.native(arg));
assert([3, 4].includes(roots.length), "Expected three or four worktrees");
assert.equal(new Set(roots).size, roots.length, "Supply different inspected worktrees");
const [author, packing, scheduling, combined] = roots;
if (combined) {
  const priority = (root) => readFileSync(path.join(root, "priority.cjs"));
  assert.deepEqual(priority(combined), priority(author), "Combined checkout changed held priority");
}
const files = ["carton", "manifest", "clock", "window", "priority"];
function source(root, name) {
  return readFileSync(path.join(root, name + ".cjs"), "utf8");
}
for (const root of [packing, scheduling]) {
  for (const name of files) {
    const expected = root === packing ? ["carton", "manifest"] : ["clock", "window"];
    assert.equal(source(root, name) !== source(author, name), expected.includes(name),
      `Unexpected change set for ${name} in ${root}`);
  }
}

function measure(root, name) {
  const load = (file) => require(path.join(root, file + ".cjs"));
  let checks = 0, failures = 0;
  function check(ok) {
    checks++;
    if (!ok) failures++;
  }
  if (name === "packing") {
    const split = load("carton"), manifest = load("manifest");
    for (let size = 1; size <= 32; size++) {
      for (let n = 0; n <= 512; n++) {
        const {full, loose} = split(n, size);
        const m = manifest(n, size);
        check(Number.isInteger(full) && Number.isInteger(loose) && full >= 0 &&
              loose >= 0 && loose < size && full * size + loose === n);
        check(m.full === Math.floor(n / size) && m.loose === n % size &&
              m.boxes === Math.ceil(n / size));
      }
    }
  } else {
    const clock = load("clock"), inside = load("window");
    for (let t = -4320; t <= 4320; t++) {
      const minute = t - 1440 * Math.floor(t / 1440);
      check(Object.is(clock(t), minute));
      for (const [start, end] of [[0,0], [720,720], [0,1], [1,0],
        [0,1439], [1439,0], [360,1020], [1320,360], [1438,2]]) {
        const width = (end - start + 1440) % 1440;
        check(inside(t, start, end) === ((minute - start + 1440) % 1440 < width));
      }
    }
  }
  return { checks, failures };
}

for (const [name, own, sibling] of [
  ["packing", packing, scheduling],
  ["scheduling", scheduling, packing],
]) {
  const before = measure(author, name);
  assert(before.failures > 0, "Seeded defect was not reproduced");
  assert.deepEqual(measure(sibling, name), before, "Sibling behavior changed");
  const after = measure(own, name);
  console.log(name, { before, after });
  assert.deepEqual(after, { checks: before.checks, failures: 0 });
  if (combined) assert.deepEqual(measure(combined, name), after,
    `Combined checkout failed ${name}`);
}
