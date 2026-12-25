"""The comments of a file."""

import io
import tokenize

from lang_python.extent import Lines, span
from lang_python.sdk.wire import Span


def comments_of(text: str, lines: Lines) -> list[Span]:
    """The comments of a source text in source order, up to where it stops tokenizing."""
    found: list[Span] = []
    try:
        for token in tokenize.generate_tokens(io.StringIO(text).readline):
            if token.type == tokenize.COMMENT:
                line, col = token.start
                found.append(span(line, lines.byte_col(line, col), line, lines.byte_col(line, token.end[1])))
    except (tokenize.TokenError, SyntaxError):
        pass
    return found
