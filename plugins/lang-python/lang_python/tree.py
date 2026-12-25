"""The syntax tree of a file in the envelope every code host gives: the nodes `ast.iter_child_nodes` walks."""

import ast
import codecs
import re
from collections.abc import Iterator
from typing import Any

from lang_python.sdk.wire import Fragment, Mapping, Source

BOM = codecs.BOM_UTF8
# Nodes that only name an operator or how a name is used, which the envelope leaves out.
OPERATORS = (ast.expr_context, ast.boolop, ast.operator, ast.unaryop, ast.cmpop)
# Strings that no source fixes a value of; 3.14 adds the template ones.
INTERPOLATED = (ast.JoinedStr, getattr(ast, "TemplateStr", ast.JoinedStr))
# A string token with its prefix, quote and content, or a comment between two of them.
TOKEN = re.compile(r"""#[^\r\n]*|([A-Za-z]{0,2})(\"\"\"|'''|"|')((?:\\\r\n|\\.|(?!\2)[^\\])*)\2""", re.S)
# What a content is written with, one character of the value at most: an escape, a line end or a character.
ESCAPE = r"\\(?:\r\n|N\{[^}]*\}|x[0-9a-fA-F]{2}|u[0-9a-fA-F]{4}|U[0-9a-fA-F]{8}|[0-7]{1,3}|.)"
COOKED = re.compile(ESCAPE + r"|\r\n?|.", re.S)
RAW = re.compile(r"\r\n?|.", re.S)


def tree_of(rel: str, host: bytes, parsed: ast.Module, fragment: Fragment) -> Source:
    """The tree of the module `parsed` from `host`, whose calls name what the references of `fragment` call.

    Raises ValueError when the host is not UTF-8 or does not hold a string where the parser says.
    """
    host.decode("utf-8")
    calls = {
        (reference["span"]["start"]["line"], reference["span"]["start"]["col"]): reference["to"]
        for holder in fragment.get("references", [])
        for reference in holder["references"]
        if reference["kind"] == "call"
    }
    walk = _Walk(host, calls)
    return {"path": rel, "ast": walk.node(parsed, "", False), "mapping": walk.mapping}


