import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { Lines } from "../src/extent/lines.ts";

describe("the lines of a text", () => {
  it("count no byte order mark, which an overlay keeps, in the columns of the first", () => {
    const lines = new Lines("\uFEFF// é\nx\n");

    assert.deepEqual(lines.span(1, 5), { start: { line: 1, col: 1 }, end: { line: 1, col: 6 } });
    assert.deepEqual(lines.position(0), { line: 1, col: 1 });
    assert.deepEqual(lines.position(6), { line: 2, col: 1 });
  });
});
