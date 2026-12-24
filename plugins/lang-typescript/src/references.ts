import { builtinModules } from "node:module";
import ts from "typescript";
import { type Decl, type FileDecls, isScript } from "./symbols.ts";
import { assignmentTarget } from "./commonjs.ts";
import type { Lines } from "./extent/lines.ts";
import type { Model } from "./model.ts";
import { modulePath, relative, slashed } from "./project/paths.ts";
import { testCallOf } from "./tests.ts";
import { parametersOf } from "./binding.ts";
import type { Argument, Node, ReferenceKind, Resolution, Span, When } from "./sdk/wire.ts";

const SOURCE_FILE = /\.[cm]?[jt]sx?$/;

const BUILTINS = new Set(builtinModules);

/** The most declarations of one name a use of unknown type is guessed to mean; a name more bear says nothing of which one is meant. */
const MAX_CANDIDATES = 8;

/** A name used at a place: by whom, whether it is called, and the value it is accessed on. */
interface Use {
  name: ts.Node;
  from: Node;
  call?: boolean;
  receiver?: ts.Expression;
}
/** Takes the references a file states. */
export interface ReferenceSink {
  /** States a reference; `external` says its target is declared outside the project. */
  reference(
    kind: ReferenceKind,
    from: Node,
    to: string,
    span: Span,
    resolution: Resolution,
    when?: When,
    external?: boolean,
    args?: Argument[],
  ): void;
  /** States that the declaration `from` implements the declaration `to`. */
  implement(from: Node, to: string): void;
}

/** Walks a file once and states what each declaration calls, reads, writes, types, imports and implements. */
export class Uses {
  private readonly lines: Lines;
  /** Whether the file is a fence: names no declaration binds are the prose's, and stated by name. */
  private readonly inRegion: boolean;
  /** How many function bodies and instance initializers enclose the code being read: it runs as the module loads when none does. */
  private deferred = 0;
  /** The depth at which a decorator of a parameter is evaluated: where its function is defined, not where it is called. */
  private readonly definedAt = new Map<ts.Node, number>();
  /** The arguments of the call whose callee is being stated. */
  private args: Argument[] = [];
  /** The arguments of the calls that call the one being read: `f(a)(b)` names `f`, and `b` is among its arguments. */
  private joined: Argument[] = [];

  constructor(
    private readonly model: Model,
    private readonly decls: FileDecls,
    private readonly sink: ReferenceSink,
  ) {
    this.lines = decls.lines;
    this.inRegion = decls.inRegion;
  }

  run(file: ts.SourceFile): void {
    this.visit(file, { module: this.decls.module });
  }

  /** States a use that is evaluated as the module loads, or only when the code that holds it runs. */
  private emit(use: {
    kind: ReferenceKind;
    from: Node;
    to: string;
    span: Span;
    resolution: Resolution;
    external?: boolean;
  }): void {
    this.sink.reference(
      use.kind,
      use.from,
      use.to,
      use.span,
      use.resolution,
      this.deferred === 0 ? "load" : "call",
      use.external,
      use.kind === "call" ? this.args : undefined,
    );
  }

  private visit(node: ts.Node, from: Node): void {
    const level = this.definedAt.get(node);
    if (level === undefined) {
      this.visitHere(node, from);
      return;
    }
    const saved = this.deferred;
    this.deferred = level;
    this.visitHere(node, from);
    this.deferred = saved;
  }

  private visitHere(node: ts.Node, from: Node): void {
    const declared = this.declaredAt(node);
    const here: Node = declared === undefined ? from : { symbol: declared.id };
    if (ts.isConstructorDeclaration(node)) this.parameterProperties(node, here);
    if (runsLater(node)) {
      this.later(node, here);
      return;
    }
    if (this.visitModuleItem(node, here) || this.visitCall(node, here) || this.visitName(node, here)) return;
    ts.forEachChild(node, (child) => this.visit(child, here));
  }

