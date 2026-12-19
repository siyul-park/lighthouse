import { it as test, vi } from "vitest";
import * as path from "node:path";
import fs from "node:fs";

function local(): void {}

export function run(values: number[], text: string): void {
  local();
  test.each(values)("adds %s", () => {});
  vi.fn();
  path.join(text, "a");
  fs.readFileSync(text);
  console.log(text);
  values.map((v) => v + 1);
  const handler = () => {};
  handler();
}
