import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { MODULE_BODY } from "../src/functions.ts";
import { placed } from "./placed.ts";
import type { Fragment } from "../src/sdk/wire.ts";
import { fragmentOf } from "./support.ts";

const bodies = (fragment: Fragment) => (fragment.symbols ?? []).filter((symbol) => symbol.name === MODULE_BODY);

describe("the references of a file", () => {
  it("state the holder of a run of references once", () => {
    const fragment = fragmentOf(
      { "run.js": "function a() {}\nfunction run() {\n  a();\n  a();\n  console.log(1);\n}\n" },
      "run.js",
    );

    const groups = fragment.references ?? [];
    for (const [index, group] of groups.entries()) {
      assert.notEqual(group.references.length, 0);
      if (index > 0) assert.notDeepEqual(groups[index - 1]!.from, group.from, "a run of one holder is one group");
    }
    const run = groups.find((group) => "symbol" in group.from && group.from.symbol === "run::run#function");
    assert.equal(run?.references.filter((reference) => reference.kind === "call").length, 3);
  });
});

describe("the body of a module", () => {
  it("owns the calls its top-level statements make", () => {
    const fragment = fragmentOf({ "run.js": "function helper() {}\nhelper();\n" }, "run.js");

    const [body] = bodies(fragment);
    assert.equal(body?.id, "run::<module>#function");
    assert.equal(body?.visibility, "private");
    const calls = placed(fragment).filter((reference) => reference.kind === "call");
    assert.deepEqual(
      calls.map((reference) => [reference.from, reference.to]),
      [[{ symbol: "run::<module>#function" }, "run::helper#function"]],
    );
  });

  it("is one symbol however many statements run", () => {
    const fragment = fragmentOf({ "run.js": "function a() {}\nfunction b() {}\na();\nb();\n" }, "run.js");

    assert.equal(bodies(fragment).length, 1);
  });

  it("is declared by no directive and no export", () => {
    const fragment = fragmentOf(
      { "lib.js": "'use strict'\nfunction used() {}\nmodule.exports = { used };\nexports.same = used;\n" },
      "lib.js",
    );

    assert.equal(bodies(fragment).length, 0);
  });

  it("is declared by no declaration", () => {
    const fragment = fragmentOf({ "decl.ts": "export const x = 1;\nexport function f(): void {}\n" }, "decl.ts");

    assert.equal(bodies(fragment).length, 0);
  });
});
