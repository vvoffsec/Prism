import { useLayoutEffect, useRef } from "react";
import { terminal, type Frame, type Job, live } from "./ipc";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import "@xterm/xterm/css/xterm.css";

function make(id: string) {
  const element = document.createElement("div");
  element.className = "screen";
  const term = new Terminal({
    cols: 90,
    rows: 28,
    scrollback: 1200,
    fontFamily: "Cascadia Mono, Consolas, monospace",
    fontSize: 13,
    theme: { background: "#191816", foreground: "#f3ebdc", cursor: "#ffa188" },
    allowProposedApi: false,
  });
  const fit = new FitAddon();
  term.loadAddon(fit);
  term.onData((text) => {
    void terminal(id, { kind: "input", text }).catch(() => {});
  });
  term.onResize(({ cols, rows }) => {
    void terminal(id, { kind: "size", cols, rows }).catch(() => {});
  });
  return { element, term, fit };
}
const bank = new Map<string, ReturnType<typeof make>>();
function get(id: string) {
  if (!bank.has(id)) bank.set(id, make(id));
  return bank.get(id)!;
}
export function write({ id, bytes }: Frame) {
  const entry = get(id);
  entry.term.write(
    new Uint8Array(bytes),
    () => void terminal(id, { kind: "ack" }).catch(() => {}),
  );
}
export function prune(jobs: Job[]) {
  for (const [id, t] of bank) {
    if (jobs.some((j) => j.id === id && live(j)) || t.element.isConnected)
      continue;
    t.term.dispose();
    bank.delete(id);
  }
}
export function Console({ id }: { id: string }) {
  const ref = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const { term, element, fit } = get(id);
    const el = ref.current!;
    el.append(element);
    // Hidden threads keep a bounded parser and answer terminal queries without a DOM renderer.
    if (!term.element) term.open(element);
    const reflow = () => {
      if (el.clientWidth > 0 && el.clientHeight > 0) fit.fit();
    };
    const obs = new ResizeObserver(reflow);
    obs.observe(el);
    reflow();
    term.focus();
    return () => {
      obs.disconnect();
      element.remove();
    };
  }, [id]);
  return <div className="console" ref={ref} />;
}
