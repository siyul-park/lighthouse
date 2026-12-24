import unittest

from lang_python.comments import Tokens
from lang_python.extent import Lines

SOURCE = "# first\n# second\ndef f():  # trailing\n    x = 1  # inner\n    return f'{x}' + 'a'\n\n# apart\n\ng = 2\n"


def tokens(text: str = SOURCE) -> Tokens:
    return Tokens(text, Lines(text))


class TokensTests(unittest.TestCase):
    def test_tokens_count(self):
        found = tokens()
        # `def f():` is five tokens; the comment after it is not one.
        self.assertEqual(found.count((3, 0), (4, 0)), 5)
        # A string with replacement fields is one token.
        self.assertEqual(found.count((5, 0), (6, 0)), 4)
        self.assertEqual(found.count((1, 0), (3, 0)), 0)

    def test_tokens_comments_are_each_their_own_in_source_order(self):
        found = [(c["start"]["line"], c["start"]["col"], c["end"]["col"]) for c in tokens().comments]
        self.assertEqual(found, [(1, 1, 8), (2, 1, 9), (3, 11, 21), (4, 12, 19), (7, 1, 8)])

    def test_tokens_columns_are_utf8_bytes(self):
        found = tokens("é = 1  # é\n")
        self.assertEqual(found.comments, [{"start": {"line": 1, "col": 9}, "end": {"line": 1, "col": 13}}])


if __name__ == "__main__":
    unittest.main()
