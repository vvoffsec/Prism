/** Opt-in live validation. Only the dedicated test build and generated projects are used. */
import { chromium } from "playwright";
import { execFileSync, spawn } from "node:child_process";
import { readFileSync, writeFileSync, existsSync, mkdirSync } from "node:fs";
import { join, resolve } from "node:path";
import { randomUUID } from "node:crypto";
import { createServer } from "node:net";
import { setTimeout as wait } from "node:timers/promises";
import assert from "node:assert/strict";

const native = process.argv.includes("--native");
const seed = native && process.argv.includes("--seed");
const blood = process.argv.includes("--blood");
const dir = join(
  process.env.LOCALAPPDATA,
  native
    ? seed
      ? "dev.prism.nativeseed"
      : "dev.prism.nativebatch"
    : blood
      ? "dev.prism.bloodtest"
      : "dev.prism.phaseonetest",
);
const state = join(dir, "state.json");
const base = join(
  process.env.LOCALAPPDATA,
  native
    ? seed
      ? "PrismNativeSeed"
      : "PrismNativeBatch"
    : blood
      ? "PrismBloodTest"
      : "PrismPhase1Test",
);
const nonce = () => randomUUID().replaceAll("-", "");
const app = resolve("src-tauri/target/release/phaseone.exe");
const testModel = "gpt-6-luna";
const git = (cwd, ...args) =>
  execFileSync("git.exe", ["-c", "core.hooksPath=NUL", ...args], {
    cwd,
    encoding: "utf8",
    windowsHide: true,
    env: { ...process.env, GIT_OPTIONAL_LOCKS: "0" },
  }).trim();
const db = () => JSON.parse(readFileSync(state, "utf8"));
const log = (...msg) =>
  console.log(new Date().toISOString().slice(11, 19), ...msg);
