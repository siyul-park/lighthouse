import unittest

from lang_python.references import Target
from lang_python.functions import Types
from lang_python.index import Unit
from lang_python.visibility import Reach
from tests.support import model_of


def unit(source: str = "") -> Unit:
    model = model_of({"pkg/shape.py": source})
    return Unit(model, Reach(model), Types(Reach(model)), model.file("pkg/shape.py"))


class UnitTests(unittest.TestCase):
    def test_unit_index(self):
        source = "from .gone import x\n\n\nclass Shape:\n    def area(self): ...\n\n\ndef probe(s):\n    s.area()\n"
        found = unit(source).index()
        self.assertEqual([s["name"] for s in found.fragment["symbols"]], ["Shape", "area", "probe"])
        self.assertEqual((found.unresolved, found.guessed), (1, True))

    def test_unit_edge(self):
        found = unit()
        source = {"symbol": "m::a#function"}
        span = {"start": {"line": 1, "col": 1}, "end": {"line": 1, "col": 2}}
        found.reference("call", source, Target("m::b#function"), span, "semantic")
        found.reference("call", source, Target("m::b#function"), span, "semantic")
        found.reference("call", source, Target("m::b#function"), span, "syntactic")
        found.reference("import", {"module": "m"}, Target("os", external=True), span, "semantic")
        self.assertEqual(
            [(h["from"], [(e["kind"], e["to"], e["resolution"]) for e in h["references"]]) for h in found.references],
            [
                (source, [("call", "m::b#function", "semantic")]),
                ({"module": "m"}, [("import", "os", "semantic")]),
            ],
        )


if __name__ == "__main__":
    unittest.main()
