import fs from "node:fs";
import path from "node:path";
import type * as sdk from "./sdk/server.ts";
import { digest } from "./api.ts";
import ts from "typescript";
import { addSource, type Found, index, read } from "./index.ts";
import { treeOf } from "./tree.ts";
import { isDeclarationFile, slashed } from "./project/paths.ts";
import { planRegions } from "./regions.ts";
import type {
  Fragment,
  Incomplete,
  IndexParams,
  IndexResult,
  LanguageManifest,
  UnitRef,
  UnitResult,
} from "./sdk/wire.ts";

const LANGUAGE = "typescript";
const SOURCE_GLOB = "**/*.{ts,tsx,mts,cts,js,jsx,mjs,cjs}";
const TEST_EXTENSIONS = "{ts,tsx,mts,cts,js,jsx,mjs,cjs}";

/** The language provider of TypeScript and JavaScript; it implements the SDK's [sdk.Provider]. */
export class Provider implements sdk.Provider {
  constructor(
    readonly name: string,
    readonly version: string,
  ) {}

  manifest(): LanguageManifest[] {
    return [
      {
        id: LANGUAGE,
        aliases: ["typescript", "ts", "tsx", "typescriptreact", "javascript", "js", "node"],
        globs: [SOURCE_GLOB],
        priority: 0,
        conventions: {
          testGlobs: [`**/*.test.${TEST_EXTENSIONS}`, `**/*.spec.${TEST_EXTENSIONS}`, "**/__tests__/**"],
          testNaming: { prefix: "", snakeCase: false, variants: false, ancestors: false },
        },
        comments: { lineComment: "//", blockComment: ["/*", "*/"] },
        capabilities: ["semantic-references", "calls", "extent", "overlays", "source-ast"],
        orderedDeclarations: true,
        units: { by: "file", settings: ["tsconfig.json", "jsconfig.json", "package.json"] },
      },
    ];
  }

  /**
   * Analyzes the files of the units asked for, and the fences of host files,
   * which go through the program of their project with the files: N files cost
   * one load. Failures are reported as incomplete entries; a bad request never
   * ends the process.
   */
  index(params: IndexParams): IndexResult {
    const unknown = unknownOption(params.context?.options?.[LANGUAGE]);
    if (unknown !== undefined) return { units: [], notices: [], incomplete: [{ reason: unknown }] };
    const run = new Indexing(params);
    const refs = params.units.flatMap((unit) => unit.files ?? []);
    const files = refs.filter((file) => file.region == null).map((file) => file.path);
    const requested = run.admit(files);
    const regions = planRegions(refs);
    const { root, overlays, found } = run;
    const tests = new Set(params.tests ?? []);
    const trees = new Set(
      refs.filter((file) => file.sourceAst === true && file.region == null).map((file) => file.path),
    );
    run.declarationTrees(trees);
    const regionFragments = index({
      root,
      overlays,
      requested,
      listed: params.files ?? files,
      // A region is a test where the host takes the file that holds it for one.
      tests: new Set([...tests, ...regions.filter((s) => tests.has(s.path)).map((s) => s.rel)]),
      trees,
      regions,
      result: found,
    });
    const answered = regions.map((region) => regionFragments.get(region) ?? emptyFragment(region.path));
    return { units: run.units(params.units, answered), notices: [], incomplete: [] };
  }
}

/** One index request in progress: where it reads from and the result it fills. */
class Indexing {
  readonly root: string;
  readonly overlays = new Map<string, string>();
  readonly found: Found = { fragments: [], notices: [], incomplete: [], sources: [], shapes: new Map() };
  /** Files with no analysis to give: declarations, and files that cannot be read. */
  private readonly bare: Fragment[] = [];
  private readonly gaps: Incomplete[] = [];

  constructor(params: IndexParams) {
    this.root = fs.realpathSync(params.project.root);
    for (const overlay of params.context?.overlays ?? [])
      this.overlays.set(slashed(path.join(this.root, overlay.path)), overlay.text);
  }

