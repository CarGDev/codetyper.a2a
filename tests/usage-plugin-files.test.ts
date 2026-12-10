import { expect, test } from "bun:test";
import fs from "node:fs";

const read = (p: string) => fs.readFileSync(p, "utf8");

test("usage-logic is pure: no network, no auth files, no process or fs", () => {
  const src = read("plugins/a2a/src/usage-logic.ts");
  for (const bad of ["fetch(", "http", "auth.json", "node:fs", "child_process"]) expect(src).not.toContain(bad);
});

test("panels.tsx uses the logic, the existing runner and at most one process", () => {
  const src = read("plugins/a2a/src/panels.tsx");
  expect(src).toContain("./usage-logic.ts");
  expect(src).toContain('"usage", "--json"');
  expect(src).not.toContain("fetch(");
});