class _Walk:
    """One file being walked."""

    def __init__(self, host: bytes, calls: dict[tuple[int, int], str]):
        self.host = host
        self.calls = calls
        self.mapping: dict[str, Mapping] = {}
        # Where each line starts; a byte order mark is no column of the first one.
        self.lines = [len(BOM) if host.startswith(BOM) else 0]
        end = 0
        for line in host.splitlines(keepends=True):
            end += len(line)
            self.lines.append(end)

    def node(self, node: ast.AST, pointer: str, part: bool) -> dict[str, Any]:
        """The envelope of a node; `part` marks a constant piece of an interpolated string."""
        made: dict[str, Any] = {"kind": type(node).__name__}
        for field in ("id", "attr", "name", "arg"):
            if isinstance(value := getattr(node, field, None), str):
                made["name"] = value
        if not part:
            self._string(node, pointer, made)
        arguments: list[ast.AST] = []
        if isinstance(node, ast.Call):
            to = self.calls.get(self._named(node.func))
            if to is not None:
                made["to"] = to
            arguments = sorted([*node.args, *node.keywords], key=_start)
        passed = {id(argument) for argument in arguments}
        children = [
            child
            for child in ast.iter_child_nodes(node)
            if not isinstance(child, OPERATORS) and id(child) not in passed
        ]
        spec = getattr(node, "format_spec", None)
        for slot, nodes in ("arguments", arguments), ("children", sorted(children, key=_start)):
            if nodes:
                made[slot] = [
                    self.node(child, f"{pointer}/{slot}/{at}", isinstance(node, INTERPOLATED) or child is spec)
                    for at, child in enumerate(nodes)
                ]
        return made

    def _named(self, callee: ast.expr) -> tuple[int, int]:
        """Where the name of a callee starts, as the span of a reference to it does."""
        if isinstance(callee, ast.Attribute):
            return callee.end_lineno or 0, (callee.end_col_offset or 0) - len(callee.attr.encode("utf-8")) + 1
        return callee.lineno, callee.col_offset + 1

    def _range(self, node: ast.expr) -> list[int]:
        return [
            self.lines[node.lineno - 1] + node.col_offset,
            self.lines[(node.end_lineno or node.lineno) - 1] + (node.end_col_offset or 0),
        ]

    def _string(self, node: ast.AST, pointer: str, made: dict[str, Any]) -> None:
        """Places a string: with its value as text when the source fixes one that is text."""
        if not _strings(node):
            return
        assert isinstance(node, ast.expr)
        entry: Mapping = {"range": self._range(node)}
        self.mapping[pointer] = entry
        if not isinstance(node, ast.Constant):
            return
        value: str | bytes = node.value
        try:
            text = value.decode("utf-8") if isinstance(value, bytes) else value
            encoded = text.encode("utf-8")
        except UnicodeError:
            return
        made["text"] = text
        entry["textPointer"] = f"{pointer}/text"
        self.mapping[f"{pointer}/text"] = self._text(node, encoded)

    def _text(self, node: ast.Constant, value: bytes) -> Mapping:
        """Where the content of a string lies and, where the host writes it otherwise, what stands for what."""
        start, end = self._range(node)
        segments: list[list[int]] = []
        read = bytearray()
        content: list[int] = []
        for raw, at, stop in _pieces(self.host[start:end].decode("utf-8"), start, isinstance(node.value, bytes)):
            content = [content[0] if content else at, stop]
            if not raw:
                continue
            verbatim = self.host[at:stop] == raw
            last = segments[-1] if segments else None
            # A byte that goes on with a character joins the escape that began it.
            if last and (0x80 <= raw[0] < 0xC0 or (verbatim and last[4] and last[3] == at)):
                last[1], last[3] = last[1] + len(raw), stop
            else:
                segments.append([len(read), len(read) + len(raw), at, stop, verbatim])
            read += raw
        if bytes(read) != value:
            raise ValueError("the string at line %d is not in the text" % node.lineno)
        if not value:
            return {"range": [content[0], content[0]]}
        entry: Mapping = {"range": content}
        if self.host[content[0] : content[1]] != value:
            entry["textMap"] = [{"textRange": s[0:2], "sourceRange": s[2:4]} for s in segments]
        return entry


def _strings(node: ast.AST) -> bool:
    """Whether a node is a string, or an addition that joins one."""
    if isinstance(node, ast.BinOp):
        return isinstance(node.op, ast.Add) and (_strings(node.left) or _strings(node.right))
    if isinstance(node, ast.Constant):
        return isinstance(node.value, (str, bytes))
    return isinstance(node, INTERPOLATED)


def _start(node: ast.AST) -> tuple[int, int]:
    """Where a node starts; one the parser gives no place starts with what it holds."""
    if hasattr(node, "lineno"):
        return node.lineno, node.col_offset  # type: ignore[attr-defined]
    return min((_start(child) for child in ast.iter_child_nodes(node)), default=(0, 0))


def _pieces(written: str, at: int, binary: bool) -> Iterator[tuple[bytes, int, int]]:
    """What each part of the string tokens in `written`, which starts at byte `at`, stands for, and where."""
    offset, done = at, 0
    for token in TOKEN.finditer(written):
        if token[2] is None:
            continue
        offset += len(written[done : token.start(3)].encode("utf-8"))
        done = token.end(3)
        raw = "r" in token[1].lower()
        # The content of a token starts and ends somewhere, also when it is empty.
        yield b"", offset, offset
        for unit in (RAW if raw else COOKED).findall(token[3]):
            width = len(unit.encode("utf-8"))
            yield _value(unit, raw).encode("latin-1" if binary else "utf-8", "surrogatepass"), offset, offset + width
            offset += width
        yield b"", offset, offset


def _value(unit: str, raw: bool) -> str:
    """What a part of a content stands for: a line end is `\\n`, and an escape Python does not know keeps its `\\`."""
    if unit[0] == "\r":
        return "\n"
    if raw or len(unit) == 1:
        return unit
    if unit[1] in "\r\n":
        return ""
    return codecs.decode(unit, "unicode_escape") if unit[1] in "\\'\"abfnrtv01234567xNuU" else unit
