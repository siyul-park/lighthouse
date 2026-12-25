import tempfile
import unittest

from lang_python.provider import ALIASES, Provider, language

from tests.support import references, fragment, index, placed, request, symbols, write_project


class ManifestTests(unittest.TestCase):
    def test_the_manifest_declares_python_with_linguist_aliases(self):
        declared = language()
        self.assertEqual(declared["id"], "python")
        self.assertEqual(declared["globs"], ["**/*.{py,pyi}"])
        self.assertEqual(declared["aliases"], ["python", "py", "py3", "python3", "rusthon"])
        self.assertEqual(ALIASES, declared["aliases"])
        self.assertEqual(declared["capabilities"], ["semantic-references", "calls", "extent", "overlays", "source-ast"])

    def test_the_manifest_declares_hash_comments_and_not_the_derived_capability(self):
        declared = language()
        self.assertEqual(declared["comments"], {"lineComment": "#"})
        self.assertNotIn("comments", declared["capabilities"])

    def test_language(self):
        naming = language()["conventions"]["testNaming"]
        self.assertEqual(naming, {"prefix": "test_", "snakeCase": True, "variants": False, "ancestors": False})
        self.assertIn("**/test_*.py", language()["conventions"]["testGlobs"])

    def test_provider_manifest(self):
        self.assertEqual(Provider("lang-python", "0").manifest(), [language()])


class AttributeTests(unittest.TestCase):
    def test_symbols_have_owners_kinds_and_visibility(self):
        result = index(
            {
                "m.py": '"""Mod."""\n\n\nclass _Hidden:\n    def run(self):\n        pass\n\n\n'
                "class Shown:\n    x = 1\n\n"
                "    def _tuck(self):\n        pass\n\n\ndef top():\n    pass\n"
            }
        )
        found = symbols(result, "m.py")
        self.assertEqual(found["m::_Hidden#type"]["visibility"], "private")
        self.assertEqual(found["m::_Hidden::run#method"]["visibility"], "internal")
        self.assertEqual(found["m::Shown::x#field"]["owner"], "m::Shown#type")
        self.assertEqual(found["m::Shown::_tuck#method"]["visibility"], "private")
        self.assertEqual(found["m::top#function"]["visibility"], "public")

    def test_the_host_decides_what_is_a_test_file(self):
        source = "def test_f():\n    pass\n"
        result = index({"a.py": source, "test_b.py": source}, tests=["a.py"])
        self.assertEqual(symbols(result, "a.py")["a::test_f#test"]["visibility"], "private")
        self.assertEqual(symbols(result, "test_b.py")["test_b::test_f#function"]["visibility"], "public")

    def test_all_decides_what_is_public(self):
        result = index({"m.py": '__all__ = ["a"]\n\n\ndef a():\n    pass\n\n\ndef b():\n    pass\n'})
        found = symbols(result, "m.py")
        self.assertEqual(found["m::a#function"]["visibility"], "public")
        self.assertEqual(found["m::b#function"]["visibility"], "private")

    def test_a_package_reexport_lifts_an_underscored_name(self):
        result = index(
            {
                "pkg/__init__.py": 'from .impl import _x\n\n__all__ = ["_x"]\n',
                "pkg/impl.py": "def _x():\n    pass\n\n\ndef _y():\n    pass\n",
            }
        )
        found = symbols(result, "pkg/impl.py")
        self.assertEqual(found["pkg/impl::_x#function"]["visibility"], "public")
        self.assertEqual(found["pkg/impl::_y#function"]["visibility"], "private")

    def test_decorated_defs_extend_to_the_decorator_and_docstrings_are_docs(self):
        result = index(
            {"m.py": "import functools\n\n# note\n@functools.cache\ndef f():\n    '''Doc.\n\n    More.\n    '''\n"}
        )
        symbol = symbols(result, "m.py")["m::f#function"]
        self.assertEqual(symbol["extent"]["start"], {"line": 4, "col": 1})
        self.assertEqual(symbol["span"]["start"], {"line": 4, "col": 1})
        self.assertEqual(symbol["doc"], "Doc.\n\nMore.")

    def test_enum_members_are_variants_and_dataclass_fields_are_fields(self):
        result = index(
            {
                "m.py": "import enum\nfrom dataclasses import dataclass\n\n\nclass C(enum.Enum):\n    A = 1\n\n\n"
                "@dataclass\nclass D:\n    x: int\n    y: int = 0\n"
            }
        )
        found = symbols(result, "m.py")
        self.assertEqual(found["m::C::A#variant"]["kind"], "variant")
        self.assertEqual(found["m::D::x#field"]["kind"], "field")
        self.assertNotIn("optional", found["m::D::x#field"])
        self.assertTrue(found["m::D::y#field"]["optional"])

    def test_overloads_merge_into_one_symbol(self):
        source = (
            "from typing import overload\n\n\n@overload\ndef f(a: int) -> int: ...\n"
            "@overload\ndef f(a: str) -> str: ...\ndef f(a):\n    return a\n"
        )
        result = index({"m.py": source})
        self.assertEqual([s for s in symbols(result, "m.py") if s.startswith("m::f")], ["m::f#function"])
        self.assertEqual(len(fragment(result, "m.py")["functions"]), 1)

    def test_module_level_statements_are_a_bodyless_module_function(self):
        result = index({"m.py": "def f():\n    pass\n\n\nf()\n"})
        self.assertIn("m::<module>#function", symbols(result, "m.py"))
        self.assertIn(("call", "m::<module>#function", "m::f#function", "semantic"), references(result, "m.py"))
        names = [fn["symbol"] for fn in fragment(result, "m.py")["functions"]]
        self.assertNotIn("m::<module>#function", names)


