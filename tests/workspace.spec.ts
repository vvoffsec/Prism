import { test, expect, Page } from "@playwright/test";
async function fixture(page: Page, empty = false) {
  await page.addInitScript((empty) => {
    const lanes = [
      ["coordinator", "Planning model", ""],
      ["codex-luna", "GPT-6 Luna", "gpt-6-luna"],
      ["codex-astra", "GPT-6.3 Astra", "gpt-6.3-astra"],
      ["codex-daybreak", "Sol · Daybreak Blue", "gpt-6-sol"],
      ["claude-cvp", "Opus · CVP", "claude-opus-5-6"],
      ["antigravity", "Gemini · Neon", "gemini-4-neon-medium"],
      ["local/gguf", "Local GGUF", "prism-gguf"],
    ].map(([id, label, model], i) => ({
      id,
      label,
      model,
      cli: i === 4 ? "claude" : i === 5 ? "agy" : "codex",
      unavailable: i >= 3 && i <= 5 ? "Preview only" : null,
    }));
    const defaults = {
      local_workers: "manual",
      ai_project: false,
      rows: [
        {
          enabled: true,
          mode: "codex-daybreak",
          phrases: "threat model, threat modeling, verify security patch",
        },
        {
          enabled: true,
          mode: "codex-astra",
          phrases:
            "algorithm verification, prove correctness, mathematical proof, second opinion",
        },
        {
          enabled: true,
          mode: "antigravity",
          phrases:
            "browser automation, browser test, browser tests, web research",
        },
        {
          enabled: true,
          mode: "claude-cvp",
          phrases: "multi-file refactor, architecture, code audit",
        },
      ],
    };
    const projects = [
      "Atlas",
      "Field notes",
      "Desktop search",
      "Build tools",
      "Documentation",
      "Design system",
    ].map((name, i) => ({
      name,
      id: String(i),
      root: "C:\\Projects\\" + name,
      notes: "",
      limit: 2,
      routing: {
        revision: 0,
        current: defaults,
        previous: null as typeof defaults | null,
      },
      seen: 1,
      head: "c6e893a71",
    }));
    const goals = [
      "Make search work offline",
      "Fix the export dialog",
      "Add keyboard shortcuts",
      "Update build scripts",
      "Add an example",
      "Review color contrast",
    ];
    const db = {
      theme: "dark",
      revision: 1,
      projects: empty ? [] : projects,
      jobs: empty
        ? []
        : projects.map((p, i) => ({
            id: "j" + i,
            project: p.id,
            planner: true,
            archived: false,
            at: 1733500000,
            event: i < 2 ? 2 : 1,
            base: p.head,
            route: { model: "gpt-6-luna", local: false },
            title: "Project brief",
            prompt: goals[i],
            after: [],
            state: i === 0 ? "Proposed" : i === 2 ? "Review" : "Answered",
            plan: {
              reply: [
                "I can separate the local index from the connection indicator. Both tasks can start from the same commit.",
                "Exports now keep their original filenames.",
                "The keyboard changes are ready to inspect.",
                "Updated the build instructions.",
                "Added a configuration example.",
                "Checked text and icon contrast.",
              ][i],
              tasks: i
                ? []
                : [
                    {
                      title: "Cache the search index",
                      prompt: "Build a local index and test it offline.",
                      after: [],
                    },
                    {
                      title: "Show connection status",
                      prompt: "Display offline status in the search field.",
                      after: [],
                    },
                  ],
            },
          })),
      releases: [],
      later: {},
    };
    const hints: boolean[] = [];
    const events: Record<string, (e: any) => void> = {};
    const entries = [
      ["user", "Build a local search index and check that it works offline."],
      [
        "assistant",
        "I’ll check how the workspace stores project files, then exercise the offline path.",
      ],
      [
        "edit",
        "src/search/index.ts",
        "@@ index @@\n+ buildIndex(project.files)",
      ],
      ["command", "npm test -- search", "3 tests passed"],
      [
        "assistant",
        "The index now works **offline**. All three checks passed, including reopening a project without a network connection.",
      ],
    ].map(([kind, text, detail], i) => ({
      kind,
      text,
      detail: detail || "",
      at: 1733500000,
      id: String(i),
      status: "completed",
    }));
    const chat = { entries, requests: [] as any[], cut: false };
    const decisions: any[] = [];
    Object.assign(window, {
      hints,
      resetFixture: () => {
        const cap = {
          models: ["model"],
          checked: 1733500000,
          windows: [
            [100, 300, 1733501000],
            [64, 10080, 1733502000],
          ],
        };
        Object.assign(db, {
          capacity: cap,
          allowances: { claude: cap, agy: cap },
          auto_resume: true,
        });
        Object.assign(db.jobs[1], {
          state: "Waiting",
          reset: 1733501000,
          session: "saved",
        });
        db.revision++;
        events.changed({});
      },
      holdFixture: () => {
        db.jobs[1].state = "Queued";
        db.revision++;
        events.changed({});
      },
      decisions,
      approveChat: () => {
        chat.requests = [
          {
            token: "only",
            kind: "command",
            action: "npm test -- search",
            reason: "Verify the updated search index.",
            cwd: "C:\\Projects\\Atlas",
          },
        ];
        db.jobs.at(-1)!.state = "Approval";
        db.revision++;
        events.changed({});
        events.chat({ payload: "worker" });
      },
      __TAURI_INTERNALS__: {
        transformCallback: (f: any) => f,
        invoke: async (cmd: string, a: any) => {
          if (cmd === "snapshot")
            return structuredClone({
              db,
              lanes,
              defaults,
              worktrees: "C:\\Prism\\wt",
            });
          if (cmd === "plugin:event|listen") events[a.event] = a.handler;
          if (cmd === "conversation") return structuredClone(chat);
          if (cmd === "memory_hint") hints.push(a.idle);
          if (cmd === "preview") {
            const policy = projects[0].routing;
            return a.items.map((t: any, i: number) => {
              const rule = (a.draft ?? policy.current).rows.find(
                (r: any) =>
                  r.enabled &&
                  r.phrases
                    .split(",")
                    .some((phrase: string) =>
                      t.prompt.toLowerCase().includes(phrase.trim()),
                    ),
              );
              const choice = a.choices[i];
              const mode = choice || rule?.mode || "coordinator";
              const lane = lanes.find((l) => l.id === mode)!;
              return {
                source: choice ? "manual" : rule ? "rule" : "default",
                mode,
                target_cli: lane.cli,
                route: {
                  model: lane.model || "gpt-6-luna",
                  local: mode === "local/gguf",
                },
                reason: rule ? "Rule match" : "Planning model",
                revision: policy.revision,
                risk_level: t.prompt.includes("permissions") ? "high" : "low",
                blocked: lane.unavailable,
                needs_security_audit: false,
                confidence: null,
              };
            });
          }
          if (cmd === "act") {
            if (a.action.kind === "proposeRules")
              return JSON.stringify({
                ...a.action.rules,
                rows: [
                  {
                    enabled: true,
                    phrases: "orchard guide",
                    mode: "codex-luna",
                  },
                ],
              });
            if (a.action.kind === "saveRules") {
              const policy = projects[0].routing;
              policy.previous = policy.current;
              policy.current = structuredClone(a.action.rules);
              policy.revision++;
            }
            if (a.action.kind === "decide") {
              decisions.push(a.action);
              chat.requests = [];
              db.jobs.at(-1)!.state = "Review";
            }
            if (a.action.kind === "reply") {
              entries.push({ ...entries[0], id: "reply", text: a.action.text });
              db.jobs.at(-1)!.state = "Running";
            }
            if (a.action.kind === "usage")
              Object.assign(db, {
                capacity: {
                  checked: 1733500000,
                  windows: [],
                  models: ["gpt-6-luna"],
                },
              });
            if (["retry", "pause"].includes(a.action.kind)) {
              const target = db.jobs.find((j) => j.id === a.action.id)!;
              target.state = a.action.kind === "retry" ? "Queued" : "Held";
              Object.assign(target, {
                reset: null,
                detail: target.state === "Held" ? "Paused by you" : "Waiting",
              });
            }
            if (a.action.kind === "stop")
              db.jobs.find((j) => j.id === a.action.id)!.state = "Stopped";
            if (a.action.kind === "theme")
              db.theme = a.action.dark ? "dark" : "light";
            if (a.action.kind === "approve") {
              db.jobs[0].state = "Dispatched";
              db.jobs.push({
                ...db.jobs[0],
                id: "worker",
                observations: [
                  {
                    attempt: "51f32caa",
                    complete: true,
                    succeeded: true,
                    scratch: null,
                    added: 1,
                    changed: 0,
                    missing: 0,
                    scratch_bytes: 0,
                    scratch_files: 0,
                    output_hints: 1,
                    skipped: 1,
                    samples: ["Possible output · build/probe.tmp"],
                  },
                ],
                session: "test-thread",
                plan: null,
                detail: "Working",
                prompt: a.action.items[0].prompt,
                title: a.action.items[0].title,
                planner: false,
                state: "Running",
                parent: "j0",
              } as any);
            }
            db.revision++;
            return "";
          }
          return 1;
        },
      },
    });
  }, empty);
  await page.goto("/");
  await expect(
    page.getByRole("heading", { name: "Project index" }),
  ).toBeVisible();
}
test("empty workspace", async ({ page }) => {
  await fixture(page, true);
  await expect(page.getByText("Choose folder")).toBeVisible();
  await page.screenshot({ path: "test-results/empty.png" });
});
test("fixture model is selectable after the usage check", async ({ page }) => {
  await fixture(page);
  await page.locator(".story").first().click();
  await page.getByRole("button", { name: "Usage", exact: true }).click();
  await page.getByRole("button", { name: "Check usage" }).click();
  await page.keyboard.press("Escape");
  const picker = page.getByLabel("Hosted model");
  await picker.selectOption("gpt-6-luna");
  await expect(picker).toHaveValue("gpt-6-luna");
});
test("idle hints preserve drafts and stay off during live work", async ({
  page,
}) => {
  await page.clock.install();
  await fixture(page);
  const hints = () => page.evaluate(() => (window as any).hints);
  await page.locator(".story").first().click();
  const draft = page.getByLabel("Project request");
  await draft.fill("Keep this draft");
  await page.clock.fastForward(11000);
  expect(await hints()).toEqual([true]);
  await draft.press("End");
  expect(await hints()).toEqual([true, false]);
  await page.getByText("Approve 2 tasks").click();
  await page
    .getByText("Cache the search index", { exact: true })
    .first()
    .click();
  await expect(
    page.getByRole("button", { name: "Stop", exact: true }),
  ).toBeVisible();
  await page.clock.fastForward(30000);
  expect(await hints()).toEqual([true, false]);
  await page.getByRole("button", { name: "Stop", exact: true }).click();
  await expect(
    page.getByRole("button", { name: "Stop", exact: true }),
  ).toHaveCount(0);
  await page.clock.fastForward(11000);
  expect(await hints()).toEqual([true, false, true]);
  await page
    .getByRole("button", { name: "Project brief", exact: true })
    .first()
    .click();
  await expect(draft).toHaveValue("Keep this draft");
  expect(await hints()).toEqual([true, false, true, false]);
});
test("worker conversation, activity, permission and follow-up", async ({
  page,
}) => {
  await fixture(page);
  await page.screenshot({ path: "test-results/home.png" });
  await page.locator(".story").first().click();
  await page.getByLabel("Project request").fill("Preserve this draft");
  await expect(page.getByText("Proposed tasks")).toBeVisible();
  await expect(page.getByText("Approve 2 tasks")).toBeEnabled();
  await expect(page.getByText("Approve 2 tasks")).toBeInViewport({ ratio: 1 });
  await page.screenshot({ path: "test-results/project.png" });
  await page.getByLabel("Task 1", { exact: true }).fill("New index");
  await page.getByText("Approve 2 tasks").click();
  await page.getByText("New index").click();
  await expect(
    page.getByText("The index now works", { exact: false }),
  ).toBeVisible();
  await page.screenshot({ path: "test-results/chat.png" });
  const metrics = () =>
    page.evaluate(() => {
      const height = (s: string) =>
        document.querySelector(s)!.getBoundingClientRect().height;
      return {
        header: height("header"),
        heading: height(".heading"),
        row: height(".activity summary"),
        composer: height(".reply"),
        chat: height(".transcript"),
        overflow: document.documentElement.scrollWidth - window.innerWidth,
        send: height(".reply button.primary"),
      };
    });
  for (const [width, height] of [
    [830, 560],
    [1081, 680],
    [1240, 780],
    [1440, 900],
  ]) {
    await page.setViewportSize({ width, height });
    const m = await metrics();
    expect(m.header).toBeLessThanOrEqual(48);
    expect(m.heading).toBeLessThanOrEqual(56);
    expect(m.row).toBeGreaterThanOrEqual(26);
    expect(m.row).toBeLessThanOrEqual(32);
    expect(m.composer).toBeLessThanOrEqual(94);
    expect(m.send).toBeGreaterThanOrEqual(28);
    expect(m.chat).toBeGreaterThan(height - 270);
    expect(m.overflow).toBe(0);
    if (width === 1240) console.log("Vellum at 1240", m);
  }
  await page.setViewportSize({ width: 1240, height: 780 });
  const input = page.getByLabel("Task reply");
  const preview = page.getByText("Cleanup preview", { exact: false });
  await preview.click();
  await expect(
    page.getByText("Possible output · build/probe.tmp"),
  ).toBeVisible();
  await expect(page.getByText(/Partial inventory/)).toBeVisible();
  await preview.click();
  await input.fill("line\n".repeat(12));
  expect((await metrics()).composer).toBeGreaterThan(110);
  await input.clear();
  await expect(page.getByText("3 tests passed")).toBeHidden();
  await page.locator(".activity summary").last().click();
  await expect(page.getByText("3 tests passed")).toBeVisible();
  await page.locator(".activity summary").first().click();
  await expect(page.getByText("buildIndex", { exact: false })).toBeVisible();
  await page
    .getByLabel("Task reply")
    .fill("Include the empty project case");
  await page.evaluate(() => (window as any).approveChat());
  await expect(page.getByText("Allow this command?")).toBeVisible();
  await page.screenshot({ path: "test-results/approval.png" });
  await page.getByRole("button", { name: "Allow once" }).click();
  expect(await page.evaluate(() => (window as any).decisions)).toEqual([
    { kind: "decide", id: "worker", token: "only", allow: true },
  ]);
  await expect(page.getByLabel("Task reply")).toHaveValue(
    "Include the empty project case",
  );
  await page.getByLabel("Use light Vellum").click();
  await page.setViewportSize({ width: 830, height: 560 });
  await page.screenshot({ path: "test-results/chat-light.png" });
  await page.getByLabel("Use dark Vellum").click();
  await page.getByLabel("Task reply").press("Enter");
  await expect(page.getByText("Include the empty project case")).toBeVisible();
  await expect(
    page.getByRole("button", { name: "Stop", exact: true }),
  ).toBeVisible();
  await page
    .getByRole("button", { name: "Project brief", exact: true })
    .first()
    .click();
  await expect(page.getByLabel("Project request")).toHaveValue(
    "Preserve this draft",
  );
  await page.getByLabel("Use light Vellum").click();
  await page.setViewportSize({ width: 830, height: 560 });
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  await page.screenshot({ path: "test-results/light.png" });
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(
    830,
  );
  await page.getByRole("button", { name: "Usage" }).click();
  await expect(page.getByText("Check usage")).toBeVisible();
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Updates" }).click();
  await expect(page.getByText("Check again")).toBeVisible();
});
test("routing rules preview, ordered changes, manual choice and risk review", async ({
  page,
}) => {
  await fixture(page);
  await page.locator(".story").first().click();
  const batch = page.locator(".batch");
  const rules = batch.getByRole("button", { name: "Model rules" });
  await rules.click();
  const drawer = page.getByRole("dialog");
  await expect(drawer.locator(".ruleTest b")).toHaveText("GPT-6.3 Astra");
  await page.screenshot({ path: "test-results/rules.png" });
  await drawer.getByRole("button", { name: "Move rule 2 up" }).click();
  await expect(drawer.getByLabel("Rule 1 destination")).toHaveValue(
    "codex-astra",
  );
  await drawer.getByLabel("Enable rule 1").uncheck();
  await expect(drawer.locator(".ruleTest b")).toHaveText("Planning model");
  await drawer.getByRole("button", { name: "Add rule" }).click();
  await drawer.getByLabel("Rule 5 destination").selectOption("codex-luna");
  await drawer.getByLabel("Rule 5 phrases").fill("local index");
  await drawer.getByLabel("Test a task").fill("Build a local index");
  await expect(drawer.locator(".ruleTest b")).toHaveText("GPT-6 Luna");
  await drawer.getByText("Save rules").click();
  await expect(batch.locator(".task").first()).toContainText("Rule match");
  await rules.click();
  await drawer.getByText("Restore previous").click();
  await drawer.getByText("Save rules").click();
  const text = batch.getByLabel("Instructions 1");
  await text.fill("Run browser automation");
  await expect(batch.getByText("Preview only", { exact: true })).toBeVisible();
  const approve = batch.getByText("Approve 2 tasks");
  await expect(approve).toBeDisabled();
  await batch.getByLabel("Destination 1").selectOption("codex-luna");
  await expect(approve).toBeEnabled();
  await text.fill("Document permissions");
  await expect(approve).toBeDisabled();
  await batch.getByRole("checkbox").check();
  await expect(approve).toBeEnabled();
  await page.getByLabel("Use light Vellum").click();
  await page.setViewportSize({ width: 830, height: 560 });
  await rules.click();
  await drawer.getByLabel("Test a task").fill("Run browser automation");
  await expect(drawer.locator(".ruleTest b")).toHaveText("Gemini · Neon");
  await drawer.locator(".ruleTest").scrollIntoViewIfNeeded();
  await page.screenshot({ path: "test-results/rules-light.png" });
  expect(
    await drawer.evaluate((e) => e.scrollWidth <= e.clientWidth),
  ).toBeTruthy();
});
test("queue controls hold and return a waiting task", async ({ page }) => {
  await fixture(page);
  await page.evaluate(() => (window as any).holdFixture());
  await page.getByRole("button", { name: "Usage" }).click();
  const queue = page.locator(".queueEntry");
  await expect(queue).toContainText("Field notes");
  await queue.getByText("Pause", { exact: true }).click();
  await expect(queue).toContainText("Paused by you");
  await queue.getByText("Return to queue").click();
  await expect(queue).toContainText("Waiting for a task slot");
});
test("provider windows, reset ownership and pause", async ({ page }) => {
  await fixture(page);
  await page.evaluate(() => (window as any).resetFixture());
  await page.getByRole("button", { name: "Usage" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByLabel("Resume at reset")).toBeChecked();
  await expect(dialog.locator("progress")).toHaveCount(6);
  await expect(dialog.locator(".queueEntry")).toContainText(
    "Continue this session",
  );
  await page.screenshot({ path: "test-results/usage.png" });
  await dialog.getByText("Pause", { exact: true }).click();
  await expect(dialog.locator(".queueEntry")).toContainText("Paused by you");
});
test("proposed rules are drafts until saved", async ({ page }) => {
  await fixture(page);
  await page.locator(".story").first().click();
  await page
    .locator(".batch")
    .getByRole("button", { name: "Model rules" })
    .click();
  const d = page.getByRole("dialog");
  const row = d.getByLabel("Rule 1 phrases");
  const original = await row.inputValue();
  await d.getByText("Draft a rule with Codex").click();
  await d.getByLabel("Rule request").fill("Route orchard guide to Luna");
  await d.getByText("Preview with Luna").click();
  await expect(d.getByText("1. orchard guide → GPT-6 Luna")).toBeVisible();
  await expect(row).toHaveValue(original);
  await d.getByText("Discard", { exact: true }).click();
  await expect(row).toHaveValue(original);
  await d.getByText("Preview with Luna").click();
  await d.getByText("Use draft").click();
  await expect(row).toHaveValue("orchard guide");
  await page.keyboard.press("Escape");
  await page
    .locator(".batch")
    .getByRole("button", { name: "Model rules" })
    .click();
  await expect(row).toHaveValue(original);
});