  /**
   * Code that runs when called, or when an object is made: what is evaluated where it is defined (decorators,
   * a computed name) is read as the code around it, the rest is read as running later.
   */
  private later(node: ts.Node, here: Node): void {
    const early = new Set<ts.Node>();
    const decorated = (n: ts.Node): readonly ts.Decorator[] =>
      ts.canHaveDecorators(n) ? (ts.getDecorators(n) ?? []) : [];
    for (const decorator of decorated(node)) early.add(decorator);
    for (const parameter of (node as ts.SignatureDeclaration).parameters ?? [])
      for (const decorator of decorated(parameter)) this.definedAt.set(decorator, this.deferred);
    const name = (node as ts.NamedDeclaration).name;
    if (name !== undefined && ts.isComputedPropertyName(name)) early.add(name);
    ts.forEachChild(node, (child) => {
      if (early.has(child)) this.visit(child, here);
    });
    this.deferred++;
    ts.forEachChild(node, (child) => {
      if (!early.has(child)) this.visit(child, here);
    });
    this.deferred--;
  }

  /** Imports, exports and the assignments that declare: true when the node is one and has been read. */
  private visitModuleItem(node: ts.Node, here: Node): boolean {
    if (ts.isImportDeclaration(node)) this.importReference(node.moduleSpecifier, node);
    else if (ts.isExportDeclaration(node)) this.exportDeclaration(node, here);
    else if (ts.isImportEqualsDeclaration(node)) this.importEquals(node, here);
    else if (ts.isBinaryExpression(node) && this.declaresByAssignment(node)) this.visit(node.right, here);
    else return false;
    return true;
  }

  /** What is called or constructed: true when the node is one and has been read. */
  private visitCall(node: ts.Node, here: Node): boolean {
    if (ts.isCallExpression(node)) this.call(node, here);
    else if (ts.isNewExpression(node)) this.construct(node, here);
    else if (ts.isTaggedTemplateExpression(node)) this.tagged(node, here);
    else if (ts.isDecorator(node)) this.decorator(node, here);
    else if (ts.isJsxOpeningLikeElement(node)) this.jsx(node, here);
    else return false;
    return true;
  }

  /** What names something: true when the node is one and has been read. */
  private visitName(node: ts.Node, here: Node): boolean {
    if (ts.isPropertyAccessExpression(node)) this.access(node, here, false);
    else if (ts.isElementAccessExpression(node)) this.elementAccess(node, here, false);
    else if (ts.isQualifiedName(node)) this.qualified(node, here);
    else if (ts.isHeritageClause(node)) this.heritage(node, here);
    else if (ts.isShorthandPropertyAssignment(node)) this.shorthand(node, here);
    else if (ts.isBindingElement(node)) this.bindingElement(node, here);
    else if (ts.isImportTypeNode(node)) this.importType(node, here);
    else if (ts.isIdentifier(node)) {
      if (isBareUse(node)) this.use({ name: node, from: here, call: false });
    } else return false;
    return true;
  }

  /** The fields a constructor sets through its parameter properties: it references each. */
  private parameterProperties(node: ts.ConstructorDeclaration, from: Node): void {
    for (const parameter of node.parameters) {
      const field = this.decls.of(parameter);
      if (field !== undefined)
        this.emit({ kind: "write", from, to: field.id, span: this.spanOf(parameter), resolution: "semantic" });
    }
  }

  /** Whether an assignment of a JavaScript file declares what it assigns to, so its left side is no use of the name. */
  private declaresByAssignment(node: ts.BinaryExpression): boolean {
    if (node.operatorToken.kind !== ts.SyntaxKind.EqualsToken || !isScript(this.decls.file)) return false;
    const target = assignmentTarget(node.left);
    if (target === undefined) return false;
    return target.base === "exports" || target.base === "module.exports" || this.decls.of(node) !== undefined;
  }

  /** The declaration a node is the declaring node of, when it starts a new owner of what its body uses. */
  private declaredAt(node: ts.Node): Decl | undefined {
    if (ts.isSourceFile(node) || ts.isBlock(node)) return undefined;
    return this.decls.of(node);
  }

