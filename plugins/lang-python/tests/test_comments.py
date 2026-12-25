import unittest

from lang_python.comments import comments_of
from lang_python.extent import Lines

SOURCE = "# first\n# second\ndef f():  # trailing\n    x = 1  # inner\n    return f'{x}' + 'a'\n\n# apart\n\ng = 2\n"


class CommentsTests(unittest.TestCase):
    def test_comments_are_each_their_own_in_source_order(self):
        found = [(c["start"]["line"], c["start"]["col"], c["end"]["col"]) for c in comments_of(SOURCE, Lines(SOURCE))]
        self.assertEqual(found, [(1, 1, 8), (2, 1, 9), (3, 11, 21), (4, 12, 19), (7, 1, 8)])

    def test_comment_columns_are_utf8_bytes(self):
        source = "é = 1  # é\n"
        found = comments_of(source, Lines(source))
        self.assertEqual(found, [{"start": {"line": 1, "col": 9}, "end": {"line": 1, "col": 13}}])


if __name__ == "__main__":
    unittest.main()
