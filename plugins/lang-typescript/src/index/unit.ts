import ts from "typescript";
import { commentsOf } from "../comments.ts";
import type { Decl } from "../symbols.ts";
import { docOf, extentOf } from "../extent.ts";
import { FlowWalker, countTokens, statementCount } from "../flow.ts";
import { forwardTarget } from "../references/forward.ts";
import type { Model } from "../model.ts";
import { subjectFiles, testedModule } from "../project/paths.ts";
import { Lines } from "../extent/lines.ts";
import { Types } from "../functions/signature.ts";
import { type ReferenceSink, Uses } from "../references.ts";
import type { Reach } from "../visibility.ts";
import { hold } from "../sdk/server.ts";
import type {
  Argument,
  Fragment,
  Holder,
  ReferenceKind,
  FunctionSummary,
  Node,
  Resolution,
  Span,
  Symbol as Sym,
  When,
} from "../sdk/wire.ts";

/** What indexing a file gave: its fragment and how many of its imports resolve nowhere. */
export interface Indexed {
  fragment: Fragment;
  unresolved: number;
}

/** What the units of one program share: its declarations, how far they reach and the types they state. */
export interface Services {
  model: Model;
  reach: Reach;
  types: Types;
}

/** Builds the fragment of one source file of the project. */
export class Unit implements ReferenceSink {
  private readonly model: Model;
  private readonly reach: Reach;
  private readonly types: Types;
  private readonly lines: Lines;
  private readonly rel: string;
  private readonly test: boolean;
  private readonly references: Holder[] = [];
  private readonly seen = new Set<string>();
  private readonly implemented = new Map<string, string[]>();
  private unresolved = 0;

  constructor(
    services: Services,
    readonly file: ts.SourceFile,
    rel: string,
  ) {
    this.model = services.model;
    this.reach = services.reach;
    this.types = services.types;
    this.lines = this.model.declsOf(file)!.lines;
    this.rel = rel;
    this.test = this.model.isTest(rel);
  }

  reference(
    kind: ReferenceKind,
    from: Node,
    to: string,
    span: Span,
    resolution: Resolution,
    when?: When,
    external?: boolean,
    args?: Argument[],
  ): void {
    const owner = "symbol" in from ? from.symbol : from.module;
    const key = `${kind}\0${owner}\0${to}\0${JSON.stringify(span)}\0${when ?? ""}`;
    if (this.seen.has(key)) return;
    this.seen.add(key);
    hold(this.references, from, {
      kind,
      to,
      resolution,
      span,
      ...(when === "load" ? { when } : {}),
      ...(external === true ? { external } : {}),
      ...(args !== undefined && args.length > 0 ? { arguments: args } : {}),
    });
    if (kind === "import" && resolution === "syntactic" && !to.startsWith("node:")) this.unresolved++;
  }

  implement(from: Node, to: string): void {
    if (!("symbol" in from)) return;
    const list = this.implemented.get(from.symbol) ?? [];
    if (!list.includes(to)) list.push(to);
    this.implemented.set(from.symbol, list);
  }

  index(): Indexed {
    const decls = this.model.declsOf(this.file)!;
    const symbols = decls.list.map((decl) => this.symbol(decl));
    new Uses(this.model, decls, this).run(this.file);
    for (const symbol of symbols) {
      const implemented = this.implemented.get(symbol.id);
      if (implemented !== undefined) symbol.implements = implemented;
    }
    const functions: FunctionSummary[] = [];
    for (const decl of decls.list) {
      if (decl.body === undefined) continue;
      functions.push(this.summary(decl));
    }
    const fragment: Fragment = {
      file: { path: this.rel },
      modules: [this.moduleRecord(decls.module)],
      symbols,
      references: this.references,
      functions,
      comments: commentsOf(this.file, this.lines, symbols),
    };
    return { fragment, unresolved: this.unresolved };
  }

  private moduleRecord(module: string): { path: string; test_of?: string } {
    if (!this.test) return { path: module };
    const held = subjectFiles(module).some((file) => this.model.isSubject(file));
    const testOf = held ? testedModule(module) : directoryOf(module);
    return { path: module, test_of: testOf };
  }

