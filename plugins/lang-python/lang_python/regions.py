"""The Python fences of host files: each is a module of its own, analysed beside its host and mapped back."""

import posixpath
from dataclasses import dataclass
from typing import Any

from lang_python.project import SNIPPETS_DIR
from lang_python.sdk.server import hold
from lang_python.sdk.wire import (
    Argument,
    Comment,
    EmbeddedFile,
    EmbeddedRegion,
    Fragment,
    Holder,
    Node,
    Position,
    Reference,
    Span,
    Symbol,
)

UNMAPPED = (-1, -1)


@dataclass
class _RegionText:
    """The text a fence is analysed as, with the host bytes each of its bytes came from."""

    text: str
    host: list[tuple[int, int]]
    """For each UTF-8 byte of `text`, the host byte range it stands for, or UNMAPPED."""


@dataclass
class Snippet:
    """One fence as a unit of its own: a file beside its host that uses the project from outside."""

    host: EmbeddedFile
    source: EmbeddedRegion
    rel: str
    text: _RegionText


def plan_snippets(hosts: list[EmbeddedFile]) -> list[Snippet]:
    """The units of the fences of the host files of a request, in the order of the fences."""
    snippets: list[Snippet] = []
    for host in hosts:
        sources = sorted(host["regions"], key=lambda s: s["source_range"][0])
        for index, source in enumerate(sources):
            directory = posixpath.dirname(host["path"])
            name = "%s.%d" % (posixpath.basename(host["path"]), index + 1)
            rel = posixpath.join(directory, SNIPPETS_DIR, name, "snippet.py")
            snippets.append(Snippet(host, source, rel, _region_text(source)))
    return snippets


def _region_text(source: EmbeddedRegion) -> _RegionText:
    """The fence as it is written, each byte at its place in the host."""
    text = source["text"]
    size = len(text.encode("utf-8"))
    start, end = source["source_range"]
    host: list[tuple[int, int]] = [(start, end)] * size
    segments = source.get("text_map")
    if not segments and end - start == size:
        host = [(start + i, start + i + 1) for i in range(size)]
    for segment in segments or []:
        text_from, text_to = segment["text_range"]
        host_from, host_to = segment["source_range"]
        linear = text_to - text_from == host_to - host_from
        for i in range(text_from, min(text_to, size)):
            host[i] = (host_from + i - text_from, host_from + i - text_from + 1) if linear else (host_from, host_to)
    return _RegionText(text, host)


def _line_starts(data: bytes) -> list[int]:
    return [0] + [i + 1 for i, byte in enumerate(data) if byte == 10]


def _position_at(starts: list[int], offset: int) -> Position:
    low, high = 0, len(starts) - 1
    while low < high:
        mid = (low + high + 1) >> 1
        if starts[mid] <= offset:
            low = mid
        else:
            high = mid - 1
    return {"line": low + 1, "col": offset - starts[low] + 1}


def host_line(snippet: Snippet) -> int:
    """The line of the host file a fence starts on."""
    upto = snippet.host["text"].encode("utf-8")[: snippet.source["source_range"][0]]
    return upto.count(b"\n") + 1


