// Pure logic of the footer token meter: parses `codetypera2a usage --json` defensively and schedules the calls.
// No I/O, no opencode imports (testable with `bun test`). The footer shows the CLI's own text: tokens, never money.

export type Level = "normal" | "warn" | "alert";
export interface UsageView {
  text: string;
  level: Level;
  hidden: boolean;
}

export const MAX_TEXT = 60;
/** At most one call per interval. */
export const INTERVAL_MS = 30_000;
/** A call that has not answered after this long is considered gone (the runner kills it at 3 s). */
export const PENDING_MAX_MS = 15_000;
/** The last good value is shown for this long after the last success, then the meter hides. */
export const FRESH_MS = 5 * 60_000;

const HIDDEN: UsageView = { text: "", level: "normal", hidden: true };
const SETTINGS_INVALID = "usage: settings invalid";
const LEDGER_WARNING = " (ledger warning)";
// eslint-disable-next-line no-control-regex
const ANSI = /\u001b\[[0-9;?]*[ -\/]*[@-~]|\u001b[@-_]/g;
// eslint-disable-next-line no-control-regex
const CONTROL = /[\u0000-\u001f\u007f-\u009f]/g;
const LEVELS: readonly string[] = ["normal", "warn", "alert"];

const clean = (s: string): string =>
  s.replace(ANSI, "").replace(CONTROL, " ").slice(0, MAX_TEXT);
const isObject = (v: unknown): v is Record<string, unknown> =>
  typeof v === "object" && v !== null && !Array.isArray(v);

/** What the footer shows for one `usage --json` answer. Never throws; anything odd hides the meter. */
export const viewOf = (raw: unknown): UsageView => {
  if (!isObject(raw) || raw.enabled !== true || raw.hidden === true)
    return HIDDEN;
  if (raw.error !== null && raw.error !== undefined)
    return { text: SETTINGS_INVALID, level: "warn", hidden: false };
  if (typeof raw.text !== "string") return HIDDEN;
  const text = clean(raw.text)
    .replace(/\bcredits\b/gi, "tokens")
    .trim();
  if (!text) return HIDDEN;
  const level =
    typeof raw.level === "string" && LEVELS.includes(raw.level)
      ? (raw.level as Level)
      : "normal";
  const marker =
    raw.warn !== null && raw.warn !== undefined ? LEDGER_WARNING : "";
  return { text: text + marker, level, hidden: false };
};

const MARKER: Record<Level, string> = { normal: "", warn: " ▲", alert: " ‼" };

/**
 * The existing status followed by the meter (unchanged when the meter is hidden). The slot takes one colour for the
 * whole line, so the level is a text marker on the meter and the status keeps its own colour.
 */
export const withFooter = (status: string, view: UsageView): string =>
  view.hidden ? status : `${status} · ${view.text}${MARKER[view.level]}`;

export interface Schedule {
  pendingSince: number | null;
  lastStart: number | null;
  good: { view: UsageView; at: number } | null;
}

export const initial = (): Schedule => ({
  pendingSince: null,
  lastStart: null,
  good: null,
});

export const shouldRun = (s: Schedule, now: number): boolean => {
  if (s.pendingSince !== null && now - s.pendingSince < PENDING_MAX_MS)
    return false;
  return s.lastStart === null || now - s.lastStart >= INTERVAL_MS;
};

export const startRun = (s: Schedule, now: number): Schedule => ({
  ...s,
  pendingSince: now,
  lastStart: now,
});
export const onSuccess = (
  s: Schedule,
  now: number,
  view: UsageView,
): Schedule => ({ ...s, pendingSince: null, good: { view, at: now } });
export const onFailure = (s: Schedule): Schedule => ({
  ...s,
  pendingSince: null,
});

export const current = (s: Schedule, now: number): UsageView =>
  s.good && now - s.good.at <= FRESH_MS ? s.good.view : HIDDEN;