  private symbol(decl: Decl): Sym {
    const node = decl.assignment ? (decl.extents[0] ?? decl.node) : decl.node;
    const doc = docOf(decl, this.file);
    const extent = extentOf(decl, this.file, this.lines);
    const symbol: Sym = {
      id: decl.id,
      kind: decl.kind,
      visibility: this.reach.visibility(decl),
      file: this.rel,
      span: this.lines.span(node.getStart(this.file), node.end),
      name: decl.name,
    };
    if (decl.owner !== undefined) symbol.owner = decl.owner.id;
    if (extent !== undefined) symbol.extent = extent;
    if (doc !== undefined) symbol.doc = doc;
    const body = decl.body?.body;
    if (body !== undefined) {
      const at = this.lines.span(body.getStart(this.file), body.end);
      symbol.body = at.start;
      if (body.end !== node.end) symbol.body_end = at.end;
    }
    if (decl.kind === "type" && ts.isTypeAliasDeclaration(decl.node) && !ts.isTypeLiteralNode(decl.node.type)) {
      symbol.type_ref = this.types.alias(decl.node.type);
    }
    if (decl.kind === "field") {
      const field = this.types.field(decl.node);
      if (field !== undefined) {
        symbol.type_ref = field.ref;
        if (field.optional) symbol.optional = true;
      }
    }
    return symbol;
  }

  private summary(decl: Decl): FunctionSummary {
    const fn = decl.body!;
    const body = fn.body!;
    const selves = new Set<ts.Symbol>();
    const own = this.model.symbolOfDecl(decl);
    if (own !== undefined) selves.add(own);
    const walker = new FlowWalker({
      calls: (call) => this.callsSelf(call, selves),
      target: (expression) => this.target(expression),
    });
    walker.run(body);
    const params = fn.parameters.filter((p) => !(ts.isIdentifier(p.name) && p.name.text === "this")).length;
    const signature = this.types.signature(fn);
    const returns = this.types.returns(fn);
    const summary: FunctionSummary = {
      symbol: decl.id,
      statements: walker.count,
      top_level: ts.isBlock(body) ? statementCount(body.statements) : 1,
      tokens: countTokens(body, this.file),
    };
    if (walker.deepest > 0) summary.max_nesting = walker.deepest;
    if (params > 0) summary.params = params;
    if (returns > 0) summary.returns = returns;
    if (walker.events.length > 0) summary.flow = walker.events;
    const forwards = forwardTarget(this.model, decl);
    if (forwards !== undefined) summary.forwards_to = forwards;
    if (signature !== undefined) summary.signature = signature;
    if (this.implementation(decl)) summary.implementation = true;
    if (this.types.constructs(decl)) summary.constructs = true;
    return summary;
  }

  /** The project declaration a name stands for, else the name as written, its parts joined by `::`. */
  private target(expression: ts.Expression): string | undefined {
    const parts: string[] = [];
    let part: ts.Expression = expression;
    while (ts.isPropertyAccessExpression(part)) {
      parts.unshift(part.name.text);
      part = part.expression;
    }
    if (ts.isIdentifier(part)) parts.unshift(part.text);
    else if (part.kind === ts.SyntaxKind.ThisKeyword) parts.unshift("this");
    if (parts.length === 0) return undefined;
    const name = ts.isPropertyAccessExpression(expression) ? expression.name : expression;
    const decl = this.model.declsOfSymbol(this.model.checker.getSymbolAtLocation(name))[0];
    return decl?.id ?? parts.join("::");
  }

  private callsSelf(call: ts.CallExpression, selves: Set<ts.Symbol>): boolean {
    if (selves.size === 0) return false;
    const callee = call.expression;
    const name = ts.isIdentifier(callee) ? callee : ts.isPropertyAccessExpression(callee) ? callee.name : undefined;
    if (name === undefined) return false;
    const symbol = this.model.checker.getSymbolAtLocation(name);
    return symbol !== undefined && selves.has(this.model.resolve(symbol));
  }

  /** Whether a method of a class implements a member its base class or an interface it names declares. */
  private implementation(decl: Decl): boolean {
    if (decl.kind !== "method" || decl.owner === undefined) return false;
    if ((ts.getCombinedModifierFlags(decl.node as ts.Declaration) & ts.ModifierFlags.Override) !== 0) return true;
    const cls = decl.owner.nodes.find(ts.isClassLike);
    if (cls === undefined || decl.name === "constructor") return false;
    for (const clause of cls.heritageClauses ?? []) {
      for (const type of clause.types) {
        const resolved = this.model.checker.getTypeAtLocation(type);
        if (resolved.getProperty(decl.name) !== undefined) return true;
      }
    }
    return false;
  }
}

/** The directory a test file tests as a whole: its own, or the one above `__tests__`. */
function directoryOf(module: string): string {
  const parts = module.split("/").slice(0, -1);
  if (parts[parts.length - 1] === "__tests__") parts.pop();
  return parts.length === 0 ? "." : parts.join("/");
}