  private visitAll(nodes: readonly ts.Node[] | undefined, from: Node): void {
    for (const node of nodes ?? []) this.visit(node, from);
  }

  private exportDeclaration(node: ts.ExportDeclaration, from: Node): void {
    if (node.moduleSpecifier !== undefined) {
      this.importReference(node.moduleSpecifier, node);
      return;
    }
    const clause = node.exportClause;
    if (clause === undefined || !ts.isNamedExports(clause)) return;
    for (const specifier of clause.elements) {
      const target = this.model.checker.getExportSpecifierLocalTargetSymbol(specifier);
      this.add(false, this.model.declsOfSymbol(target), {
        name: specifier.propertyName ?? specifier.name,
        from,
      });
    }
  }

  private importEquals(node: ts.ImportEqualsDeclaration, from: Node): void {
    const reference = node.moduleReference;
    if (ts.isExternalModuleReference(reference)) this.importReference(reference.expression, node);
    else this.visit(reference, from);
  }

  private importType(node: ts.ImportTypeNode, from: Node): void {
    if (ts.isLiteralTypeNode(node.argument)) this.importReference(node.argument.literal, node);
    if (node.qualifier !== undefined) this.visit(node.qualifier, from);
    this.visitAll(node.typeArguments, from);
  }

  /** An `import` reference to the module a specifier names, with the import as written for its span. */
  private importReference(specifier: ts.Node, site: ts.Node): void {
    if (!ts.isStringLiteralLike(specifier)) return;
    const [to, resolution, external] = this.importTarget(specifier);
    this.sink.reference(
      "import",
      { module: this.decls.module },
      to,
      this.spanOf(site),
      resolution,
      undefined,
      external,
    );
  }

  /** What a specifier names, how sure that is, and whether it is declared outside the project. */
  private importTarget(specifier: ts.StringLiteralLike): [string, Resolution, boolean] {
    const symbol = this.model.checker.getSymbolAtLocation(specifier);
    const file =
      symbol?.declarations?.find(ts.isSourceFile)?.fileName ?? this.model.resolveFile(specifier.text, this.decls.file);
    if (file !== undefined) {
      const rel = relative(this.model.root, file);
      const inside = rel !== undefined && this.model.isSubject(rel) && SOURCE_FILE.test(file);
      return [inside ? modulePath(rel) : specifier.text, "semantic", !inside];
    }
    if (symbol !== undefined || isBuiltin(specifier.text)) return [specifier.text, "semantic", true];
    if (specifier.text.startsWith(".")) return [this.relativeTarget(specifier.text), "syntactic", false];
    return [specifier.text, "syntactic", true];
  }

  /** The project path a relative specifier that resolves nowhere would name. */
  private relativeTarget(text: string): string {
    const file = this.decls.file.fileName;
    const dir = slashed(file.slice(0, file.lastIndexOf("/")));
    const joined = slashed(new URL(text, `file://${dir}/`).pathname);
    const rel = relative(this.model.root, joined);
    return rel === undefined ? text : modulePath(rel);
  }

  private call(node: ts.CallExpression, from: Node): void {
    const callee = strip(node.expression);
    if (callee.kind === ts.SyntaxKind.ImportKeyword || isRequire(node)) {
      const [argument] = node.arguments;
      if (argument !== undefined && ts.isStringLiteralLike(argument)) this.importReference(argument, node);
      this.visitAll(node.arguments, from);
      return;
    }
    // A callee that is itself a call is a value: its parameters are not those of what the reference names.
    const curried = ts.isCallExpression(callee) || ts.isTaggedTemplateExpression(callee);
    const stated = [...this.argumentsOf(node, !curried), ...this.joined];
    this.joined = [];
    // A tagged template that builds the callee (``it.each`a|b`("x", fn)``) is its first argument.
    if (ts.isTaggedTemplateExpression(callee)) stated.unshift({});
    if (curried) this.joined = stated;
    else this.args = stated;
    this.callee(callee, from);
    this.args = [];
    this.joined = [];
    this.visitAll(node.typeArguments, from);
    this.visitAll(node.arguments, from);
  }

