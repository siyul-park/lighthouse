"""Which files are tests, and what the body of a def states."""

import ast

from lang_python.symbols import is_docstring


def is_test_file(rel: str) -> bool:
    """Whether a project-relative file is a test file by the conventions the manifest declares."""
    parts = rel.split("/")
    name = parts[-1]
    stem = name.rsplit(".", 1)[0]
    if stem == "conftest" or stem.startswith("test_") or stem.endswith("_test"):
        return True
    return "tests" in parts[:-1] or "test" in parts[:-1]


def body_statements(node: ast.AST) -> list[ast.stmt]:
    """The statements of a def's body without its docstring."""
    body = node.body  # type: ignore[attr-defined]
    return body[1:] if body and is_docstring(body[0]) else body
