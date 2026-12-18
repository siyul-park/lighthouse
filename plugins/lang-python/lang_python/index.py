"""The fragment of one source file: its symbols, edges, function summaries, tests and comments."""

import json
from dataclasses import dataclass

from lang_python.symbols import MODULE_BODY, Decl
from lang_python.extent import doc_of, extent_of, span_for
from lang_python.project import Model, ParsedFile
from lang_python.project import SNIPPETS_DIR
from lang_python.modules import directory_of, tested_module
from lang_python.tests import is_test_file
from lang_python.extent import span_of
from lang_python.project import Resolver, resolver_of
from lang_python.project import Scope
from lang_python.tests import role_of, test_case
from lang_python.functions import Functions, Types
from lang_python.edges import Uses
from lang_python.visibility import Reach
from lang_python.sdk.wire import (
    Edge,
    EdgeKind,
    Fragment,
    FunctionSummary,
    Module,
    Node,
    Resolution,
    Span,
    Symbol,
    TestCase,
)


def _edge_of(kind: EdgeKind, source: Node, to: str, site: Span | None, resolution: Resolution) -> Edge:
    edge: Edge = {"kind": kind, "from": source, "to": to, "resolution": resolution}
    if site is not None:
        edge["site"] = site
    return edge


@dataclass
class Indexed:
    """What indexing a file gave: its fragment and how many of its imports and names could not be resolved."""

    fragment: Fragment
    unresolved: int
    guessed: bool


class Unit:
    """Builds the fragment of one parsed file of the project."""

    def __init__(self, model: Model, reach: Reach, types: Types, parsed: ParsedFile):
        self.model = model
        self.reach = reach
        self.types = types
        self.parsed = parsed
        self.decls = parsed.decls
        self.rel = parsed.rel
        self.test = is_test_file(parsed.rel)
        self.fence = SNIPPETS_DIR in parsed.rel.split("/")
        self.resolver: Resolver = resolver_of(model, parsed)
        self.module_scope = parsed.scopes().module(parsed.tree)
        self.edges: list[Edge] = []
        self.seen: set[str] = set()
        self.targets: dict[str, dict[str, None]] = {}
        self.implemented: dict[str, list[str]] = {}
        self.uses: Uses | None = None
        self.functions = Functions(model, parsed, types)

    def edge(self, kind: EdgeKind, source: Node, to: str, site: Span | None, resolution: Resolution) -> None:
        """Records an edge once, however often it is stated; a call or reference also says what its source touches."""
        self._keep(_edge_of(kind, source, to, site, resolution))

    def implement(self, source: Node, to: str) -> None:
        """Records that a declaration implements another: a class that names a contract as a base."""
        if "symbol" not in source:
            return
        implemented = self.implemented.setdefault(source["symbol"], [])
        if to not in implemented:
            implemented.append(to)

    def load_edge(self, kind: EdgeKind, source: Node, to: str, site: Span | None, resolution: Resolution) -> None:
        """The same for a use that is evaluated as the module loads."""
        edge = _edge_of(kind, source, to, site, resolution)
        edge["when"] = "load"
        self._keep(edge)

    def _keep(self, edge: Edge) -> None:
        key = json.dumps([edge["kind"], edge["from"], edge["to"], edge.get("site"), edge.get("when")], sort_keys=True)
        if key in self.seen:
            return
        self.seen.add(key)
        self.edges.append(edge)
        source = edge["from"]
        if edge["kind"] in ("calls", "references") and "symbol" in source:
            self.targets.setdefault(source["symbol"], {})[edge["to"]] = None

    def index(self) -> Indexed:
        """The fragment of the file, with the count of imports that resolved nowhere and whether names were guessed."""
        decls = self.decls
        symbols = [self._symbol(decl) for decl in decls.list]
        self.uses = Uses(self.model, self.parsed, self, self.fence)
        self.uses.run()
        for symbol in symbols:
            implemented = self.implemented.get(symbol["id"])
            if implemented:
                symbol["implements"] = implemented
        functions: list[FunctionSummary] = []
        tests: list[TestCase] = []
        for decl in decls.list:
            if decl.body is None:
                continue
            functions.append(self.functions.summary(decl, self._function_scope(decl)))
            if decl.kind == "test":
                tests.append(test_case(decl, self.parsed.tree, self.targets.get(decl.id, {})))
        starts = {}
        for symbol in symbols:
            starts.setdefault(symbol["span"]["start"]["line"], symbol["id"])
        fragment: Fragment = {
            "file": {"path": self.rel},
            "modules": [self._module_record(decls.module)],
            "symbols": symbols,
            "edges": self.edges,
            "functions": functions,
            "tests": tests,
            "comments": self.parsed.tokens.grouped(starts),
        }
        return Indexed(fragment, self.uses.unresolved_imports, self.uses.guessed)

    def _module_record(self, module: str) -> Module:
        if not self.test:
            return {"path": module}
        named = tested_module(module, self.model.project.modules())
        return {"path": module, "test_of": named if named is not None else directory_of(module)}

    # symbols

    def _symbol(self, decl: Decl) -> Symbol:
        lines = self.parsed.lines
        symbol: Symbol = {
            "id": decl.id,
            "kind": decl.kind,
            "visibility": self.reach.visibility(decl, self.rel),
            "file": self.rel,
            "span": span_for(decl, lines) if decl.name != MODULE_BODY else span_of(decl.node),
            "name": decl.name,
        }
        if decl.owner is not None:
            symbol["owner"] = decl.owner.id
        if decl.name != MODULE_BODY:
            extent = extent_of(decl, self.parsed.tokens, lines)
            if extent is not None:
                symbol["extent"] = extent
            doc = doc_of(decl)
            if doc is not None:
                symbol["doc"] = doc
        role = role_of(decl, self.test)
        if role is not None:
            symbol["role"] = role
        if decl.kind == "field":
            field = self.types.field(decl, self.resolver, self.module_scope)
            if field is not None:
                symbol["type_ref"] = field[0]
                if field[1]:
                    symbol["optional"] = True
        return symbol

    # summaries

    def _function_scope(self, decl: Decl) -> Scope:
        scope = self.uses.scopes.get(id(decl.body)) if self.uses is not None else None
        return scope if scope is not None else self.module_scope