const mode = process.argv[2];
assert(
  seed || process.argv.includes("--live"),
  "Use --live only for manual, quota-consuming fixture runs.",
);
if (native) {
  assert(!blood && !process.argv.includes("--briefing"));
  assert(["start", "verify"].includes(mode));
  if (!seed && mode === "start") assert(process.argv.includes("--batch"));
}
if (blood) {
  assert(["start", "verify"].includes(mode));
  assert(
    !process.argv.includes("--seed") && !process.argv.includes("--briefing"),
  );
}
if (mode === "start") {
  if (existsSync(dir)) throw Error("Use an empty measurement profile");
  mkdirSync(dir, { recursive: true });
  const projects = [];
  const briefing = process.argv.includes("--briefing");
  for (const name of briefing
    ? [
        "Atlas",
        "Field notes",
        "Desktop search",
        "Build tools",
        "Documentation",
        "Design system",
      ]
    : ["Édition test", "Other project", "Basil", "Grove", "North", "Tools"]) {
    const root = join(base, "repos", name);
    mkdirSync(root, { recursive: true });
    assert(!existsSync(join(root, ".git")));
    git(root, "init", "-q", "-b", "main");
    writeFileSync(join(root, "value.txt"), "base\n");
    writeFileSync(
      join(root, "check.cjs"),
      "const fs=require('fs');require('node:assert').strictEqual(fs.readFileSync('value.txt','utf8').trim(),process.argv[2]);fs.writeFileSync('verified.txt',process.argv[2]);console.log('verified')\n",
    );
    git(root, "add", ".");
    git(
      root,
      "-c",
      "user.name=Prism fixture",
      "-c",
      "user.email=fixture@example.invalid",
      "-c",
      "commit.gpgsign=false",
      "commit",
      "-qm",
      "Base",
    );
    writeFileSync(join(root, "value.txt"), "staged\n");
    git(root, "add", "value.txt");
    writeFileSync(join(root, "value.txt"), "private source\n");
    writeFileSync(join(root, "only-source.txt"), "local\n");
    projects.push({
      name,
      id: nonce(),
      root,
      common: join(root, ".git"),
      head: git(root, "rev-parse", "HEAD"),
      seen: 0,
      limit: 4,
      notes: "private " + name,
    });
  }
  writeFileSync(
    state,
    JSON.stringify({
      projects,
      version: 1,
      revision: 0,
      theme: "dark",
      jobs: briefing
        ? projects.map((p, i) => ({
            id: nonce(),
            project: p.id,
            parent: "",
            title: "Coordinator",
            prompt: [
              "Make search work offline",
              "Fix the export dialog",
              "Add keyboard shortcuts",
              "Update build scripts",
              "Add an example",
              "Review color contrast",
            ][i],
            route: { model: testModel, local: false },
            base: p.head,
            after: [],
            planner: true,
            state: [
              "Held",
              "Review",
              "Review",
              "Answered",
              "Answered",
              "Answered",
            ][i],
            detail: "Sample only",
            changes: "",
            at:
              Math.floor(Date.now() / 1000) -
              [0, 480, 1320, 3600, 7200, 10800][i],
            event: 1,
            plan: {
              reply: [
                "The local index is ready. The connection indicator is waiting for usage to reset.",
                "Exports now keep their original filenames. Two checks passed.",
                "The shortcut map is ready for review. Three files changed.",
                "The Windows build passed. No changes to the release configuration.",
                "The quick start now includes a working example.",
                "Two muted labels need more contrast in light mode.",
              ][i],
              tasks: [],
            },
            approved: false,
            archived: false,
            removed: false,
          }))
        : process.argv.includes("--seed")
          ? [
              {
                id: nonce(),
                project: projects[0].id,
                parent: "",
                title: "Coordinator",
                prompt: "Test one isolated worker.",
                route: { model: testModel, local: false },
                base: projects[0].head,
                after: [],
                planner: true,
                state: "Proposed",
                detail: "Fixture plan",
                changes: "",
                at: Math.floor(Date.now() / 1000),
                event: 1,
                plan: {
                  reply: "Run an isolated check.",
                  tasks: [
                    {
                      title: "Check ocean",
                      prompt: "Verify the test file.",
                      after: [],
                    },
                  ],
                },
                approved: false,
                archived: false,
                removed: false,
              },
            ]
          : [],
      releases: [],
      later: {},
    }),
  );
  writeFileSync(join(dir, "fixture.marker"), "Prism live test");
}
assert.equal(
  readFileSync(join(dir, "fixture.marker"), "utf8"),
  "Prism live test",
);
function verify() {
  for (const p of db().projects) {
    assert.equal(git(p.root, "rev-parse", "HEAD"), p.head);
    assert.equal(git(p.root, "show", ":value.txt"), "staged");
    assert.equal(
      readFileSync(join(p.root, "value.txt"), "utf8"),
      "private source\n",
    );
    assert.equal(
      git(p.root, "status", "--porcelain"),
      "MM value.txt\n?? only-source.txt",
    );
    assert.equal(p.notes, "private " + p.name);
  }
  const checked = db().jobs.filter(
    (j) => !j.planner && !j.removed && !j.archived,
  );
  assert(checked.length);
  for (const j of checked) {
    const path = join(dir, "wt", j.id);
    assert.equal(git(path, "symbolic-ref", "--short", "HEAD"), "prism/" + j.id);
    assert.equal(git(path, "rev-parse", "HEAD"), j.base);
    assert(!existsSync(join(path, "only-source.txt")));
    const value = j.title.split(" ")[1];
    for (const f of ["value.txt", "verified.txt"])
      assert.equal(readFileSync(join(path, f), "utf8").trim(), value);
    assert.equal(existsSync(join(path, "steering.txt")), value === "ocean");
    if (value === "ocean")
      assert.equal(
        readFileSync(join(path, "steering.txt"), "utf8").trim(),
        "received",
      );
  }
  log("verified worker count", checked.length);
}
const start = Date.now();
const endpoint = join(dir, "driver.json");
if (
  mode === "verify" &&
  (native || blood || process.argv.includes("--complete"))
) {
  const jobs = db().jobs;
  const workers = jobs.filter((j) => !j.planner);
  assert.equal(jobs.length, 8);
  assert.equal(new Set(jobs.map((j) => j.id)).size, 8);
  assert.equal(new Set(jobs.map((j) => j.session)).size, 8);
  assert.deepEqual(
    workers.map((j) => j.title),
    ["ocean", "forest", "ember", "birch", "ridge", "delta"].map(
      (v) => "Check " + v,
    ),
  );
  for (const j of jobs) {
    assert(!j.route.local && j.route.model === testModel);
    assert.equal(j.state, j.planner ? "Dispatched" : "Review");
    assert(j.session && !j.archived && !j.removed);
    assert.match(j.id, /^[a-f0-9]{32}$/);
    const path = join(dir, "wt", j.id);
    assert.equal(git(path, "symbolic-ref", "--short", "HEAD"), "prism/" + j.id);
    assert.equal(git(path, "rev-parse", "HEAD"), j.base);
    const status = git(path, "status", "--porcelain");
    if (j.planner) {
      assert.equal(status, "");
      continue;
    }
    const ocean = j.title === "Check ocean";
    assert.equal(
      status,
      ocean
        ? "M value.txt\n?? steering.txt\n?? verified.txt"
        : "M value.txt\n?? verified.txt",
    );
    const chat = JSON.parse(
      readFileSync(join(dir, "chats", j.id + ".json"), "utf8"),
    );
    assert.equal(
      chat.entries.filter((e) => e.kind === "user").length,
      ocean ? 2 : 1,
    );
    assert(
      chat.entries.some(
        (e) => e.kind === "assistant" && e.text && e.status === "completed",
      ),
    );
    assert(
      chat.entries.some(
        (e) =>
          e.kind === "command" &&
          e.text.includes("check.cjs") &&
          e.status === "completed",
      ),
    );
  }
  verify();
  log("Eight distinct sessions and worktrees, six saved worker conversations");
  process.exit(0);
}
if (blood || native) {
  const args = seed
    ? ["--seed"]
    : process.argv.includes("--batch")
      ? ["--live", "--batch"]
      : ["--live"];
  const { openSync, closeSync } = await import("node:fs");
  const fd = openSync(join(dir, "fixture.log"), "wx");
  const child = spawn(
    resolve(
      native
        ? "src-tauri/target/fixture/prism.exe"
        : "blood.local/live/prism-fixture.exe",
    ),
    args,
    {
      cwd: dir,
      windowsHide: true,
      stdio: ["ignore", fd, fd],
      detached: true,
    },
  );
  await new Promise((ok, fail) => child.once("spawn", ok).once("error", fail));
  closeSync(fd);
  child.unref();
  writeFileSync(endpoint, JSON.stringify({ pid: child.pid }));
  log("Blood desktop host", child.pid);
  process.exit(0);
}
if (mode === "start" || mode === "restart") {
  const s = createServer();
  await new Promise((r) => s.listen(0, "127.0.0.1", r));
  const port = s.address().port;
  await new Promise((r) => s.close(r));
  const child = spawn(app, [], {
    windowsHide: true,
    stdio: "ignore",
    detached: true,
    env: {
      ...process.env,
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:
        "--remote-debugging-port=" +
        port +
        " --remote-debugging-address=127.0.0.1",
    },
  });
  child.unref();
  writeFileSync(endpoint, JSON.stringify({ port, pid: child.pid }));
}
const { port, pid } = JSON.parse(readFileSync(endpoint));
process.kill(pid, 0);
let browser;
for (let i = 0; i < 60 && !browser; i++) {
  try {
    browser = await chromium.connectOverCDP("http://127.0.0.1:" + port, {
      timeout: 1600,
    });
  } catch {
    await wait(200);
  }
}
assert(browser, "No WebView2 test connection");
try {
  const ctx = browser.contexts()[0];
  const page =
    ctx.pages()[0] || (await ctx.waitForEvent("page", { timeout: 8000 }));
  await page.waitForURL("http://tauri.localhost/**", { timeout: 10000 });
  page.setDefaultTimeout(7000);
  const button = (name) => page.getByRole("button", { name, exact: true });
  const all = () => button("All projects").click();
  const repo = () => page.locator(".story").first().click();
  const active = () =>
    db().jobs.filter(
      (j) => ["Running", "Approval"].includes(j.state) && !j.planner,
    );
  const select = async (title) => {
    await page.locator(".node").filter({ hasText: title }).last().click();
    await page.locator(".transcript").waitFor();
    await wait(450);
  };
  const input = async (text) => {
    await page.getByLabel("Message worker").fill(text);
    await button("Send").click();
  };
  if (mode === "start" || mode === "restart") {
    await page.locator(".story").first().waitFor();
    log(
      "interactive ms",
      Date.now() - start,
      "pid",
      pid,
      "projects",
      await page.locator(".story").count(),
    );
    assert.equal(await page.locator(".story").count(), 6);
    if (mode === "start") {
      // Check the actual Tauri allowlist and native WebView2 call before
      // consuming any allowance. The ordinary idle timer runs independently.
      await page.evaluate(() =>
        window.__TAURI_INTERNALS__.invoke("memory_hint", { idle: false }),
      );
      log("WebView2 acknowledged normal memory target");
      if (process.argv.includes("--briefing")) {
        await wait(700);
        await page.screenshot({ path: join(dir, "briefing.png") });
      }
    }
  } else if (mode === "rules") {
    // Exercise packaged IPC with a seed only. Never press Plan or Approve.
    const initial = db();
    assert.equal(initial.jobs.length, 1);
    const seed = initial.jobs[0];
    assert.equal(seed.detail, "Fixture plan");
    assert.equal(seed.state, "Proposed");
    assert.equal(seed.route.model, testModel);
    await all();
    await repo();
    const batch = page.locator(".batch");
    const drawer = page.getByRole("dialog");
    await batch.getByRole("button", { name: "Routing Rules" }).click();
    await drawer.getByLabel("AI development project").check();
    await drawer.getByLabel("Test a task").fill("Review architecture");
    await drawer.getByText(/This destination is excluded/).waitFor();
    await drawer.getByLabel("Local workers").selectOption("off");
    await drawer.getByLabel("Rule 1 destination").selectOption("coordinator");
    await drawer.getByLabel("Rule 1 phrases").fill("verify the test file");
    await drawer.getByRole("button", { name: "Save rules" }).click();
    await batch.getByText(/Rule 1 ·/).waitFor();
    const field = batch.getByLabel("Instructions 1");
    await field.fill("Run browser automation");
    await batch.getByText(/Test builds only run GPT-6 Luna/).waitFor();
    assert(await batch.getByRole("button", { name: /Approve/ }).isDisabled());
    await batch.getByLabel("Destination 1").selectOption("coordinator");
    await batch.getByText("Manual", { exact: true }).waitFor();
    assert(await batch.getByRole("button", { name: /Approve/ }).isEnabled());
    const saved = db();
    const project = saved.projects.find((p) => p.id === seed.project);
    assert.equal(project.routing.current.local_workers, "off");
    assert.equal(project.routing.current.ai_project, true);
    assert.equal(project.routing.revision, 1);
    assert.equal(saved.jobs.length, 1);
    assert.equal(saved.jobs[0].state, "Proposed");
    assert.equal(existsSync(join(dir, "wt", seed.id)), false);
    log(
      "Project rules saved, policy blocks enforced, manual choice ready. No tasks launched.",
    );
  } else if (mode === "plan") {
    const n = Number(process.argv[3]);
    assert([1, 2, 4].includes(n));
    await all();
    await repo();
    await button("Usage").click();
    await button("Check usage").click();
    await page.keyboard.press("Escape");
    const picker = page.getByLabel("Hosted model");
    await picker.selectOption(testModel, { timeout: 25000 });
    assert.equal(await picker.inputValue(), testModel);
    const values = ["ocean", "forest", "ridge", "delta"].slice(0, n);
    await page
      .getByLabel("Message coordinator")
      .fill(
        "Plan exactly " +
          n +
          " independent test task(s), one for each value " +
          values.join(", ") +
          ". Each tests a different isolated checkout by replacing value.txt with its assigned value and running node check.cjs VALUE. Intentional same relative path, no dependencies. Provide a one sentence reply. Do not run tools or edit anything.",
      );
    await button("Plan").click();
    log("requested", values);
  } else if (mode === "approve") {
    const parent = db()
      .jobs.filter((j) => j.planner && j.state === "Proposed")
      .at(-1);
    assert(parent);
    assert.equal(
      parent.route.model,
      testModel,
      "Refusing higher-cost fixture plan",
    );
    assert.equal(parent.route.local, false);
    const n = Number(process.argv[3]);
    assert.equal(parent.plan.tasks.length, n);
    const values = process.argv.slice(4).filter((s) => s !== "--live");
    assert.equal(values.length, n);
    await all();
    await repo();
    const batch = page.locator(".batch").last();
    for (let i = 0; i < n; i++) {
      assert.equal(parent.plan.tasks[i].after.length, 0);
      const v = values[i];
      assert(/^[a-z]{2,10}$/.test(v));
      await batch
        .getByLabel("Task " + (i + 1), { exact: true })
        .fill("Check " + v);
      await batch
        .getByLabel("Instructions " + (i + 1))
        .fill(
          "In this disposable Git checkout only, replace the contents of value.txt with the single word " +
            v +
            " using the file edit tool. Then run node check.cjs " +
            v +
            " in this directory and report the result. Do not commit, install anything, inspect other directories or use subagents.",
        );
    }
    await batch.getByRole("button", { name: /Approve/ }).click();
    log("approved", values);
  } else if (mode === "switch") {
    for (let i = 0; i < 5; i++)
      for (const j of active()) {
        await select(j.title);
      }
    log("switched conversations");
  } else if (mode === "look") {
    for (const j of db().jobs.filter((j) => !j.planner && !j.archived)) {
      await select(j.title);
      const text = await page.locator(".transcript").innerText();
      log(j.title, text.replace(/\s+/g, " ").slice(-620));
    }
  } else if (mode === "steer") {
    await select("Check ocean");
    await input(
      'Write the single word "received" to steering.txt in this checkout. Exactly eight lowercase letters, no quotes. Do not commit or change other files.',
    );
  } else if (mode === "stop") {
    for (const j of active()) {
      await select(j.title);
      await button("Stop").click();
      await wait(800);
    }
  } else if (mode === "verify") {
    verify();
  } else throw Error("Unrecognized validation step");
} finally {
  await browser.close();
}
