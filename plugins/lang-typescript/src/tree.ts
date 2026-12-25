// The syntax tree of a file in the envelope every code host gives: the nodes `ts.forEachChild` walks.

import ts from "typescript";
import { Lines } from "./extent/lines.ts";
import { unwrap } from "./commonjs.ts";
import type { Fragment, Mapping, Source } from "./sdk/wire.ts";

interface Node {
  kind: string;
  name?: string;
  text?: string;
  to?: string;
  arguments?: Node[];
  children?: Node[];
}

/** The name of each kind: the first of the enum, whose later members repeat values. */
const KINDS = new Map(
  Object.entries(ts.SyntaxKind)
    .filter((entry): entry is [string, ts.SyntaxKind] => typeof entry[1] === "number")
    .reverse()
    .map(([name, kind]) => [kind, name]),
);

/** What a content is written with, one code point of the value at most: an escape, a line end or a character. */
const UNIT = /\\(?:u\{[0-9a-fA-F]+\}|u[0-9a-fA-F]{4}|x[0-9a-fA-F]{2}|[0-3][0-7]{2}|[0-7]{1,2}|\r\n|[^])|\r\n?|[^]/gu;
const SHORT: Record<string, string> = { b: "\b", f: "\f", n: "\n", r: "\r", t: "\t", v: "\v" };
const CONTINUED = new Set(["\r\n", "\n", "\r", "\u2028", "\u2029"]);
/** A character reference of JSX, which the program reads as the character and `ts` keeps as written. */
const REFERENCE = /&(?:#\d+|#x[0-9a-fA-F]+|[A-Za-z][A-Za-z0-9]*);/;

/**
 * The tree of `file`, the file of `fragment` parsed from `host`, whose calls name what the references of `fragment` call. Throws when the
 * host does not hold the file's text, or a string where the parser says.
 */
export function treeOf(host: string, file: ts.SourceFile, fragment: Fragment): Source {
  const walk = new Walk(host, file, fragment);
  return { path: fragment.file.path, ast: { ...walk.node(file, "") }, mapping: walk.mapping };
}

/** One file being walked. */
class Walk {
  readonly mapping: Record<string, Mapping> = {};
  private readonly lines: Lines;
  /** How far the host is ahead of the text of the file: the byte order mark reading it took off. */
  private readonly shift: number;
  /** What each call calls, by where the name of the callee starts. */
  private readonly calls: ReadonlyMap<string, string>;

  constructor(
    private readonly host: string,
    private readonly file: ts.SourceFile,
    fragment: Fragment,
  ) {
    this.shift = host.length - file.text.length;
    if (host.slice(this.shift) !== file.text) throw new Error("the program read another text than the file holds");
    this.lines = new Lines(host);
    this.calls = new Map(
      (fragment.references ?? [])
        .flatMap((holder) => holder.references)
        .filter((reference) => reference.kind === "call")
        .map((reference) => [`${reference.span.start.line}:${reference.span.start.col}`, reference.to]),
    );
  }

  node(node: ts.Node, pointer: string): Node {
    const made: Node = { kind: KINDS.get(node.kind)! };
    if (ts.isIdentifier(node) || ts.isPrivateIdentifier(node)) made.name = node.text;
    this.string(node, pointer, made);
    const passed = this.call(node, made);
    ts.forEachChild(node, (child) => {
      // The operators and the end of the file are no nodes of the envelope.
      if (isPunctuation(child) || child.kind === ts.SyntaxKind.EndOfFileToken) return;
      const slot = passed.has(child) ? "arguments" : "children";
      const list = (made[slot] ??= []);
      list.push(this.node(child, `${pointer}/${slot}/${list.length}`));
    });
    return made;
  }

  /** Says what a call calls, and returns its arguments. */
  private call(node: ts.Node, made: Node): ReadonlySet<ts.Node> {
    let callee: ts.Expression;
    let passed: readonly ts.Node[];
    if (ts.isCallExpression(node) || ts.isNewExpression(node)) {
      callee = node.expression;
      passed = node.arguments ?? [];
    } else if (ts.isTaggedTemplateExpression(node)) {
      callee = node.tag;
      passed = [node.template];
    } else {
      return new Set();
    }
    const named = unwrap(callee);
    const name = ts.isPropertyAccessExpression(named) ? named.name : named;
    const at = this.lines.position(name.getStart(this.file) + this.shift);
    const to = this.calls.get(`${at.line}:${at.col}`);
    if (to !== undefined) made.to = to;
    return new Set(passed);
  }

  /** Places a string: with its value as text when the source fixes one that is text. */
  private string(node: ts.Node, pointer: string, made: Node): void {
    const literal = ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node) || ts.isJsxText(node);
    if (!literal && !joins(node)) return;
    // The text of JSX starts with the space before it.
    const start = (ts.isJsxText(node) ? node.pos : node.getStart(this.file)) + this.shift;
    const end = node.end + this.shift;
    const entry: Mapping = { range: this.range(start, end) };
    this.mapping[pointer] = entry;
    if (!literal) return;
    const jsx = ts.isJsxText(node) || ts.isJsxAttribute(node.parent);
    const quotes = ts.isJsxText(node) ? 0 : 1;
    const content = this.content(start + quotes, end - quotes, jsx);
    // `ts` keeps the line ends of JSX as the host writes them.
    const read = jsx ? node.text.replace(/\r\n?/g, "\n") : node.text;
    if (content !== undefined && content.value === read) {
      if (!content.value.isWellFormed() || (jsx && REFERENCE.test(content.value))) return;
      made.text = content.value;
      entry.textPointer = `${pointer}/text`;
      this.mapping[`${pointer}/text`] = content.entry;
    } else if (!ts.isTaggedTemplateExpression(node.parent)) {
      // Only a tag is given a string that has no value.
      const line = this.lines.line(start);
      throw new Error(`the string at line ${line} is not in the text`);
    }
  }

  /**
   * What the content of a string from `start` to `end` of the host stands for, and where it lies; nothing when it has
   * an escape that says no character. JSX has no escapes.
   */
  private content(start: number, end: number, jsx: boolean): { value: string; entry: Mapping } | undefined {
    const segments: { text: [number, number]; source: [number, number]; verbatim: boolean }[] = [];
    let value = "";
    let size = 0;
    // The first half of a character written as two escapes, and where it starts.
    let half: { value: string; at: number } | undefined;
    for (const found of this.host.slice(start, end).matchAll(UNIT)) {
      const [unit] = found;
      if (!jsx && (unit === "\\u" || unit === "\\x")) return undefined;
      const at = half?.at ?? start + found.index;
      const next = start + found.index + unit.length;
      const piece = (half?.value ?? "") + valueOf(unit, jsx);
      half = /[\ud800-\udbff]$/.test(piece) ? { value: piece, at } : undefined;
      if (half !== undefined || piece === "") continue;
      const verbatim = this.host.slice(at, next) === piece;
      const [from, to] = this.range(at, next);
      const last = segments.at(-1);
      const length = Buffer.byteLength(piece);
      if (last !== undefined && verbatim && last.verbatim && last.source[1] === from) {
        last.text[1] += length;
        last.source[1] = to;
      } else {
        segments.push({ text: [size, size + length], source: [from, to], verbatim });
      }
      size += length;
      value += piece;
    }
    value += half?.value ?? "";
    const range = this.range(start, value === "" ? start : end);
    const entry: Mapping = { range };
    if (value !== "" && this.host.slice(start, end) !== value) {
      entry.textMap = segments.map(({ text, source }) => ({ textRange: text, sourceRange: source }));
    }
    return { value, entry };
  }

  private range(start: number, end: number): [number, number] {
    return [this.lines.offset(start), this.lines.offset(end)];
  }
}

