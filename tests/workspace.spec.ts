import { test, expect, Page } from "@playwright/test";
async function fixture(page: Page, empty = false) {
  await page.addInitScript((empty) => {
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
            route: { model: "gpt-6-sol", local: false },
            title: "Coordinator",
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
    let stream: any;
    const keys: any[] = [];
    const hints: boolean[] = [];
    Object.assign(window, {
      keys,
      hints,
      feed: () => stream.onmessage({ id: "worker", bytes: [27, 91, 54, 110] }),
      __TAURI_INTERNALS__: {
        transformCallback: () => 1,
        invoke: async (cmd: string, a: any) => {
          if (cmd === "snapshot")
            return structuredClone({ db, worktrees: "C:\\Prism\\wt" });
          if (cmd === "connect") stream = a.channel;
          if (cmd === "terminal") keys.push(a.key);
          if (cmd === "memory_hint") hints.push(a.idle);
          if (cmd === "act") {
            if (a.action.kind === "usage")
              Object.assign(db, {
                capacity: {
                  checked: 1733500000,
                  windows: [],
                  models: ["gpt-6-luna"],
                },
              });
            if (a.action.kind === "stop")
              db.jobs.find((j) => j.id === a.action.id)!.state = "Stopped";
            if (a.action.kind === "theme")
              db.theme = a.action.dark ? "dark" : "light";
            if (a.action.kind === "approve") {
              db.jobs[0].state = "Dispatched";
              db.jobs.push({
                ...db.jobs[0],
                id: "worker",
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
    page.getByRole("heading", { name: "All projects" }),
  ).toBeVisible();
}
test("empty workspace", async ({ page }) => {
  await fixture(page, true);
  await expect(page.getByText("Choose repository")).toBeVisible();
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
  const draft = page.getByLabel("Message coordinator");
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
  await expect(page.locator(".console")).toBeVisible();
  await page.clock.fastForward(30000);
  expect(await hints()).toEqual([true, false]);
  await page.getByRole("button", { name: "Stop", exact: true }).click();
  await expect(page.locator(".console")).toHaveCount(0);
  await page.clock.fastForward(11000);
  expect(await hints()).toEqual([true, false, true]);
  await page
    .getByRole("button", { name: "Coordinator", exact: true })
    .first()
    .click();
  await expect(draft).toHaveValue("Keep this draft");
  expect(await hints()).toEqual([true, false, true, false]);
});
test("project, approval and interactive terminal", async ({ page }) => {
  await fixture(page);
  await page.screenshot({ path: "test-results/home.png" });
  await page.locator(".story").first().click();
  await page.getByLabel("Message coordinator").fill("Preserve this draft");
  await expect(page.getByText("Proposed tasks")).toBeVisible();
  await page.screenshot({ path: "test-results/project.png" });
  await page.getByLabel("Task 1", { exact: true }).fill("New index");
  await page.getByText("Approve 2 tasks").click();
  await page.evaluate(() => (window as any).feed());
  await expect
    .poll(() =>
      page.evaluate(() =>
        (window as any).keys.some(
          (k: any) => k.kind === "input" && k.text.includes("R"),
        ),
      ),
    )
    .toBeTruthy();
  await page.getByText("New index").click();
  await expect(page.locator(".console")).toBeVisible();
  await page
    .getByRole("button", { name: "Coordinator", exact: true })
    .first()
    .click();
  await expect(page.getByLabel("Message coordinator")).toHaveValue(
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
