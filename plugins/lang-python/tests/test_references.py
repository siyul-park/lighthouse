import unittest

from lang_python.references import Uses
from tests.support import model_of

FILES = {
    "lib/__init__.py": "",
    "lib/base.py": "class Base:\n    def run(self): ...\n\n\nclass Contract:\n    pass\n",
    "lib/util.py": "def helper(): ...\n\n\nCONST = 1\n",
    "lib/state.py": (
        "COUNT = 0\n\n\n"
        "def bump():\n"
        "    global COUNT\n"
        "    COUNT += 1\n\n\n"
        "def reset():\n"
        "    global COUNT\n"
        "    COUNT = 0\n"
        "    del COUNT\n"
    ),
    "lib/app.py": (
        "from lib.base import Base\n"
        "from lib import util\n"
        "import os\n"
        "from .missing import gone\n\n\n"
        "class Child(Base):\n"
        "    def run(self):\n"
        "        util.helper()\n"
        "        return os.getcwd(), util.CONST\n\n\n"
        "def use(child: Child, other):\n"
        "    child.run()\n"
        "    other.run()\n"
        "    return getattr(other, 'run')\n"
    ),
}


class Sink:
    def __init__(self):
        self.references: list[tuple[str, str, str, str]] = []
        self.loads: list[tuple[str, str, str]] = []
        self.arguments: list[tuple[str, list]] = []
        self.implemented: list[tuple[str, str]] = []

    def implement(self, source, to):
        self.implemented.append((source.get("symbol") or source["module"], to))

    def reference(self, kind, source, to, span, resolution):
        self.references.append((kind, source.get("symbol") or source["module"], to.id, resolution))
        if to.arguments:
            self.arguments.append((to.id, list(to.arguments)))

    def load_reference(self, kind, source, to, span, resolution):
        self.reference(kind, source, to, span, resolution)
        self.loads.append((kind, source.get("symbol") or source["module"], to.id))


def uses(rel: str = "lib/app.py", in_region: bool = False, files: dict[str, str] | None = None):
    model = model_of(files or FILES)
    sink = Sink()
    walker = Uses(model, model.file(rel), sink, in_region)
    walker.run()
    return sink.references, walker


def stated(rel: str, files: dict[str, str]) -> list[tuple[str, list]]:
    model = model_of(files)
    sink = Sink()
    Uses(model, model.file(rel), sink, False).run()
    return sink.arguments


