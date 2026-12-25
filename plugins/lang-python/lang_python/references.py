"""The references a file states: what each declaration calls, reads, writes, types, imports and implements."""

import ast
import builtins
import contextlib
from typing import Any, Callable, Iterator, Literal, NamedTuple, Protocol

from lang_python.symbols import FUNCTION_NODES, MODULE_BODY, Decl, bound_names
from lang_python.project import Model, ParsedFile
from lang_python.extent import Lines, span, span_of
from lang_python.project import STDLIB, ModuleLoc
from lang_python.project import (
    INNER,
    DeclVal,
    InstanceVal,
    ModuleVal,
    Resolver,
    answering_scope,
    constants,
    resolver_of,
    static_all,
)
from lang_python.project import COMPREHENSIONS, Scope
from lang_python.binding import bind
from lang_python.sdk.wire import Argument, Node, ReferenceKind, Resolution, Span, When

MAX_CANDIDATES = 8
CALLABLE = ("function", "method", "test")
TYPES = ("type", "interface")
GUESS_CALLS = frozenset({"getattr", "hasattr", "setattr", "delattr"})


def _literal_prefix(expr: ast.expr) -> str:
    """The text a name starts with before its dynamic part: `f"_on_{x}"` and `"_on_" + x` start with `_on_`."""
    if isinstance(expr, ast.JoinedStr) and expr.values:
        first = expr.values[0]
        return first.value if isinstance(first, ast.Constant) and isinstance(first.value, str) else ""
    if isinstance(expr, ast.BinOp) and isinstance(expr.op, ast.Add):
        left = expr.left
        return left.value if isinstance(left, ast.Constant) and isinstance(left.value, str) else ""
    return ""


def _is_literal(node: ast.expr) -> bool:
    """A value the source states: a constant, or a number with its sign."""
    if isinstance(node, ast.UnaryOp) and isinstance(node.op, (ast.USub, ast.UAdd)):
        node = node.operand
    return isinstance(node, ast.Constant)


def _defers_annotations(tree: ast.Module) -> bool:
    """Whether the module turns on `from __future__ import annotations`."""
    return any(
        isinstance(stmt, ast.ImportFrom)
        and stmt.module == "__future__"
        and any(alias.name == "annotations" for alias in stmt.names)
        for stmt in tree.body
    )


Use = Literal["call", "read", "write"]
"""How a name is used where it stands: called, read, or assigned."""


class Target(NamedTuple):
    """What a reference names: a module path or a symbol id, and whether it is declared outside the project."""

    id: str
    external: bool = False
    # The arguments of a call.
    arguments: tuple[Argument, ...] = ()


def _use_of(decl: Decl) -> ReferenceKind:
    """How a declaration that is not called is used: a class is used as a type, anything else is read."""
    return "type" if decl.kind in TYPES else "read"


class _ReferenceSink(Protocol):
    def reference(self, kind: ReferenceKind, source: Node, to: Target, span: Span, resolution: Resolution) -> None: ...

    def implement(self, source: Node, to: str) -> None: ...

    def load_reference(
        self, kind: ReferenceKind, source: Node, to: Target, span: Span, resolution: Resolution
    ) -> None: ...


