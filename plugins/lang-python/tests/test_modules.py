import unittest

from lang_python.modules import directory_of, is_private_module, module_path, tested_module
from lang_python.project import Project


def tested(module: str, known: frozenset[str], tests: frozenset[str] | None = None) -> str | None:
    """`tested_module` in a project of the modules `known`; by default the host takes what lies in a `tests`
    directory for tests."""
    if tests is None:
        tests = frozenset(m for m in known if "tests" in m.split("/")[:-1])
    listed = [m + ".py" for m in known]
    project = Project("/nonexistent", {}, listed=listed, tests=[m + ".py" for m in tests])
    return tested_module(module, project.modules, project.sources)


class ModulesTests(unittest.TestCase):
    def test_module_path(self):
        self.assertEqual(module_path("pkg/mod.py"), "pkg/mod")
        self.assertEqual(module_path("pkg/__init__.py"), "pkg")
        self.assertEqual(module_path("__init__.py"), ".")
        self.assertEqual(module_path("pkg/mod.pyi"), "pkg/mod")

    def test_tested_module(self):
        known = frozenset({"a/b", "a/c", "x/shape", "y/shape", "tests/test_b", "a/tests/test_c"})
        self.assertEqual(tested("a/test_b", known), "a/b")
        self.assertEqual(tested("a/c_test", known), "a/c")
        self.assertIsNone(tested("a/other", known))
        self.assertIsNone(tested("a/test_missing", known))

    def test_tested_module_of_a_tests_directory_mirrors_the_layout_beside_it(self):
        known = frozenset({"pkg/core", "pkg/sub/core", "x/shape", "y/shape", "tests/test_core"})
        self.assertEqual(tested("pkg/tests/test_core", known), "pkg/core")
        self.assertEqual(tested("tests/sub/test_core", known), "pkg/sub/core")
        # `shape` is in two packages, so the name alone does not say which one.
        self.assertIsNone(tested("tests/test_shape", known))
        self.assertEqual(tested("x/tests/test_shape", known), "x/shape")
        self.assertIsNone(tested("tests/test_core", known | {"other/core"}))

    def test_a_mirrored_name_that_is_itself_a_test_is_no_candidate(self):
        known = frozenset({"pkg/shape", "lib/shape"})
        self.assertIsNone(tested("tests/test_shape", known))
        self.assertEqual(tested("tests/test_shape", known, frozenset({"pkg/shape"})), "lib/shape")
        self.assertIsNone(tested("tests/test_shape", known, known))
        self.assertIsNone(tested("pkg/tests/test_shape", known, frozenset({"pkg/shape"})))

    def test_a_stub_that_is_a_test_leaves_its_implementation_a_source(self):
        listed = ["pkg/shape.py", "pkg/shape.pyi"]
        project = Project("/nonexistent", {}, listed=listed, tests=["pkg/shape.pyi"])
        self.assertEqual(tested_module("tests/test_shape", project.modules, project.sources), "pkg/shape")

    def test_directory_of(self):
        self.assertEqual(directory_of("pkg/tests/test_a"), "pkg")
        self.assertEqual(directory_of("tests/test_a"), ".")
        self.assertEqual(directory_of("pkg/test_a"), "pkg")
        self.assertEqual(directory_of("test_a"), ".")

    def test_is_private_module(self):
        self.assertTrue(is_private_module("pkg/_impl/mod"))
        self.assertTrue(is_private_module("_vendor"))
        self.assertFalse(is_private_module("pkg/__main__"))
        self.assertFalse(is_private_module("pkg/mod"))


if __name__ == "__main__":
    unittest.main()
