import {
  memo,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import Markdown from "react-markdown";
import {
  ArrowUp,
  Check,
  ChevronRight,
  Copy,
  FilePenLine,
  ShieldQuestion,
  SquareChevronRight,
  Wrench,
  ArrowDown,
} from "lucide-react";
import {
  conversation,
  onChat,
  live,
  stamp,
  type Action,
  type Job,
  type Entry,
  type Chat,
} from "./ipc";

const time = (at: number) =>
  new Date(at * 1000).toLocaleTimeString(undefined, {
    hour: "numeric",
    minute: "2-digit",
  });
function activityName(e: Entry) {
  if (e.kind === "edit")
    return e.text
      .split(", ")
      .map((p) => p.split(/[\\/]/).pop())
      .join(", ");
  if (e.kind === "command")
    return e.text.replace(
      /^"[^"]*\\(?:pwsh|powershell)\.exe" -Command '(.*)'$/i,
      "$1",
    );
  return e.text;
}
const Message = memo(
  function Message({ e, author = "Codex" }: { e: Entry; author?: string }) {
    const [copied, setCopied] = useState(false);
    if (e.kind === "notice") return <p className="warn">{e.text}</p>;
    if (e.kind === "user" || e.kind === "assistant") {
      const mine = e.kind === "user";
      return (
        <div className="utterance">
          <div className="row speaker">
            <b>{mine ? "You" : author}</b>
            <small title={stamp(e.at)}>{time(e.at)}</small>
            {e.status === "incomplete" && <small>Interrupted</small>}
            <button
              aria-label={copied ? "Copied" : "Copy message"}
              title={copied ? "Copied" : "Copy message"}
              onClick={async () => {
                await navigator.clipboard.writeText(e.text);
                setCopied(true);
                setTimeout(() => setCopied(false), 1600);
              }}
            >
              {copied ? <Check /> : <Copy />}
            </button>
          </div>
          {mine ? (
            <div className="prose own">{e.text}</div>
          ) : (
            <div className="prose">
              <Markdown
                skipHtml
                disallowedElements={["img", "a"]}
                unwrapDisallowed
              >
                {e.text}
              </Markdown>
            </div>
          )}
        </div>
      );
    }
    const cmd = e.kind === "command",
      file = e.kind === "edit",
      bad = ["failed", "declined", "incomplete"].includes(e.status);
    return (
      <details className="activity">
        <summary>
          {cmd ? (
            <SquareChevronRight />
          ) : file ? (
            <FilePenLine />
          ) : e.kind === "decision" ? (
            <ShieldQuestion />
          ) : (
            <Wrench />
          )}
          <span className={cmd ? "mono truncate" : "truncate"} title={e.text}>
            {file ? "Edit · " : ""}
            {activityName(e)}
          </span>
          <small className={bad ? "warn" : ""}>
            {e.status === "running" ? (
              "In progress"
            ) : bad ? (
              e.status
            ) : (
              <Check className="good" aria-label="Done" />
            )}
          </small>
          <ChevronRight />
        </summary>
        {cmd && <pre>{e.text}</pre>}
        {e.detail ? (
          <pre>{e.detail}</pre>
        ) : (
          <small>
            {e.status === "running" ? "Waiting for output…" : "No output"}
          </small>
        )}
      </details>
    );
  },
  (a, b) =>
    a.author === b.author &&
    a.e.id === b.e.id &&
    a.e.status === b.e.status &&
    a.e.text === b.e.text &&
    a.e.detail === b.e.detail,
);

