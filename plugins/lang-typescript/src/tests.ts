import ts from "typescript";
import { type FileDecls, type FunctionBody, functionInitializer } from "./symbols.ts";
import { unwrap } from "./commonjs.ts";

const TEST_NAMES = new Set(["describe", "it", "test", "suite", "context", "specify"]);
/** The test names whose callback runs as the file loads, declaring the tests inside. */
const SUITE_NAMES = new Set(["describe", "suite", "context"]);
const RUNNERS = new Set(["vitest", "@jest/globals", "mocha", "node:test", "bun:test", "@playwright/test", "ava"]);

/** A call of a test framework that declares a test, a suite or a table of them. */
export interface TestCall {
  title: string;
  callback: FunctionBody | undefined;
  each: boolean;
  /** A suite: its callback runs as the file loads. */
  suite: boolean;
}

/** What the callee of a call says it is: `describe`, `it.skip`, `test.each(rows)`; none when it is no test call. */
export function calleeOf(call: ts.CallExpression): { each: boolean; suite: boolean } | undefined {
  let each = false;
  let suite = false;
  let current: ts.Expression = call.expression;
  for (;;) {
    current = unwrap(current);
    if (ts.isIdentifier(current)) {
      if (!TEST_NAMES.has(current.text)) return undefined;
      suite = SUITE_NAMES.has(current.text);
      return { each, suite };
    }
    if (ts.isPropertyAccessExpression(current)) {
      each ||= current.name.text === "each";
      current = current.expression;
    } else if (ts.isCallExpression(current)) {
      current = current.expression;
    } else if (ts.isTaggedTemplateExpression(current)) {
      current = current.tag;
    } else {
      return undefined;
    }
  }
}

/** The test a call declares: `describe("x", fn)`, `it.skip("x", fn)`, `test.each(rows)("x", fn)`. */
export function testCallOf(call: ts.CallExpression): TestCall | undefined {
  const callee = calleeOf(call);
  if (callee === undefined) return undefined;
  const { each, suite } = callee;
  const [first] = call.arguments;
  if (first === undefined || !ts.isStringLiteralLike(first)) return undefined;
  const callback = [...call.arguments]
    .reverse()
    .map((a) => functionInitializer(a))
    .find((f) => f !== undefined);
  return { title: first.text, callback, each, suite };
}

/** Whether a file is written for a test framework: it imports a runner. */
export function importsRunner(file: ts.SourceFile): boolean {
  return file.statements.some(
    (statement) =>
      ts.isImportDeclaration(statement) &&
      ts.isStringLiteralLike(statement.moduleSpecifier) &&
      RUNNERS.has(statement.moduleSpecifier.text),
  );
}

/** Declares the top-level tests of a file. */
export function declareTests(decls: FileDecls): void {
  for (const statement of decls.file.statements) {
    if (!ts.isExpressionStatement(statement) || !ts.isCallExpression(statement.expression)) continue;
    const test = testCallOf(statement.expression);
    if (test === undefined) continue;
    decls.add({
      kind: "test",
      name: test.title,
      node: statement,
      extent: statement,
      body: test.callback,
    });
  }
}
