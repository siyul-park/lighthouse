import ts from "typescript";
import { exportedNames } from "./commonjs.ts";
import { type Decl, FileDecls } from "./symbols.ts";
import { declareModuleBody } from "./functions.ts";
import { isDeclarationFile, isSourceFile, modulePath, relative, slashed } from "./project/paths.ts";
import { selfReference } from "./project/selfref.ts";
import { declareTests, importsRunner } from "./tests.ts";

/** What one program knows of the project: its declarations, by file, and how symbols reach them. */
export class Model {
  readonly checker: ts.TypeChecker;
  private readonly files = new Map<ts.SourceFile, FileDecls | null>();
  private readonly exports = new Map<ts.SourceFile, Set<ts.Symbol>>();
  private names: Map<string, Decl[]> | undefined;

  constructor(
    readonly program: ts.Program,
    private readonly host: ts.ModuleResolutionHost,
    /**
     * The project root, and the project-relative files of the request: the host lists the project, so only these are
     * subjects, and it says which of them are tests.
     */
    private readonly project: {
      readonly root: string;
      readonly subjects: ReadonlySet<string>;
      readonly tests: ReadonlySet<string>;
    },
  ) {
    this.checker = program.getTypeChecker();
  }

  get root(): string {
    return this.project.root;
  }

  /** Whether a project-relative file is a subject of the project. */
  isSubject(rel: string): boolean {
    return this.project.subjects.has(rel);
  }

  /** Whether a project-relative file is a test file. */
  isTest(rel: string): boolean {
    return this.project.tests.has(rel);
  }

  /** The project-relative path of a source file, when it is a subject of the project. */
  relOf(file: ts.SourceFile): string | undefined {
    if (isDeclarationFile(file.fileName) || this.program.isSourceFileFromExternalLibrary(file)) return undefined;
    if (this.program.isSourceFileDefaultLibrary(file)) return undefined;
    const rel = relative(this.root, slashed(file.fileName));
    return rel === undefined || !this.isSubject(rel) ? undefined : rel;
  }

  /** The declarations of a source file, or undefined for a file that is not the project's. */
  declsOf(file: ts.SourceFile): FileDecls | undefined {
    let decls = this.files.get(file);
    if (decls === undefined) {
      const rel = this.relOf(file);
      decls = rel === undefined ? null : this.collect(file, rel);
      this.files.set(file, decls);
    }
    return decls ?? undefined;
  }

  private collect(file: ts.SourceFile, rel: string): FileDecls {
    const decls = new FileDecls(file, modulePath(rel));
    if (this.isTest(rel) || importsRunner(file)) declareTests(decls);
    declareModuleBody(decls);
    return decls;
  }

  /** The module path of a source file inside the project. */
  moduleOf(file: ts.SourceFile): string | undefined {
    const rel = this.relOf(file);
    return rel === undefined ? undefined : modulePath(rel);
  }

  /** The file a module specifier names from a file, the way the program resolved it. */
  resolveFile(specifier: string, from: ts.SourceFile, mode?: ts.ResolutionMode): string | undefined {
    const options = this.program.getCompilerOptions();
    const found = ts.resolveModuleName(specifier, from.fileName, options, this.host, undefined, undefined, mode);
    const resolved = found.resolvedModule;
    if (resolved !== undefined) return resolved.isExternalLibraryImport ? undefined : resolved.resolvedFileName;
    return selfReference(from.fileName, specifier, (file) => this.host.fileExists(file))?.resolvedFileName;
  }

  /**
   * The project files the resolver tries for a specifier from a file: any of
   * them would satisfy the import once it exists.
   */
  soughtBy(specifier: string, from: ts.SourceFile): string[] {
    const tried: string[] = [];
    // A host that holds nothing and tells of no directory is asked for every candidate.
    const host: ts.ModuleResolutionHost = {
      fileExists: (file) => {
        tried.push(file);
        return false;
      },
      readFile: (file) => this.host.readFile(file),
    };
    ts.resolveModuleName(specifier, from.fileName, this.program.getCompilerOptions(), host);
    return tried.flatMap((file) => {
      const rel = relative(this.root, slashed(file));
      return rel !== undefined && isSourceFile(rel) && !rel.split("/").includes("node_modules") ? [rel] : [];
    });
  }

  /** The declarations of the project that bear a name; a use of a name none bears can name nothing of the project. */
  declsNamed(name: string): readonly Decl[] {
    if (this.names === undefined) {
      this.names = new Map();
      for (const file of this.program.getSourceFiles()) {
        for (const decl of this.declsOf(file)?.list ?? []) {
          this.names.set(decl.name, [...(this.names.get(decl.name) ?? []), decl]);
        }
      }
    }
    return this.names.get(name) ?? [];
  }

  /** The declaration a node declares. */
  declOf(node: ts.Node): Decl | undefined {
    return this.declsOf(node.getSourceFile())?.of(node);
  }

  /** The declarations of the project a symbol resolves to, through aliases. */
  declsOfSymbol(symbol: ts.Symbol | undefined): Decl[] {
    return symbol === undefined ? [] : this.declarationsOf(this.resolve(symbol));
  }

  private declarationsOf(symbol: ts.Symbol): Decl[] {
    const found: Decl[] = [];
    for (const node of symbol.declarations ?? []) {
      const decl = this.declOf(node);
      if (decl !== undefined && !found.includes(decl)) found.push(decl);
    }
    return found;
  }

  /** The symbol an alias (an import, a re-export) stands for. */
  resolve(symbol: ts.Symbol): ts.Symbol {
    if ((symbol.flags & ts.SymbolFlags.Alias) === 0) return symbol;
    const target = this.checker.getAliasedSymbol(symbol);
    // An import that resolves nowhere aliases the checker's one `unknown` symbol, which is no name of its own.
    return target.declarations === undefined ? symbol : target;
  }

  /** The symbols a file exports, aliases resolved. */
  exportsOf(file: ts.SourceFile): Set<ts.Symbol> {
    let found = this.exports.get(file);
    if (found === undefined) {
      found = new Set();
      // The checker answers for ES modules; a CommonJS file is no module to it, so its exports are read off its assignments.
      const module = this.checker.getSymbolAtLocation(file);
      if (module !== undefined) {
        for (const exported of this.checker.getExportsOfModule(module)) found.add(this.resolve(exported));
      }
      for (const statement of file.statements) {
        for (const target of exportedNames(statement)) {
          const symbol = ts.isShorthandPropertyAssignment(target.parent)
            ? this.checker.getShorthandAssignmentValueSymbol(target.parent)
            : this.checker.getSymbolAtLocation(target);
          if (symbol !== undefined) found.add(this.resolve(symbol));
        }
      }
      this.exports.set(file, found);
    }
    return found;
  }

  /** The symbol a declaration's name introduces. */
  symbolOfDecl(decl: Decl): ts.Symbol | undefined {
    for (const node of decl.nodes) {
      const named = nameNodeOf(node);
      const symbol = named === undefined ? undefined : this.checker.getSymbolAtLocation(named);
      if (symbol !== undefined) return this.resolve(symbol);
    }
    return undefined;
  }
}

/** The node that carries the name of a declaration. */
export function nameNodeOf(node: ts.Node): ts.Node | undefined {
  if (ts.isBinaryExpression(node)) return nameNodeOf(node.left);
  if (ts.isExpressionStatement(node)) return nameNodeOf(node.expression);
  if (ts.isPropertyAccessExpression(node)) return node.name;
  if (ts.isExportAssignment(node)) return undefined;
  const named = (node as ts.NamedDeclaration).name;
  return named;
}