  /** The arguments of a call: whether each is a literal, the span of a function and the parameter it is bound to. */
  private argumentsOf(call: ts.CallExpression | ts.NewExpression, bound: boolean): Argument[] {
    const parameters = bound ? parametersOf(this.model.checker, call) : [];
    return (call.arguments ?? []).map((argument, at) => {
      const value = strip(argument);
      const stated: Argument = {};
      const parameter = parameters[at];
      if (parameter !== undefined) stated.parameter = parameter;
      if (isLiteral(value)) stated.constant = true;
      if (ts.isArrowFunction(value) || ts.isFunctionExpression(value)) stated.function = this.spanOf(value);
      return stated;
    });
  }

  private callee(callee: ts.Expression, from: Node): void {
    if (ts.isIdentifier(callee)) this.use({ name: callee, from, call: true });
    else if (ts.isPropertyAccessExpression(callee)) this.access(callee, from, true);
    else if (ts.isElementAccessExpression(callee)) this.elementAccess(callee, from, true);
    else this.visit(callee, from);
  }

  private construct(node: ts.NewExpression, from: Node): void {
    const callee = strip(node.expression);
    const name = ts.isIdentifier(callee) ? callee : ts.isPropertyAccessExpression(callee) ? callee.name : undefined;
    if (name === undefined) this.visit(callee, from);
    else {
      if (ts.isPropertyAccessExpression(callee)) this.visit(callee.expression, from);
      this.args = this.argumentsOf(node, true);
      this.newTarget(name, from);
      this.args = [];
    }
    this.visitAll(node.typeArguments, from);
    this.visitAll(node.arguments, from);
  }

  /** `new C()` calls the constructor `C` declares, else uses `C`. */
  private newTarget(name: ts.Identifier | ts.PrivateIdentifier, from: Node): void {
    const found = this.model.declsOfSymbol(this.model.checker.getSymbolAtLocation(name));
    const cls = found.find((decl) => decl.kind === "type");
    const constructor =
      cls === undefined ? undefined : this.model.declsOf(cls.nodes[0]!.getSourceFile())?.memberOf(cls, "constructor");
    if (constructor !== undefined) this.add(true, [constructor], { name, from });
    else this.use({ name: name, from, call: true });
  }

  private tagged(node: ts.TaggedTemplateExpression, from: Node): void {
    this.args = this.joined;
    this.joined = [];
    this.callee(strip(node.tag), from);
    this.args = [];
    this.visit(node.template, from);
  }

  private decorator(node: ts.Decorator, from: Node): void {
    const expression = strip(node.expression);
    if (ts.isCallExpression(expression)) this.call(expression, from);
    else this.callee(expression, from);
  }

  private jsx(node: ts.JsxOpeningLikeElement, from: Node): void {
    const tag = node.tagName;
    if (ts.isIdentifier(tag)) this.use({ name: tag, from, call: false });
    else if (ts.isPropertyAccessExpression(tag)) this.access(tag, from, false);
    this.visitAll(node.typeArguments, from);
    this.visit(node.attributes, from);
  }

  private access(node: ts.PropertyAccessExpression, from: Node, call: boolean): void {
    this.receiver(node.expression, from);
    this.use({ name: node.name, from, call: call, receiver: node.expression });
  }

  /** The value a member is read of. A call in it states its own arguments and leaves those of the call of the member. */
  private receiver(node: ts.Expression, from: Node): void {
    const args = this.args;
    this.args = [];
    this.visit(node, from);
    this.args = args;
  }

  private elementAccess(node: ts.ElementAccessExpression, from: Node, call: boolean): void {
    this.receiver(node.expression, from);
    const argument = node.argumentExpression;
    if (ts.isStringLiteralLike(argument)) this.use({ name: argument, from, call: call, receiver: node.expression });
    else this.visit(argument, from);
  }

