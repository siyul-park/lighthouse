import os
import tempfile
import unittest

from lang_python.project import Project, declared_roots, decode
from lang_python.project.files import is_stub


def project(files: dict[str, str]) -> Project:
    with tempfile.TemporaryDirectory() as root:
        return Project(root, files)


class FilePathTests(unittest.TestCase):
    def test_is_stub(self):
        self.assertTrue(is_stub("pkg/a.pyi"))
        self.assertFalse(is_stub("pkg/a.py"))


class ProjectTests(unittest.TestCase):
    def test_project_read(self):
        found = project({"a.py": "x = 1\n"})
        self.assertEqual(found.read("a.py"), "x = 1\n")
        self.assertIsNone(found.read("missing.py"))

    def test_project_host(self):
        found = project({})
        self.assertIsNone(found.host("missing.py"))
        self.assertEqual(Project("/nowhere", {"a.py": "x\r\n"}).host("a.py"), b"x\r\n")

    def test_project_host_opens_regular_files_only(self):
        with tempfile.TemporaryDirectory() as root:
            os.mkfifo(os.path.join(root, "pyproject.toml"))
            self.assertIsNone(Project(root, {}).host("pyproject.toml"))

    def test_project_read_prefers_overlays_and_reads_regions(self):
        with tempfile.TemporaryDirectory() as root:
            found = Project(root, {"a.py": "overlay\n"}, {"snip/snippet.py": "fence\n"})
            self.assertEqual(found.read("snip/snippet.py"), "fence\n")
            self.assertEqual(found.read("a.py"), "overlay\n")

    def test_an_emptied_overlay_of_pyproject_declares_no_roots(self):
        with tempfile.TemporaryDirectory() as root:
            with open(os.path.join(root, "pyproject.toml"), "w", encoding="utf-8") as handle:
                handle.write('[tool.setuptools]\npackage-dir = {"" = "lib"}\n')
            files = {"lib/pkg/__init__.py": ""}
            self.assertIsNotNone(Project(root, files).find("pkg"))
            self.assertIsNone(Project(root, {**files, "pyproject.toml": ""}).find("pkg"))

    def test_project_modules(self):
        found = project({"pkg/__init__.py": "", "pkg/a.py": "", "pkg/a.pyi": "", "b.py": ""})
        self.assertEqual(found.modules, {"pkg", "pkg/a", "b"})

    def test_project_find(self):
        found = project(
            {"pkg/__init__.py": "", "pkg/a.py": "", "ns/b.py": "", "src/lib/mod.py": "", "pyproject.toml": ""}
        )
        self.assertEqual((found.find("pkg.a").module, found.find("pkg.a").is_package), ("pkg/a", False))
        self.assertEqual((found.find("pkg").rel, found.find("pkg").is_package), ("pkg/__init__.py", True))
        namespace = found.find("ns")
        self.assertEqual((namespace.module, namespace.rel, namespace.is_package), ("ns", None, True))
        self.assertEqual(found.find("lib.mod").rel, "src/lib/mod.py")
        self.assertIsNone(found.find("nowhere"))

    def test_project_find_looks_beside_the_importing_script_first(self):
        found = project({"tool/util.py": "", "util.py": "", "tool/run.py": ""})
        self.assertEqual(found.find("util", "tool/run.py").rel, "tool/util.py")
        self.assertEqual(found.find("util").rel, "util.py")

    def test_project_find_relative(self):
        found = project({"pkg/__init__.py": "", "pkg/a.py": "", "pkg/sub/__init__.py": "", "pkg/sub/b.py": ""})
        self.assertEqual(found.find_relative("pkg/sub/b.py", 1, None).module, "pkg/sub")
        self.assertEqual(found.find_relative("pkg/sub/b.py", 2, "a").module, "pkg/a")
        self.assertIsNone(found.find_relative("pkg/sub/b.py", 1, "missing"))
        self.assertIsNone(found.find_relative("pkg/a.py", 4, "x"))

    def test_project_relative_path(self):
        found = project({})
        self.assertEqual(found.relative_path("pkg/sub/b.py", 2, "a.c"), "pkg/a/c")
        self.assertEqual(found.relative_path("pkg/sub/b.py", 1, None), "pkg/sub")
        self.assertEqual(found.relative_path("b.py", 1, None), ".")


class DeclaredRootsTests(unittest.TestCase):
    def test_declared_package_dirs_of_setuptools_and_hatch(self):
        data = {
            "tool": {
                "setuptools": {"package-dir": {"": "lib"}},
                "hatch": {"build": {"targets": {"wheel": {"packages": ["python/pkg"]}}}},
            }
        }
        self.assertEqual(declared_roots(data), ["lib", "python"])

    def test_declared_package_dirs_of_find_where_and_hatch_sources(self):
        data = {
            "tool": {
                "setuptools": {"packages": {"find": {"where": ["src", 3]}}},
                "hatch": {"build": {"sources": ["lib"], "packages": ["flat"]}},
            }
        }
        self.assertEqual(declared_roots(data), ["src", "lib"])
        self.assertEqual(declared_roots({"tool": {"hatch": {"build": "nonsense"}}}), [])
        self.assertEqual(declared_roots({}), [])

    def test_source_bytes_honour_coding_cookies_and_byte_order_marks(self):
        self.assertEqual(decode("﻿x = 1\r\n".encode("utf-8")), "x = 1\n")
        # Only the mark that starts the file: the host reads comments by their places in it.
        self.assertEqual(decode("x = '\ufeff'  # \ufeff\n".encode()), "x = '\ufeff'  # \ufeff\n")
        self.assertEqual(decode("# -*- coding: latin-1 -*-\nx = 'é'\n".encode("latin-1")).splitlines()[1], "x = 'é'")


if __name__ == "__main__":
    unittest.main()