type Props = {
  j: Job;
  wt: string;
  draft: string;
  edit: (value: string) => void;
  busy: boolean;
  run: (action: Action) => Promise<string | undefined>;
  children: ReactNode;
};
export default function WorkerChat({
  j,
  wt,
  draft,
  edit,
  busy,
  run,
  children,
}: Props) {
  const [log, setLog] = useState<Chat>(),
    [error, setError] = useState(""),
    [below, setBelow] = useState(false);
  const view = useRef<HTMLDivElement>(null),
    pinned = useRef(true),
    reload = useRef(() => {});
  const [sending, setSending] = useState(false);
  useEffect(() => {
    let closed = false,
      reading = false,
      again = false;
    async function read() {
      if (closed) return;
      if (reading) {
        again = true;
        return;
      }
      reading = true;
      do {
        again = false;
        try {
          const next = await conversation(j.id);
          if (!closed) {
            setLog(next);
            setError("");
          }
        } catch (err) {
          if (!closed) setError(String(err));
        }
      } while (again && !closed);
      reading = false;
    }
    reload.current = read;
    const off = onChat(j.id, read);
    void off.then(read).catch((e) => {
      if (!closed) setError(String(e));
    });
    return () => {
      closed = true;
      void off.then((f) => f()).catch(() => {});
    };
  }, [j.id]);
  useEffect(() => {
    reload.current();
  }, [j.state, j.event]);
  function bottom() {
    const el = view.current;
    if (el) {
      el.scrollTop =
        el.scrollHeight - el.clientHeight < 44 ? 0 : el.scrollHeight;
      pinned.current = true;
      setBelow(false);
    }
  }
  useLayoutEffect(() => {
    if (pinned.current) bottom();
  }, [log, j.state]);
  const active = live(j),
    held = j.state === "Held" || j.state === "Waiting",
    pending = active || held || j.state === "Queued";
  const ask = j.state === "Approval" ? log?.requests[0] : undefined;
  const usable = !j.archived && !j.removed && j.state !== "Accepted";
  const canReply = usable && !!j.session && !pending;
  async function send() {
    if (!canReply || busy || sending || !draft.trim()) return;
    setSending(true);
    if (
      (await run({ kind: "reply", id: j.id, text: draft.trim() })) !== undefined
    ) {
      edit("");
      bottom();
    }
    setSending(false);
  }
  return (
    <>
      <div
        className="transcript"
        ref={view}
        role="log"
        aria-label="Worker conversation"
        aria-live="off"
        onScroll={(e) => {
          const el = e.currentTarget;
          pinned.current =
            el.scrollHeight - el.scrollTop - el.clientHeight < 48;
          setBelow(!pinned.current);
        }}
      >
        {log?.cut && (
          <small>
            Showing recent activity. Older messages are outside the local
            history limit.
          </small>
        )}
        {log?.entries.length ? (
          log.entries.map((e) => (
            <Message
              author={
                j.route.local
                  ? "Local"
                  : j.route.model.startsWith("claude")
                    ? "Claude"
                    : j.route.model.startsWith("gemini")
                      ? "Gemini"
                      : "Codex"
              }
              key={e.id}
              e={e}
            />
          ))
        ) : (
          <Message
            e={{
              kind: "user",
              id: j.id,
              at: j.at,
              text: j.prompt,
              status: "completed",
              detail: "",
            }}
          />
        )}
        {error && (
          <p role="alert" className="warn">
            {error}
          </p>
        )}
        {j.followup && j.followup !== log?.entries.at(-1)?.text && (
          <p className="prose own">{j.followup}</p>
        )}
        {j.followup && !pending && usable && (
          <button disabled={!!draft.trim()} onClick={() => edit(j.followup!)}>
            Restore unsent message
          </button>
        )}
        {j.state !== "Approval" &&
          (pending || log?.entries.at(-1)?.text !== j.detail) && (
            <p className="chatStatus" role="status">
              {pending && <span className="inkDot" />}
              {j.detail || j.state}
            </p>
          )}
        {held && usable && (
          <button
            disabled={busy}
            className="outline"
            onClick={() => run({ kind: "retry", id: j.id })}
          >
            Retry preflight
          </button>
        )}
        {children}
      </div>
      {ask ? (
        <section
          className="approval"
          aria-label="Permission request"
          key={ask.token}
        >
          <div className="row">
            <ShieldQuestion />
            <strong>
              {ask.kind === "command"
                ? "Allow this command?"
                : "Allow these file changes?"}
            </strong>
          </div>
          <div className="requestText">
            <small>{ask.cwd || wt}</small>
            <pre>{ask.action}</pre>
            {ask.reason && <p>{ask.reason}</p>}
          </div>
          <div className="row">
            <button
              className="outline ml-auto"
              disabled={busy}
              onClick={() =>
                run({
                  kind: "decide",
                  id: j.id,
                  token: ask.token,
                  allow: false,
                })
              }
            >
              Decline
            </button>
            <button
              className="primary"
              disabled={busy}
              onClick={() =>
                run({ kind: "decide", id: j.id, token: ask.token, allow: true })
              }
            >
              Allow once
            </button>
          </div>
        </section>
      ) : (
        usable &&
        (j.session || pending) && (
          <div className="compose reply">
            <textarea
              aria-label="Message worker"
              placeholder={
                active
                  ? "Draft a follow-up while the worker runs…"
                  : "Message this worker…"
              }
              rows={2}
              value={draft}
              readOnly={sending}
              onChange={(e) => edit(e.target.value)}
              onKeyDown={(e) => {
                if (
                  e.key === "Enter" &&
                  !e.shiftKey &&
                  !e.nativeEvent.isComposing &&
                  canReply
                ) {
                  e.preventDefault();
                  void send();
                }
              }}
            />
            <div className="row">
              {below ? (
                <button className="latest" onClick={bottom}>
                  <ArrowDown />
                  Latest
                </button>
              ) : (
                <small>
                  {pending
                    ? "Send when this turn finishes"
                    : "Enter to send · Shift + Enter for a new line"}
                </small>
              )}
              <button
                className="primary ml-auto"
                disabled={!canReply || busy || sending || !draft.trim()}
                onClick={send}
              >
                Send <ArrowUp />
              </button>
            </div>
          </div>
        )
      )}
    </>
  );
}
