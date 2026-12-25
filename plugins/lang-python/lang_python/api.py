"""What a file shows the others: its declarations without the bodies of its functions and methods."""

import ast
import contextlib
import copy
import hashlib

from lang_python.symbols import FUNCTION_NODES, blocks, is_docstring, walk_flat


def _bare(node: ast.AST, in_class: bool = False) -> ast.AST:
    """The node as the interface has it: the body of every function emptied, and of every method but for the
    statements that set a field (`self.name = value`), as a field a method declares is a member of its class and the
    value gives its type. A function keeps its decorators, parameters and annotations. The node is a new one, which
    shares with the tree what stays as it was."""
    if isinstance(node, FUNCTION_NODES):
        changed = {"body": _fields(node) if in_class else [ast.Pass()]}
    else:
        in_class = in_class or isinstance(node, ast.ClassDef)
        changed = {name: [_bare(child, in_class) for child in block] for name, block in blocks(node)}
        if isinstance(node, (ast.Module, ast.ClassDef)):
            changed["body"] = _undocumented(changed["body"])
        if not changed:
            return node
    bare = copy.copy(node)
    for name, value in changed.items():
        setattr(bare, name, value)
    return bare


def _fields(node: ast.FunctionDef | ast.AsyncFunctionDef) -> list[ast.stmt]:
    """The statements of a method that set an attribute of its first parameter, in order."""
    first = node.args.args[0].arg if node.args.args else None
    kept = [stmt for stmt in walk_flat(node.body) if first is not None and _sets(stmt, first)]
    return kept or [ast.Pass()]


def _undocumented(body: list[ast.stmt]) -> list[ast.stmt]:
    """The statements without the docstring that leads them: it is a fact of the fragment, not of the interface."""
    return body[1:] or [ast.Pass()] if body and is_docstring(body[0]) else body


def _sets(stmt: ast.stmt, receiver: str) -> bool:
    """Whether a statement assigns `receiver.name`."""
    targets = stmt.targets if isinstance(stmt, ast.Assign) else [stmt.target] if isinstance(stmt, ast.AnnAssign) else []
    return any(
        isinstance(target, ast.Attribute) and isinstance(target.value, ast.Name) and target.value.id == receiver
        for target in targets
    )


def digest(tree: ast.Module | None, text: str) -> str:
    """The hash of what a file shows the others: its tree without function bodies, else its text."""
    data = text
    if tree is not None:
        # A tree too deep to write out keeps the text, which every edit of the file changes.
        with contextlib.suppress(RecursionError):
            data = ast.dump(_bare(tree), include_attributes=False)
    return hashlib.sha256(data.encode("utf-8", "surrogatepass")).hexdigest()
