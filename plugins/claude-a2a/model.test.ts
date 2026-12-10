import { expect, test } from "claude-code/testing";

import {
  clip,
  logRows,
  parse,
  sorted,
  summary,
  viewArg,
} from "./hooks/model";

const task = (short: string, state: string) => ({
  id: short,
  short,
  from: "orchestrator",
  to: "x",
  state,
  question: null,
});

test("open and waiting tasks sort first and the band summarises them", () => {
  const tasks = [
    task("c", "completed"),
    task("w", "working"),
    {
      ...task("q", "input-required"),
      question: { text: "Which?\n1) a", options: ["a"] },
    },
  ];
  expect(sorted(tasks).map((t) => t.short)).toEqual(["q", "w", "c"]);
  const line = summary({
    isDispatcherUp: true,
    tasks,
    messages: [],
    error: null,
  });
  expect(line).toBe("a2a ● 2 open · 1 waiting: q x: Which?");
  expect(
    summary({
      isDispatcherUp: true,
      tasks: [task("c", "completed")],
      messages: [],
      error: null,
    }),
  ).toBeNull();
});

test("clip keeps the first line and an unreadable output keeps the last good data", () => {
  expect(clip("abcdefghij\nsecond", 5)).toBe("abcd…");
  const last = {
    isDispatcherUp: true,
    tasks: [task("w", "working")],
    messages: [],
    error: null,
  };
  const next = parse("not json", "{}", last);
  expect(next.tasks).toEqual(last.tasks);
  expect(next.error).toMatch(/not readable/);
});

test("running tasks share the rows, never under ten each, and /a2a takes two views", () => {
  expect(logRows(60, 1)).toBe(56);
  expect(logRows(60, 2)).toBe(26);
  expect(logRows(20, 4)).toBe(10);
  expect(logRows(60, 0)).toBe(56);
  expect([viewArg(""), viewArg(" compact "), viewArg("verbose")]).toEqual([
    "toggle",
    "compact",
    "verbose",
  ]);
  expect(viewArg("__proto__")).toBeNull();
});