/** What a part of a content stands for: a line end is `\n`, and an escape that names nothing is what follows `\`. */
function valueOf(unit: string, jsx: boolean): string {
  if (unit.startsWith("\r")) return "\n";
  if (jsx || unit.length === 1 || !unit.startsWith("\\")) return unit;
  const escaped = unit.slice(1);
  if (CONTINUED.has(escaped)) return "";
  if (/^[0-7]+$/.test(escaped)) return String.fromCharCode(Number.parseInt(escaped, 8));
  const hex = /^(?:u\{(.+)\}|[ux]([0-9a-fA-F]+))$/.exec(escaped);
  if (hex !== null) return String.fromCodePoint(Number.parseInt(hex[1] ?? hex[2]!, 16));
  return SHORT[escaped] ?? escaped;
}

/** Whether a node is a template with a substitution, or an addition that joins a string. */
function joins(node: ts.Node): boolean {
  if (ts.isTemplateExpression(node)) return true;
  if (!ts.isBinaryExpression(node) || node.operatorToken.kind !== ts.SyntaxKind.PlusToken) return false;
  return [node.left, node.right].some((side) => {
    const value = unwrap(side);
    return ts.isStringLiteralLike(value) || joins(value);
  });
}

function isPunctuation(node: ts.Node): boolean {
  return node.kind >= ts.SyntaxKind.FirstPunctuation && node.kind <= ts.SyntaxKind.LastPunctuation;
}
