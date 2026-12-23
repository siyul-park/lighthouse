import ast
import unittest

from lang_python.tests import body_statements


class TestCaseTests(unittest.TestCase):
    def test_body_statements(self):
        node = ast.parse('def f():\n    """Docs."""\n    x = 1\n    return x\n').body[0]
        self.assertEqual([type(s).__name__ for s in body_statements(node)], ["Assign", "Return"])
        bare = ast.parse("def f():\n    pass\n").body[0]
        self.assertEqual(len(body_statements(bare)), 1)


if __name__ == "__main__":
    unittest.main()
