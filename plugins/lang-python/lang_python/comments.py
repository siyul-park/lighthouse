"""The tokens of a file: its comments and how many significant tokens a range holds."""

import bisect
import io
import tokenize

from lang_python.extent import Lines, span
from lang_python.sdk.wire import Span

SKIPPED = {
    tokenize.COMMENT,
    tokenize.NL,
    tokenize.NEWLINE,
    tokenize.INDENT,
    tokenize.DEDENT,
    tokenize.ENDMARKER,
    tokenize.ENCODING,
}
STRING_STARTS = {getattr(tokenize, name) for name in ("FSTRING_START", "TSTRING_START") if hasattr(tokenize, name)}
STRING_ENDS = {getattr(tokenize, name) for name in ("FSTRING_END", "TSTRING_END") if hasattr(tokenize, name)}


class Tokens:
    """The comments and the significant tokens of a source text, read once."""

    def __init__(self, text: str, lines: Lines):
        self.lines = lines
        self.comments: list[Span] = []
        self.starts: list[tuple[int, int]] = []
        depth = 0
        try:
            for token in tokenize.generate_tokens(io.StringIO(text).readline):
                if token.type == tokenize.COMMENT:
                    self.comments.append(self._comment(token))
                elif token.type in STRING_STARTS:
                    if depth == 0:
                        self.starts.append(self._start(token))
                    depth += 1
                elif token.type in STRING_ENDS:
                    depth = max(0, depth - 1)
                elif token.type not in SKIPPED and depth == 0:
                    self.starts.append(self._start(token))
        except (tokenize.TokenError, SyntaxError):
            pass

    def _start(self, token: tokenize.TokenInfo) -> tuple[int, int]:
        return token.start[0], self.lines.byte_col(*token.start)

    def _comment(self, token: tokenize.TokenInfo) -> Span:
        line, col = token.start
        return span(line, self.lines.byte_col(line, col), line, self.lines.byte_col(line, token.end[1]))

    def count(self, start: tuple[int, int], end: tuple[int, int]) -> int:
        """The significant tokens that start in [start, end): comments and layout excluded, a string with
        replacement fields one token."""
        return bisect.bisect_left(self.starts, end) - bisect.bisect_left(self.starts, start)
