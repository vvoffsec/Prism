import { useState, useEffect } from "react";
import {
  ArrowDown,
  ArrowUp,
  ArrowRight,
  Plus,
  Trash2,
  ListOrdered,
} from "lucide-react";
import {
  preview,
  type Action,
  type Rules,
  type Decision,
  type Project,
  type Job,
  type Item,
  type Lane,
  type DB,
} from "./ipc";

type Controls = {
  busy: boolean;
  run: (action: Action) => Promise<string | undefined>;
  lanes: Lane[];
};
function usePreview(
  p: Project,
  db: DB,
  parent: string | null,
  items: Item[],
  choices: (string | null)[],
  draft: Rules | null,
) {
  const [response, set] = useState<{
    key: string;
    results?: Decision[];
    error?: string;
  }>();
  const input = JSON.stringify([p.id, parent, items, choices, draft]);
  const key = JSON.stringify([
    input,
    p.routing.revision,
    db.capacity,
    db.allowances,
    db.claude_enabled,
    db.selected_profile,
    db.kev_generation,
    db.weights,
    db.engine,
  ]);
  useEffect(() => {
    let active = true;
    const timer = setTimeout(() => {
      const args: Parameters<typeof preview> = JSON.parse(input);
      preview(...args)
        .then((results) => {
          if (active) set({ key, results });
        })
        .catch((e) => {
          if (active) set({ key, error: String(e) });
        });
    }, 120);
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [input, key]);
  return { key, ...(response?.key === key ? response : {}) };
}
export function destination(d: Pick<Decision, "mode">, lanes: Lane[]) {
  return lanes.find((l) => l.id === d.mode)?.label || "Unavailable model";
}

export function RoutedBatch({
  j,
  p,
  db,
  lanes,
  busy,
  run,
  show,
}: {
  j: Job;
  p: Project;
  db: DB;
  show: (name: "Model rules" | "Local model" | "Usage") => void;
} & Controls) {
  const [items, set] = useState(j.plan!.tasks);
  const [choices, choose] = useState<(string | null)[]>(() =>
    items.map(() => null),
  );
  const [confirmed, confirm] = useState("");
  const { results, error, key } = usePreview(p, db, j.id, items, choices, null);
  const high = results?.some((d) => d.risk_level === "high");
  const ready =
    results?.length === items.length &&
    !results.some((d) => d.blocked) &&
    (!high || confirmed === key);
  const change = (i: number, update: Partial<Item>) =>
    set(items.map((t, n) => (i === n ? { ...t, ...update } : t)));
  return (
    <section className="batch">
      <div className="row batchTitle">
        <h2>Proposed tasks</h2>
        {db.kev && !j.route.local && (
          <button
            className="outline"
            disabled={busy}
            onClick={() =>
              run({
                kind: "askKev",
                project: p.id,
                parent: j.id,
                items,
                draft: null,
              })
            }
          >
            Ask Kev
          </button>
        )}
        <button className="ml-auto" onClick={() => show("Model rules")}>
          <ListOrdered /> Model rules
        </button>
      </div>
      {items.map((t, i) => {
        const d = results?.[i];
        const id = i + 1;
        const chosen = choices[i] ?? "";
        const model = d?.route.local
          ? d.route.weights?.split(/[\\/]/).pop()
          : d?.route.model;
        return (
          <div className="task" key={i}>
            <input
              aria-label={"Task " + id}
              value={t.title}
              onChange={(e) => change(i, { title: e.target.value })}
            />
            <textarea
              aria-label={"Instructions " + id}
              value={t.prompt}
              onChange={(e) => change(i, { prompt: e.target.value })}
            />
            <div className="row wrap taskRoute">
              <small>
                {t.after.length
                  ? "After " + t.after.map((n) => n + 1).join(", ")
                  : "Independent"}
              </small>
              <select
                aria-label={"Destination " + id}
                value={chosen}
                onChange={(e) =>
                  choose(
                    choices.map((v, n) =>
                      n === i ? e.target.value || null : v,
                    ),
                  )
                }
              >
                <option value="">
                  Auto ·{" "}
                  {d && !chosen
                    ? d.mode === "coordinator"
                      ? j.route.model
                      : destination(d, lanes)
                    : "Rules"}
                </option>
                {lanes.map((l) => (
                  <option key={l.id} value={l.id} disabled={!!l.unavailable}>
                    {l.id === "coordinator"
                      ? "Plan · " + j.route.model
                      : l.label}
                    {l.unavailable ? " (preview)" : ""}
                  </option>
                ))}
              </select>
              <small>
                {d?.source === "rule" || d?.source === "kev"
                  ? d.reason
                  : d?.source === "manual"
                    ? "Manual"
                    : d
                      ? "Planning model"
                      : "Checking…"}
              </small>
              {d?.risk_level === "high" && (
                <small className="warn">
                  High risk{d.needs_security_audit ? " · review suggested" : ""}
                </small>
              )}
            </div>
            {d && d.mode !== "coordinator" && (
              <small className="routeModel">
                {d.target_cli} · {model || "Model not set"}
                {d.route.local ? " · local" : " · hosted"}
              </small>
            )}
            {d?.blocked && (
              <div className="row wrap">
                <small className="warn">{d.blocked}</small>
                {d.route.local ? (
                  <button onClick={() => show("Local model")}>
                    Local model
                  </button>
                ) : (
                  d.target_cli === "codex" && (
                    <button onClick={() => show("Usage")}>Usage</button>
                  )
                )}
              </div>
            )}
          </div>
        );
      })}
      {error && (
        <p className="warn" role="alert">
          {error}
        </p>
      )}
      {high && (
        <label className="checkLine">
          <input
            type="checkbox"
            checked={confirmed === key}
            onChange={(e) => confirm(e.target.checked ? key : "")}
          />
          I reviewed the high-risk tasks and their destinations.
        </label>
      )}
      <small>
        Separate checkouts · Base {j.base.slice(0, 7)} · Hosted tasks send their
        instructions and checkout context to Codex.
      </small>
      <button
        className="primary"
        disabled={busy || !ready}
        onClick={() =>
          results &&
          run({
            kind: "approve",
            id: j.id,
            items,
            selections: results.map((expected, i) => ({
              expected,
              choice: choices[i],
            })),
            confirm_risk: confirmed === key,
          })
        }
      >
        Approve {items.length} {items.length === 1 ? "task" : "tasks"}{" "}
        <ArrowRight />
      </button>
    </section>
  );
}

export function RuleEditor({
  p,
  db,
  defaults,
  lanes,
  busy,
  run,
  close,
}: { p: Project; db: DB; defaults: Rules; close: () => void } & Controls) {
  const [request, setRequest] = useState("");
  const [proposal, setProposal] = useState<Rules>();
  const [original] = useState(p.routing);
  const [rules, edit] = useState(original.current);
  const [sample, test] = useState("Prove correctness of the sorting algorithm");
  const { results, error } = usePreview(
    p,
    db,
    null,
    [{ title: "", prompt: sample, after: [] }],
    [null],
    rules,
  );
  const result = results?.[0];
  const dirty = JSON.stringify(rules) !== JSON.stringify(original.current);
  const stale = original.revision !== p.routing.revision;
  function move(i: number, delta: number) {
    const rows = [...rules.rows];
    const [row] = rows.splice(i, 1);
    rows.splice(i + delta, 0, row);
    edit({ ...rules, rows });
  }
  return (
    <>
      <div>
        <h3>{p.name}</h3>
        <small>
          Revision {original.revision} · Local phrase rules ·{" "}
          {db.kev ? "Kev 4B ready" : "Kev not installed"}
        </small>
      </div>
      <div className="ruleOptions">
        <label className="checkLine">
          <input
            type="checkbox"
            checked={rules.ai_project}
            onChange={(e) => edit({ ...rules, ai_project: e.target.checked })}
          />
          AI development project
        </label>
        <small>Requires GPT coordination. Claude is excluded.</small>
        <label className="localChoice">
          Local models
          <select
            value={rules.local_workers}
            onChange={(e) =>
              edit({
                ...rules,
                local_workers: e.target.value as Rules["local_workers"],
              })
            }
          >
            <option value="off">Off</option>
            <option value="manual">Ask each time</option>
            <option value="rules">Allow matching rules</option>
          </select>
        </label>
      </div>
      <details className="ruleDraft">
        <summary>Draft a rule with Codex</summary>
        <p>
          GPT-6 Luna receives the request and current phrase rows only. Review
          edits before saving.
        </p>
        <textarea
          value={request}
          onChange={(e) => {
            setRequest(e.target.value);
            setProposal(undefined);
          }}
          placeholder="Use my local model for form tests"
          aria-label="Rule request"
        />
        <button
          className="outline"
          disabled={!request.trim() || busy || stale}
          onClick={async () => {
            const reply = await run({
              kind: "proposeRules",
              id: p.id,
              revision: original.revision,
              rules,
              text: request,
            });
            if (reply) setProposal(JSON.parse(reply));
          }}
        >
          Preview with Luna
        </button>
        {proposal && (
          <>
            <h3>Proposed order</h3>
            {proposal.rows.map((r, i) => (
              <p key={i}>
                {i + 1}. {r.phrases} → {destination(r, lanes)}
                {!r.enabled ? " · disabled" : ""}
              </p>
            ))}
            <div className="row">
              <button
                className="outline"
                onClick={() => {
                  edit(proposal);
                  setProposal(undefined);
                }}
              >
                Use draft
              </button>
              <button onClick={() => setProposal(undefined)}>Discard</button>
            </div>
          </>
        )}
      </details>
      <section className="ruleTest">
        <h3>Test a task</h3>
        <textarea
          aria-label="Test a task"
          value={sample}
          rows={2}
          maxLength={8000}
          onChange={(e) => test(e.target.value)}
        />
        <div aria-live="polite">
          {error ? (
            <p className="warn">{error}</p>
          ) : !sample.trim() ? (
            <small>Enter a sample instruction.</small>
          ) : result ? (
            <>
              <b>{destination(result, lanes)}</b> · {result.reason}
              <br />
              <small>
                {result.target_cli} ·{" "}
                {result.route.model || "Chosen at planning"} ·{" "}
                {result.risk_level} risk
              </small>
              {result.blocked && <p className="warn">{result.blocked}</p>}
            </>
          ) : (
            <small>Checking…</small>
          )}
        </div>
        {db.kev ? (
          <>
            <button
              className="outline"
              disabled={busy || !sample.trim()}
              onClick={() =>
                run({
                  kind: "askKev",
                  project: p.id,
                  parent: null,
                  items: [{ title: "", prompt: sample, after: [] }],
                  draft: rules,
                })
              }
            >
              Ask Kev
            </button>
            <small>
              Local inference for unmatched tasks. Refresh Usage for hosted
              options.
            </small>
          </>
        ) : (
          <small>Only local rules run here. No model calls or checkouts.</small>
        )}
      </section>
      <div>
        <h3>First match wins</h3>
        <small>
          Separate phrases with commas. Each task still needs your batch
          approval.
        </small>
      </div>
      <ol className="ruleList">
        {rules.rows.map((row, i) => {
          const update = (props: Partial<typeof row>) =>
            edit({
              ...rules,
              rows: rules.rows.map((r, k) =>
                k === i ? { ...r, ...props } : r,
              ),
            });
          return (
            <li key={i}>
              <div className="row">
                <input
                  aria-label={"Enable rule " + (i + 1)}
                  title="Enabled"
                  type="checkbox"
                  checked={row.enabled}
                  onChange={(e) => update({ enabled: e.target.checked })}
                />
                <select
                  aria-label={"Rule " + (i + 1) + " destination"}
                  value={row.mode}
                  onChange={(e) => update({ mode: e.target.value })}
                >
                  {lanes.map((l) => (
                    <option value={l.id} key={l.id}>
                      {l.label}
                      {l.unavailable ? " (preview)" : ""}
                    </option>
                  ))}
                </select>
                <button
                  title="Move up"
                  aria-label={"Move rule " + (i + 1) + " up"}
                  disabled={i === 0}
                  onClick={() => move(i, -1)}
                >
                  <ArrowUp />
                </button>
                <button
                  title="Move down"
                  aria-label={"Move rule " + (i + 1) + " down"}
                  disabled={i === rules.rows.length - 1}
                  onClick={() => move(i, 1)}
                >
                  <ArrowDown />
                </button>
                <button
                  title="Remove"
                  aria-label={"Remove rule " + (i + 1)}
                  onClick={() =>
                    edit({
                      ...rules,
                      rows: rules.rows.filter((_, n) => n !== i),
                    })
                  }
                >
                  <Trash2 />
                </button>
              </div>
              <textarea
                aria-label={"Rule " + (i + 1) + " phrases"}
                rows={2}
                placeholder="Phrases to match"
                value={row.phrases}
                onChange={(e) => update({ phrases: e.target.value })}
              />
            </li>
          );
        })}
      </ol>
      <button
        className="outline"
        disabled={rules.rows.length >= 32}
        onClick={() =>
          edit({
            ...rules,
            rows: [
              ...rules.rows,
              { enabled: true, mode: "coordinator", phrases: "" },
            ],
          })
        }
      >
        <Plus />
        Add rule
      </button>
      <div className="ruleFooter">
        {stale && (
          <p className="warn">Rules changed. Reopen this drawer to refresh.</p>
        )}
        <div className="row wrap">
          <button
            disabled={busy}
            onClick={() => edit({ ...rules, rows: defaults.rows })}
          >
            Reset rules
          </button>
          {original.previous && (
            <button
              disabled={busy}
              onClick={() => edit({ ...rules, rows: original.previous!.rows })}
            >
              Restore previous
            </button>
          )}
          <button
            className="primary ml-auto"
            disabled={busy || !dirty || stale || !!error || !result}
            onClick={async () => {
              if (
                (await run({
                  kind: "saveRules",
                  id: p.id,
                  revision: original.revision,
                  rules,
                })) !== undefined
              )
                close();
            }}
          >
            Save rules
          </button>
        </div>
      </div>
    </>
  );
}