class UsesTests(unittest.TestCase):
    def test_the_arguments_of_a_curried_call_join_the_call_that_names_the_function(self):
        files = {
            "lib/__init__.py": "",
            "lib/util.py": "def each(*a): ...\n",
            "lib/app.py": "from lib.util import each\n\n\ndef use(rows):\n    each(rows)('adds', lambda: 1)\n",
        }
        ((to, arguments),) = stated("lib/app.py", files)
        self.assertEqual(to, "lib/util::each#function")
        self.assertEqual([bool(a.get("constant")) for a in arguments], [False, True, False])
        self.assertEqual([("function" in a) for a in arguments], [False, False, True])

    def test_a_call_states_whether_each_argument_is_a_literal_and_where_a_lambda_is(self):
        files = {
            "lib/__init__.py": "",
            "lib/util.py": "def helper(*a, **k): ...\n",
            "lib/app.py": "from lib.util import helper\n\n\ndef use(x):\n    helper('a', -1, x, lambda: 1, key=2)\n",
        }
        ((to, arguments),) = stated("lib/app.py", files)
        self.assertEqual(to, "lib/util::helper#function")
        self.assertEqual([bool(a.get("constant")) for a in arguments], [True, True, False, False, True])
        self.assertEqual([("function" in a) for a in arguments], [False, False, False, True, False])
        self.assertEqual(arguments[3]["function"]["start"], {"line": 5, "col": 24})

    def test_a_method_called_on_the_result_of_a_call_keeps_its_arguments(self):
        files = {
            "lib/__init__.py": "",
            "lib/app.py": "def make():\n    ...\n\n\ndef use():\n    make().write('x', lambda: 1)\n",
        }
        arguments = dict(stated("lib/app.py", files))["write"]
        self.assertEqual([bool(a.get("constant")) for a in arguments], [True, False])
        self.assertEqual([("function" in a) for a in arguments], [False, True])

    def test_uses_run(self):
        references, _ = uses()
        self.assertIn(("import", "lib/app", "lib/base", "semantic"), references)
        self.assertIn(("import", "lib/app", "os", "semantic"), references)
        self.assertIn(("call", "lib/app::Child::run#method", "lib/util::helper#function", "semantic"), references)
        self.assertIn(("read", "lib/app::Child::run#method", "lib/util::CONST#const", "semantic"), references)
        self.assertIn(("call", "lib/app::use#function", "lib/app::Child::run#method", "semantic"), references)
        self.assertIn(("type", "lib/app::Child#type", "lib/base::Base#type", "semantic"), references)

    def test_a_name_that_is_assigned_augmented_or_deleted_is_a_write_of_its_declaration(self):
        found, _ = uses("lib/state.py")
        writes = [(source, to) for kind, source, to, _ in found if kind == "write"]
        self.assertEqual(
            writes,
            [
                ("lib/state::bump#function", "lib/state::COUNT#const"),
                ("lib/state::reset#function", "lib/state::COUNT#const"),
                ("lib/state::reset#function", "lib/state::COUNT#const"),
            ],
        )

    def test_uses_run_guesses_members_of_untyped_receivers_by_name(self):
        references, walker = uses()
        guessed = [
            e
            for e in references
            if e[1] == "lib/app::use#function" and e[3] == "heuristic" and e[0] == "read" and "#" in e[2]
        ]
        self.assertEqual(sorted({e[2] for e in guessed}), ["lib/app::Child::run#method", "lib/base::Base::run#method"])
        self.assertTrue(walker.guessed)

    def test_uses_run_counts_relative_imports_that_resolve_nowhere(self):
        references, walker = uses()
        self.assertEqual(walker.unresolved_imports, 1)
        self.assertIn(("import", "lib/app", "lib/missing", "syntactic"), references)

    def test_uses_run_states_implements_for_contracts(self):
        model = model_of(
            {"m.py": "from abc import ABC\n\n\nclass Base(ABC):\n    pass\n\n\nclass Impl(Base):\n    pass\n"}
        )
        sink = Sink()
        Uses(model, model.file("m.py"), sink).run()
        self.assertIn(("m::Impl#type", "m::Base#type"), sink.implemented)
        self.assertIn(("type", "m::Impl#type", "m::Base#type", "semantic"), sink.references)

    def test_uses_run_reports_a_modules_exports_as_references(self):
        model = model_of({"m.py": "__all__ = ['f']\n\n\ndef f(): ...\n"})
        sink = Sink()
        Uses(model, model.file("m.py"), sink).run()
        self.assertIn(("read", "m", "m::f#function", "semantic"), sink.references)

    def test_getattr_with_a_literal_prefix_uses_the_members_of_the_receivers_class(self):
        source = (
            "class Validator:\n"
            "    def check(self, kind):\n"
            "        return getattr(self, f'_check_{kind}')()\n\n"
            "    def _check_name(self): ...\n\n"
            "    def _check_size(self): ...\n\n"
            "    def _other(self): ...\n\n\n"
            "def loose(thing, kind):\n"
            "    return getattr(thing, '_check_' + kind)\n"
        )
        model = model_of({"m.py": source})
        sink = Sink()
        Uses(model, model.file("m.py"), sink).run()
        used = {to for kind, frm, to, res in sink.references if kind == "read" and res == "syntactic"}
        self.assertEqual(used, {"m::Validator::_check_name#method", "m::Validator::_check_size#method"})

    def test_what_runs_as_the_module_loads_is_marked_load(self):
        source = (
            "from __future__ import annotations\n\n\n"
            "LIMIT = 4\nOTHER = LIMIT * 2\n\n\n"
            "class Base: ...\n\n\n"
            "def register(n): ...\n\n\n"
            "@register(LIMIT)\n"
            "def make(x=LIMIT, y: Base = None):\n"
            "    return x * OTHER\n\n\n"
            "class Row(Base):\n"
            "    size = LIMIT\n"
            "    def m(self, z=OTHER):\n"
            "        return LIMIT\n"
        )
        model = model_of({"m.py": source})
        sink = Sink()
        Uses(model, model.file("m.py"), sink).run()
        loads = {(owner.split("::")[-1], to.split("::")[-1]) for _, owner, to in sink.loads}
        self.assertIn(("OTHER#const", "LIMIT#const"), loads)
        self.assertIn(("make#function", "LIMIT#const"), loads)
        self.assertIn(("make#function", "register#function"), loads)
        self.assertIn(("Row#type", "Base#type"), loads)
        self.assertIn(("size#field", "LIMIT#const"), loads)
        self.assertIn(("m#method", "OTHER#const"), loads)
        # The body of a function and an annotation of a file that defers them run later.
        self.assertNotIn(("make#function", "OTHER#const"), loads)
        self.assertNotIn(("m#method", "LIMIT#const"), loads)
        self.assertNotIn(("make#function", "Base#type"), loads)

    def test_a_decorator_that_reads_a_later_constant_is_a_use_while_loading_only_at_the_top_level(self):
        source = "def outer():\n    @deco(K)\n    def inner(): ...\n    return inner\n\n\nK = 1\n\n\ndef deco(k): ...\n"
        model = model_of({"m.py": source})
        sink = Sink()
        Uses(model, model.file("m.py"), sink).run()
        self.assertEqual(sink.loads, [])


if __name__ == "__main__":
    unittest.main()
