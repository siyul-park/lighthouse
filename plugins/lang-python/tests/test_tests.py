import ast
import unittest

from lang_python.tests import body_statements, is_test_file


class TestFileTests(unittest.TestCase):
    def test_is_test_file(self):
        for rel in (
            "test_a.py",
            "pkg/a_test.py",
            "conftest.py",
            "tests/a.py",
            "pkg/test/helpers.py",
            "pkg/tests/sub/a.py",
        ):
            self.assertTrue(is_test_file(rel), rel)
        for rel in ("a.py", "pkg/testing.py", "pkg/contest.py", "pkg/tests.py"):
            self.assertFalse(is_test_file(rel), rel)


class TestCaseTests(unittest.TestCase):
    def test_body_statements(self):
        node = ast.parse('def f():\n    """Docs."""\n    x = 1\n    return x\n').body[0]
        self.assertEqual([type(s).__name__ for s in body_statements(node)], ["Assign", "Return"])
        bare = ast.parse("def f():\n    pass\n").body[0]
        self.assertEqual(len(body_statements(bare)), 1)


if __name__ == "__main__":
    unittest.main()
