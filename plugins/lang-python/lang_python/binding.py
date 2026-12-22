"""The parameter of a declaration that each argument of a call of it is bound to."""

import ast

from lang_python.sdk.wire import Argument
from lang_python.symbols import Decl

SAME_SIGNATURE = frozenset(("staticmethod", "classmethod", "abstractmethod", "override", "final", "cache", "lru_cache"))
"""The decorators that leave the parameters of a function as its `def` writes them; any other may not."""


def bind(stated: list[Argument], call: ast.Call, decl: Decl, given: bool) -> list[Argument]:
    """The `stated` arguments of `call`, positional then keyword, each with the parameter of `decl` it is bound to.
    One bound to none or to several (a splat that no `*args` takes, `**kwargs`) states none, and so do all when
    `decl` does not state its signature: several definitions, a decorator that may change it. `given` says the
    receiver of a method is given by what it is called on. Arguments beyond those of `call` are left as they are."""
    function = decl.body
    if function is None or len(decl.nodes) > 1:
        return stated
    decorators = {_last_name(d) for d in getattr(function, "decorator_list", [])}
    if not decorators <= SAME_SIGNATURE:
        return stated
    receiver = decl.kind == "method" and "staticmethod" not in decorators and (given or "classmethod" in decorators)
    names = [*_positional(call.args, function.args, int(receiver)), *_keywords(call.keywords, function.args)]
    named = [{**argument, "parameter": name} if name else argument for argument, name in zip(stated, names)]
    return [*named, *stated[len(named) :]]


def _positional(arguments: list[ast.expr], signature: ast.arguments, skipped: int) -> list[str | None]:
    declared = [a.arg for a in [*signature.posonlyargs, *signature.args]][skipped:]
    rest = signature.vararg.arg if signature.vararg else None
    splat = next((at for at, a in enumerate(arguments) if isinstance(a, ast.Starred)), len(arguments))
    # From a splat on, where an argument lands is not known, unless `*args` takes all of them.
    known = len(arguments) if rest is not None and splat >= len(declared) else splat
    return [(declared[at] if at < len(declared) else rest) if at < known else None for at in range(len(arguments))]


def _keywords(keywords: list[ast.keyword], signature: ast.arguments) -> list[str | None]:
    by_name = {a.arg for a in [*signature.args, *signature.kwonlyargs]}
    others = signature.kwarg.arg if signature.kwarg else None
    return [None if k.arg is None else k.arg if k.arg in by_name else others for k in keywords]


def _last_name(decorator: ast.expr) -> str:
    node = decorator.func if isinstance(decorator, ast.Call) else decorator
    return node.attr if isinstance(node, ast.Attribute) else getattr(node, "id", "")
