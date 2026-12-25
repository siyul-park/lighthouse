"""The Python language provider: the manifest and one `index` request."""

import hashlib
import os
from typing import Any

from lang_python.project import Model
from lang_python.sdk.wire import FileRef, UnitRef, UnitResult
from lang_python.project import is_stub
from lang_python.modules import module_path
from lang_python.project import Project
from lang_python.regions import RegionUnit, plan_regions
from lang_python.functions import Types
from lang_python import api
from lang_python.index import Indexed, Unit
from lang_python.tree import tree_of
from lang_python.visibility import Reach
from lang_python.sdk.wire import (
    Fragment,
    Incomplete,
    IndexParams,
    IndexResult,
    LanguageManifest,
    Source,
)

LANGUAGE = "python"
# The import that stands for every unit: a name is looked up in the whole project.
EVERY = "*"
SETTINGS = ["pyproject.toml"]
# GitHub Linguist's name and aliases for Python (lib/linguist/languages.yml).
ALIASES = ["python", "py", "py3", "python3", "rusthon"]
SOURCE_GLOB = "**/*.{py,pyi}"
TEST_GLOBS = ["**/test_*.py", "**/*_test.py", "**/conftest.py", "**/tests/**", "**/test/**"]
CAPABILITIES = ["semantic-references", "calls", "extent", "overlays", "source-ast"]


def language() -> LanguageManifest:
    """The manifest of Python: its globs, aliases, test conventions and capabilities."""
    return {
        "id": LANGUAGE,
        "aliases": ALIASES,
        "globs": [SOURCE_GLOB],
        "priority": 0,
        "conventions": {
            "testGlobs": TEST_GLOBS,
            "testNaming": {"prefix": "test_", "snakeCase": True, "variants": False, "ancestors": False},
        },
        "comments": {"lineComment": "#"},
        "capabilities": CAPABILITIES,
        "orderedDeclarations": True,
        "units": {"by": "file", "settings": SETTINGS},
    }


def _empty_fragment(rel: str) -> Fragment:
    return {
        "file": {"path": rel},
        "modules": [],
        "symbols": [],
        "references": [],
        "functions": [],
        "comments": [],
    }


class Provider:
    """The language provider of Python: it implements the SDK's `Provider`."""

    def __init__(self, name: str, version: str):
        self.name = name
        self.version = version

    def manifest(self) -> list[LanguageManifest]:
        """The language manifests the provider answers with."""
        return [language()]

    def index(self, params: IndexParams) -> IndexResult:
        """Analyzes the files of every unit asked for, fences among them. A failure on one file is an
        incomplete entry; a bad request never ends the process."""
        unknown = _unknown_option((params.get("context") or {}).get("options", {}).get(LANGUAGE))
        if unknown is not None:
            return {"units": [], "notices": [], "incomplete": [{"reason": unknown}]}
        return _Indexing(params).run()


