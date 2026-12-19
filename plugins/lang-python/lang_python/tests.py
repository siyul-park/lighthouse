"""Tests: what checks on behalf of tests, and hand-written checks."""

import ast
import re

from lang_python.symbols import FUNCTION_NODES, MODULE_BODY, Decl, dotted, is_docstring

ASSERTING = ("assert", "raises", "warns", "fail", "approx_raises")
FAILURES = re.compile(r"AssertionError|Failed|failureException|\w+Failure")
"""The exceptions a test raises to fail: `AssertionError`, pytest's `Failed`, unittest's `failureException` and
the `...Failure` classes projects define for it."""


def is_test_file(rel: str) -> bool:
    """Whether a project-relative file is a test file by the conventions the manifest declares."""
    parts = rel.split("/")
    name = parts[-1]
    stem = name.rsplit(".", 1)[0]
    if stem == "conftest" or stem.startswith("test_") or stem.endswith("_test"):
        return True
    return "tests" in parts[:-1] or "test" in parts[:-1]


def _calls_assertion(node: ast.AST | None) -> bool:
    """Whether a function asserts, or calls an `assert*`, `raises` or `fail` function: it checks on behalf of tests."""
    if not isinstance(node, FUNCTION_NODES):
        return False
    for child in ast.walk(node):
        if isinstance(child, ast.Assert):
            return True
        if isinstance(child, ast.Call):
            name = (dotted(child.func) or "").rsplit(".", 1)[-1]
            if any(name.startswith(prefix) for prefix in ASSERTING):
                return True
    return False


def _comparing(expr: ast.expr) -> bool:
    """A comparison, a negation, or a boolean combination of them."""
    if isinstance(expr, ast.UnaryOp):
        return isinstance(expr.op, ast.Not)
    if isinstance(expr, ast.BoolOp):
        return all(_comparing(v) for v in expr.values)
    return isinstance(expr, ast.Compare)


def _fails_only(body: list[ast.stmt]) -> bool:
    """A body of one statement that fails the test: raising an exception that means a failed check, or a call of
    `fail`. Any other exception is a simulated failure of what the test drives, not a check."""
    if len(body) != 1:
        return False
    stmt = body[0]
    if isinstance(stmt, ast.Raise):
        raised = stmt.exc.func if isinstance(stmt.exc, ast.Call) else stmt.exc
        return raised is not None and FAILURES.fullmatch((dotted(raised) or "").rsplit(".", 1)[-1]) is not None
    if isinstance(stmt, ast.Expr) and isinstance(stmt.value, ast.Call):
        return (dotted(stmt.value.func) or "").rsplit(".", 1)[-1] == "fail"
    return False


def manual_assertions(node: ast.AST) -> int:
    """The checks written out by hand: an `if` with no `else` that compares or negates and only fails the test."""
    count = 0
    for child in ast.walk(node):
        if isinstance(child, ast.If) and not child.orelse and _comparing(child.test) and _fails_only(child.body):
            count += 1
    return count


def body_statements(node: ast.AST) -> list[ast.stmt]:
    """The statements of a def's body without its docstring."""
    body = node.body  # type: ignore[attr-defined]
    return body[1:] if body and is_docstring(body[0]) else body


def role_of(decl: Decl, test: bool) -> str | None:
    """The role of a declaration of a test file: fixtures are data, helpers check on behalf of tests."""
    if not test or decl.owner is not None or decl.name == MODULE_BODY:
        return None
    if decl.kind == "function":
        return "test-helper" if _calls_assertion(decl.body) else "fixture"
    if decl.kind in ("type", "interface") and decl.traits & {"testcase", "test-class"}:
        return None
    return "fixture" if decl.kind in ("type", "interface", "const", "var") else None