class Uses:
    """Walks a file once and states what each declaration calls, reads, writes, types, imports and implements."""

    def __init__(self, model: Model, parsed: ParsedFile, sink: _ReferenceSink, in_region: bool = False):
        self.model = model
        self.parsed = parsed
        self.decls = parsed.decls
        self.sink = sink
        self.in_region = in_region
        self.lines: Lines = parsed.lines
        self.resolver: Resolver = resolver_of(model, parsed)
        self.module: Node = {"module": self.decls.module}
        self.scopes: dict[int, Scope] = {}
        self.unresolved_imports = 0
        self.guessed = False
        # When the code being read runs: as the module loads at its top level, in a class body and in the
        # decorators, bases and default arguments of a definition; only when called inside a function body.
        self.when: When = "load"
        # The arguments of the call whose callee is being stated.
        self.arguments: list[Argument] = []
        # That call, and whether the callee's receiver is given by what it is called on.
        self.current: ast.Call | None = None
        self.receiver_given = False
        # The arguments of the calls that call the one being read: `f(a)(b)` names `f`, and `b` is among its arguments.
        self.joined: list[Argument] = []
        # Annotations are not evaluated as the module loads when `from __future__ import annotations` is on.
        self.deferred_annotations = _defers_annotations(parsed.tree)
        self._handlers: tuple[tuple[type | tuple[type, ...], Callable[[Any, Scope, Node], None]], ...] = (
            (FUNCTION_NODES, self._function),
            (ast.ClassDef, self._klass),
            ((ast.Assign, ast.AnnAssign), self._assignment),
            (ast.Lambda, self._lambda_),
            (COMPREHENSIONS, self._comprehension),
            (ast.Call, self._call),
        )

    def run(self) -> None:
        """Walks the whole module once and reports every reference to the sink."""
        tree = self.parsed.tree
        scope = self.parsed.scopes().module(tree)
        body = self.decls.module_body
        owner: Node = {"symbol": body.id} if body is not None else self.module
        self._exports(tree)
        for stmt in tree.body:
            self._visit(stmt, scope, owner)

    # statements

    def _visit(self, node: ast.AST, scope: Scope, owner: Node) -> None:
        for kinds, handler in self._handlers:
            if isinstance(node, kinds):
                handler(node, scope, owner)
                return
        if isinstance(node, ast.Import):
            self._import_statement(node)
        elif isinstance(node, ast.ImportFrom):
            self._import_from(node)
        elif isinstance(node, ast.Attribute):
            self._attribute(node, scope, owner, call=False)
        elif isinstance(node, ast.Name):
            if isinstance(node.ctx, ast.Load):
                self._use_name(node, scope, owner, call=False)
            else:
                self._write_name(node, scope, owner)
        else:
            self._children(node, scope, owner)

    @contextlib.contextmanager
    def _running(self, when: When) -> Iterator[None]:
        saved, self.when = self.when, when
        try:
            yield
        finally:
            self.when = saved

    def _reference(
        self, kind: ReferenceKind, source: Node, to: str | Target, span: Span, resolution: Resolution
    ) -> None:
        target = to if isinstance(to, Target) else Target(to)
        if kind == "call" and self.arguments:
            target = target._replace(arguments=tuple(self.arguments))
        if self.when == "load":
            self.sink.load_reference(kind, source, target, span, resolution)
        else:
            self.sink.reference(kind, source, target, span, resolution)

    def _children(self, node: ast.AST, scope: Scope, owner: Node) -> None:
        for child in ast.iter_child_nodes(node):
            self._visit(child, scope, owner)

    def _declared(self, node: ast.AST, owner: Node) -> Node:
        decl = self.decls.of(node)
        return owner if decl is None else {"symbol": decl.id}

    def _function(self, node: ast.FunctionDef | ast.AsyncFunctionDef, scope: Scope, owner: Node) -> None:
        here = self._declared(node, owner)
        for decorator in node.decorator_list:
            self._decorator(decorator, scope, here)
        args = node.args
        for default in [*args.defaults, *(d for d in args.kw_defaults if d is not None)]:
            self._visit(default, scope, here)
        for arg in [*args.posonlyargs, *args.args, *args.kwonlyargs, args.vararg, args.kwarg]:
            if arg is not None and arg.annotation is not None:
                self._annotation(arg.annotation, scope, here)
        if node.returns is not None:
            self._annotation(node.returns, scope, here)
        inner = self.parsed.scopes().enter(node, scope)
        self.scopes[id(node)] = inner
        with self._running("call"):
            for stmt in node.body:
                self._visit(stmt, inner, here)

    def _lambda_(self, node: ast.Lambda, scope: Scope, owner: Node) -> None:
        args = node.args
        for default in [*args.defaults, *(d for d in args.kw_defaults if d is not None)]:
            self._visit(default, scope, owner)
        inner = self.parsed.scopes().enter(node, scope)
        self.scopes[id(node)] = inner
        with self._running("call"):
            self._visit(node.body, inner, owner)

    def _comprehension(self, node: ast.AST, scope: Scope, owner: Node) -> None:
        generators = node.generators  # type: ignore[attr-defined]
        self._visit(generators[0].iter, scope, owner)
        inner = self.parsed.scopes().enter(node, scope)
        for index, generator in enumerate(generators):
            if index > 0:
                self._visit(generator.iter, inner, owner)
            self._visit(generator.target, inner, owner)
            for condition in generator.ifs:
                self._visit(condition, inner, owner)
        if isinstance(node, ast.DictComp):
            self._visit(node.key, inner, owner)
            self._visit(node.value, inner, owner)
        else:
            self._visit(node.elt, inner, owner)  # type: ignore[attr-defined]

    def _klass(self, node: ast.ClassDef, scope: Scope, owner: Node) -> None:
        here = self._declared(node, owner)
        decl = self.decls.of(node)
        for decorator in node.decorator_list:
            self._decorator(decorator, scope, here)
        for base in node.bases:
            self._heritage(base, scope, here, decl)
        for keyword in node.keywords:
            self._visit(keyword.value, scope, here)
        inner = self.parsed.scopes().enter(node, scope)
        for stmt in node.body:
            self._visit(stmt, inner, here)

    def _assignment(self, node: ast.Assign | ast.AnnAssign, scope: Scope, owner: Node) -> None:
        targets = node.targets if isinstance(node, ast.Assign) else [node.target]
        here = self._declared(node, owner)
        if here is owner:
            for target in targets:
                names = bound_names(target)
                decl = self.decls.of(names[0]) if names else None
                if decl is not None:
                    here = {"symbol": decl.id}
                    break
        if isinstance(node, ast.AnnAssign):
            self._annotation(node.annotation, scope, here)
        if node.value is not None:
            self._visit(node.value, scope, here)
        for target in targets:
            self._visit_target(target, scope, here)

    def _visit_target(self, target: ast.expr, scope: Scope, owner: Node) -> None:
        """The parts of an assignment target that are uses: `a.b`, `a[i]` read `a` and `i`."""
        if isinstance(target, (ast.Tuple, ast.List)):
            for element in target.elts:
                self._visit_target(element, scope, owner)
        elif isinstance(target, ast.Attribute):
            self._attribute(target, scope, owner, call=False)
        elif isinstance(target, ast.Subscript):
            self._visit(target.value, scope, owner)
            self._visit(target.slice, scope, owner)
        elif isinstance(target, ast.Starred):
            self._visit_target(target.value, scope, owner)
        elif isinstance(target, ast.Name):
            self._write_name(target, scope, owner)

    def _decorator(self, node: ast.expr, scope: Scope, owner: Node) -> None:
        if isinstance(node, ast.Call):
            self._call(node, scope, owner)
        elif isinstance(node, ast.Attribute):
            self._attribute(node, scope, owner, call=True)
        elif isinstance(node, ast.Name):
            self._use_name(node, scope, owner, call=True)
        else:
            self._visit(node, scope, owner)

    def _heritage(self, base: ast.expr, scope: Scope, owner: Node, decl: Decl | None) -> None:
        """A base class: a reference, and an implemented contract when it is a project interface or abstract class."""
        inner = base.value if isinstance(base, ast.Subscript) else base
        value = self.resolver.expr_value(inner, scope) if isinstance(inner, (ast.Name, ast.Attribute)) else None
        if isinstance(value, DeclVal) and value.decl.kind in TYPES:
            self._walk_names(inner, scope, owner)
            if self._is_contract(value.decl):
                self.sink.implement(owner, value.decl.id)
            self._reference("type", owner, value.decl.id, self._name_span(inner), "semantic")
            if isinstance(base, ast.Subscript):
                self._visit(base.slice, scope, owner)
            return
        self._visit(base, scope, owner)

    def _is_contract(self, cls: Decl) -> bool:
        return cls.kind == "interface" or "abstract" in cls.traits

    def _walk_names(self, expr: ast.expr, scope: Scope, owner: Node) -> None:
        """The qualifier of a dotted name is a use of its first name; the last name is stated by the caller."""
        if isinstance(expr, ast.Attribute):
            self._visit(expr.value, scope, owner)

    # imports

    def _import_statement(self, node: ast.Import) -> None:
        site = span_of(node)
        for alias in node.names:
            self._import_edge(0, alias.name, site)

    def _import_from(self, node: ast.ImportFrom) -> None:
        site = span_of(node)
        loc = self._import_edge(node.level, node.module, site)
        for alias in node.names:
            if alias.name == "*" or loc is None:
                continue
            value = self.resolver.module_attribute(ModuleVal(node.module or "", loc), alias.name)
            if isinstance(value, ModuleVal) and value.loc is not None:
                self.sink.reference("import", self.module, Target(value.loc.module), site, "semantic")
            elif isinstance(value, DeclVal) and self.parsed.rel.endswith("__init__.py"):
                self.sink.reference(_use_of(value.decl), self.module, Target(value.decl.id), site, "semantic")

    def _import_edge(self, level: int, module: str | None, site: Span) -> ModuleLoc | None:
        """An `import` reference to the module an import names; the project module it resolves to, if any."""
        rel = self.parsed.rel
        if level == 0 and module is not None:
            loc = self.model.project.find(module, rel)
            if loc is not None:
                self.sink.reference("import", self.module, Target(loc.module), site, "semantic")
                return loc
            resolution: Resolution = "semantic" if module.split(".")[0] in STDLIB else "syntactic"
            self.sink.reference("import", self.module, Target(module, external=True), site, resolution)
            return None
        loc = self.model.project.find_relative(rel, level, module)
        if loc is not None:
            self.sink.reference("import", self.module, Target(loc.module), site, "semantic")
            return loc
        self.unresolved_imports += 1
        target = self.model.project.relative_path(rel, level, module)
        self.sink.reference("import", self.module, Target(target), site, "syntactic")
        return None

    def _exports(self, tree: ast.Module) -> None:
        """The names of `__all__` are uses of what they name, by the module."""
        for constant in static_all(tree) or []:
            value = self.resolver.module_value(constant.value)
            if isinstance(value, DeclVal):
                self.sink.reference(
                    _use_of(value.decl), self.module, Target(value.decl.id), span_of(constant), "semantic"
                )

    # names

    def _call(self, node: ast.Call, scope: Scope, owner: Node) -> None:
        func = node.func
        stated = [*self._arguments(node), *self.joined]
        self.joined = []
        if isinstance(func, ast.Call):
            self.joined = stated
        else:
            self.arguments, self.current = stated, node
        if isinstance(func, ast.Name):
            self._use_name(func, scope, owner, call=True)
            self._guess_member(node, func.id, scope, owner)
        elif isinstance(func, ast.Attribute):
            self._attribute(func, scope, owner, call=True)
        else:
            self._visit(func, scope, owner)
        self.arguments, self.current, self.receiver_given = [], None, False
        for argument in node.args:
            self._visit(argument, scope, owner)
        for keyword in node.keywords:
            self._visit(keyword.value, scope, owner)

    def _arguments(self, node: ast.Call) -> list[Argument]:
        """The arguments of a call: whether each is a literal, and the span of a lambda."""
        stated: list[Argument] = []
        for argument in [*node.args, *(keyword.value for keyword in node.keywords)]:
            value = argument.value if isinstance(argument, ast.Starred) else argument
            item: Argument = {}
            if _is_literal(value):
                item["constant"] = True
            if isinstance(value, ast.Lambda):
                item["function"] = span_of(value)
            stated.append(item)
        return stated

    def _guess_member(self, node: ast.Call, name: str, scope: Scope, owner: Node) -> None:
        """`getattr(x, "name")` uses a member named `name` of something unknown."""
        if name not in GUESS_CALLS or len(node.args) < 2 or self._is_bound(name, scope):
            return
        for literal in constants(node.args[1]):
            self._by_name(literal.value, span_of(literal), owner, "read", members=True)
        self._guess_prefixed(node, scope, owner)

    def _guess_prefixed(self, node: ast.Call, scope: Scope, owner: Node) -> None:
        """`getattr(self, f"_handle_{kind}")` uses the members of the receiver's class whose names start with
        the literal part; a receiver of unknown type names nothing."""
        prefix = _literal_prefix(node.args[1])
        base = self.resolver.expr_value(node.args[0], scope)
        cls = base.cls if isinstance(base, InstanceVal) else base.decl if isinstance(base, DeclVal) else None
        if not prefix or cls is None or cls.kind not in TYPES:
            return
        site = span_of(node.args[1])
        for decl in self._members_starting(cls, prefix):
            self._to_decl(decl, site, owner, "read", "syntactic")

    def _members_starting(self, cls: Decl, prefix: str) -> list[Decl]:
        """The members of a class and of the project classes it derives from whose names start with `prefix`."""
        found: list[Decl] = []
        for holder in [cls, *self.resolver.ancestors(cls)]:
            declared = self.model.decls(self.resolver.file_of(holder))
            if declared is not None:
                found += [
                    d for d in declared.list if d.owner is holder and d.name.startswith(prefix) and d.name != prefix
                ]
        return found

    def _is_bound(self, name: str, scope: Scope) -> bool:
        return self.resolver.lookup(name, scope) is not None or name in self.decls.top

    def _use_name(self, node: ast.Name, scope: Scope, owner: Node, call: bool) -> None:
        value = self.resolver.lookup(node.id, scope)
        if isinstance(value, DeclVal):
            self._to_decl(value.decl, span_of(node), owner, "call" if call else "read", "semantic")
        elif value is None and self.in_region and self._undefined(node.id, scope):
            self._by_name(node.id, span_of(node), owner, "call" if call else "read", members=False)
        elif call and not isinstance(value, InstanceVal):
            self._outside(node, scope, owner, span_of(node))

    def _write_name(self, node: ast.Name, scope: Scope, owner: Node) -> None:
        """A name that is assigned, augmented or deleted writes the declaration it resolves to; a local is no one's."""
        value = self.resolver.lookup(node.id, scope)
        if isinstance(value, DeclVal):
            self._to_decl(value.decl, span_of(node), owner, "write", "semantic")

    def _undefined(self, name: str, scope: Scope) -> bool:
        """Whether a bare name is bound by nothing in the file and is no builtin: in a fence, the prose's."""
        if hasattr(builtins, name):
            return False
        holder = answering_scope(scope, name)
        if isinstance(holder.node, INNER):
            return False
        symbol = holder.symbol(name)
        return symbol is None or not (symbol.is_local() or symbol.is_parameter() or symbol.is_imported())

    def _attribute(self, node: ast.Attribute, scope: Scope, owner: Node, call: bool) -> None:
        # A call in the receiver states its own arguments and leaves those of the call of the attribute.
        arguments, self.arguments = self.arguments, []
        current, self.current = self.current, None
        self._visit(node.value, scope, owner)
        self.arguments, self.current = arguments, current
        site = self._attr_span(node)
        how: Use = "call" if call else "read" if isinstance(node.ctx, ast.Load) else "write"
        if self._is_super(node.value, scope):
            self._super_member(node, scope, owner, call, site)
            return
        base = self.resolver.expr_value(node.value, scope)
        self.receiver_given = isinstance(base, InstanceVal)
        if isinstance(base, ModuleVal) and base.loc is None:
            if call:
                self._outside(node, scope, owner, site)
            return
        found = None if base is None else self.resolver.attribute(base, node.attr)
        if isinstance(found, DeclVal):
            self._to_decl(found.decl, site, owner, how, "semantic")
        elif isinstance(found, ModuleVal):
            return
        elif isinstance(base, ModuleVal):
            if call:
                self._reference("call", owner, node.attr, site, "unresolved")
            return
        elif self._by_name(node.attr, site, owner, how, members=True) and call:
            return
        if call and not isinstance(found, DeclVal):
            self._outside(node, scope, owner, site)

    def _outside(self, callee: ast.Name | ast.Attribute, scope: Scope, owner: Node, site: Span) -> None:
        """A call of a name no declaration of the project answers. Written through an import, it is named by the
        module as imported and the names after it (`pytest::mark::parametrize`), whatever the import binds it to;
        a builtin or a global is named as written; a method of a value is named by itself, since the value is not
        the project's. A call of a local name is a call of a value of the code, which has no name."""
        names: list[str] = []
        head: ast.expr = callee
        while isinstance(head, ast.Attribute):
            names.insert(0, head.attr)
            head = head.value
        if not isinstance(head, ast.Name):
            self._reference("call", owner, names[-1], site, "unresolved")
            return
        imported = self.resolver.imported(head.id, scope, tuple(names))
        if imported is not None:
            self._reference("call", owner, Target("::".join(imported), external=True), site, "syntactic")
            return
        holder = answering_scope(scope, head.id)
        symbol = holder.symbol(head.id)
        if isinstance(holder.node, INNER) or (
            symbol is not None and (symbol.is_local() or symbol.is_parameter() or symbol.is_free())
        ):
            if names:
                self._reference("call", owner, names[-1], site, "unresolved")
            return
        if head.id in self.decls.top or self.resolver.lookup(head.id, scope) is not None:
            if names:
                self._reference("call", owner, names[-1], site, "unresolved")
            return
        written = "::".join([head.id, *names])
        if hasattr(builtins, head.id):
            self._reference("call", owner, Target(written, external=True), site, "syntactic")
        else:
            self._reference("call", owner, written, site, "unresolved")

    def _is_super(self, expr: ast.expr, scope: Scope) -> bool:
        return (
            isinstance(expr, ast.Call)
            and isinstance(expr.func, ast.Name)
            and expr.func.id == "super"
            and self.resolver.lookup("super", scope) is None
        )

    def _super_member(self, node: ast.Attribute, scope: Scope, owner: Node, call: bool, site: Span) -> None:
        """`super().name` is the member of the nearest base class that has it."""
        cls = self._enclosing_class(scope)
        if cls is None:
            return
        for base in self.resolver.ancestors(cls):
            found = self.resolver.member(base, node.attr)
            if found is not None:
                self.receiver_given = True
                self._to_decl(found, site, owner, "call" if call else "read", "semantic")
                return

    def _enclosing_class(self, scope: Scope) -> Decl | None:
        """The project class the code of a scope belongs to."""
        current: Scope | None = scope
        while current is not None:
            parent = current.parent
            if current.kind == "function" and parent is not None and parent.kind == "class" and parent.node:
                return self.decls.of(parent.node)
            current = parent
        return None

    def _by_name(self, name: str, site: Span, owner: Node, how: Use, members: bool) -> bool:
        """A use of a name the file cannot resolve: each project declaration that bears it, when few do. Whether
        a guess stands for the call: then no `unresolved` call of the same place is added."""
        candidates = [d for d in self.model.named(name) if (d.owner is not None) == members and d.name != MODULE_BODY]
        if members:
            candidates = [d for d in candidates if d.kind != "test"]
        if not candidates or len(candidates) > MAX_CANDIDATES:
            return False
        self.guessed = True
        for decl in candidates:
            if decl.id != owner.get("symbol"):
                self._to_decl(decl, site, owner, "read" if how == "call" else how, "heuristic")
        return any(d.kind in TYPES or d.kind in CALLABLE for d in candidates)

    def _to_decl(self, decl: Decl, site: Span, owner: Node, how: Use, resolution: Resolution) -> None:
        source = owner.get("symbol")
        call = how == "call"
        if call and decl.kind in TYPES:
            constructor = self.resolver.member(decl, "__init__")
            if constructor is not None:
                self.receiver_given = True
                self._call_of(constructor, site, owner, resolution)
                return
        if call and decl.kind in CALLABLE:
            self._call_of(decl, site, owner, resolution)
            return
        if source == decl.id:
            return
        self._reference("write" if how == "write" else _use_of(decl), owner, decl.id, site, resolution)

    def _call_of(self, decl: Decl, site: Span, owner: Node, resolution: Resolution) -> None:
        """A call of a declaration; one that names resolve states the parameter each of its own arguments takes."""
        stated = self.arguments
        if resolution == "semantic" and self.current is not None:
            self.arguments = bind(stated, self.current, decl, self.receiver_given)
        self._reference("call", owner, decl.id, site, resolution)
        self.arguments = stated

    # annotations

    def _annotation(self, expr: ast.expr, scope: Scope, owner: Node) -> None:
        """A type annotation: its names are uses, evaluated as the module loads unless the file defers annotations
        or the annotation is quoted; a quoted one is read with positions mapped into the quotes."""
        if isinstance(expr, ast.Constant) and isinstance(expr.value, str):
            expr, quoted = self._quoted(expr), True
        else:
            quoted = False
        if expr is None:
            return
        if (quoted or self.deferred_annotations) and self.when == "load":
            with self._running("call"):
                self._annotation(expr, scope, owner)
            return
        if isinstance(expr, ast.Subscript):
            self._annotation(expr.value, scope, owner)
            slice_ = expr.slice
            for part in slice_.elts if isinstance(slice_, ast.Tuple) else [slice_]:
                self._annotation(part, scope, owner)
            return
        if isinstance(expr, ast.BinOp):
            self._annotation(expr.left, scope, owner)
            self._annotation(expr.right, scope, owner)
            return
        if isinstance(expr, (ast.List, ast.Tuple)):
            for element in expr.elts:
                self._annotation(element, scope, owner)
            return
        self._visit(expr, scope, owner)

    def _quoted(self, node: ast.Constant) -> ast.expr | None:
        """The expression inside a quoted annotation, positioned in the file, when it can be placed exactly."""
        if node.end_lineno != node.lineno:
            return None
        text = self.lines.line_text(node.lineno).encode("utf-8")[node.col_offset : node.end_col_offset].decode("utf-8")
        body = text.lstrip("rRuUbB")
        quote = 3 if body.startswith(('"""', "'''")) else 1
        if "\\" in body or len(body) < 2 * quote + 1:
            return None
        shift = node.col_offset + (len(text) - len(body)) + quote
        try:
            parsed = ast.parse(node.value, mode="eval").body
        except SyntaxError:
            return None
        if "\n" in node.value:
            return None
        for child in ast.walk(parsed):
            if hasattr(child, "lineno"):
                child.lineno = child.end_lineno = node.lineno
                child.col_offset += shift
                child.end_col_offset += shift
        return parsed

    # spans

    def _attr_span(self, node: ast.Attribute) -> Span:
        """The span of the identifier after the dot."""
        width = len(node.attr.encode("utf-8"))
        return span(node.end_lineno, node.end_col_offset - width, node.end_lineno, node.end_col_offset)

    def _name_span(self, expr: ast.expr) -> Span:
        return self._attr_span(expr) if isinstance(expr, ast.Attribute) else span_of(expr)