  private qualified(node: ts.QualifiedName, from: Node): void {
    this.visit(node.left, from);
    this.use({ name: node.right, from, call: false });
  }

  private heritage(node: ts.HeritageClause, from: Node): void {
    for (const type of node.types) {
      const name = nameOf(type.expression);
      if (node.token === ts.SyntaxKind.ImplementsKeyword && name !== undefined) {
        const symbol = this.model.checker.getSymbolAtLocation(name);
        const decl = this.model.declsOfSymbol(symbol)[0];
        if (decl !== undefined) {
          this.sink.implement(from, decl.id);
          this.emit({ kind: "type", from, to: decl.id, span: this.spanOf(name), resolution: "semantic" });
        } else this.use({ name: name, from, call: false });
      } else this.visit(type.expression, from);
      this.visitAll(type.typeArguments, from);
    }
  }

  private shorthand(node: ts.ShorthandPropertyAssignment, from: Node): void {
    const symbol = this.model.checker.getShorthandAssignmentValueSymbol(node);
    this.add(false, this.model.declsOfSymbol(symbol), { name: node.name, from });
    if (node.objectAssignmentInitializer !== undefined) this.visit(node.objectAssignmentInitializer, from);
  }

  /** A destructured property is a use of the property of the destructured value. */
  private bindingElement(node: ts.BindingElement, from: Node): void {
    const pattern = node.parent;
    if (ts.isObjectBindingPattern(pattern)) {
      const key = node.propertyName ?? (ts.isIdentifier(node.name) ? node.name : undefined);
      const text =
        key === undefined ? undefined : ts.isIdentifier(key) || ts.isStringLiteralLike(key) ? key.text : undefined;
      if (key !== undefined && text !== undefined) {
        const type = this.model.checker.getTypeAtLocation(pattern);
        this.add(false, this.model.declsOfSymbol(type.getProperty(text)), { name: key, from });
      }
      if (node.propertyName !== undefined && !ts.isIdentifier(node.propertyName)) this.visit(node.propertyName, from);
    }
    if (!ts.isIdentifier(node.name)) this.visit(node.name, from);
    if (node.initializer !== undefined) this.visit(node.initializer, from);
  }

  /** A use of a name: a call when it is called and names a function, else a reference. */
  private use(at: Use): void {
    const { name, from, call = false } = at;
    const symbol = this.model.checker.getSymbolAtLocation(name);
    const found = this.model.declsOfSymbol(symbol);
    if (found.length > 0) {
      this.add(call, found, at);
    } else if (this.model.declsNamed(textOf(name)).length > 0 && this.unknownTarget(symbol, at)) {
      this.emit({
        kind: call ? "call" : usageOf(name),
        from,
        to: textOf(name),
        span: this.spanOf(name),
        resolution: "syntactic",
      });
      this.mayName(name, from);
    } else if (call) {
      this.outside(name, from);
    }
  }

  /**
   * A call of a name no declaration of the project answers. Written through an import, it is named by the module as
   * imported and the names after it (`vitest::it::each`), whatever the import binds it to; a global is named as
   * written; a method of a value is named by itself, since the type of the value is not the project's.
   */
  private outside(name: ts.Node, from: Node): void {
    const callee =
      name.parent !== undefined && ts.isPropertyAccessExpression(name.parent) && name.parent.name === name
        ? name.parent
        : name;
    const stated = this.written(callee);
    if (stated === "value") return;
    const [to, resolution, external] = stated ?? [textOf(name), "unresolved" as const, false];
    if (to !== "") this.emit({ kind: "call", from, to, span: this.spanOf(name), resolution, external });
  }

