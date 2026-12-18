import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { after, describe, it } from "node:test";
import { Provider } from "../src/provider.ts";

const roots: string[] = [];

after(() => {
  for (const root of roots) fs.rmSync(root, { recursive: true, force: true });
});

/** The case style of each top-level test of one file, by title. */
function styles(text: string): Record<string, string> {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "lang-typescript-tests-")));
  roots.push(root);
  fs.writeFileSync(path.join(root, "package.json"), '{ "name": "demo" }\n');
  fs.writeFileSync(path.join(root, "a.test.ts"), text);
  const result = new Provider("lang-typescript", "0").index({
    project: { root },
    language: "typescript",
    units: [{ id: "a.test.ts", key: "", files: [{ path: "a.test.ts", hash: "x" }], imports: {} }],
    files: ["a.test.ts"],
    context: { options: {} },
  });
  const name = (id: string) => id.split("::").slice(1).join("::").replace(/#.*/, "");
  const found: Record<string, string> = {};
  for (const test of result.units[0]!.fragments[0]!.tests ?? []) found[name(test.symbol)] = test.style;
  return found;
}

describe("the case style of a test", () => {
  it("is a table for `it.each` and a scenario for a plain `it`", () => {
    const found = styles(["it('plain', () => {});", "it.each([[1], [2]])('rows %s', (n) => {});"].join("\n"));
    assert.deepEqual(found, { plain: "scenario", "rows %s": "table" });
  });

  it("is a table for a `describe` whose cases are an `it.each`", () => {
    const found = styles(
      [
        "describe('grouped rows', () => {",
        "  it.each([[1], [2]])('rows %s', (n) => {});",
        "});",
        "describe('grouped scenarios', () => {",
        "  it('plain', () => {});",
        "});",
      ].join("\n"),
    );
    assert.deepEqual(found, { "grouped rows": "table", "grouped scenarios": "scenario" });
  });

  it("is not a table for a `describe` whose nested `describe` holds the `.each`", () => {
    const found = styles(
      [
        "describe('outer', () => {",
        "  it('plain', () => {});",
        "  describe('inner', () => {",
        "    it.each([[1], [2]])('rows %s', (n) => {});",
        "  });",
        "});",
      ].join("\n"),
    );
    assert.deepEqual(found, { outer: "scenario" });
  });

  it("is not a table for a `describe` whose nested `describe.each` holds the rows", () => {
    const found = styles(
      [
        "describe('outer', () => {",
        "  it('plain', () => {});",
        "  describe.each([[1], [2]])('inner %s', (n) => {});",
        "});",
      ].join("\n"),
    );
    assert.deepEqual(found, { outer: "scenario" });
  });

  it("is not a table for a `describe` whose nested suite has a computed title", () => {
    const found = styles(
      [
        "const name = 'inner';",
        "describe('outer', () => {",
        "  it('plain', () => {});",
        "  describe(name, () => {",
        "    it.each([[1], [2]])('rows %s', (n) => {});",
        "  });",
        "});",
      ].join("\n"),
    );
    assert.deepEqual(found, { outer: "scenario" });
  });

  it("is not a table for a `describe` that only builds rows with `.each`", () => {
    const found = styles(
      ["describe('builder', () => {", "  const rows = it.each([[1], [2]]);", "  it('plain', () => {});", "});"].join(
        "\n",
      ),
    );
    assert.deepEqual(found, { builder: "scenario" });
  });

  it("is a table for a tagged-template `it.each`", () => {
    const found = styles("it.each`\n  a | b\n  ${1} | ${2}\n`('rows', ({ a }) => {});");
    assert.deepEqual(found, { rows: "table" });
  });

  it("is not a table for a `describe` whose nested `describe` loops over literal rows", () => {
    const found = styles(
      [
        "describe('outer', () => {",
        "  it('plain', () => {});",
        "  describe('inner', () => {",
        "    for (const row of [[1], [2]]) it('row', () => {});",
        "  });",
        "});",
      ].join("\n"),
    );
    assert.deepEqual(found, { outer: "scenario" });
  });

  it("is a table for a `describe` whose own case is an applied `.each` with a computed title", () => {
    const found = styles(
      [
        "const name = 'rows';",
        "describe('computed', () => {",
        "  it.each([[1], [2]])(name, (n) => {});",
        "});",
        "describe('templated', () => {",
        "  it.each([[1], [2]])(`rows ${name}`, (n) => {});",
        "});",
      ].join("\n"),
    );
    assert.deepEqual(found, { computed: "table", templated: "table" });
  });
});
