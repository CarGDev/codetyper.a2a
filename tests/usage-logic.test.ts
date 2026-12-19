import { expect, test } from "bun:test";
import {
  FRESH_MS,
  INTERVAL_MS,
  MAX_TEXT,
  current,
  initial,
  onFailure,
  onSuccess,
  shouldRun,
  startRun,
  viewOf,
  withFooter,
} from "../plugins/a2a/src/usage-logic";

const ok = (o: Record<string, unknown> = {}) => ({
  enabled: true,
  hidden: false,
  level: "normal",
  text: "tokens 1.2k / 30k (4%)",
  warn: null,
  error: null,
  ...o,
});

test("normal, warn and alert map to the three levels and show the CLI text unchanged", () => {
  expect(viewOf(ok())).toEqual({ text: "tokens 1.2k / 30k (4%)", level: "normal", hidden: false });
  expect(viewOf(ok({ level: "warn" })).level).toBe("warn");
  expect(viewOf(ok({ level: "alert", text: "tokens 40k / 30k (133%)" }))).toEqual({
    text: "tokens 40k / 30k (133%)",
    level: "alert",
    hidden: false,
  });
});

test("disabled and hidden hide the meter", () => {
  expect(viewOf(ok({ enabled: false })).hidden).toBe(true);
  expect(viewOf(ok({ hidden: true })).hidden).toBe(true);
});

test("an error shows a fixed warn text, never the raw error", () => {
  const v = viewOf(ok({ error: "bad file /Users/me/.codetypera2a/usage.json" }));
  expect(v).toEqual({ text: "usage: settings invalid", level: "warn", hidden: false });
});

test("a ledger warning adds a fixed marker", () => {
  expect(viewOf(ok({ warn: "3 corrupt lines at /x" })).text).toBe("tokens 1.2k / 30k (4%) (ledger warning)");
});

test("huge text is cut, control characters and ANSI are stripped", () => {
  const v = viewOf(ok({ text: "\u001b[31mred\u001b[0m\u0007 " + "x".repeat(5000) }));
  expect(v.text.length).toBeLessThanOrEqual(MAX_TEXT + " (ledger warning)".length);
  expect(v.text.startsWith("red ")).toBe(true);
  expect(/[\u0000-\u001f\u007f]/.test(v.text)).toBe(false);
});

test("odd shapes hide and never throw", () => {
  for (const raw of [
    null,
    undefined,
    5,
    "x",
    [],
    {},
    { enabled: true },
    ok({ text: 5 }),
    ok({ text: "" }),
    ok({ level: "purple" }),
  ]) {
    const v = viewOf(raw);
    expect(typeof v.hidden).toBe("boolean");
  }
  expect(viewOf({ enabled: true, hidden: false }).hidden).toBe(true);
  expect(viewOf(ok({ level: "purple" })).level).toBe("normal");
});

test("only the whole word credits is replaced", () => {
  expect(viewOf(ok({ text: "discredits accredits" })).text).toBe("discredits accredits");
  expect(viewOf(ok({ text: "5 credits" })).text).toBe("5 tokens");
});

test("the existing status is never touched: the level is a text marker on the meter only", () => {
  const status = "a2a ● 1 open";
  for (const level of ["normal", "warn", "alert"] as const) {
    const line = withFooter(status, { text: "t", level, hidden: false });
    expect(line.startsWith(status + " · t")).toBe(true);
  }
  expect(withFooter(status, { text: "t", level: "warn", hidden: false })).toBe(status + " · t ▲");
  expect(withFooter(status, { text: "t", level: "alert", hidden: false })).toBe(status + " · t ‼");
  expect(withFooter(status, { text: "", level: "alert", hidden: true })).toBe(status);
});

test("the word credits never appears", () => {
  expect(viewOf(ok({ text: "5 credits left" })).text.toLowerCase()).not.toContain("credits");
});

test("fuzz: 200 deterministic garbage inputs never throw", () => {
  let seed = 12345;
  const rnd = () => (seed = (seed * 1103515245 + 12345) & 0x7fffffff) / 0x7fffffff;
  const pool = [null, undefined, 0, -1, 1e308, "", "\u001b[", "x".repeat(300), true, [], {}, { a: 1 }, NaN];
  const pick = () => pool[Math.floor(rnd() * pool.length)];
  for (let i = 0; i < 200; i++) {
    const o: Record<string, unknown> = {};
    for (const k of ["enabled", "hidden", "level", "text", "warn", "error", "extra"]) if (rnd() < 0.7) o[k] = pick();
    const v = viewOf(rnd() < 0.2 ? pick() : o);
    expect(["normal", "warn", "alert"]).toContain(v.level);
  }
});

test("withFooter appends after the existing status with a separator", () => {
  expect(withFooter("a2a ● 1 open", { text: "t", level: "normal", hidden: false })).toBe("a2a ● 1 open · t");
  expect(withFooter("a2a", { text: "t", level: "normal", hidden: true })).toBe("a2a");
});

test("scheduler: every 30 s, one in flight, last good value for 5 minutes then hidden", () => {
  let s = initial();
  expect(shouldRun(s, 0)).toBe(true);
  s = startRun(s, 0);
  expect(shouldRun(s, 14_000)).toBe(false); // pending
  const good = { text: "t", level: "normal" as const, hidden: false };
  s = onSuccess(s, 1_000, good);
  expect(shouldRun(s, INTERVAL_MS - 1)).toBe(false);
  expect(shouldRun(s, INTERVAL_MS + 1_000)).toBe(true);
  s = startRun(s, INTERVAL_MS + 1_000);
  s = onFailure(s);
  expect(current(s, 2 * INTERVAL_MS).text).toBe("t");
  expect(current(s, 1_000 + FRESH_MS + 1).hidden).toBe(true);
  expect(shouldRun(s, 2 * INTERVAL_MS + 2_000)).toBe(true);
});

test("a stuck run is released after its timeout so one hang cannot stop the meter", () => {
  const s = startRun(initial(), 0);
  expect(shouldRun(s, 10_000)).toBe(false);
  expect(shouldRun(s, 60_000)).toBe(true);
});
