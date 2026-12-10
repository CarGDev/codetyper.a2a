import { Snapshot, Task } from "./interfaces/panel.interface";
import { OPEN, PALETTE, NAMED, INITIAL_STATE, cost } from "./constants/panel";

export const isOpen = (t: Task): boolean => OPEN.includes(t.state);
export const waiting = (s: Snapshot): Task[] =>
  s.tasks.filter(
    (t) => t.state === "input-required" || t.state === "auth-required",
  );
export const capped = (s: Snapshot): Task[] =>
  s.tasks.filter((t) => t.hop_capped);

/** Filled part and thin rule of the progress bar: `[full, rest]`, e.g. `["██████", "──────"]`. */
export const barParts = (
  done: number,
  total: number,
  width = 12,
): [string, string] => {
  if (total <= 0) return ["", "─".repeat(width)];
  const full = Math.min(width, Math.round((done / total) * width));
  return ["█".repeat(full), "─".repeat(width - full)];
};

export const bar = (done: number, total: number, width = 12): string =>
  barParts(done, total, width).join("");

/** The fewest log lines a running task shows, however small the terminal. */
export const MIN_LOG_ROWS = 10;
const CHROME_ROWS = 4;

export const logRows = (rows: number, running: number): number =>
  Math.max(MIN_LOG_ROWS, Math.floor(rows / Math.max(1, running)) - CHROME_ROWS);

export const progressLabel = (done: number, total: number): string =>
  `${done.toFixed(1)} / ${total}`;

export const glyph = (state: string): string => {
  const hasState = Object.prototype.hasOwnProperty.call(INITIAL_STATE, state);
  if (!hasState) {
    return ".";
  }
  return INITIAL_STATE[state as keyof typeof INITIAL_STATE];
};

export const tokens = (n: number): string => {
  if (n >= 1_000_000) {
    return `${(n / 1e6).toFixed(1)}M`;
  }
  if (n >= 1_000) {
    return `${(n / 1e3).toFixed(1)}k`;
  }
  return String(n);
};

export const statusLine = (snap: Snapshot): string => {
  const open = snap.tasks.filter(isOpen).length;
  const token = snap.today.tokens_in + snap.today.tokens_out;
  const base = `a2a ${snap.dispatcher ? "●" : "○"} ${open} open · ${cost(snap.today.cost_usd)} · ${tokens(token)} tok today`;
  const waitingResults = snap.pending?.waiting ?? 0;
  if (waitingResults > 0) {
    return `${base} · ${waitingResults} results waiting`;
  }
  return base;
};

export type Change = { kind: "input" | "done" | "failed" | "cap"; task: Task };

/** What changed since `seen` (task id -> "state|capped"); `seen` is updated. The first call only seeds it. */
export const changes = (seen: Map<string, string>, s: Snapshot): Change[] => {
  const seeded = seen.size > 0 || s.tasks.length === 0;
  const out: Change[] = [];
  for (const t of s.tasks) {
    const key = `${t.state}|${t.hop_capped}`;
    const prev = seen.get(t.id);
    seen.set(t.id, key);
    if (!seeded || prev === key) continue;
    const [prevState, prevCap] = (prev ?? "|false").split("|");
    if (t.state !== prevState) {
      if (t.state === "input-required" || t.state === "auth-required")
        out.push({ kind: "input", task: t });
      else if (t.state === "completed") out.push({ kind: "done", task: t });
      else if (t.state === "failed") out.push({ kind: "failed", task: t });
    }
    if (t.hop_capped && prevCap !== "true") out.push({ kind: "cap", task: t });
  }
  return out;
};

/** The `color:` of an agent file's frontmatter (hex or a theme name), as hex; undefined when absent. */
export const frontmatterColor = (md: string): string | undefined => {
  const fm = /^---\n([\s\S]*?)\n---/.exec(md)?.[1] ?? "";
  const v = /^color:\s*["']?([#\w]+)["']?\s*$/m.exec(fm)?.[1];
  if (!v) return undefined;
  return v.startsWith("#") ? v : NAMED[v];
};

/** A stable colour per agent name, for agents that set none. */
export const hashColor = (name: string): string => {
  let h = 0;
  for (const c of name) h = (h * 31 + c.charCodeAt(0)) >>> 0;
  return PALETTE[h % PALETTE.length];
};

export const STATE_COLOR: Record<string, string> = {
  working: "#7dcfff",
  "input-required": "#e0af68",
  "auth-required": "#e0af68",
  completed: "#9ece6a",
  failed: "#f7768e",
};
