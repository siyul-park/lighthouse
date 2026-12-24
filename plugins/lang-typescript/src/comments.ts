import ts from "typescript";
import type { Lines } from "./extent/lines.ts";
import type { Span } from "./sdk/wire.ts";

/** Every comment of the file, by position: those in the gaps between its tokens. */
export function commentsOf(file: ts.SourceFile, lines: Lines): Span[] {
  const found = new Map<number, number>();
  const add = (start: number, end: number): void => {
    found.set(start, end);
  };
  const collect = (pos: number): void => {
    ts.forEachLeadingCommentRange(file.text, pos, add);
    ts.forEachTrailingCommentRange(file.text, pos, add);
  };
  const visit = (node: ts.Node): void => {
    if (node.kind >= ts.SyntaxKind.FirstJSDocNode && node.kind <= ts.SyntaxKind.LastJSDocNode) return;
    const children = node.getChildren(file);
    if (children.length === 0) {
      if (node.kind !== ts.SyntaxKind.JsxText && node.kind !== ts.SyntaxKind.JsxTextAllWhiteSpaces) collect(node.pos);
      return;
    }
    for (const child of children) visit(child);
  };
  visit(file);
  return [...found].sort(([a], [b]) => a - b).map(([start, end]) => lines.span(start, end));
}