class EdgeTests(unittest.TestCase):
    def test_edges_resolve_through_imports_annotations_and_self(self):
        result = index(
            {
                "pkg/__init__.py": "",
                "pkg/a.py": "class A:\n    def go(self):\n        return 1\n",
                "pkg/b.py": "from .a import A\n\n\nclass B:\n    def use(self, a: A):\n        a.go()\n"
                "        self.use(a)\n",
            }
        )
        found = references(result, "pkg/b.py")
        self.assertIn(("import", "pkg/b", "pkg/a", "semantic"), found)
        self.assertIn(("call", "pkg/b::B::use#method", "pkg/a::A::go#method", "semantic"), found)
        self.assertIn(("call", "pkg/b::B::use#method", "pkg/b::B::use#method", "semantic"), found)

    def test_attribute_writes_of_a_method_are_fields_and_references_to_them(self):
        result = index(
            {
                "m.py": "class A:\n    def __init__(self):\n        self.items = []\n\n"
                "    def add(self, x):\n        self.items.append(x)\n        self.last = x\n\n"
                "    @classmethod\n    def make(cls):\n        cls.shared = 1\n"
            }
        )
        found = symbols(result, "m.py")
        self.assertEqual(found["m::A::items#field"]["owner"], "m::A#type")
        self.assertIn("m::A::last#field", found)
        self.assertNotIn("m::A::shared#field", found)
        refs = references(result, "m.py")
        self.assertIn(("write", "m::A::__init__#method", "m::A::items#field", "semantic"), refs)
        self.assertIn(("read", "m::A::add#method", "m::A::items#field", "semantic"), refs)
        self.assertIn(("write", "m::A::add#method", "m::A::last#field", "semantic"), refs)

    def test_a_call_of_what_a_project_module_does_not_declare_is_stated_by_its_name(self):
        result = index(
            {"pkg/__init__.py": "", "pkg/lib.py": "", "m.py": "from pkg import lib\n\n\ndef f():\n    lib.missing()\n"}
        )
        found = [(c[2], c[3]) for c in references(result, "m.py", "call")]
        self.assertEqual(found, [("missing", "unresolved")])

    def test_a_call_outside_the_project_has_one_name_whatever_the_import_spelling(self):
        spellings = {
            "import os": "os.path.join(x)",
            "from os import path": "path.join(x)",
            "import os.path": "os.path.join(x)",
            "import os.path as p": "p.join(x)",
            "from os.path import join": "join(x)",
        }
        for statement, call in spellings.items():
            with self.subTest(statement):
                result = index({"m.py": f"{statement}\n\n\ndef f(x):\n    {call}\n"})
                self.assertEqual([c[2] for c in references(result, "m.py", "call")], ["os::path::join"])

    def test_an_untyped_receiver_is_a_guess_and_every_method_is_stated_by_its_name(self):
        result = index(
            {
                "m.py": "class A:\n    def go(self):\n        pass\n\n\ndef f(x):\n    x.go()\n    x.nothing()\n",
            }
        )
        self.assertEqual(references(result, "m.py", "call"), [("call", "m::f#function", "nothing", "unresolved")])
        self.assertIn(("read", "m::f#function", "m::A::go#method", "heuristic"), references(result, "m.py", "read"))

    def test_an_inner_scope_sees_the_names_its_function_binds(self):
        uses = {
            "lambda_": "return (lambda: self.f())()",
            "list_": "return [self.f() for _ in xs]",
            "set_": "return {self.f() for _ in xs}",
            "dict_": "return {x: self.f() for x in xs}",
            "generator": "return sum(self.f() for _ in xs)",
            "nested": "return [[self.f() for _ in x] for x in xs]",
            "local": "other: A = xs\n        return [other.f() for _ in xs]",
            "inner_def": "def inner():\n            return self.f()\n\n        return inner()",
        }
        methods = "".join(f"    def {name}(self, xs):\n        {body}\n\n" for name, body in uses.items())
        result = index({"m.py": "class A:\n    def f(self):\n        pass\n\n" + methods})
        found = [(e[0], e[1], e[3]) for e in references(result, "m.py") if e[2] == "m::A::f#method"]
        self.assertEqual(found, [("call", f"m::A::{name}#method", "semantic") for name in uses])

    def test_a_parameter_or_a_target_of_an_inner_scope_hides_the_name(self):
        uses = {
            "lambda_": "return lambda self: self.f()",
            "comprehension": "return [self.f() for self in xs]",
        }
        methods = "".join(f"    def {name}(self, xs):\n        {body}\n\n" for name, body in uses.items())
        result = index({"m.py": "class A:\n    def f(self):\n        pass\n\n" + methods})
        found = [(e[0], e[3]) for e in references(result, "m.py") if e[2] == "m::A::f#method"]
        self.assertEqual(found, [("read", "heuristic")] * len(uses))

    def test_a_lambda_binds_its_parameters_and_the_walrus_of_its_own_scope_only(self):
        uses = {
            "comprehension_target": "return lambda: ([helper for helper in xs], helper())",
            "nested_walrus": "return lambda: (lambda: (helper := 1), helper())",
            "walrus": "return lambda: ((helper := xs), helper())",
            "walrus_in_comprehension": "return lambda: ([(helper := x) for x in xs], helper())",
            "walrus_in_nested_default": "return lambda: (lambda a=(helper := xs): a, helper())",
        }
        functions = "".join(f"def {name}(xs):\n    {body}\n\n\n" for name, body in uses.items())
        result = index({"m.py": "def helper():\n    pass\n\n\n" + functions})
        found = {e[1] for e in references(result, "m.py", "call") if e[2] == "m::helper#function"}
        self.assertEqual(found, {"m::comprehension_target#function", "m::nested_walrus#function"})

    def test_the_target_of_a_comprehension_binds_its_names_not_what_it_subscripts(self):
        source = (
            "def helper():\n    pass\n\n\n"
            "def use(xs, slots):\n    return [helper() for slots[(lambda: (helper := 0))()] in xs]\n"
        )
        result = index({"m.py": source})
        found = [e[1] for e in references(result, "m.py", "call") if e[2] == "m::helper#function"]
        self.assertEqual(found, ["m::use#function"])

    def test_a_function_named_as_the_table_of_an_inner_scope_keeps_its_own(self):
        # Before 3.12 every comprehension has a table, and later some do: a function on the
        # same line with the same name must not be given that one.
        defaults = {
            "genexpr": "(i for i in ())",
            "listcomp": "[i for i in ()]",
            "setcomp": "{i for i in ()}",
            "dictcomp": "{i: i for i in ()}",
        }
        functions = "".join(
            f"def {name}(helper={default}):\n    return helper()\n\n\n" for name, default in defaults.items()
        )
        result = index({"m.py": "def helper():\n    pass\n\n\n" + functions})
        self.assertEqual([e for e in references(result, "m.py", "call") if e[2] == "m::helper#function"], [])

    def test_a_field_of_a_value_of_unknown_type_is_a_guess(self):
        result = index(
            {
                "m.py": "class Store:\n    width: int\n\n    def __init__(self, node: object):\n"
                "        self.width = _width(node)\n\n\ndef _width(node: object):\n    return node.width\n"
            }
        )
        found = [e for e in references(result, "m.py", "read") if e[1] == "m::_width#function"]
        self.assertIn(("read", "m::_width#function", "m::Store::width#field", "heuristic"), found)
        self.assertEqual([e for e in found if e[3] != "heuristic" and e[2].startswith("m::Store")], [])

    def test_a_call_outside_the_project_is_named_by_its_import_and_the_call_of_a_local_has_no_name(self):
        result = index(
            {
                "m.py": "import os.path\nimport numpy as np\nimport pytest\nfrom pytest import mark as marks\n\n\n"
                "def f(x):\n    np.array(x)\n    os.path.join(x)\n    marks.parametrize(x)\n    print(x)\n"
                "    g = len\n    g(x)\n"
            }
        )
        found = [(c[2], c[3]) for c in references(result, "m.py", "call")]
        self.assertEqual(
            found,
            [
                ("numpy::array", "syntactic"),
                ("os::path::join", "syntactic"),
                ("pytest::mark::parametrize", "syntactic"),
                ("print", "syntactic"),
            ],
        )
        external = {e["to"] for e in placed(fragment(result, "m.py")) if e.get("external") and e["kind"] == "call"}
        self.assertEqual(external, {"numpy::array", "os::path::join", "pytest::mark::parametrize", "print"})

    def test_a_local_that_shadows_a_module_name_is_not_an_edge(self):
        result = index({"m.py": "def g():\n    pass\n\n\ndef f():\n    g = 1\n    return g\n"})
        self.assertEqual(references(result, "m.py", "read"), [])

    def test_implements_runs_to_project_interfaces_and_abstract_classes(self):
        result = index(
            {
                "m.py": "from abc import ABC\nfrom typing import Protocol\n\n\nclass P(Protocol):\n    pass\n\n\n"
                "class B(ABC):\n    pass\n\n\nclass C(P, B):\n    pass\n\n\nclass D(C):\n    pass\n"
            }
        )
        found = references(result, "m.py")
        self.assertIn(("type", "m::C#type", "m::P#interface", "semantic"), found)
        self.assertIn(("type", "m::C#type", "m::B#type", "semantic"), found)
        self.assertIn(("type", "m::D#type", "m::C#type", "semantic"), found)
        implements = {i: s.get("implements") for i, s in symbols(result, "m.py").items()}
        self.assertEqual(implements["m::C#type"], ["m::P#interface", "m::B#type"])
        self.assertIsNone(implements["m::D#type"])

    def test_a_relative_import_that_resolves_nowhere_is_a_notice(self):
        result = index({"m.py": "from .ghost import x\n"})
        self.assertEqual(references(result, "m.py", "import"), [("import", "m", "ghost", "syntactic")])
        self.assertTrue(any("relative import" in n for n in result["notices"]))

    def test_a_relative_import_from_the_project_root_resolves(self):
        files = {"util.py": "def g():\n    pass\n", "a.py": "from . import util\n\n\ndef f():\n    util.g()\n"}
        for name, extra in {"namespace": {}, "package": {"__init__.py": ""}}.items():
            with self.subTest(name):
                result = index({**files, **extra})
                self.assertEqual(
                    references(result, "a.py", "call"), [("call", "a::f#function", "util::g#function", "semantic")]
                )
                self.assertEqual(result["notices"], [])

    def test_an_import_is_external_unless_the_project_holds_the_module(self):
        result = index({"errors/__init__.py": "", "m.py": "import os\nimport requests\nimport errors\n"})
        found = {r["to"]: r.get("external", False) for r in placed(fragment(result, "m.py")) if r["kind"] == "import"}
        self.assertEqual(found, {"os": True, "requests": True, "errors": False})

    def test_src_layout_and_namespace_packages_resolve(self):
        result = index(
            {
                "pyproject.toml": '[project]\nname = "p"\n',
                "src/p/__init__.py": "",
                "src/p/m.py": "def f():\n    pass\n",
                "ns/x/y.py": "def g():\n    pass\n",
                "use.py": "import p.m\nimport ns.x.y\n\n\ndef use():\n    p.m.f()\n    ns.x.y.g()\n",
            }
        )
        found = references(result, "use.py")
        self.assertIn(("call", "use::use#function", "src/p/m::f#function", "semantic"), found)
        self.assertIn(("call", "use::use#function", "ns/x/y::g#function", "semantic"), found)


