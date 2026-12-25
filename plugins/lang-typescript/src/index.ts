import { isUtf8 } from "node:buffer";
import fs from "node:fs";
import path from "node:path";
import type ts from "typescript";
import { Model } from "./model.ts";
import { slashed } from "./project/paths.ts";
import { type Built, Workspace } from "./project.ts";
import { syntaxProblem } from "./index/diagnostics.ts";
import { type RegionUnit } from "./regions.ts";
import { Types } from "./functions/signature.ts";
import { type Services, Unit } from "./index/unit.ts";
import { treeOf } from "./tree.ts";
import { Reach } from "./visibility.ts";
import { Shapes, type Shape } from "./api.ts";
import type { Fragment, Incomplete, Source } from "./sdk/wire.ts";

const TOO_DEEP = "the file is nested too deeply to analyze";

/** What the analysis of a request found: fragments, shapes and gaps, notices of the fences. */
export interface Found {
  fragments: Fragment[];
  notices: string[];
  incomplete: Incomplete[];
  /** The syntax trees asked for. */
  sources: Source[];
  /** Of each analysed file: what importers see of it and what it imports. */
  shapes: Map<string, Shape & { notices: string[] }>;
}

/** What one index request asks to analyze. */
export interface Request {
  root: string;
  overlays: Map<string, string>;
  /** Project-relative paths of the files to analyze. */
  requested: readonly string[];
  /** Every file the host sent, analysed or not: the files of the project. */
  listed: readonly string[];
  /** Those of the listed files and fences that are tests, as the host decided. */
  tests: ReadonlySet<string>;
  /** Those of the requested files whose syntax tree is asked for. */
  trees: ReadonlySet<string>;
  regions: readonly RegionUnit[];
  result: Found;
}

/** The files of one program: those the program is made of and the fences that join it. */
interface Group {
  config: string | undefined;
  files: Map<string, string>;
  regions: RegionUnit[];
}

/** One index request in progress: its workspace, the fragments of its fences and what it could not resolve. */
class Analysis {
  private readonly workspace: Workspace;
  private readonly regionFragments = new Map<RegionUnit, Fragment>();
  private readonly subjects: ReadonlySet<string>;
  private shapes: Shapes | undefined;
  private untyped = 0;

  constructor(private readonly request: Request) {
    const overlays = new Map(request.overlays);
    for (const region of request.regions) overlays.set(this.absolute(region.rel), region.text);
    this.workspace = new Workspace(request.root, overlays);
    this.subjects = new Set([...request.listed, ...request.regions.map((s) => s.rel)]);
  }

  index(): Map<RegionUnit, Fragment> {
    for (const members of this.groups()) this.indexGroup(members);
    this.summarize();
    return this.regionFragments;
  }

  private absolute(rel: string): string {
    return slashed(path.join(this.request.root, rel));
  }

  /** The requested files and fences, by the program of their project. */
  private groups(): Group[] {
    const groups = new Map<string, Group>();
    const group = (config: string | undefined): Group => {
      const key = config ?? "";
      let found = groups.get(key);
      if (found === undefined) {
        found = { config, files: new Map(), regions: [] };
        groups.set(key, found);
      }
      return found;
    };
    for (const rel of this.request.requested) {
      const abs = this.absolute(rel);
      group(this.workspace.ownerOf(abs)).files.set(abs, rel);
    }
    for (const region of this.request.regions) {
      group(this.workspace.nearestConfig(this.absolute(region.rel))).regions.push(region);
    }
    return [...groups.values()];
  }

  private indexGroup(members: Group): void {
    const { result } = this.request;
    const abs = [...members.files.keys(), ...members.regions.map((s) => this.absolute(s.rel))];
    let built;
    try {
      built = this.workspace.build(members.config, abs);
    } catch (error) {
      const reason = `cannot build the program: ${error instanceof Error ? error.message : String(error)}`;
      for (const rel of members.files.values()) result.incomplete.push({ path: rel, reason });
      return;
    }
    const model = new Model(built.program, built.host, {
      root: this.request.root,
      subjects: this.subjects,
      tests: this.request.tests,
    });
    this.shapes = new Shapes(model);
    const reach = new Reach(model, this.request.root);
    const services: Services = { model, reach, types: new Types(model, reach) };
    for (const [file, rel] of members.files) {
      this.indexFile(built, this.unitOf(services, file, rel), rel);
    }
    for (const region of members.regions) {
      const unit = this.unitOf(services, this.absolute(region.rel), region.rel);
      this.indexRegion(built, unit, region);
    }
  }

