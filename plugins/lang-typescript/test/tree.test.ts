import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { after, describe, it } from "node:test";
import { Provider } from "../src/provider.ts";
import type { Source, UnitResult } from "../src/sdk/wire.ts";

const roots: string[] = [];

after(() => {
  for (const root of roots) fs.rmSync(root, { recursive: true, force: true });
});

/** The unit answered for the file `name` of `text`, asked for its syntax tree. */
function answer(name: string, text: string | Buffer, overlay?: string): UnitResult {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "lang-typescript-")));
  roots.push(root);
  fs.writeFileSync(path.join(root, name), text);
  const [unit] = new Provider("lang-typescript", "0").index({
    project: { root },
    units: [{ id: name, files: [{ path: name, digest: "x", sourceAst: true }] }],
    files: [name],
    tests: [],
    context: overlay === undefined ? {} : { overlays: [{ path: name, text: overlay }] },
  }).units;
  return unit!;
}

interface Node {
  kind: string;
  text?: string;
  children?: Node[];
  arguments?: Node[];
}

function texts(node: Node): string[] {
  const held = [...(node.arguments ?? []), ...(node.children ?? [])];
  return [...(node.text === undefined ? [] : [node.text]), ...held.flatMap(texts)];
}

/** What the host writes for each string of a tree, in the order of the file. */
function written(source: Source, host: string): string[] {
  const bytes = Buffer.from(host);
  return Object.entries(source.mapping)
    .filter(([pointer]) => pointer.endsWith("/text"))
    .map(([, entry]) => bytes.subarray(...entry!.range!).toString());
}

describe("the syntax tree", () => {
  for (const name of ["q.ts", "q.tsx", "q.mts", "q.cts", "q.js", "q.d.ts"]) {
    it(`is given for ${name}`, () => {
      const unit = answer(name, 'export const a = "one";\n');

      assert.deepEqual(texts(unit.sources![0]!.ast as unknown as Node), ["one"]);
    });
  }

  it("states the strings of JSX and decorators", () => {
    const source = '@tag("d")\nclass C {}\nconst a = <A k="\\n">\n  b {"c"}</A>;\n';

    const unit = answer("q.tsx", source);

    assert.deepEqual(texts(unit.sources![0]!.ast as unknown as Node), ["d", "\\n", "\n  b ", "c"]);
  });

  it("keeps the carriage return an escape writes", () => {
    const unit = answer("q.ts", 'const a = "\\r\\n\\r";\n');

    assert.deepEqual(texts(unit.sources![0]!.ast as unknown as Node), ["\r\n\r"]);
  });

  it("gives no text for a character reference of JSX", () => {
    const unit = answer("q.tsx", 'const a = <A k="&amp;">&lt;</A>;\n');

    assert.deepEqual(texts(unit.sources![0]!.ast as unknown as Node), []);
  });

  it("places strings behind a byte order mark, on disk and in an overlay", () => {
    const source = '\uFEFF// é😀\r\nconst a = "é😀", b = "x";\r\n';

    for (const unit of [answer("q.ts", source), answer("q.ts", "", source)]) {
      assert.deepEqual(written(unit.sources![0]!, source), ["é😀", "x"]);
    }
  });

  it("is not given for a file that is not UTF-8 or does not parse", () => {
    const latin = Buffer.from('const a = "\xe9";\n', "latin1");
    for (const unit of [answer("q.ts", latin), answer("q.ts", "const = ;"), answer("q.d.ts", "const = ;")]) {
      assert.equal(unit.sources, undefined);
      assert.ok(unit.incomplete!.length > 0);
    }
  });
});
