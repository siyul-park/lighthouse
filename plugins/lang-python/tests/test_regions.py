import posixpath
import unittest
from typing import Any

from lang_python.regions import plan_snippets
from tests.support import references, fragment, index, placed

LIB = {"pkg/__init__.py": "", "pkg/core.py": "def compute(x):\n    return x\n"}


def region(host: str, code: str, line: int = 1, number: int = 1) -> dict[str, Any]:
    """The file of the region `number` of `host`, whose text `code` starts on `line` of it."""
    directory, name = posixpath.split(host)
    path = posixpath.join(directory, ".lighthouse-snippets", "%s.%d" % (name, number))
    return {"path": path, "hash": "0", "region": {"label": "%s:%d" % (host, line), "text": code}}


def snippet(host: str, number: int = 1) -> str:
    return region(host, "", number=number)["path"]


class RegionTests(unittest.TestCase):
    def test_plan_snippets(self):
        files = [
            region("docs/guide.md", "a = 1\n", 4),
            {"path": "pkg/core.py", "hash": "0"},
            region("docs/guide.md", "def demo():\n    pass\n", 8, 2),
        ]
        self.assertEqual(
            [(s.path, s.rel, s.label, s.text) for s in plan_snippets(files)],
            [
                (files[0]["path"], files[0]["path"] + "/snippet.py", "docs/guide.md:4", "a = 1\n"),
                (files[2]["path"], files[2]["path"] + "/snippet.py", "docs/guide.md:8", "def demo():\n    pass\n"),
            ],
        )
        self.assertEqual(plan_snippets([]), [])

    def test_a_fence_is_a_module_whose_edges_land_in_the_host(self):
        code = "from pkg.core import compute\n\n\ndef demo():\n    return compute(1)\n"
        result = index(LIB, regions=[region("docs/guide.md", code, 4)])
        merged = fragment(result, snippet("docs/guide.md"))
        self.assertEqual([m["path"] for m in merged["modules"]], ["docs/.lighthouse-snippets/guide.md.1/snippet"])
        self.assertEqual(merged["symbols"][0]["file"], snippet("docs/guide.md"))
        self.assertEqual(merged["symbols"][0]["span"]["start"], {"line": 4, "col": 1})
        call = next(e for e in placed(merged) if e["kind"] == "call")
        self.assertEqual(call["to"], "pkg/core::compute#function")
        self.assertEqual(call["span"]["start"], {"line": 5, "col": 12})
        self.assertEqual(result["notices"], [])

    def test_a_function_argument_of_a_call_in_a_fence_is_placed_in_the_host(self):
        code = "from pkg.core import compute\n\ncompute(lambda: 1)\n"
        merged = fragment(index(LIB, regions=[region("docs/guide.md", code, 4)]), snippet("docs/guide.md"))
        call = next(e for e in placed(merged) if e["kind"] == "call")
        self.assertEqual(call["arguments"][0]["function"]["start"], {"line": 3, "col": 9})

    def test_a_fence_that_is_not_python_is_a_notice(self):
        code = ">>> compute(1)\n1\n"
        result = index(LIB, regions=[region("README.md", code, 2)])
        self.assertEqual(fragment(result, snippet("README.md"))["symbols"], [])
        self.assertTrue(result["notices"][0].startswith("README.md:2: the Python fence is not valid Python"))
        self.assertEqual(result["incomplete"], [])

    def test_names_the_prose_defines_degrade_to_syntactic_edges_with_a_notice(self):
        code = "def demo():\n    return compute(1)\n"
        result = index(LIB, regions=[region("README.md", code, 2)])
        found = references(result, snippet("README.md"), "call")
        self.assertEqual([e[2:] for e in found], [("pkg/core::compute#function", "syntactic")])
        self.assertTrue(any("matched by name" in n for n in result["notices"]))

    def test_a_fence_exports_only_what_its_own_all_lists(self):
        code = "__all__ = ['shown']\n\n\ndef shown():\n    pass\n\n\ndef hidden():\n    pass\n"
        merged = fragment(index(LIB, regions=[region("README.md", code, 2)]), snippet("README.md"))
        visibility = {s["name"]: s["visibility"] for s in merged["symbols"] if s["kind"] == "function"}
        self.assertEqual(visibility, {"shown": "public", "hidden": "private"})
        plain = "def demo():\n    pass\n"
        merged = fragment(index(LIB, regions=[region("README.md", plain, 2)]), snippet("README.md"))
        self.assertEqual([s["visibility"] for s in merged["symbols"] if s["name"] == "demo"], ["private"])

    def test_an_answer_is_in_the_coordinates_of_the_region(self):
        code = "# note\ndef f():\n    pass\n"
        result = index(LIB, regions=[region("README.md", code, 40)])
        merged = fragment(result, snippet("README.md"))
        self.assertEqual(merged["symbols"][0]["file"], snippet("README.md"))
        self.assertEqual(merged["comments"][0]["span"]["start"], {"line": 1, "col": 1})
        self.assertEqual(merged["comments"][0]["attached_to"], merged["symbols"][0]["id"])


if __name__ == "__main__":
    unittest.main()