  private unitOf(services: Services, file: string, rel: string): Unit | undefined {
    const source = services.model.program.getSourceFile(file);
    return source === undefined || services.model.declsOf(source) === undefined
      ? undefined
      : new Unit(services, source, rel);
  }

  private indexFile(built: Built, unit: Unit | undefined, rel: string): void {
    const { result } = this.request;
    if (built.deep.has(this.absolute(rel))) {
      result.incomplete.push({ path: rel, reason: TOO_DEEP });
      return;
    }
    if (unit === undefined) {
      result.incomplete.push({ path: rel, reason: "the program does not contain the file" });
      return;
    }
    const problem = syntaxProblem(built.program, unit.file);
    if (problem !== undefined) result.incomplete.push({ path: rel, reason: problem });
    const indexed = unit.index();
    const shape = this.shapes!.of(unit.file);
    const own = [...built.notices];
    if (indexed.unresolved > 0) own.push(unresolvedNotice(indexed.unresolved));
    result.shapes.set(rel, { ...shape, notices: own });
    result.fragments.push(indexed.fragment);
    // A file with a syntax problem has no tree: it is incomplete already.
    if (problem === undefined && this.request.trees.has(rel)) this.expose(unit.file, indexed.fragment);
  }

  /** Adds the syntax tree of a file of the project. */
  private expose(file: ts.SourceFile, fragment: Fragment): void {
    const rel = fragment.file.path;
    const abs = this.absolute(rel);
    const { result, overlays } = this.request;
    addSource(result, rel, () => treeOf(overlays.get(abs) ?? read(abs), file, fragment));
  }

  private indexRegion({ program, deep }: Built, unit: Unit | undefined, region: RegionUnit): void {
    if (unit === undefined) return;
    if (deep.has(this.absolute(region.rel))) {
      this.request.result.notices.push(`${region.label}: ${TOO_DEEP}`);
      return;
    }
    if (syntaxProblem(program, unit.file) !== undefined) {
      this.request.result.notices.push(
        `${region.label}: the ${language(region)} fence is not valid ${language(region)} and is not analysed`,
      );
      return;
    }
    if (program.getSemanticDiagnostics(unit.file).length > 0) this.untyped++;
    const { fragment } = unit.index();
    this.regionFragments.set(region, {
      ...fragment,
      file: { path: region.path },
      symbols: (fragment.symbols ?? []).map((symbol) => ({ ...symbol, file: region.path })),
    });
  }

  private summarize(): void {
    const { notices } = this.request.result;
    if (this.untyped > 0) {
      notices.push(
        `${this.untyped} TypeScript/JavaScript fence(s) do not type-check (names the prose defines, or code that is not meant to compile); what resolves is reported`,
      );
    }
  }
}

/**
 * Loads one program per project and indexes the requested files and fences
 * through it. The fragments of files go into the result; those of fences
 * come back by region unit, in its coordinates.
 */
export function index(request: Request): Map<RegionUnit, Fragment> {
  return new Analysis(request).index();
}

/** The text of a file on disk as the host holds it, its byte order mark with it. */
export function read(file: string): string {
  const bytes = fs.readFileSync(file);
  if (!isUtf8(bytes)) throw new Error("the file is not UTF-8 text");
  return bytes.toString("utf8");
}

/** Adds the tree `made` gives; a failure to make it is an incomplete entry of the file. */
export function addSource(result: Found, rel: string, made: () => Source): void {
  try {
    result.sources.push(made());
  } catch (error) {
    const reason = error instanceof RangeError ? TOO_DEEP : error instanceof Error ? error.message : error;
    result.incomplete.push({ path: rel, reason: `cannot expose TypeScript syntax tree: ${String(reason)}` });
  }
}

function unresolvedNotice(count: number): string {
  return `${count} import(s) resolve to no file (dependencies not installed, or paths the configuration does not map); their references are syntactic`;
}

function language(region: RegionUnit): string {
  return region.rel.endsWith(".js") ? "JavaScript" : "TypeScript";
}
