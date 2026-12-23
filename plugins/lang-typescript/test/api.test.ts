import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";
import ts from "typescript";
import { skeleton } from "../src/api.ts";
import { Provider } from "../src/provider.ts";

function of(text: string, name = "a.ts"): string {
  return skeleton(ts.createSourceFile(name, text, ts.ScriptTarget.Latest, true));
}

const base = "export interface S { a: number }\nexport function f(x: number): number {\n  return x + 1;\n}\n";

describe("the api of a file", () => {
  it("is not moved by a body, a comment, a doc comment or the layout", () => {
    assert.equal(of(base), of(base.replace("x + 1", "x + 2")));
    assert.equal(of(base), of(`// about\n${base.replace("a: number", "a:   number /* c */")}\n\n`));
    assert.equal(of(base), of(`/** The file. */\n/** The type. */\n${base}`));
  });

  it("is moved by a signature, a member or a name", () => {
    for (const edited of [
      base.replace("x: number", "x: string"),
      base.replace("a: number", "a: string"),
      base.replace("function f", "function g"),
    ]) {
      assert.notEqual(of(base), of(edited));
    }
  });

  it("ignores comments and layout of a JavaScript file, where the text stays whole", () => {
    const js = "exports.f = function (x) { return x; };\nconst r = /a b/;\n";
    assert.equal(of(js, "a.js"), of(`// about\n${js.replace("function (x)", "function(x)")}`, "a.js"));
    assert.notEqual(of(js, "a.js"), of(js.replace("/a b/", "/ab/"), "a.js"));
  });
});

describe("the imports of a file", () => {
  it("are the project files its resolutions ask for, and none of a package", () => {
    const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "lang-typescript-api-")));
    try {
      const write = (name: string, text: string) => {
        fs.mkdirSync(path.dirname(path.join(root, name)), { recursive: true });
        fs.writeFileSync(path.join(root, name), text);
      };
      write("package.json", '{ "name": "demo" }\n');
      write("node_modules/dep/index.d.ts", "export declare const d: number;\n");
      write("a.ts", 'import { d } from "dep";\nimport { gone } from "absent";\nimport { b } from "./b";\n');
      write("b.ts", "export const b = 1;\n");
      const result = new Provider("lang-typescript", "0").index({
        project: { root },
        language: "typescript",
        units: [{ id: "a.ts", key: "", files: [{ path: "a.ts", hash: "x" }], imports: {} }],
        files: ["a.ts", "b.ts"],
        tests: [],
        context: { options: {} },
      });
      assert.deepEqual(result.units[0]!.imports, ["b.ts"]);
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });
});
