import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { after, describe, it } from "node:test";
import { fileURLToPath } from "node:url";
import { PROTOCOL_VERSION, type IndexResult } from "../src/sdk/wire.ts";

const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "lang-typescript-")));

after(() => fs.rmSync(root, { recursive: true, force: true }));

/** What the plugin, started as a host starts it, answers for the files at once. */
async function indexed(files: Record<string, string>): Promise<IndexResult> {
  for (const [name, text] of Object.entries(files)) fs.writeFileSync(path.join(root, name), text);
  const paths = Object.keys(files);
  const main = fileURLToPath(new URL("../src/main.js", import.meta.url));
  const plugin = spawn(process.execPath, [main], { stdio: ["pipe", "pipe", "inherit"] });
  const messages = [
    {
      id: 1,
      method: "initialize",
      params: {
        protocolVersion: PROTOCOL_VERSION,
        clientInfo: { name: "test", version: "0" },
        workspaceFolders: [{ uri: "file:///workspace", name: "workspace" }],
      },
    },
    {
      id: 2,
      method: "lighthouse/index",
      params: {
        project: { root },
        units: paths.map((name) => ({ id: name, files: [{ path: name, digest: "x" }] })),
        files: paths,
      },
    },
    { id: 3, method: "shutdown" },
  ];
  for (const message of messages) {
    const body = JSON.stringify({ jsonrpc: "2.0", ...message });
    plugin.stdin.write(`Content-Length: ${Buffer.byteLength(body)}\r\n\r\n${body}`);
  }
  let output = "";
  for await (const chunk of plugin.stdout) {
    output += String(chunk);
    // The last answer: the host then says to go.
    if (output.includes('"id":3')) {
      const body = JSON.stringify({ jsonrpc: "2.0", method: "exit" });
      plugin.stdin.end(`Content-Length: ${Buffer.byteLength(body)}\r\n\r\n${body}`);
    }
  }
  const replies = output.split(/Content-Length: \d+\r\n\r\n/).filter((reply) => reply !== "");
  const [, answer] = replies.map((reply) => JSON.parse(reply) as { result: IndexResult });
  return answer!.result;
}

/** The functions, and the reasons of the gaps, of the unit of each file. */
function said(result: IndexResult): Record<string, [number, string[]]> {
  return Object.fromEntries(
    result.units.map((unit) => [
      unit.id,
      [unit.fragments[0]?.symbols?.length ?? 0, (unit.incomplete ?? []).map((gap) => gap.reason)],
    ]),
  );
}

describe("a deeply nested file", () => {
  const chain = (calls: number): string => `declare const x: any;\nexport const y = x${".a()".repeat(calls)};\n`;
  const good = 'import { y } from "./deep.ts";\nexport const z = y;\n';

  it("is analyzed when a thread of the plugin can follow it", async () => {
    const result = await indexed({ "deep.ts": chain(1500), "good.ts": good });

    assert.deepEqual(said(result), { "deep.ts": [2, []], "good.ts": [1, []] });
  });

  for (const [shape, text] of [
    ["a chain of calls", chain(20_000)],
    ["parentheses", `export const y = ${"(".repeat(200_000)}1${")".repeat(200_000)};\n`],
  ] as const) {
    it(`costs only its own file, as ${shape}`, async () => {
      const result = await indexed({ "deep.ts": text, "good.ts": good });

      assert.deepEqual(said(result), {
        "deep.ts": [0, ["the file is nested too deeply to analyze"]],
        "good.ts": [1, []],
      });
    });
  }
});
