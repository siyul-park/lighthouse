import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { after, describe, it } from "node:test";
import ts from "typescript";
import { Provider } from "../src/provider.ts";
import { type Placed, placed } from "./placed.ts";

const roots: string[] = [];

after(() => {
  for (const root of roots) fs.rmSync(root, { recursive: true, force: true });
});

/** The call references `run.ts` of a project of the given files states. */
function callReferences(files: Record<string, string>): Placed[] {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "lang-typescript-calls-")));
  roots.push(root);
  fs.writeFileSync(path.join(root, "package.json"), '{ "name": "demo" }\n');
  for (const [name, text] of Object.entries(files)) {
    fs.mkdirSync(path.dirname(path.join(root, name)), { recursive: true });
    fs.writeFileSync(path.join(root, name), text);
  }
  const result = new Provider("lang-typescript", "0").index({
    project: { root },
    language: "typescript",
    units: [{ id: "run.ts", key: "", files: [{ path: "run.ts", hash: "x" }], imports: {} }],
    files: ["run.ts"],
    context: { options: {} },
  });
  return placed(result.units[0]!.fragments[0]!).filter((reference) => reference.kind === "call");
}

/** The calls `run.ts` of a project of the given files makes, as `to resolution external`. */
function callsOf(files: Record<string, string>): string[] {
  return callReferences(files).map(
    (reference) => `${reference.to} ${reference.resolution} ${reference.external === true}`,
  );
}

describe("a call of what the project does not declare", () => {
  it("through a relative import names the module as the import of it does, and is no external", () => {
    const calls = callsOf({ "run.ts": 'import { gone } from "./gone";\nexport function run() {\n  gone();\n}\n' });

    assert.deepEqual(calls, ["gone::gone unresolved false"]);
  });

  it("through a package names the module as written, and is external", () => {
    const calls = callsOf({
      "run.ts": 'import { make } from "pkg";\nexport function run() {\n  make();\n}\n',
      "node_modules/pkg/index.d.ts": "export function make(): void;\n",
    });

    assert.deepEqual(calls, ["pkg::make syntactic true"]);
  });

  it("of a global a package declares is external, and is not taken for a value of the code", () => {
    const calls = callsOf({
      "run.ts":
        '/// <reference path="node_modules/@types/gl/index.d.ts" />\ndescribe("x", () => {\n  console.log(1);\n});\n',
      "node_modules/@types/gl/index.d.ts": "declare function describe(name: string, body: () => void): void;\n",
    });

    assert.deepEqual(calls, ["describe semantic true", "console::log semantic true"]);
  });

  it("of a global node's types declare is external, whatever holds the declaration", () => {
    const calls = callsOf({
      "run.ts": '/// <reference path="node_modules/@types/node/index.d.ts" />\nprocess.exit(1);\n',
      "node_modules/@types/node/index.d.ts": "declare const process: { exit(code?: number): never };\n",
    });

    assert.deepEqual(calls, ["process::exit semantic true"]);
  });

  it("of a global nothing declares is stated as written", () => {
    assert.deepEqual(callsOf({ "run.ts": "process.exit(1);\n" }), ["process::exit unresolved false"]);
  });

  it("through `require` and `import = require` names the module", () => {
    const calls = callsOf({
      "run.ts": 'import x = require("pkg");\nconst y = require("other");\nx();\ny.go();\n',
    });

    assert.deepEqual(calls, ["pkg syntactic true", "other::go syntactic true"]);
  });
});

describe("the name an import gives a default", () => {
  it("is `default` for a real `export default` only", () => {
    const calls = callsOf({
      "run.ts": 'import real from "real";\nimport cjs from "cjs";\nreal();\ncjs();\n',
      "node_modules/real/index.d.ts": "export default function make(): void;\n",
      "node_modules/cjs/index.d.ts": "declare function make(): void;\nexport = make;\n",
    });

    assert.deepEqual(calls, ["real::default syntactic true", "cjs syntactic true"]);
  });

  it("is the name the checker gives a default export", () => {
    const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "lang-typescript-default-")));
    roots.push(root);
    const file = path.join(root, "mod.ts");
    fs.writeFileSync(file, "export default function make(): void {}\n");
    const program = ts.createProgram([file], {});
    const checker = program.getTypeChecker();

    const exported = checker.getExportsOfModule(checker.getSymbolAtLocation(program.getSourceFile(file)!)!);

    assert.deepEqual(
      exported.map((symbol) => symbol.name),
      [ts.InternalSymbolName.Default],
    );
  });
});

describe("the arguments of a call", () => {
  it("state whether each is a literal and where a function is", () => {
    const [call] = callReferences({
      "run.ts":
        'export function run(x: number) {\n  go("a", -1, x, () => 1, function () {});\n}\nfunction go(...a: unknown[]) {}\n',
    });
    assert.deepEqual(
      call!.arguments?.map((a) => [a.constant === true, a.function?.start.col]),
      [
        [true, undefined],
        [true, undefined],
        [false, undefined],
        [false, 18],
        [false, 27],
      ],
    );
  });

  it("of a curried call join those of the call that names the function", () => {
    const [call] = callReferences({
      "run.ts":
        'import { it } from "vitest";\nexport function run(rows: number[]) {\n  it.each(rows)("adds", () => {});\n}\n',
    });
    assert.equal(call!.to, "vitest::it::each");
    assert.deepEqual(
      call!.arguments?.map((a) => [a.constant === true, a.function !== undefined]),
      [
        [false, false],
        [true, false],
        [false, true],
      ],
    );
  });

  it("stay with a method called on the result of a call", () => {
    const calls = callReferences({
      "run.ts":
        'import { expect } from "vitest";\nexport function run(page: any) {\n  expect(add(2)).toBe(4);\n  page.locator("a")["poll"](() => {});\n}\nfunction add(n: number) { return n; }\n',
    });
    const named = (to: string) =>
      calls.find((c) => c.to === to)!.arguments?.map((a) => [a.constant === true, a.function !== undefined]);
    assert.deepEqual(named("toBe"), [[true, false]]);
    assert.deepEqual(named("poll"), [[false, true]]);
  });
});
