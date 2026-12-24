import ts from "typescript";
import type { Decl } from "./symbols.ts";
import type { Lines } from "./extent/lines.ts";
import type { Span } from "./sdk/wire.ts";

/** The whole of a declaration, from its first token to its last. */
export function extentOf(decl: Decl, file: ts.SourceFile, lines: Lines): Span | undefined {
  const nodes = extentNodes(decl);
  return nodes && lines.span(nodes[0]!.getStart(file), nodes[nodes.length - 1]!.end);
}

/** The documentation comment of a declaration: the last JSDoc block before it, without its markers. */
export function docOf(decl: Decl, file: ts.SourceFile): string | undefined {
  const node = decl.extents[0] ?? decl.node;
  const docs = ts.getJSDocCommentsAndTags(node).filter(ts.isJSDoc);
  const last = docs[docs.length - 1];
  if (last === undefined || last.getSourceFile() !== file) return undefined;
  const raw = file.text.slice(last.getStart(file), last.end);
  const body = raw
    .replace(/^\/\*\*+/, "")
    .replace(/\*+\/$/, "")
    .split(/\r?\n/)
    .map((line) => line.replace(/^\s*\*? ?/, ""))
    .join("\n")
    .trim();
  return body === "" ? undefined : body;
}

/** The nodes an extent runs over: all the overloads of a function, else the first declaration alone. */
function extentNodes(decl: Decl): ts.Node[] | undefined {
  const marked = decl.extents;
  if (marked.length === 0 || marked[0] === undefined) return undefined;
  const sameKind = decl.nodes.every((node) => node.kind === decl.nodes[0]!.kind);
  if ((decl.kind === "function" || decl.kind === "method") && sameKind && marked.every((node) => node !== undefined)) {
    return marked as ts.Node[];
  }
  return [marked[0]];
}
