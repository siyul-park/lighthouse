import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { after, describe, it } from "node:test";
import { MODULE_BODY } from "../src/functions.ts";
import ts from "typescript";
import { Provider } from "../src/provider.ts";
import { placed } from "./placed.ts";
import type { Fragment } from "../src/sdk/wire.ts";

const roots: string[] = [];

after(() => {
  for (const root of roots) fs.rmSync(root, { recursive: true, force: true });
});

/** The fragment of one file of a project made of the given files. */
function fragmentOf(files: Record<string, string>, target: string): Fragment {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "lang-typescript-module-body-")));
  roots.push(root);
  fs.writeFileSync(path.join(root, "package.json"), '{ "name": "demo" }\n');
  for (const [name, text] of Object.entries(files)) fs.writeFileSync(path.join(root, name), text);
  const result = new Provider("lang-typescript", "0").index({
    project: { root },
    language: "typescript",
    units: [{ id: target, key: "", files: [{ path: target, hash: "x" }], imports: {} }],
    files: [target],
    context: { options: {} },
  });
  return result.units[0]!.fragments[0]!;
}

const bodies = (fragment: Fragment) => (fragment.symbols ?? []).filter((symbol) => symbol.name === MODULE_BODY);

describe("the references of a file", () => {
  it("name the default export of a module as the checker does", () => {
    const fragment = fragmentOf(
      { "run.js": 'import make from "ghost-pkg";\nfunction run() {\n  make();\n}\n' },
      "run.js",
    );

    const call = placed(fragment).find((reference) => reference.kind === "call");
    assert.equal(call?.to, "ghost-pkg::default");

    const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "lang-typescript-default-")));
    roots.push(root);
    const file = path.join(root, "mod.ts");
    fs.writeFileSync(file, "export default function make(): void {}\n");
    const program = ts.createProgram([file], {});
    const exported = program
      .getTypeChecker()
      .getExportsOfModule(program.getTypeChecker().getSymbolAtLocation(program.getSourceFile(file)!)!);
    assert.deepEqual(
      exported.map((symbol) => symbol.name),
      [ts.InternalSymbolName.Default],
    );
    assert.equal(call?.to.split("::").pop(), exported[0]!.name);
  });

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