  /**
   * The path of a callee made of names, and what that says. `undefined` when it is a method of a value, which has
   * no name but its own; `"value"` when it is a value of the code that is called, which has none. A name the
   * project declares is a value of the code; one declared outside it (the default library, a package's types, an
   * import) is external, however it is written.
   */
  private written(callee: ts.Node): [string, Resolution, boolean] | "value" | undefined {
    const names: string[] = [];
    let at: ts.Node = callee;
    while (ts.isPropertyAccessExpression(at) && ts.isIdentifier(at.name)) {
      names.unshift(at.name.text);
      at = strip(at.expression);
    }
    if (!ts.isIdentifier(at)) return undefined;
    const symbol = this.model.checker.getSymbolAtLocation(at);
    const imported = symbol === undefined ? undefined : this.importedAs(symbol);
    if (imported !== undefined) {
      const [module, external] = imported.module;
      return [[module, ...imported.names, ...names].join("::"), external ? "syntactic" : "unresolved", external];
    }
    const declared = symbol?.declarations ?? [];
    if (declared.some((d) => this.inProject(d.getSourceFile()))) return names.length === 0 ? "value" : undefined;
    return [[at.text, ...names].join("::"), declared.length > 0 ? "semantic" : "unresolved", declared.length > 0];
  }

  /** Whether a source file is code of the project, as an import of it is. */
  private inProject(file: ts.SourceFile): boolean {
    const rel = relative(this.model.root, file.fileName);
    return rel !== undefined && this.model.isSubject(rel) && SOURCE_FILE.test(file.fileName);
  }

  /**
   * What an imported name is called by the module that exports it: the module as `importTarget` names it, then the
   * name it exports. A namespace import, a synthesized default (`esModuleInterop`, `export =`) and a `require` of a
   * module name no export, so they are the module alone; only a real `export default` is `default`, the name the
   * checker gives it.
   */
  private importedAs(symbol: ts.Symbol): { module: [string, boolean]; names: string[] } | undefined {
    if ((symbol.flags & ts.SymbolFlags.Alias) === 0 && !symbol.declarations?.some(requiresModule)) return undefined;
    const declaration = symbol.declarations?.[0];
    if (declaration === undefined) return undefined;
    const specifier = specifierOf(declaration);
    if (specifier === undefined) return undefined;
    const [module, , external] = this.importTarget(specifier);
    const names = this.exportedAs(declaration, specifier);
    return { module: [module, external], names };
  }

  private exportedAs(declaration: ts.Declaration, specifier: ts.StringLiteralLike): string[] {
    if (ts.isImportSpecifier(declaration)) return [(declaration.propertyName ?? declaration.name).text];
    if (ts.isBindingElement(declaration)) {
      const key = declaration.propertyName ?? declaration.name;
      return ts.isIdentifier(key) || ts.isStringLiteralLike(key) ? [key.text] : [];
    }
    if (!ts.isImportClause(declaration)) return [];
    const module = this.model.checker.getSymbolAtLocation(specifier);
    const exported = module === undefined ? [] : this.model.checker.getExportsOfModule(module);
    return exported.some((e) => e.name === ts.InternalSymbolName.Default) ? [ts.InternalSymbolName.Default] : [];
  }

  /** A name used on a value of no known type may be any function or method that bears it, when few do: each is referenced, as a guess. */
  private mayName(name: ts.Node, from: Node): void {
    const candidates = this.model.declsNamed(textOf(name)).filter((d) => d.kind === "function" || d.kind === "method");
    if (candidates.length === 0 || candidates.length > MAX_CANDIDATES) return;
    for (const decl of candidates)
      this.emit({ kind: "read", from, to: decl.id, span: this.spanOf(name), resolution: "heuristic" });
  }