class SummaryTests(unittest.TestCase):
    def test_flow_and_counts(self):
        source = (
            "def f(a, b):\n    if a and b or not a:\n        return 1\n    elif b:\n        return 2\n    else:\n"
            "        for x in a:\n            pass\n    return f(a, b)\n"
        )
        summary = fragment(index({"m.py": source}), "m.py")["functions"][0]
        kinds = [e["kind"] for e in summary["flow"]]
        self.assertEqual(kinds, ["if", "logic", "logic", "else-if", "else", "loop", "recursion"])
        self.assertEqual(summary["params"], 2)
        self.assertEqual(summary["maxNesting"], 2)
        self.assertEqual(summary["topLevel"], 2)

    def test_the_receiver_is_not_a_parameter_and_static_methods_have_none(self):
        source = "class A:\n    def m(self, x):\n        pass\n\n    @staticmethod\n    def s(x):\n        pass\n"
        found = {f["symbol"]: f for f in fragment(index({"m.py": source}), "m.py")["functions"]}
        self.assertEqual(found["m::A::m#method"]["params"], 1)
        self.assertEqual(found["m::A::s#method"]["params"], 1)


class TestCaseTests(unittest.TestCase):
    def test_pytest_and_unittest_cases(self):
        source = (
            "import unittest\nimport pytest\n\nROWS = [(1, 2)]\n\n\ndef test_a():\n    assert 1\n\n\n"
            '@pytest.mark.parametrize("a", [1, 2])\ndef test_b(a):\n    assert a\n\n\nclass TestC:\n'
            "    def test_c(self):\n        for r in ROWS:\n            assert r\n\n\n"
            "class U(unittest.TestCase):\n    def test_u(self):\n        self.assertTrue(1)\n\n"
            "    def helper(self):\n        pass\n"
        )
        result = index({"test_x.py": source})
        found = symbols(result, "test_x.py")
        tests = sorted(i for i, s in found.items() if s["kind"] == "test")
        self.assertEqual(
            tests,
            ["test_x::TestC::test_c#test", "test_x::U::test_u#test", "test_x::test_a#test", "test_x::test_b#test"],
        )
        self.assertEqual(found["test_x::U::helper#method"]["kind"], "method")
        self.assertEqual(fragment(result, "test_x.py")["modules"][0]["testOf"], ".")

    def test_a_test_below_tests_names_the_module_it_mirrors(self):
        files = {
            "pkg/__init__.py": "",
            "pkg/shape.py": "def area():\n    pass\n",
            "other/shape.py": "def area():\n    pass\n",
            "tests/test_shape.py": "def test_area():\n    assert 1\n",
            "pkg/tests/test_shape.py": "def test_area():\n    assert 1\n",
            "tests/pkg/test_shape.py": "def test_area():\n    assert 1\n",
            "tests/test_unknown.py": "def test_x():\n    assert 1\n",
        }
        result = index(files)
        of = {rel: fragment(result, rel)["modules"][0]["testOf"] for rel in files if "test_" in rel}
        self.assertEqual(
            of,
            {
                "tests/test_shape.py": ".",
                "pkg/tests/test_shape.py": "pkg/shape",
                "tests/pkg/test_shape.py": "pkg/shape",
                "tests/test_unknown.py": ".",
            },
        )

    def test_a_test_in_nested_test_classes_is_a_test_symbol_of_its_owners(self):
        source = (
            "def test_a():\n    assert 1\n\n\nclass TestOuter:\n    def test_b(self):\n        assert 1\n\n"
            "    class TestMiddle:\n        class TestInner:\n            def test_c(self):\n                assert 1\n"
        )
        result = index({"test_x.py": source})
        tests = sorted(i for i, s in symbols(result, "test_x.py").items() if s["kind"] == "test")
        self.assertEqual(
            tests,
            [
                "test_x::TestOuter::TestMiddle::TestInner::test_c#test",
                "test_x::TestOuter::test_b#test",
                "test_x::test_a#test",
            ],
        )

    def test_a_non_test_file_declares_pytest_names_as_functions(self):
        result = index({"lib.py": "def test_a():\n    pass\n"})
        self.assertEqual(symbols(result, "lib.py")["lib::test_a#function"]["kind"], "function")


