import {
  useEffect,
  useState,
  useRef,
  createContext,
  useContext,
  lazy,
  Suspense,
} from "react";
import { createRoot } from "react-dom/client";
import {
  ArrowLeft,
  ArrowUpRight,
  ArrowUp,
  ListOrdered,
  Plus,
  FolderOpen,
  GitBranch,
  Sun,
  Moon,
  RefreshCw,
  Gauge,
  Settings2,
  X,
  Check,
  Clock3,
  Archive,
  TriangleAlert,
  ChevronRight,
  CornerDownRight,
  Copy,
  FolderGit2,
  MessageSquare,
  Square,
  PanelLeft,
} from "lucide-react";
import {
  connect,
  snapshot,
  action,
  memoryHint,
  stamp,
  live,
  waiting,
  type Action,
  type DB,
  type Job,
  type Project,
  type Snapshot,
} from "./ipc";
import { RuleEditor, RoutedBatch } from "./Routing";
import "./styles.css";
const WorkerChat = lazy(() => import("./WorkerChat"));
type Panel =
  "Routing Rules" | "Usage" | "Updates" | "Project settings" | "Local model";
type Ctx = {
  lanes: Snapshot["lanes"];
  defaults: Snapshot["defaults"];
  db: DB;
  busy: boolean;
  run: (a: Action) => Promise<string | undefined>;
  open: (p: string, id?: string) => void;
  add: () => void;
  show: (p: Panel) => void;
};
const AppContext = createContext<Ctx>(null!);
const useApp = () => useContext(AppContext);
const names: Record<string, string> = {
  codex: "Codex",
  claude: "Claude Code",
  agy: "Antigravity",
};
const label = (j: Job) => (j.planner ? j.prompt : j.title);
const active = (j: Job) => !j.archived;
const newest = (a: Job, b: Job) => b.event - a.event;
function Mark() {
  return (
    <svg viewBox="0 0 64 56" aria-hidden="true" className="mark">
      <path
        d="M32 4 61 52H3Z M32 4 39 52 17.5 28M39 52 46.5 28"
        fill="none"
        stroke="currentColor"
        strokeWidth="3"
        strokeLinejoin="round"
      />
    </svg>
  );
}
// Keep normal caches for live workers and active interaction. An idle hint
// never suspends the page, disconnects IPC or replaces a user's draft.
function useIdleMemory(eligible: boolean) {
  useEffect(() => {
    if (!eligible) return;
    let idle = false;
    let timer: number;
    const wake = () => {
      clearTimeout(timer);
      if (idle) void memoryHint(false);
      idle = false;
    };
    const schedule = () => {
      wake();
      timer = window.setTimeout(() => {
        idle = true;
        void memoryHint(true);
      }, 10_000);
    };
    const events = ["keydown", "pointerdown", "wheel", "focus"];
    for (const event of events) window.addEventListener(event, schedule);
    schedule();
    return () => {
      for (const event of events) window.removeEventListener(event, schedule);
      wake();
    };
  }, [eligible]);
}
function App() {
  const [data, setData] = useState<Snapshot>(),
    [error, fail] = useState(""),
    [busy, setBusy] = useState(false);
  const [target, setTarget] = useState({ p: "", id: "" }),
    [panel, show] = useState<Panel>(),
    [drafts, setDrafts] = useState<Record<string, string>>({});
  const lock = useRef(false);
  useIdleMemory(!!data && !data.db.jobs.some(live));
  const refresh = async () => {
    try {
      const next = await snapshot();
      setData((old) =>
        old && old.db.revision > next.db.revision ? old : next,
      );
    } catch (e) {
      fail(String(e));
    }
  };
  useEffect(() => {
    connect(refresh, fail).catch((e) => fail(String(e)));
  }, []);
  useEffect(() => {
    if (data) {
      document.documentElement.dataset.theme = data.db.theme;
    }
  }, [data, target]);
  async function run(a: Action) {
    if (lock.current) return;
    lock.current = true;
    setBusy(true);
    fail("");
    try {
      const result = await action(a);
      await refresh();
      return result;
    } catch (e) {
      fail(String(e));
    } finally {
      lock.current = false;
      setBusy(false);
    }
  }
  function open(p: string, id = "") {
    setTarget({ p, id });
    show(undefined);
    if (p) void run({ kind: "open", id: p });
  }
  const add = async () => {
    const p = await run({ kind: "add" });
    if (p) open(p);
  };
  if (!data)
    return (
      <div className="boot">
        <Mark />
        <h2>Prism</h2>
        <p>{error || "Opening projects…"}</p>
      </div>
    );
  const { db } = data,
    p = db.projects.find((p) => p.id === target.p);
  const count = db.releases.filter(
    (r) =>
      r.offered && r.status.startsWith("New") && r.offered !== db.later[r.name],
  ).length;
  const dark = db.theme === "dark";
  return (
    <AppContext.Provider
      value={{
        db,
        busy,
        run,
        open,
        add,
        show,
        lanes: data.lanes,
        defaults: data.defaults,
      }}
    >
      <div className="app">
        <header className="flex items-center gap-2">
          <button className="brand" onClick={() => open("")}>
            <Mark />
            Prism
          </button>
          <span className="divider" />
          <button className="breadcrumb" onClick={() => open("")}>
            {p && <ArrowLeft />}All projects
          </button>
          {p && (
            <>
              <ChevronRight />
              <span className="truncate">{p.name}</span>
            </>
          )}
          <div className="grow" />
          <button onClick={() => show("Usage")}>
            <Gauge />
            Usage
          </button>
          <button onClick={() => show("Updates")}>
            <RefreshCw />
            Updates{count > 0 && <b className="count">{count}</b>}
          </button>
          <button
            aria-label={dark ? "Use light Vellum" : "Use dark Vellum"}
            onClick={() => run({ kind: "theme", dark: !dark })}
          >
            {dark ? <Sun /> : <Moon />}
          </button>
          <button className="outline" disabled={busy} onClick={add}>
            <Plus />
            Add project
          </button>
        </header>
        {p ? (
          <Workspace
            key={p.id}
            p={p}
            selected={target.id}
            worktrees={data.worktrees}
            draft={drafts[target.id || p.id] || ""}
            edit={(s) => setDrafts((d) => ({ ...d, [target.id || p.id]: s }))}
          />
        ) : (
          <Home />
        )}
        {panel && (
          <Drawer
            key={panel}
            title={panel}
            p={p}
            close={() => show(undefined)}
            error={error}
          />
        )}
        {error && !panel && (
          <div className="error" role="alert">
            <TriangleAlert />
            {error}
            <button aria-label="Dismiss" onClick={() => fail("")}>
              <X />
            </button>
          </div>
        )}
      </div>
    </AppContext.Provider>
  );
}
function Home() {
  const { db, open, add, busy } = useApp();
  const jobs = db.jobs.filter(active).sort(newest);
  const queue = (review: boolean) => {
    const list = jobs.filter((j) =>
      review ? j.state === "Review" : waiting(j),
    );
    return (
      <section>
        <h2>
          {review ? "Ready for review" : "Needs attention"}{" "}
          <small>{list.length}</small>
        </h2>
        {list.length === 0 ? (
          <p className="quiet">
            {review ? "No changes awaiting review." : "No decisions pending."}
          </p>
        ) : (
          list.map((j) => (
            <button
              className="queueRow"
              key={j.id}
              onClick={() => open(j.project, j.id)}
            >
              {review ? (
                <Check className="good" />
              ) : (
                <Clock3 className="warn" />
              )}
              <span>
                <small>
                  {db.projects.find((p) => p.id === j.project)?.name} ·{" "}
                  {j.state}
                </small>
                <strong>{label(j)}</strong>
              </span>
              <ArrowUpRight />
            </button>
          ))
        )}
      </section>
    );
  };
  return (
    <main className="home">
      <div className="pageHead">
        <h1>All projects</h1>
        <span>
          {new Date().toLocaleDateString(undefined, {
            weekday: "long",
            month: "long",
            day: "numeric",
          })}
        </span>
      </div>
      {!db.projects.length ? (
        <section className="empty">
          <svg viewBox="0 0 286 140" className="engraving" aria-hidden="true">
            <g stroke="currentColor" strokeWidth="1" fill="none">
              {[0, 1, 2, 3, 4, 5, 6, 7].map((i) => (
                <path
                  key={i}
                  d={
                    "M 23 " +
                    (80 + i * 4) +
                    " L 117 " +
                    (25 + i * 4) +
                    " L 161 " +
                    (32 + i * 4) +
                    " L 175 " +
                    (48 + i * 4) +
                    " L 260 " +
                    (62 + i * 4) +
                    " L 165 " +
                    (118 + i * 3) +
                    " Z"
                  }
                />
              ))}
              <path d="M23 80 36 56 117 9 168 18 185 37 260 50 260 62M36 56 170 85 260 50M170 85 165 118" />
            </g>
          </svg>
          <h2>Open a project folder</h2>
          <p>
            Open a trusted folder to edit files directly. Git projects with
            commits use isolated worktrees.
          </p>
          <button className="primary" onClick={add} disabled={busy}>
            <FolderOpen />
            Choose folder
          </button>
          <small>Requires at least one commit</small>
        </section>
      ) : (
        <div className="briefing">
          <section>
            <div className="quiet">Since your last visit</div>
            {db.projects.map((p) => {
              const threads = jobs.filter((j) => j.project === p.id),
                last = threads[0],
                unread = threads.filter((j) => j.event > p.seen);
              const running = threads.filter(live).length;
              return (
                <button key={p.id} className="story" onClick={() => open(p.id)}>
                  <span className="row">
                    <b>{p.name}</b>
                    <ArrowUpRight />
                    {!!unread.length && <em>{unread.length} new</em>}
                    <small className="ml-auto">
                      {running
                        ? running + " live"
                        : last
                          ? stamp(last.at)
                          : "No threads"}
                    </small>
                  </span>
                  <span className="summary">
                    {last
                      ? last.state + " · " + (last.plan?.reply || label(last))
                      : p.root}
                  </span>
                </button>
              );
            })}
          </section>
          <aside>
            {queue(false)}
            {queue(true)}
          </aside>
        </div>
      )}
    </main>
  );
}
function Workspace({
  p,
  selected,
  worktrees,
  draft,
  edit,
}: {
  p: Project;
  selected: string;
  worktrees: string;
  draft: string;
  edit: (s: string) => void;
}) {
  const { db, open, show, run, busy } = useApp();
  const jobs = db.jobs.filter((j) => j.project === p.id),
    job = jobs.find((j) => j.id === selected);
  const [archive, toggle] = useState(false),
    [model, setModel] = useState("gpt-6-sol"),
    [nav, setNav] = useState(false);
  const list = jobs.filter((j) => j.archived === archive);
  const plans = jobs.filter((j) => j.planner && !j.archived);
  const end = useRef<HTMLDivElement>(null);
  useEffect(() => {
    end.current?.previousElementSibling?.scrollIntoView({ block: "start" });
  }, [plans.length, selected, plans.at(-1)?.state]);
  async function submit() {
    if (!draft.trim() || (!p.direct && !p.head)) return;
    const value = await run({
      kind: "plan",
      id: p.id,
      prompt: draft,
      model,
      base: p.head,
    });
    if (value !== undefined) edit("");
  }
  function thread(j: Job) {
    return (
      <button
        key={j.id}
        onClick={() => open(p.id, j.id)}
        className={"node " + (j.id === selected ? "chosen" : "")}
      >
        <span className="row">
          {j.planner ? <GitBranch /> : <CornerDownRight />}
          <strong>{label(j)}</strong>
        </span>
        <small
          className={waiting(j) ? "warn" : j.state === "Review" ? "good" : ""}
        >
          {j.state} · {j.route.local ? "Local" : j.route.model}
        </small>
      </button>
    );
  }
  return (
    <div className={"workspace " + (nav ? "navopen" : "")}>
      <nav>
        <span className="quiet">Projects</span>
        {db.projects.map((x) => (
          <button
            key={x.id}
            title={x.root}
            className={p.id === x.id ? "chosen" : ""}
            onClick={() => open(x.id)}
          >
            <FolderGit2 />
            <span className="truncate">{x.name}</span>
          </button>
        ))}
        <button className="mt-auto" onClick={() => show("Routing Rules")}>
          <ListOrdered />
          Routing Rules
        </button>
        <button onClick={() => show("Project settings")}>
          <Settings2 />
          Project settings
        </button>
      </nav>
      <main className="middle">
        <div className="heading">
          <button
            className="toggleNav"
            onClick={() => setNav(!nav)}
            aria-label="Show projects"
          >
            <PanelLeft />
          </button>
          {job && (
            <button onClick={() => open(p.id)}>
              <ArrowLeft />
              Coordinator
            </button>
          )}
          <h1 title={job?.title || p.name}>{job ? job.title : p.name}</h1>
          <button
            className="ml-auto"
            title="Project settings"
            onClick={() => show("Project settings")}
          >
            <Settings2 />
          </button>
        </div>
        {job ? (
          <Thread
            key={job.id}
            draft={draft}
            edit={edit}
            j={job}
            wt={p.direct ? p.root : worktrees + "\\" + job.id}
          />
        ) : (
          <>
            <div className="history">
              {!plans.length && (
                <div className="intro">
                  <GitBranch />
                  <h2>What would you like to change?</h2>
                  <p>
                    Describe a goal. Your coordinator will propose tasks for
                    approval.
                  </p>
                  <small>{p.root}</small>
                </div>
              )}
              {plans.map((j) => (
                <article key={j.id}>
                  <div className="row">
                    <b>You</b>
                    <small>{stamp(j.at)}</small>
                  </div>
                  <p className="message">{j.prompt}</p>
                  <button onClick={() => open(p.id, j.id)} className="byline">
                    Coordinator <span>· {j.route.model}</span>
                    <ArrowUpRight />
                  </button>
                  <p className="message">
                    {j.plan?.reply || j.detail || j.state}
                  </p>
                  {j.state === "Proposed" &&
                    j.detail?.startsWith("Kev unavailable") && (
                      <p className="warn">{j.detail}</p>
                    )}
                  {j.state === "Proposed" && <Batch j={j} />}
                  {j.state === "Held" && (
                    <button
                      className="outline"
                      onClick={() => run({ kind: "retry", id: j.id })}
                    >
                      Retry check
                    </button>
                  )}
                  {j.approved && (
                    <p className="quiet">
                      {jobs.filter((x) => x.parent === j.id).length} tasks
                      dispatched
                    </p>
                  )}
                </article>
              ))}
              <div ref={end} />
            </div>
            <div className="compose">
              <textarea
                aria-label="Message coordinator"
                placeholder="Message the coordinator…"
                value={draft}
                onChange={(e) => edit(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && e.ctrlKey) void submit();
                }}
              />
              <div className="row wrap">
                <select
                  aria-label="Hosted model"
                  value={model}
                  onChange={(e) => setModel(e.target.value)}
                >
                  {Array.from(
                    new Set([
                      ...(model.startsWith("gpt-") ? [model] : []),
                      ...(db.capacity?.models?.length
                        ? db.capacity.models
                        : ["gpt-6-sol", "gpt-6.3-astra"]),
                    ]),
                  ).map((m) => (
                    <option key={m}>{m}</option>
                  ))}
                  {db.claude_enabled && (
                    <option value="claude-opus-5-6">Claude · Opus 5.6</option>
                  )}
                  <option value="gemini-4-neon-medium">Gemini · Neon</option>
                  {db.selected_profile && (
                    <option value="local/gguf">
                      Local task · {db.selected_profile}
                    </option>
                  )}
                </select>
                <small>
                  {model === "local/gguf" ? "Local" : "Hosted · plan"} ·{" "}
                  {p.direct ? "Folder" : p.head.slice(0, 7) || "HEAD missing"}
                </small>
                <button
                  className="primary ml-auto"
                  disabled={
                    busy ||
                    (!p.direct && !p.head) ||
                    !draft.trim() ||
                    plans.some(live)
                  }
                  onClick={submit}
                >
                  {model === "local/gguf" ? "Preview" : "Plan"} <ArrowUp />
                </button>
              </div>
              <small>
                {model === "local/gguf"
                  ? "No hosted planner. Review before launching."
                  : p.direct
                    ? "Workers edit this folder in place, one task at a time."
                    : "Shares the goal and repository with the selected CLI. AI development requires GPT."}
              </small>
            </div>
          </>
        )}
      </main>
      <aside className="threads">
        <div className="row">
          <h2>{archive ? "Archive" : "Threads"}</h2>
          <button
            className="ml-auto"
            aria-label={archive ? "Show current" : "Show archive"}
            onClick={() => toggle(!archive)}
          >
            <Archive />
          </button>
        </div>
        {!archive && (
          <button
            className={"rootNode " + (!job ? "chosen" : "")}
            onClick={() => open(p.id)}
          >
            <Mark />
            Coordinator
          </button>
        )}
        <div className="tree">
          {list
            .filter((j) => j.planner || !list.some((x) => x.id === j.parent))
            .map((j) => (
              <div key={j.id}>
                {thread(j)}
                <div className="children">
                  {list.filter((x) => x.parent === j.id).map(thread)}
                </div>
              </div>
            ))}
        </div>
        {!list.length && (
          <p className="quiet">
            {archive
              ? "No archived threads."
              : "Approved tasks will appear here."}
          </p>
        )}
        <div className="footnote">
          {jobs.filter(live).length} active · limit {p.limit}
        </div>
      </aside>
    </div>
  );
}
function Batch({ j }: { j: Job }) {
  const { db, run, busy, lanes, show } = useApp();
  const p = db.projects.find((p) => p.id === j.project)!;
  return (
    <RoutedBatch
      j={j}
      p={p}
      db={db}
      run={run}
      busy={busy}
      lanes={lanes}
      show={show}
    />
  );
}
function Thread({
  j,
  wt,
  draft,
  edit,
}: {
  j: Job;
  wt: string;
  draft: string;
  edit: (s: string) => void;
}) {
  const { run, open, db, busy } = useApp();
  return (
    <section className="detail">
      <div className="row wrap">
        <MessageSquare />
        <strong>{j.state}</strong>
        <span>
          {j.route.local ? "Local" : "Hosted"} · {j.route.model}
        </span>
        <small>{j.base.slice(0, 7)}</small>
        {live(j) && (
          <button
            className="outline ml-auto"
            onClick={() => run({ kind: "stop", id: j.id })}
          >
            <Square />
            Stop
          </button>
        )}
      </div>
      {j.decision && (
        <small>
          {j.decision.reason} · {j.decision.mode} · Revision{" "}
          {j.decision.revision}
        </small>
      )}
      {j.planner && <p className="summary">{j.prompt}</p>}
      {j.planner && <p className="quiet">{j.detail}</p>}
      {j.after.length > 0 && (
        <small>
          Requires{" "}
          {j.after
            .map((d) => db.jobs.find((x) => x.id === d)?.title)
            .join(", ")}
        </small>
      )}
      {j.planner ? (
        <div className="threadBody">
          {j.plan && <p className="message">{j.plan.reply}</p>}
          {j.state === "Proposed" && <Batch j={j} />}
          {j.state === "Held" && !j.archived && (
            <button
              className="outline"
              onClick={() => run({ kind: "retry", id: j.id })}
            >
              Retry preflight
            </button>
          )}
          <Checkout j={j} wt={wt} />
        </div>
      ) : (
        <Suspense fallback={<p className="quiet">Opening conversation…</p>}>
          <WorkerChat
            j={j}
            wt={wt}
            run={run}
            busy={busy}
            draft={draft}
            edit={edit}
          >
            <>
              {j.observations?.length ? (
                <details className="checkout">
                  <summary>
                    Cleanup preview · Observation only <ChevronRight />
                  </summary>
                  <p>
                    Prism moves or deletes nothing. Other tools can also change
                    workspace files.
                  </p>
                  {j.observations
                    .slice()
                    .reverse()
                    .map((r) => (
                      <div key={r.attempt}>
                        <p>
                          Turn {r.attempt.slice(0, 8)} ·{" "}
                          {r.complete
                            ? r.succeeded
                              ? "Retained"
                              : "Stopped or failed"
                            : "Incomplete"}
                        </p>
                        {r.complete && (
                          <>
                            <p>
                              {r.added} new · {r.changed} changed · {r.missing}{" "}
                              missing · {r.output_hints} possible outputs
                            </p>
                            <p>
                              Scratch · {r.scratch_files} files ·{" "}
                              {r.scratch_bytes} bytes
                            </p>
                            {r.skipped > 0 && (
                              <p>Partial inventory. Some paths were skipped.</p>
                            )}
                            {r.samples.length > 0 && (
                              <pre>{r.samples.join("\n")}</pre>
                            )}
                          </>
                        )}
                        <div className="path">
                          {r.scratch ?? "Private scratch unavailable"}
                        </div>
                      </div>
                    ))}
                </details>
              ) : null}
              <Checkout j={j} wt={wt} />
            </>
          </WorkerChat>
        </Suspense>
      )}
    </section>
  );
}
function Checkout({ j, wt }: { j: Job; wt: string }) {
  const { run, open, db } = useApp();
  const direct = db.projects.find((p) => p.id === j.project)?.direct;
  const [confirm, set] = useState(false);
  return (
    <details className="checkout">
      <summary>
        <GitBranch /> {direct ? "Project folder" : "Worktree"}{" "}
        {j.changes && "and changes"} <ChevronRight />
      </summary>
      {j.changes && <pre>{j.changes}</pre>}
      {j.removed ? (
        <p>Checkout removed. Branch retained.</p>
      ) : (
        !["Held", "Checking", "Queued", "Waiting"].includes(j.state) && (
          <>
            <div className="path">
              {direct ? "Files are edited directly" : "prism/" + j.id}
              <br />
              {wt}
            </div>
            {j.evidence && (
              <p>
                {j.evidence.problem || "Patch checks passed"}
                {j.evidence.result && " · " + j.evidence.result}
                {j.evidence.reviewed_by.length > 0 && " · Independently reviewed"}
              </p>
            )}
            <div className="row wrap">
              <button onClick={() => navigator.clipboard.writeText(wt)}>
                <Copy />
                Copy path
              </button>
              {!direct && !live(j) && (
                <button onClick={() => run({ kind: "inspect", id: j.id })}>
                  <RefreshCw />
                  Check files
                </button>
              )}
              {!direct && j.state === "Review" && (
                <button onClick={() => run({ kind: "checkPatch", id: j.id })}>
                  Check patch
                </button>
              )}
              {j.state === "Review" && (
                <button onClick={() => run({ kind: "accept", id: j.id })}>
                  <Check />
                  {direct ? "Accept manually" : "Accept commit"}
                </button>
              )}
            </div>
          </>
        )
      )}
      {!live(j) && (
        <div className="row wrap">
          <button
            className="outline"
            onClick={async () => {
              if ((await run({ kind: "archive", id: j.id })) !== undefined)
                open(j.project);
            }}
          >
            <Archive />
            {j.archived ? "Restore" : "Archive"}
          </button>
          {!direct && j.archived && !j.removed && (
            <button
              className="warn"
              onClick={() => {
                if (confirm) void run({ kind: "remove", id: j.id });
                else set(true);
              }}
            >
              {confirm
                ? "Confirm removal · keep branch"
                : "Remove clean worktree"}
            </button>
          )}
        </div>
      )}
    </details>
  );
}
function Drawer({
  title,
  p,
  close,
  error,
}: {
  title: Panel;
  p?: Project;
  close: () => void;
  error: string;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const { db, run, busy, show, lanes, defaults } = useApp();
  const [limit, setLimit] = useState(p?.limit || 2),
    [profile, nameProfile] = useState(""),
    [approved, approve] = useState(false),
    [notes, setNotes] = useState(p?.notes || "");
  useEffect(() => {
    approve(false);
  }, [db.engine, db.weights]);
  useEffect(() => {
    ref.current?.showModal();
  }, []);
  return (
    <dialog
      ref={ref}
      className={title === "Routing Rules" ? "rulesPanel" : undefined}
      onCancel={close}
      onClick={(e) => {
        if (e.target === ref.current) close();
      }}
    >
      <section className="drawer">
        <div className="row">
          <h2>{title}</h2>
          <button className="ml-auto" aria-label="Close" onClick={close}>
            <X />
          </button>
        </div>
        {error && (
          <p className="warn" role="alert">
            {error}
          </p>
        )}
        {title === "Routing Rules" && p && (
          <RuleEditor
            p={p}
            db={db}
            lanes={lanes}
            defaults={defaults}
            busy={busy}
            run={run}
            close={close}
          />
        )}
        {title === "Usage" && (
          <>
            <label className="checkLine">
              <input
                type="checkbox"
                disabled={busy}
                checked={!!db.auto_resume}
                onChange={(e) =>
                  run({ kind: "autoResume", enabled: e.target.checked })
                }
              />
              Resume at reset
            </label>
            <small>
              Recheck before starting or continuing a confirmed stopped worker.
              Keep Prism open. Unknown limits stay paused.
            </small>
            {(["codex", "claude", "agy"] as const).map((cli) => {
              const cap = cli === "codex" ? db.capacity : db.allowances?.[cli];
              return (
                <section className="allowance" key={cli}>
                  <div className="row">
                    <h3>
                      {cli === "codex"
                        ? "Codex"
                        : cli === "agy"
                          ? "Antigravity · Gemini"
                          : "Claude Code · Opus"}
                    </h3>
                    <button
                      className="outline ml-auto"
                      disabled={busy}
                      onClick={() =>
                        run(
                          cli === "codex"
                            ? { kind: "usage" }
                            : { kind: "providerUsage", cli },
                        )
                      }
                    >
                      <RefreshCw />
                      {cli === "codex"
                        ? "Check usage"
                        : cli === "agy"
                          ? "Check Gemini"
                          : "Check Claude"}
                    </button>
                  </div>
                  {!cap ? (
                    <small>Unchecked · no usage data</small>
                  ) : (
                    <>
                      {cap.windows.map(([used, mins, reset], i) => (
                        <div key={i} className="quotaWindow">
                          <div className="row">
                            <span>
                              {mins === 10080
                                ? "Weekly"
                                : mins
                                  ? mins / 60 + " hours"
                                  : "Window " + (i + 1)}
                            </span>
                            <small>
                              {reset
                                ? "Resets " + stamp(reset)
                                : "Reset time unknown"}
                            </small>
                            <b className="ml-auto">{used}% used</b>
                          </div>
                          <progress
                            aria-label={cli + " usage " + (i + 1)}
                            value={used}
                            max="100"
                          />
                        </div>
                      ))}
                      <small>
                        Last observed {stamp(cap.checked)}
                        {!cap.models?.length ? " · Model unconfirmed" : ""}
                      </small>
                    </>
                  )}
                  {cli === "claude" && (
                    <>
                      <label className="checkLine">
                        <input
                          type="checkbox"
                          checked={!!db.claude_enabled}
                          onChange={(e) =>
                            run({
                              kind: "enableClaude",
                              enabled: e.target.checked,
                            })
                          }
                        />
                        Enable Claude Code for permitted use
                      </label>
                      <small>
                        Use only with authorization under Anthropic’s terms.
                        Excluded from AI development.
                      </small>
                    </>
                  )}
                </section>
              );
            })}
            <h3>Task queue</h3>
            {db.jobs
              .filter(
                (j) =>
                  active(j) && ["Queued", "Held", "Waiting"].includes(j.state),
              )
              .map((j) => (
                <Pending j={j} key={j.id} />
              ))}
            {!db.jobs.some(
              (j) =>
                active(j) && ["Queued", "Held", "Waiting"].includes(j.state),
            ) && <p>No tasks waiting.</p>}
          </>
        )}
        {title === "Updates" && (
          <>
            <p>New CLI releases queue automatically. Prism waits until idle.</p>
            {[...db.releases]
              .sort((a, b) => a.name.localeCompare(b.name))
              .map((r) => (
                <section key={r.name} className="release">
                  <h3>
                    {names[r.name] || r.name} <small>{r.installed}</small>
                  </h3>
                  <p>
                    {r.status} {r.offered}
                  </p>
                  {r.checked > 0 && (
                    <small>Last checked {stamp(r.checked)}</small>
                  )}
                  <div className="row wrap">
                    <small>
                      {db.installing === r.name
                        ? "Updating…"
                        : db.updates?.[r.name]?.status}
                    </small>
                    {r.status.startsWith("New") &&
                      db.installing !== r.name &&
                      (r.name === "Prism" ? (
                        <small>Update from the native desktop.</small>
                      ) : (
                        <>
                          {(!db.updates?.[r.name] ||
                            db.updates[r.name].status.startsWith("Failed")) && (
                            <button
                              onClick={() =>
                                run({
                                  kind: "update",
                                  name: r.name,
                                  version: r.offered,
                                  immediate: false,
                                })
                              }
                            >
                              Queue
                            </button>
                          )}
                          <button
                            onClick={() => {
                              if (
                                window.confirm(
                                  "Update " +
                                    r.name +
                                    " now? This can interrupt active or queued work, including sessions outside Prism.",
                                )
                              ) {
                                void run({
                                  kind: "update",
                                  name: r.name,
                                  version: r.offered,
                                  immediate: true,
                                });
                              }
                            }}
                          >
                            Update now
                          </button>
                          {db.updates?.[r.name] && (
                            <button
                              onClick={() =>
                                run({ kind: "later", name: r.name })
                              }
                            >
                              Defer
                            </button>
                          )}
                        </>
                      ))}
                  </div>
                </section>
              ))}
            <button
              className="outline"
              onClick={() => run({ kind: "updates" })}
            >
              <RefreshCw />
              Check again
            </button>
          </>
        )}
        {title === "Project settings" && p && (
          <>
            <h3>{p.name}</h3>
            <div className="path">{p.root}</div>
            <label>
              Concurrent threads
              <select
                disabled={p.direct}
                value={limit}
                onChange={(e) => setLimit(Number(e.target.value))}
              >
                {[1, 2, 3, 4].map((n) => (
                  <option key={n}>{n}</option>
                ))}
              </select>
            </label>
            <label>
              Private notes
              <textarea
                rows={6}
                value={notes}
                onChange={(e) => setNotes(e.target.value)}
              />
            </label>
            <small>Stored on this device. Never attached automatically.</small>
            <button
              className="primary"
              onClick={async () => {
                if (
                  (await run({ kind: "settings", id: p.id, notes, limit })) !==
                  undefined
                )
                  close();
              }}
            >
              Save settings
            </button>
            <button onClick={() => show("Routing Rules")}>
              <ListOrdered />
              Routing Rules <ChevronRight />
            </button>
            <button onClick={() => show("Local model")}>
              Local model <ChevronRight />
            </button>
          </>
        )}
        {title === "Local model" && (
          <>
            <p>
              Experimental · use only trusted binaries and models. Test on a
              disposable project first. Codex still manages its own tools and
              permissions.
            </p>
            <h3>Saved profiles</h3>
            <div className="row wrap">
              {db.profiles?.map((p) => (
                <button
                  className="outline"
                  key={p.name}
                  disabled={busy || db.selected_profile === p.name}
                  onClick={() => run({ kind: "selectProfile", name: p.name })}
                >
                  {p.name}
                  {db.selected_profile === p.name ? " · active" : ""}
                </button>
              ))}
            </div>
            <h3>llama.cpp · b13810 · Windows x64</h3>
            <small>
              Download an engine or select an existing installation. MIT
              license.
            </small>
            <div className="row wrap">
              {[
                ["cpu", "CPU · 28 MB"],
                ["vulkan", "Vulkan · 31 MB"],
                ["sycl", "SYCL · 187 MB"],
              ].map(([backend, label]) => (
                <button
                  key={backend}
                  className="outline"
                  disabled={busy}
                  onClick={() => run({ kind: "downloadEngine", backend })}
                >
                  {label}
                </button>
              ))}
            </div>
            <button className="outline" onClick={() => run({ kind: "engine" })}>
              Choose llama-server.exe
            </button>
            <small>{db.engine}</small>
            <button
              className="outline"
              onClick={() => run({ kind: "weights" })}
            >
              Choose GGUF
            </button>
            <small>{db.weights}</small>
            <label>
              Profile name
              <input
                placeholder="e.g. Qwen · CPU"
                value={profile}
                onChange={(e) => nameProfile(e.target.value)}
              />
            </label>
            <label className="checkLine">
              <input
                type="checkbox"
                checked={approved}
                onChange={(e) => approve(e.target.checked)}
              />
              I verified this is a non-Claude model and approve it for AI
              development.
            </label>
            <button
              className="outline"
              disabled={busy || !profile.trim() || !db.engine || !db.weights}
              onClick={async () => {
                if (
                  (await run({
                    kind: "saveProfile",
                    name: profile,
                    approved,
                  })) !== undefined
                ) {
                  nameProfile("");
                  approve(false);
                }
              }}
            >
              {db.profiles?.some((p) => p.name === profile.trim())
                ? "Replace profile"
                : "Save profile"}
            </button>
            <small>
              One local worker at a time. Choose Local task to skip hosted
              planning.
            </small>
            <h3>Kev 4B · local routing</h3>
            <small>
              {db.kev
                ? "Verified · " + db.kev
                : "CPU Q4 · 2,528,544,324 bytes · Apache 2.0"}
            </small>
            <div className="row wrap">
              {!db.kev && (
                <button
                  className="outline"
                  disabled={busy}
                  onClick={() => run({ kind: "installKev", download: true })}
                >
                  Download Kev
                </button>
              )}
              <button
                className="outline"
                disabled={busy}
                onClick={() => run({ kind: "installKev", download: false })}
              >
                Verify existing folder
              </button>
            </div>
            {db.kev && (
              <label className="checkLine">
                <input
                  type="checkbox"
                  checked={!!db.auto_kev}
                  onChange={(e) =>
                    run({ kind: "autoKev", enabled: e.target.checked })
                  }
                />
                Ask Kev automatically for new plans
              </label>
            )}
            <small>
              Explicit rules take priority. Kev exits after each batch.
            </small>
          </>
        )}
      </section>
    </dialog>
  );
}
function Pending({ j }: { j: Job }) {
  const { open, db, busy, run } = useApp();
  const blockers = j.after
    .map((id) => db.jobs.find((x) => x.id === id))
    .filter((x) => x?.state !== "Accepted");
  const project = db.projects.find((p) => p.id === j.project);
  const queued = j.state === "Queued" || j.state === "Waiting";
  return (
    <section className="queueEntry">
      <small>
        {project?.name} · {j.route.local ? "Local" : j.route.model} · {j.state}
      </small>
      <button onClick={() => open(j.project, j.id)}>
        {label(j)} <ChevronRight />
      </button>
      <p>
        {j.reset
          ? (j.session ? "Continue this session" : "First start") +
            " · recheck " +
            stamp(j.reset)
          : !queued
            ? j.detail
            : blockers.length
              ? "Waiting for approval of " +
                blockers.map((x) => x?.title ?? "missing task").join(", ")
              : "Waiting for a worker slot"}
      </p>
      <button
        className="outline"
        disabled={busy}
        onClick={() => run({ kind: queued ? "pause" : "retry", id: j.id })}
      >
        {queued
          ? "Pause"
          : j.detail === "Paused by you"
            ? "Return to queue"
            : "Retry check"}
      </button>
    </section>
  );
}
createRoot(document.getElementById("root")!).render(<App />);