class _Indexing:
    """One index request in progress."""

    def __init__(self, params: IndexParams):
        self.root = os.path.realpath(params["project"]["root"])
        context = params.get("context") or {}
        overlays = {o["path"]: o["text"] for o in context.get("overlays") or []}
        self.units = params["units"]
        asked = [file for unit in self.units for file in unit.get("files") or []]
        self.files = [file["path"] for file in asked if file.get("region") is None]
        self.regions = plan_regions(asked)
        # A fence is a test where the host takes its path for one.
        listed = set(params.get("tests", []))
        tests = [*listed, *(s.rel for s in self.regions if s.path in listed)]
        self.project = Project(
            self.root, overlays, {s.rel: s.text for s in self.regions}, params.get("files") or self.files, tests
        )
        self.model = Model(self.project)
        self.reach = Reach(self.model)
        self.types = Types(self.reach)
        self.incomplete: list[Incomplete] = []
        self.unresolved: dict[str, int] = {}
        self.guessed = 0
        self.notices: list[str] = []

    def run(self) -> IndexResult:
        region_fragments = self._region_fragments()
        gaps = self.incomplete
        units = [self._unit(unit, region_fragments, gaps) for unit in self.units]
        return {"units": units, "notices": [], "incomplete": []}

    def _unit(self, unit: UnitRef, region_fragments: dict[str, Fragment], gaps: list[Incomplete]) -> UnitResult:
        """The answer for one unit: its files, or its fences."""
        asked = unit.get("files") or []
        files = [file for file in asked if file.get("region") is None]
        regions = [file for file in asked if file.get("region") is not None]
        self.incomplete = []
        found = [self._file(file["path"]) for file in files]
        fragments = [fragment for fragment in found if fragment is not None]
        sources = self._sources(files, fragments)
        fragments.extend(region_fragments[file["path"]] for file in regions)
        fragments.sort(key=lambda f: f["file"]["path"])
        notices = [
            "%s: %d relative import(s) resolve to no file; their references are syntactic"
            % (path, self.unresolved[path])
            for path in sorted({file["path"] for file in files})
            if path in self.unresolved
        ]
        if regions:
            notices.extend(self.notices)
            if self.guessed:
                notices.append(
                    "%d Python fence(s) use names they do not define or import; those are matched by name (heuristic)"
                    % self.guessed
                )
        result: UnitResult = {
            "id": unit["id"],
            "fragments": fragments,
            "api": "" if regions else self._api(files),
            "imports": [EVERY],
            "notices": notices,
            "incomplete": [*self.incomplete, *gaps] if regions else self.incomplete,
        }
        if sources:
            result["sources"] = sources
        return result

    def _sources(self, files: list[FileRef], fragments: list[Fragment]) -> list[Source]:
        """The syntax tree of each file asked for one: of one that parses, as another is incomplete already."""
        calls = {fragment["file"]["path"]: fragment for fragment in fragments}
        found: list[Source] = []
        for file in files:
            rel = file["path"]
            if not file.get("sourceAst"):
                continue
            parsed, host = self.model.file(rel), self.project.host(rel)
            if parsed is None or parsed.tree is None or host is None:
                continue
            try:
                found.append(tree_of(rel, host, parsed.tree, calls[rel]))
            except (ValueError, RecursionError) as error:
                reason = "the file is nested too deeply" if isinstance(error, RecursionError) else str(error)
                self.incomplete.append({"path": rel, "reason": "cannot expose Python syntax tree: " + reason})
        return found

    def _api(self, files: list[FileRef]) -> str:
        parts = []
        for file in files:
            if file["path"] in self.project.tests:
                continue
            parsed = self.model.file(file["path"])
            parts.append(file["digest"] if parsed is None else api.digest(parsed.tree, parsed.text))
        return hashlib.sha256("\n".join(parts).encode()).hexdigest()

    def _file(self, rel: str) -> Fragment | None:
        """The fragment of one file; None when the file cannot be read."""
        if is_stub(rel):
            return _empty_fragment(rel)
        parsed = self.model.file(rel)
        if parsed is None:
            self.incomplete.append({"path": rel, "reason": "cannot read the file"})
            return None
        if parsed.tree is None:
            self.incomplete.append({"path": rel, "reason": parsed.error or "cannot parse the file"})
            fragment = _empty_fragment(rel)
            fragment["modules"] = [{"path": module_path(rel)}]
            return fragment
        indexed = self._analyze(rel)
        if indexed is None:
            return _empty_fragment(rel)
        if indexed.unresolved:
            self.unresolved[rel] = indexed.unresolved
        return indexed.fragment

    def _analyze(self, rel: str, reported: str | None = None) -> Indexed | None:
        """The facts of one file; a failure is an incomplete entry under the path the host knows it by."""
        reported = reported or rel
        parsed = self.model.file(rel)
        try:
            return Unit(self.model, self.reach, self.types, parsed).index()
        except RecursionError:
            self.incomplete.append({"path": reported, "reason": "the file is nested too deeply to analyze"})
        except Exception as error:  # one file must not end the batch
            self.incomplete.append(
                {"path": reported, "reason": "internal error: %s: %s" % (type(error).__name__, error)}
            )
        return None

    def _region_fragments(self) -> dict[str, Fragment]:
        """One fragment per fence, in the fence's coordinates and under the path the host gave it."""
        return {region.path: self._region_fragment(region) for region in self.regions}

    def _region_fragment(self, region: RegionUnit) -> Fragment:
        parsed = self.model.file(region.rel)
        if parsed is None or parsed.tree is None:
            self.notices.append("%s: the Python fence is not valid Python and is not analysed" % region.label)
            return _empty_fragment(region.path)
        indexed = self._analyze(region.rel, region.path)
        if indexed is None:
            return _empty_fragment(region.path)
        if indexed.guessed:
            self.guessed += 1
        symbols = [{**symbol, "file": region.path} for symbol in indexed.fragment.get("symbols", [])]
        return {**indexed.fragment, "file": {"path": region.path}, "symbols": symbols}


def _unknown_option(options: Any) -> str | None:
    """The reason the provider's options are refused, if they are: it has none yet, so any key is unknown."""
    if options is None:
        return None
    if not isinstance(options, dict):
        return "[spec.languages.%s] must be a table" % LANGUAGE
    for key in options:
        return "unknown key `%s` in [spec.languages.%s]" % (key, LANGUAGE)
    return None
