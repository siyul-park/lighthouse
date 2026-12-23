import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { after, describe, it } from "node:test";
import { Provider } from "../src/provider.ts";
import { placed } from "./placed.ts";

const roots: string[] = [];

after(() => {
  for (const root of roots) fs.rmSync(root, { recursive: true, force: true });
});

/** The calls of one test file, as `holder call`, the holder named by its title. */
function holders(text: string): string[] {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "lang-typescript-tests-")));
  roots.push(root);
  fs.writeFileSync(path.join(root, "package.json"), '{ "name": "demo" }\n');
  fs.writeFileSync(path.join(root, "a.test.ts"), text);
  const result = new Provider("lang-typescript", "0").index({
    project: { root },
    language: "typescript",
    units: [{ id: "a.test.ts", key: "", files: [{ path: "a.test.ts", hash: "x" }], imports: {} }],
    files: ["a.test.ts"],
    tests: ["a.test.ts"],
    context: { options: {} },
  });
  const name = (from: { symbol?: string; module?: string }) =>
    from.symbol === undefined ? "<module>" : from.symbol.split("::").slice(1).join("::").replace(/#.*/, "");
  return placed(result.units[0]!.fragments[0]!)
    .filter((reference) => reference.kind === "call")
    .map((reference) => `${name(reference.from)} ${reference.to}`);
}

describe("the calls of a test", () => {
  it("are held by the test symbol, the call that declares it among them", () => {
    const found = holders(
      ["describe('outer', () => {", "  it('inner', () => {", "    work();", "  });", "});"].join("\n"),
    );
    assert.deepEqual(found, ["outer describe", "outer it", "outer work"]);
  });

  it("of a table are held by the test symbol, `it.each` among them", () => {
    const found = holders("it.each([[1], [2]])('rows %s', (n) => { work(n); });");
    assert.deepEqual(found, ["rows %s it::each", "rows %s work"]);
  });
});
