import ast
import unittest

from lang_python import api


class ApiTests(unittest.TestCase):
    def test_digest(self):
        def of(text):
            return api.digest(ast.parse(text), text)

        self.assertEqual(of("def f(x):\n    return x\n"), of("def f(x):\n    return x + 1\n"))
        self.assertNotEqual(of("def f(x):\n    pass\n"), of("def f(x, y):\n    pass\n"))
        self.assertNotEqual(
            of("class C:\n    def m(self):\n        self.a = 1\n"),
            of("class C:\n    def m(self):\n        self.b = 1\n"),
        )
        self.assertEqual(
            of("class C:\n    def m(self):\n        return 1\n"),
            of("class C:\n    def m(self):\n        return 2\n"),
        )
        self.assertEqual(
            of("class C:\n    def m(self):\n        self.a = 1\n        print(1)\n"),
            of("class C:\n    def m(self):\n        self.a = 1\n        print(2)\n"),
        )
        self.assertNotEqual(
            of("class C:\n    def m(self):\n        self.a = A()\n"),
            of("class C:\n    def m(self):\n        self.a = B()\n"),
        )
        self.assertNotEqual(
            of("class C:\n    def m(self, x):\n        return x\n"),
            of("class C:\n    def m(self):\n        return 1\n"),
        )
        self.assertNotEqual(api.digest(None, "def f(:\n"), api.digest(None, "def g(:\n"))

    def test_digest_empties_every_function_a_module_or_class_holds_and_leaves_the_tree(self):
        nested = (
            "if x:\n    def f():\n        BODY\nelse:\n    async def g():\n        BODY\n"
            "try:\n    class C:\n        if y:\n            async def m(self):\n                BODY\n"
            "except E:\n    def h():\n        BODY\nfinally:\n    pass\n"
            "match z:\n    case 1:\n        def i():\n            BODY\n"
            "class D:\n    class E:\n        def n(self):\n            BODY\n"
        )
        tree = ast.parse(nested.replace("BODY", "return 1"))
        before = ast.dump(tree, include_attributes=True)

        digest = api.digest(tree, "")

        self.assertEqual(digest, api.digest(ast.parse(nested.replace("BODY", "pass")), ""))
        self.assertEqual(before, ast.dump(tree, include_attributes=True))

    def test_comments_whitespace_and_docstrings_are_not_the_interface(self):
        def of(text):
            return api.digest(ast.parse(text), text)

        plain = "class C:\n    x = 1\n\ndef f(a):\n    return a\n"
        self.assertEqual(of(plain), of("# about\n" + plain.replace("x = 1", "x = 1  # one").replace("\n\n", "\n\n\n")))
        self.assertEqual(of(plain), of('"""The module."""\n' + plain.replace("x = 1", '"""The class."""\n    x = 1')))
        self.assertNotEqual(of(plain), of(plain.replace("x = 1", "x = 2")))
