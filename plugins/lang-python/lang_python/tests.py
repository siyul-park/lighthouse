"""What the body of a def states."""

import ast

from lang_python.symbols import is_docstring


def body_statements(node: ast.AST) -> list[ast.stmt]:
    """The statements of a def's body without its docstring."""
    body = node.body  # type: ignore[attr-defined]
    return body[1:] if body and is_docstring(body[0]) else body