  /** Whether a name resolves nowhere because of an unresolved import or a receiver of type `any`. */
  private unknownTarget(symbol: ts.Symbol | undefined, { receiver, call = false }: Use): boolean {
    if (symbol === undefined) {
      if (receiver === undefined) return this.inRegion;
      // A JavaScript file is not checked: a property its checker cannot find is not known to be absent.
      if (receiver.kind === ts.SyntaxKind.ThisKeyword || isScript(this.decls.file)) return true;
      const type = this.model.checker.getTypeAtLocation(receiver);
      return call && (type.flags & ts.TypeFlags.Any) !== 0;
    }
    if ((symbol.flags & ts.SymbolFlags.Alias) === 0) return false;
    if (this.model.checker.getAliasedSymbol(symbol).name !== "unknown") return false;
    return importedFromProject(symbol);
  }

  private add(call: boolean, found: readonly Decl[], at: Use): void {
    const decl = found[0];
    if (decl === undefined) return;
    const callable = decl.kind === "function" || decl.kind === "method";
    const typed = decl.kind === "type" || decl.kind === "interface";
    this.emit({
      kind: call && callable ? "call" : typed ? "type" : usageOf(at.name),
      from: at.from,
      to: decl.id,
      span: this.spanOf(at.name),
      resolution: "semantic",
    });
  }

  private spanOf(node: ts.Node): Span {
    return this.lines.span(node.getStart(this.decls.file), node.end);
  }
}

/**
 * Whether the code of a node runs only when it is called or an object is made: a function that is not called where
 * it is written, and the initializer of an instance property. The callback of a test suite, and a function called
 * where it is written, run as the module loads.
 */
function runsLater(node: ts.Node): boolean {
  if (ts.isPropertyDeclaration(node)) return (ts.getCombinedModifierFlags(node) & ts.ModifierFlags.Static) === 0;
  if (!ts.isFunctionLike(node) || ts.isClassStaticBlockDeclaration(node)) return false;
  if (!ts.isArrowFunction(node) && !ts.isFunctionExpression(node)) return true;
  let at: ts.Node = node;
  while (at.parent !== undefined && ts.isParenthesizedExpression(at.parent)) at = at.parent;
  const parent = at.parent;
  if (parent === undefined || !ts.isCallExpression(parent)) return true;
  if (parent.expression === at) return false;
  return testCallOf(parent)?.suite !== true;
}

/** Whether a name is assigned, incremented or deleted where it stands: a write; any other use of a value reads it. */
function usageOf(name: ts.Node): ReferenceKind {
  let at: ts.Node = name;
  const parent = at.parent;
  if (parent !== undefined && ts.isPropertyAccessExpression(parent) && parent.name === at) at = parent;
  else if (parent !== undefined && ts.isElementAccessExpression(parent) && parent.argumentExpression === at)
    at = parent;
  while (at.parent !== undefined && ts.isParenthesizedExpression(at.parent)) at = at.parent;
  const outer = at.parent;
  if (outer === undefined) return "read";
  if (ts.isBinaryExpression(outer))
    return outer.left === at &&
      outer.operatorToken.kind >= ts.SyntaxKind.FirstAssignment &&
      outer.operatorToken.kind <= ts.SyntaxKind.LastAssignment
      ? "write"
      : "read";
  if (ts.isPrefixUnaryExpression(outer) || ts.isPostfixUnaryExpression(outer))
    return outer.operator === ts.SyntaxKind.PlusPlusToken || outer.operator === ts.SyntaxKind.MinusMinusToken
      ? "write"
      : "read";
  return ts.isDeleteExpression(outer) ? "write" : "read";
}

function textOf(node: ts.Node): string {
  return ts.isIdentifier(node) || ts.isPrivateIdentifier(node) || ts.isStringLiteralLike(node) ? node.text : "";
}

/** Whether an identifier names something, rather than declaring a name or labelling a statement. */
function isBareUse(id: ts.Identifier): boolean {
  const parent = id.parent;
  if (parent === undefined) return false;
  if (ts.isShorthandPropertyAssignment(parent) || ts.isExportSpecifier(parent) || ts.isImportSpecifier(parent))
    return false;
  if (ts.isBindingElement(parent) && parent.propertyName === id) return false;
  if (ts.isLabeledStatement(parent) || ts.isBreakOrContinueStatement(parent)) return false;
  if (ts.isJsxAttribute(parent) || ts.isJsxNamespacedName(parent)) return false;
  if (ts.isPropertyAccessExpression(parent)) return parent.expression === id;
  if (ts.isQualifiedName(parent)) return parent.left === id;
  if (ts.isTypePredicateNode(parent) && parent.parameterName === id) return false;
  if (ts.isNamespaceExportDeclaration(parent)) return false;
  return (parent as ts.NamedDeclaration).name !== id;
}

