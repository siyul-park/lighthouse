"""The fragment of one source file: its symbols, references, function summaries, tests and comments."""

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
from lang_python.references import Target, Uses
from lang_python.sdk.server import hold
from lang_python.visibility import Reach
from lang_python.sdk.wire import (
    Fragment,
    FunctionSummary,
    Module,
    Node,
    Holder,
    Reference,
    ReferenceKind,
    Resolution,
    Span,
    Symbol,
    TestCase,
)


def _reference_of(kind: ReferenceKind, to: Target, span: Span, resolution: Resolution) -> Reference:
    reference: Reference = {"kind": kind, "to": to.id, "resolution": resolution, "span": span}
    if to.external:
        reference["external"] = True
    if to.arguments:
        reference["arguments"] = list(to.arguments)
    return reference


def _is_outside(reference: Reference) -> bool:
    """Whether a reference names what the project does not declare: it is no target of a test."""
    return reference.get("external", False) or reference["resolution"] == "unresolved"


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
        self.references: list[Holder] = []
        self.seen: set[str] = set()
        self.targets: dict[str, dict[str, None]] = {}
        self.implemented: dict[str, list[str]] = {}
        self.uses: Uses | None = None
        self.functions = Functions(model, parsed, types)

    def reference(self, kind: ReferenceKind, source: Node, to: Target, span: Span, resolution: Resolution) -> None:
        """Records a reference once, however often it is stated; a use also says what its source touches."""
        self._keep(source, _reference_of(kind, to, span, resolution))

    def implement(self, source: Node, to: str) -> None:
        """Records that a declaration implements another: a class that names a contract as a base."""
        if "symbol" not in source:
            return
        implemented = self.implemented.setdefault(source["symbol"], [])
        if to not in implemented:
            implemented.append(to)

    def load_reference(self, kind: ReferenceKind, source: Node, to: Target, span: Span, resolution: Resolution) -> None:
        """The same for a use that is evaluated as the module loads."""
        reference = _reference_of(kind, to, span, resolution)
        reference["when"] = "load"
        self._keep(source, reference)

    def _keep(self, source: Node, reference: Reference) -> None:
        key = json.dumps(
            [reference["kind"], source, reference["to"], reference["span"], reference.get("when")],
            sort_keys=True,
        )
        if key in self.seen:
            return
        self.seen.add(key)
        hold(self.references, source, reference)
        if reference["kind"] != "import" and "symbol" in source and not _is_outside(reference):
            self.targets.setdefault(source["symbol"], {})[reference["to"]] = None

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
            "references": self.references,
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