class FileTests(unittest.TestCase):
    def test_a_syntax_error_is_incomplete_and_the_file_keeps_a_fragment(self):
        result = index({"bad.py": "def f(:\n    pass\n", "ok.py": "def g():\n    pass\n"})
        self.assertEqual(len(result["incomplete"]), 1)
        self.assertEqual(result["incomplete"][0]["path"], "bad.py")
        self.assertTrue(result["incomplete"][0]["reason"].startswith("1:7: "))
        self.assertEqual(fragment(result, "bad.py")["symbols"], [])
        self.assertEqual(len(fragment(result, "ok.py")["symbols"]), 1)

    def test_stubs_have_empty_fragments_and_hidden_directories_are_analyzed(self):
        files = {
            "a.pyi": "def f() -> int: ...\n",
            ".h/x.py": "def f():\n    pass\n",
        }
        result = index(files)
        self.assertEqual(fragment(result, "a.pyi")["symbols"], [])
        self.assertEqual(len(fragment(result, ".h/x.py")["symbols"]), 1)
        self.assertEqual(result["incomplete"], [])

    def test_a_missing_file_is_incomplete(self):
        result = index({"a.py": ""}, paths=["gone.py"])
        self.assertEqual(result["incomplete"], [{"path": "gone.py", "reason": "cannot read the file"}])

    def test_unknown_options_are_refused(self):
        result = index({"a.py": ""}, options={"nope": 1})
        self.assertEqual(result["fragments"], [])
        self.assertIn("nope", result["incomplete"][0]["reason"])

    def test_every_comment_is_reported_for_the_host_to_read_the_head_of_a_file(self):
        result = index({"a.py": "# @generated\nX = 1\n", "b.py": "X = 1\n# @generated\n"})
        self.assertEqual([c["start"]["line"] for c in fragment(result, "a.py")["comments"]], [1])
        self.assertEqual([c["start"]["line"] for c in fragment(result, "b.py")["comments"]], [2])
        self.assertNotIn("generated", fragment(result, "a.py")["file"])

    def test_columns_count_utf8_bytes(self):
        result = index({"a.py": 'def f():\n    return "é" + g()\n\n\ndef g():\n    pass\n'})
        site = next(e["span"] for e in placed(fragment(result, "a.py")) if e["kind"] == "call")
        self.assertEqual(site["start"], {"line": 2, "col": 19})