/** Whether an unresolved import names a file by a relative path: what it names is the project's, not a dependency's. */
function importedFromProject(alias: ts.Symbol): boolean {
  const declaration = alias.declarations?.[0];
  const statement = declaration === undefined ? undefined : ts.findAncestor(declaration, ts.isImportDeclaration);
  const specifier = statement?.moduleSpecifier;
  return specifier !== undefined && ts.isStringLiteralLike(specifier) && specifier.text.startsWith(".");
}

function strip(expression: ts.Expression): ts.Expression {
  let current = expression;
  while (
    ts.isParenthesizedExpression(current) ||
    ts.isNonNullExpression(current) ||
    ts.isAsExpression(current) ||
    ts.isTypeAssertionExpression(current) ||
    ts.isSatisfiesExpression(current)
  ) {
    current = current.expression;
  }
  return current;
}

function nameOf(expression: ts.Expression): ts.Identifier | undefined {
  if (ts.isIdentifier(expression)) return expression;
  return ts.isPropertyAccessExpression(expression) && ts.isIdentifier(expression.name) ? expression.name : undefined;
}

/** A value the source states: a string, a number, a boolean, `null`, or a signed number. */
function isLiteral(node: ts.Expression): boolean {
  if (ts.isPrefixUnaryExpression(node)) return ts.isNumericLiteral(node.operand);
  return (
    ts.isStringLiteralLike(node) ||
    ts.isNumericLiteral(node) ||
    ts.isBigIntLiteral(node) ||
    node.kind === ts.SyntaxKind.TrueKeyword ||
    node.kind === ts.SyntaxKind.FalseKeyword ||
    node.kind === ts.SyntaxKind.NullKeyword
  );
}

function isRequire(call: ts.CallExpression): boolean {
  return ts.isIdentifier(call.expression) && call.expression.text === "require" && call.arguments.length === 1;
}

/** The module name an import or a `require` of a declaration writes. */
function specifierOf(declaration: ts.Declaration): ts.StringLiteralLike | undefined {
  if (ts.isImportEqualsDeclaration(declaration)) {
    const reference = declaration.moduleReference;
    return ts.isExternalModuleReference(reference) && ts.isStringLiteralLike(reference.expression)
      ? reference.expression
      : undefined;
  }
  const required = requireOf(declaration);
  if (required !== undefined) return required;
  const specifier = ts.findAncestor(declaration, ts.isImportDeclaration)?.moduleSpecifier;
  return specifier !== undefined && ts.isStringLiteralLike(specifier) ? specifier : undefined;
}

/** The module name of `const x = require("m")` or `const { x } = require("m")`. */
function requireOf(declaration: ts.Declaration): ts.StringLiteralLike | undefined {
  const variable = ts.isBindingElement(declaration)
    ? ts.findAncestor(declaration, ts.isVariableDeclaration)
    : ts.isVariableDeclaration(declaration)
      ? declaration
      : undefined;
  const init = variable?.initializer === undefined ? undefined : strip(variable.initializer);
  if (init === undefined || !ts.isCallExpression(init) || !isRequire(init)) return undefined;
  const [argument] = init.arguments;
  return argument !== undefined && ts.isStringLiteralLike(argument) ? argument : undefined;
}

function requiresModule(declaration: ts.Declaration): boolean {
  return requireOf(declaration) !== undefined;
}

function isBuiltin(specifier: string): boolean {
  return specifier.startsWith("node:") || BUILTINS.has(specifier);
}
