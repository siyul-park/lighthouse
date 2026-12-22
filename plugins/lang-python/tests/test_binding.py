import ast
import unittest

from lang_python.binding import bind
from lang_python.symbols import Decl


def function(source: str) -> Decl:
    node = ast.parse(source).body[0]
    return Decl("m::f", "function", "f", "m", None, node, nodes=[node], body=node)


def parameters(declared: str, called: str) -> list[str | None]:
    call = ast.parse(called).body[0].value
    stated = [{} for _ in [*call.args, *call.keywords]]
    return [a.get("parameter") for a in bind(stated, call, function(declared), False)]


class BindingTests(unittest.TestCase):
    def test_bind(self):
        declared = "def f(a, b=0, *rest, c=0, **more): pass"

        self.assertEqual(parameters(declared, "f(1, 2, 3, 4, c=5, d=6)"), ["a", "b", "rest", "rest", "c", "more"])
        self.assertEqual(parameters(declared, "f(1, *x, 2)"), ["a", None, None])
        self.assertEqual(parameters(declared, "f(1, 2, *x, 3)"), ["a", "b", "rest", "rest"])
        self.assertEqual(parameters(declared, "f(b=2, **x)"), ["b", None])
        self.assertEqual(parameters("@wraps\ndef f(a): pass", "f(1)"), [None])


if __name__ == "__main__":
    unittest.main()