if __name__ == "__main__":
    unittest.main()


class UnitTests(unittest.TestCase):
    def answers(self, files, paths=None):
        with tempfile.TemporaryDirectory() as root:
            write_project(root, files)
            wanted = sorted(files) if paths is None else paths
            result = Provider("lang-python", "0").index(request(root, wanted))
            return {unit["id"]: unit for unit in result["units"]}

    def test_a_unit_per_file_imports_every_unit(self):
        answers = self.answers({"a.py": "def f():\n    pass\n", "b.py": "X = 1\n"})
        self.assertEqual(sorted(answers), ["a.py", "b.py"])
        self.assertEqual(answers["a.py"]["imports"], ["*"])

    def test_a_function_body_edit_keeps_the_api(self):
        one = self.answers({"a.py": "def f(x):\n    return x\n"})["a.py"]
        two = self.answers({"a.py": "def f(x):\n    return x + 1\n"})["a.py"]
        self.assertEqual(one["api"], two["api"])

    def test_a_signature_edit_moves_the_api(self):
        one = self.answers({"a.py": "def f(x):\n    return x\n"})["a.py"]
        two = self.answers({"a.py": "def f(x, y):\n    return x\n"})["a.py"]
        self.assertNotEqual(one["api"], two["api"])

    def test_a_test_file_edit_keeps_the_api(self):
        one = self.answers({"test_a.py": "def test_f():\n    pass\n"})["test_a.py"]
        two = self.answers({"test_a.py": "def test_f(x):\n    pass\n"})["test_a.py"]
        self.assertEqual(one["api"], two["api"])

    def test_a_method_body_edit_keeps_the_api(self):
        one = self.answers({"a.py": "class C:\n    def m(self):\n        return 1\n"})["a.py"]
        two = self.answers({"a.py": "class C:\n    def m(self):\n        return 2\n"})["a.py"]
        self.assertEqual(one["api"], two["api"])

    def test_a_field_a_method_sets_moves_the_api(self):
        one = self.answers({"a.py": "class C:\n    def __init__(self):\n        self.a = 1\n"})["a.py"]
        two = self.answers({"a.py": "class C:\n    def __init__(self):\n        self.b = 1\n"})["a.py"]
        self.assertNotEqual(one["api"], two["api"])
