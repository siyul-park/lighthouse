import path from "node:path";
import ts from "typescript";
import type { FileRef, Region } from "./sdk/wire.ts";

/** The extension a fence's language is analysed under, by the first word of its info string (Linguist's names). */
const EXTENSIONS: Record<string, string> = {
  typescript: ".ts",
  ts: ".ts",
  tsx: ".tsx",
  typescriptreact: ".tsx",
  javascript: ".js",
  js: ".js",
  node: ".js",
};

const MODULE_TAIL = "\nexport {};\n";

/** One region as a unit of its own: a file beside its host that uses the project from outside. */
export interface RegionUnit {
  /** The path the region goes by. */
  path: string;
  label: string;
  /** The project-relative path of the unit's file. */
  rel: string;
  text: string;
}

/** The units of the regions among the files of a request. */
export function planRegions(files: readonly FileRef[]): RegionUnit[] {
  return files.flatMap(({ path: at, region }) =>
    region == null
      ? []
      : [
          {
            path: at,
            label: region.label,
            rel: path.posix.join(at, `snippet${extensionOf(region)}`),
            text: asModule(region.text),
          },
        ],
  );
}

function extensionOf(region: Region): string {
  const info = region.context?.["info"];
  const word =
    typeof info === "string"
      ? info
          .trim()
          .split(/[\s,{]/)[0]
          ?.toLowerCase()
      : undefined;
  return (word === undefined ? undefined : EXTENSIONS[word]) ?? ".ts";
}

/**
 * A fence is a module of its own: one that neither imports nor exports is made
 * one, so its names stay its own. What is added comes after its text, so every
 * position of the text stays where it is.
 */
function asModule(text: string): string {
  const probe = ts.createSourceFile("snippet.tsx", text, ts.ScriptTarget.ESNext, false);
  return ts.isExternalModule(probe) ? text : text + MODULE_TAIL;
}
