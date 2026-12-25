import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { placed } from "./placed.ts";
import { fragmentOf } from "./support.ts";

/** The calls of one test file, as `holder call`, the holder named by its title. */
function holders(text: string): string[] {
  const name = (from: { symbol?: string; module?: string }) =>
    from.symbol === undefined ? "<module>" : from.symbol.split("::").slice(1).join("::").replace(/#.*/, "");
  return placed(fragmentOf({ "a.test.ts": text }, "a.test.ts", ["a.test.ts"]))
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
