import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { placed } from "./placed.ts";
import { fragmentOf } from "./support.ts";

/** The `from -> to` pairs of the uses of one file's declarations that are evaluated as the module loads, by name. */
function loads(text: string): string[] {
  const name = (id: string) => id.split("::").slice(1).join("::").replace(/#.*/, "");
  return placed(fragmentOf({ "a.test.ts": text }, "a.test.ts", ["a.test.ts"]))
    .filter((reference) => reference.when === "load" && reference.resolution !== "unresolved")
    .map(
      (reference) =>
        `${"symbol" in reference.from ? name(reference.from.symbol) : "<module>"} -> ${name(reference.to)}`,
    )
    .sort();
}

describe("the uses evaluated as the module loads", () => {
  it("are initializers, the callback of a suite and top-level code, not function bodies or tests", () => {
    const found = loads(
      [
        "const base = 1;",
        "const next = base + 1;",
        "const later = () => base;",
        "const v = later();",
        "describe('x', () => {",
        "  const w = later();",
        "  it('a', () => { later(); });",
        "});",
        "later();",
      ].join("\n"),
    );
    assert.deepEqual(found, ["<module> -> later", "next -> base", "v -> later", "x -> later"]);
  });

  it("are class bases, decorators and static initializers, not instance initializers or methods", () => {
    const found = loads(
      [
        "const K = 1;",
        "function deco(_: unknown): ClassDecorator { return () => {}; }",
        "class Base {}",
        "@deco(K)",
        "class A extends Base {",
        "  static s = K;",
        "  field = K;",
        "  m() { return K; }",
        "}",
        "const iife = (() => K)();",
      ].join("\n"),
    );
    assert.deepEqual(found, ["A -> Base", "A -> K", "A -> deco", "A::s -> K", "iife -> K"]);
  });
});
