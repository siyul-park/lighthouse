import ast
import os
import tempfile
import unittest
from typing import Any
from unittest import mock

from lang_python.provider import Provider
from lang_python.tree import tree_of

from tests.support import request, write_project


def answer(files: dict[str, str], overlays: dict[str, str] | None = None, raw: bytes | None = None) -> Any:
    """The unit answered for `q.py`, asked for its syntax tree."""
    with tempfile.TemporaryDirectory() as root:
        write_project(root, files)
        if raw is not None:
            with open(os.path.join(root, "q.py"), "wb") as handle:
                handle.write(raw)
        asked = request(root, ["q.py"])
        asked["units"][0]["files"][0]["sourceAst"] = True
        asked["context"]["overlays"] = [{"path": path, "text": text} for path, text in (overlays or {}).items()]
        return Provider("lang-python", "0").index(asked)["units"][0]


def texts(node: Any) -> list[str]:
    held = [*node.get("arguments", []), *node.get("children", [])]
    return ([node["text"]] if "text" in node else []) + [text for child in held for text in texts(child)]


class SyntaxTree(unittest.TestCase):
    def test_children_are_in_source_order(self):
        source = '@d("1")\ndef f(a="2", *, b="3") -> "4":\n    return {"5": "6", "7": "8"} if "9" else "10"\n'

        unit = answer({"q.py": source})

        self.assertEqual(texts(unit["sources"][0]["ast"]), ["1", "2", "3", "4", "5", "6", "7", "8", "9", "10"])

    def test_the_arguments_of_a_call_are_in_source_order(self):
        unit = answer({"q.py": 'f(k="1", *["2"], **{"3": 0})\n'})

        call = unit["sources"][0]["ast"]["children"][0]["children"][0]

        self.assertEqual([node["kind"] for node in call["arguments"]], ["keyword", "Starred", "keyword"])
        self.assertEqual(texts(call), ["1", "2", "3"])

    def test_telling_the_arguments_of_a_call_apart_compares_none(self):
        compared = []

        def equal(self: ast.AST, other: object) -> bool:
            compared.append(other)
            return self is other

        source = "f(%s)\n" % ", ".join(["1"] * 8)
        with mock.patch.object(ast.Constant, "__eq__", equal, create=True):
            unit = answer({"q.py": source})

        self.assertEqual(len(unit["sources"]), 1)
        self.assertEqual(compared, [])

    def test_tree_of(self):
        parsed = ast.parse('f("x")\n')
        fragment = {"file": {"path": "q.py"}}

        source = tree_of("q.py", b'f("x")\n', parsed, fragment)

        self.assertEqual(source["path"], "q.py")
        self.assertEqual(texts(source["ast"]), ["x"])

    def test_an_overlay_is_placed_in_its_own_bytes(self):
        overlay = 'a = 0\r\nb = "x"\r\n'

        unit = answer({"q.py": ""}, overlays={"q.py": overlay})

        source = unit["sources"][0]
        [start, end] = source["mapping"]["/children/1/children/1/text"]["range"]
        self.assertEqual(overlay.encode()[start:end], b"x")

    def test_a_file_that_is_not_utf8_is_incomplete(self):
        unit = answer({"q.py": ""}, raw=b'# -*- coding: latin-1 -*-\na = "\xe9"\n')

        self.assertNotIn("sources", unit)
        self.assertEqual([gap["path"] for gap in unit["incomplete"]], ["q.py"])

    def test_a_file_that_does_not_parse_has_no_tree(self):
        unit = answer({"q.py": "def ("})

        self.assertNotIn("sources", unit)

    def test_a_file_nested_too_deeply_is_incomplete(self):
        unit = answer({"q.py": "a = " + " + ".join(["1"] * 3000) + "\n"})

        self.assertNotIn("sources", unit)
        self.assertEqual([gap["path"] for gap in unit["incomplete"]][-1:], ["q.py"])


if __name__ == "__main__":
    unittest.main()
