import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { after } from "node:test";
import { Provider } from "../src/provider.ts";
import type { Fragment } from "../src/sdk/wire.ts";

const roots: string[] = [];

after(() => {
  for (const root of roots) fs.rmSync(root, { recursive: true, force: true });
});

/** A temporary directory holding the given files, removed after the tests. */
export function project(files: Record<string, string | Buffer>): string {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "lang-typescript-")));
  roots.push(root);
  for (const [name, text] of Object.entries(files)) {
    fs.mkdirSync(path.dirname(path.join(root, name)), { recursive: true });
    fs.writeFileSync(path.join(root, name), text);
  }
  return root;
}

/** The fragment of one file of a package made of the given files. */
export function fragmentOf(files: Record<string, string>, target: string, tests: string[] = []): Fragment {
  const root = project({ "package.json": '{ "name": "demo" }\n', ...files });
  const result = new Provider("lang-typescript", "0").index({
    project: { root },
    units: [{ id: target, files: [{ path: target, digest: "x" }] }],
    files: [target],
    tests,
    context: { options: {} },
  });
  return result.units[0]!.fragments[0]!;
}