  /** The requested files that are analysed; the others get an empty fragment or are incomplete. */
  admit(files: readonly string[]): string[] {
    const admitted: string[] = [];
    for (const rel of new Set(files)) {
      const abs = slashed(path.join(this.root, rel));
      if (isDeclarationFile(rel)) {
        this.bare.push(emptyFragment(rel));
      } else if (!this.overlays.has(abs) && !fs.existsSync(abs)) {
        this.gaps.push({ path: rel, reason: "cannot read the file" });
      } else {
        admitted.push(rel);
      }
    }
    return admitted;
  }

  /** A declaration file is not analysed, so its tree, which names no call, is parsed here. */
  declarationTrees(wanted: ReadonlySet<string>): void {
    for (const rel of wanted) {
      if (!isDeclarationFile(rel)) continue;
      const abs = slashed(path.join(this.root, rel));
      addSource(this.found, rel, () => {
        const text = this.overlays.get(abs) ?? read(abs);
        const file = ts.createSourceFile(rel, text, ts.ScriptTarget.Latest, true);
        // No program reads the file, which would say what does not parse; the parser keeps it here.
        const { parseDiagnostics } = file as ts.SourceFile & { parseDiagnostics?: readonly ts.Diagnostic[] };
        if (parseDiagnostics !== undefined && parseDiagnostics.length > 0) throw new Error("the file does not parse");
        return treeOf(text, file, emptyFragment(rel));
      });
    }
  }

  /** The answers for the units: what was found is grouped by path once, for all of them. */
  units(units: readonly UnitRef[], answered: readonly Fragment[]): UnitResult[] {
    const fragments = Map.groupBy([...this.found.fragments, ...this.bare, ...answered], (f) => f.file.path);
    const sources = Map.groupBy(this.found.sources, (source) => source.path);
    const gaps = Map.groupBy([...this.found.incomplete, ...this.gaps], (gap) => gap.path);
    return units.map((unit) => {
      const trees = (unit.files ?? []).flatMap((file) => sources.get(file.path) ?? []);
      const result = this.unit(unit, fragments, gaps);
      return trees.length === 0 ? result : { ...result, sources: trees };
    });
  }

  /** The answer for one unit: its files, or its regions. */
  private unit(
    unit: UnitRef,
    fragmentsAt: ReadonlyMap<string, Fragment[]>,
    gapsAt: ReadonlyMap<Incomplete["path"], Incomplete[]>,
  ): UnitResult {
    const files = unit.files ?? [];
    const paths = [...new Set(files.map((file) => file.path))];
    const byPath = (a: { file: { path: string } }, b: { file: { path: string } }) =>
      a.file.path < b.file.path ? -1 : a.file.path > b.file.path ? 1 : 0;
    const fragments = paths.flatMap((path) => fragmentsAt.get(path) ?? []).sort(byPath);
    const incomplete = paths.flatMap((path) => gapsAt.get(path) ?? []);
    const shapes = paths.flatMap((path) => this.found.shapes.get(path) ?? []);
    const notices = [...new Set(shapes.flatMap((shape) => shape.notices))];
    const api = digest(...files.map((file) => file.digest));
    const result: UnitResult = { id: unit.id, fragments, api, imports: [], notices, incomplete };
    if (files.some((file) => file.region != null)) {
      result.notices = [...notices, ...this.found.notices];
    } else if (shapes.length > 0) {
      result.api = digest(...shapes.map((shape) => shape.api));
      result.imports = [...new Set(shapes.flatMap((shape) => shape.imports))].filter((id) => id !== unit.id).sort();
    }
    return result;
  }
}

function emptyFragment(rel: string): Fragment {
  return { file: { path: rel }, modules: [], symbols: [], references: [], functions: [], comments: [] };
}

/** The reason the provider's options are refused, if they are: it has none yet, so any key is unknown. */
function unknownOption(options: unknown): string | undefined {
  if (options === undefined || options === null) return undefined;
  if (typeof options !== "object" || Array.isArray(options)) return `[spec.languages.${LANGUAGE}] must be a table`;
  const [key] = Object.keys(options);
  return key === undefined ? undefined : `unknown key \`${key}\` in [spec.languages.${LANGUAGE}]`;
}