class Remap:
    """Puts the spans of the fragment of a fence's file where the host file shows them."""

    def __init__(self, snippet: Snippet, module: str):
        self.snippet = snippet
        self.module = module
        self.lines = _line_starts(snippet.text.text.encode("utf-8"))
        self.host_lines = _line_starts(snippet.host["text"].encode("utf-8"))
        self.lost = 0
        """How many references of the last fragment stood where the host shows nothing, and were left out."""

    def fragment(self, source: Fragment) -> Fragment:
        """The fragment as the host shows it, with the host path as its own."""
        dropped: set[str] = set()
        symbols: list[Symbol] = []
        for symbol in source.get("symbols", []):
            where = self._span(symbol["span"])
            if where is None:
                dropped.add(symbol["id"])
                continue
            mapped: Symbol = {**symbol, "span": where, "file": self.snippet.host["path"]}
            if "extent" in symbol:
                extent = self._span(symbol["extent"])
                if extent is None:
                    del mapped["extent"]
                else:
                    mapped["extent"] = extent
            if "body" in symbol:
                self._body(symbol, mapped)
            symbols.append(mapped)
        for symbol in symbols:
            if symbol.get("owner") in dropped:
                del symbol["owner"]
        return {
            "file": {"path": self.snippet.host["path"]},
            "modules": source.get("modules", []),
            "symbols": symbols,
            "references": self._references(source.get("references", []), dropped),
            "functions": [f for f in source.get("functions", []) if f["symbol"] not in dropped],
            "comments": self._comments(source.get("comments", []), dropped),
        }

    def _body(self, symbol: Symbol, mapped: Symbol) -> None:
        """The body at its place in the host; left out where the host does not show it whole."""
        mapped.pop("body", None)
        mapped.pop("body_end", None)
        body = self._span({"start": symbol["body"], "end": symbol.get("body_end", symbol["span"]["end"])})
        if body is not None:
            mapped["body"] = body["start"]
            if body["end"] != mapped["span"]["end"]:
                mapped["body_end"] = body["end"]

    def _references(self, holders: list[Holder], dropped: set[str]) -> list[Holder]:
        """The references that stand where the host shows something; an import the fence lacks stands at its start."""
        shown: list[Holder] = []
        self.lost = 0
        for holder in holders:
            source: Node = {"module": self.module} if holder["from"].get("symbol") in dropped else holder["from"]
            for reference in holder["references"]:
                if reference["to"] in dropped:
                    continue
                span = self._span(reference["span"])
                if span is None and reference["kind"] == "import":
                    span = self._start()
                arguments = self._arguments(reference.get("arguments", []))
                if span is None or arguments is None:
                    self.lost += 1
                    continue
                mapped: Reference = {**reference, "span": span}
                if "arguments" in reference:
                    mapped["arguments"] = arguments
                hold(shown, source, mapped)
        return shown

    def _arguments(self, arguments: list[Argument]) -> list[Argument] | None:
        """The arguments of a call, each lambda at its place in the host; None where the host shows nothing of one."""
        shown: list[Argument] = []
        for argument in arguments:
            if "function" in argument:
                span = self._span(argument["function"])
                if span is None:
                    return None
                argument = {**argument, "function": span}
            shown.append(argument)
        return shown

    def _start(self) -> Span | None:
        """The empty span at the first byte of the fence that the host shows."""
        for first, _ in self.snippet.text.host:
            if first != -1:
                at = _position_at(self.host_lines, first)
                return {"start": at, "end": at}
        return None

    def _comments(self, comments: list[Comment], dropped: set[str]) -> list[Comment]:
        shown: list[Comment] = []
        for comment in comments:
            where = self._span(comment["span"])
            if where is None:
                continue
            mapped: Comment = {**comment, "span": where}
            if mapped.get("attached_to") in dropped:
                del mapped["attached_to"]
            shown.append(mapped)
        return shown

    def _span(self, span: Span) -> Span | None:
        """The host span of a span of the fence's file; None where the host shows nothing of it."""
        start = self._offset(span["start"])
        end = self._offset(span["end"])
        if start is None or end is None:
            return None
        at = self._host_range(start, end)
        if at is None:
            return None
        return {
            "start": _position_at(self.host_lines, at[0]),
            "end": _position_at(self.host_lines, at[1]),
        }

    def _offset(self, position: Any) -> int | None:
        line = position["line"] - 1
        if line < 0 or line >= len(self.lines) or position["col"] < 1:
            return None
        return self.lines[line] + position["col"] - 1

    def _host_range(self, start: int, end: int) -> tuple[int, int] | None:
        """The host bytes of the bytes start..end: from where the first starts to where the last the host shows ends."""
        host = self.snippet.text.host
        if start >= len(host) or host[start] == UNMAPPED:
            return None
        first = host[start]
        for at in range(min(max(end, start + 1), len(host)) - 1, start - 1, -1):
            if host[at] != UNMAPPED:
                return first[0], max(host[at][1], first[0])
        return None
