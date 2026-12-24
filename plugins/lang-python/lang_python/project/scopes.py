"""Scopes: what `symtable` says of where each name of a file is bound."""

import ast
import symtable
from collections import defaultdict, deque
from dataclasses import dataclass, field

COMPREHENSIONS = (ast.ListComp, ast.SetComp, ast.DictComp, ast.GeneratorExp)
# The scopes whose names are read from the syntax: `symtable` has no table for an inlined comprehension
# (3.12 on) and names the tables of the others by version.
INNER = (ast.Lambda, *COMPREHENSIONS)


def _table_names() -> dict[type, str]:
    """What this Python names the table of each inner scope; a kind it inlines has none."""
    probes = ("lambda: 0", "[0 for _ in ()]", "{0 for _ in ()}", "{0: 0 for _ in ()}", "(0 for _ in ())")
    return {
        kind: table.get_name()
        for kind, probe in zip(INNER, probes, strict=True)
        for table in symtable.symtable(probe, "<probe>", "exec").get_children()
    }


INNER_TABLES = _table_names()


@dataclass(eq=False)
class Scope:
    """One scope of a file: a module, a class, a function, a lambda or a comprehension."""

    kind: str
    """`module`, `class` or `function` (lambdas and comprehensions are functions)."""
    table: symtable.SymbolTable | None
    parent: "Scope | None"
    node: ast.AST | None = None
    cache: dict = field(default_factory=dict)

    def binds(self, name: str) -> bool:
        """Whether a parameter or a walrus of a lambda, or a target of a comprehension, binds the name.

        A walrus in a comprehension binds in the lambda around it, a target does not."""
        node = self.node
        if isinstance(node, ast.Lambda):
            args = node.args
            every = [*args.posonlyargs, *args.args, *args.kwonlyargs, args.vararg, args.kwarg]
            return name in {a.arg for a in every if a is not None} or name in _walruses(node.body)
        return any(_stores(generator.target, name) for generator in getattr(node, "generators", ()))

    def symbol(self, name: str) -> symtable.Symbol | None:
        """The `symtable` symbol of a name in this scope; None when the scope has no table or the name is unknown."""
        if self.table is None:
            return None
        try:
            return self.table.lookup(name)
        except KeyError:
            return None


class ScopeTree:
    """The tables of a file, handed out to the scopes of its AST in source order."""

    def __init__(self, text: str, rel: str):
        self.queues: dict[tuple[str, int], deque[symtable.SymbolTable]] = defaultdict(deque)
        self.root: symtable.SymbolTable | None
        try:
            self.root = symtable.symtable(text, rel, "exec")
        except (SyntaxError, ValueError):
            self.root = None
        else:
            self._collect(self.root)

    def _collect(self, table: symtable.SymbolTable) -> None:
        for child in table.get_children():
            if child.get_type() in ("function", "class"):
                self.queues[(child.get_name(), child.get_lineno())].append(child)
            self._collect(child)

    def module(self, node: ast.Module) -> Scope:
        """The module scope of the tree."""
        return Scope("module", self.root, None, node)

    def enter(self, node: ast.AST, parent: Scope) -> Scope:
        """The scope a def, class, lambda or comprehension opens inside a scope."""
        if isinstance(node, INNER):
            # The table is not read, but it is taken: a function of the same name and line
            # takes the one after it.
            self._take(INNER_TABLES.get(type(node)), node.lineno)
            return Scope("function", None, parent, node)
        kind = "class" if isinstance(node, ast.ClassDef) else "function"
        return Scope(kind, self._take(node.name, node.lineno), parent, node)  # type: ignore[attr-defined]

    def _take(self, name: str | None, line: int) -> symtable.SymbolTable | None:
        queue = self.queues.get((name, line)) if name is not None else None
        return queue.popleft() if queue else None


def _stores(node: ast.AST, name: str) -> bool:
    return any(isinstance(n, ast.Name) and isinstance(n.ctx, ast.Store) and n.id == name for n in ast.walk(node))


def _walruses(body: ast.expr) -> set[str]:
    """The names `:=` binds in a lambda with this body: not those of a lambda within it."""
    found: set[str] = set()
    pending: list[ast.AST] = [body]
    while pending:
        node = pending.pop()
        if isinstance(node, ast.NamedExpr):
            found.add(node.target.id)
        if isinstance(node, ast.Lambda):
            pending.extend(d for d in [*node.args.defaults, *node.args.kw_defaults] if d is not None)
        else:
            pending.extend(ast.iter_child_nodes(node))
    return found


def answering_scope(scope: Scope, name: str) -> Scope:
    """The scope that answers for a name used in a scope: a lambda or a comprehension only for a name it binds,
    every other name is that of the scope around it, past a class, as Python's closures have it."""
    while isinstance(scope.node, INNER) and not scope.binds(name) and scope.parent is not None:
        scope = scope.parent
        while scope.kind == "class" and scope.parent is not None:
            scope = scope.parent
    return scope


def binding_scope(scope: Scope, name: str) -> Scope | None:
    """The scope that binds a name used in a scope: None for a module-level or builtin name.

    Class scopes are skipped by the scopes nested in them, as Python does."""
    scope = answering_scope(scope, name)
    if isinstance(scope.node, INNER):
        return scope
    symbol = scope.symbol(name)
    if symbol is None or symbol.is_declared_global() or scope.kind == "module" or symbol.is_global():
        return None
    if symbol.is_local():
        return scope
    return _enclosing_binder(scope, name)


def _enclosing_binder(scope: Scope, name: str) -> Scope | None:
    """The nearest enclosing function scope that binds a free name."""
    outer = scope.parent
    while outer is not None:
        if outer.kind == "function":
            found = outer.symbol(name)
            if found is not None and found.is_local() and not found.is_declared_global():
                return outer
        outer = outer.parent
    return None
