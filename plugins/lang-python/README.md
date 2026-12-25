# lang-python

The Python language provider: parses each file with the `ast` of the interpreter that runs it, reads scopes from `symtable`, and speaks the plugin protocol on stdin and stdout.

## Role

**Layer.** Out-of-process Python plugin (Python 3.11 or newer, standard library only); depends on no package and no host crate. Built by `make plugins` into `target/plugins/lang-python`. It always runs in isolated mode (`python3 -I`): no user site, no `PYTHON*` environment, no script directory on `sys.path`; only its own package is added, by absolute path. Code of the project is parsed, never imported or executed.

## Modules

- `sdk/`: the JSON-RPC loop and its framing (`server.py`, `serve(provider)`), and the wire types and protocol version (`wire.py`, generated from the protocol schema by `scripts/wire.py` and checked in; `make lint` fails when it is stale). Nothing in it is about a language.
- `main.py`, `provider.py`: the entry, and the `Provider` with `manifest()` and `index(params)`; one request is one `Indexing`.
- `index.py`: one parsed file to one `Fragment`.
- `project/`: the files and import roots (`files.py`), parsed files (`model.py`), `symtable` scopes (`scopes.py`) and names resolved to declarations (`resolve.py`).
- Roles, named after the `Fragment` field they fill: `modules.py`, `symbols.py`, `references.py`, `functions.py` (with `flow.py`), `comments.py`, `regions.py`; `tree.py`, the syntax tree; and `extent.py`, `visibility.py`, `generated.py`.

## Attributes and capabilities

| Attribute | Source |
| --- | --- |
| `modules` | one per file; a package's `__init__.py` is its directory; `testOf` for test files: the module the file name points at, mirrored from a `tests/` directory (`tests/test_b.py` names the one module `b`), else the directory |
| `symbols` | functions, classes (`interface` for `Protocol`), methods, class and dataclass fields, the fields a method sets (`self.name = ...`, the first write declares it), `Enum` members, assignments, tests; `extent`, `doc` (PEP 257), `typeRef` of fields and `type` statements, `body` |
| `references` | `call`, `read`, `write`, `type`, `import`, each at its identifier; `implements` on the symbol; `semantic` where scopes, imports and annotations settle the name, `heuristic` where only the name is left to match, else `syntactic`; a call of what the project does not declare is `external` through its import (`pytest::mark::parametrize`) or `unresolved` (a builtin as written, a method by its name) |
| `functions` | flow, nesting, statements, parameters, returns, signature, `forwardsTo`, `implementation`, `constructs` |
| `tests` | `test_*` functions, `Test*` classes, `unittest.TestCase` methods, symbols of kind `test` |
| `comments` | the span of every comment (the host reads the `@generated` and `DO NOT EDIT` headers) |

Capabilities: `semantic-references` (partial: annotations, imports and local inference only), `calls`, `extent`, `overlays`, `source-ast`.

- `source-ast` is the tree of the file as it is written ([the envelope](../../docs/plugin-protocol.md#the-syntax-tree-of-a-code-host)).

## Project model

- Import roots: the project root, `src` where the layout says so, the package directories `pyproject.toml` declares statically (`[tool.setuptools]`, `[tool.hatch]`), and the directory above the topmost package of the importing file. Regular packages and modules win over PEP 420 namespace packages.
- Public means: no leading `_` (dunder names are public), or listed in the module's static `__all__` when it has one, or imported and listed in the `__all__` of a package `__init__.py` above it. A public name of a module whose path has an underscore component is `internal`; everything in a test file is `private`, and so is everything in a fence (an example nothing imports) unless the fence has its own `__all__`.
- `implementation` marks a method that fixes no contract of its own: a special method (`__repr__`, `__call__`), an override of a project base class, of a class of the standard library or of the builtins (read by importing the standard library module in the provider, never a project module or a third party), a method every other method of a project `Protocol` is matched by (PEP 544), and the module hooks `__getattr__` and `__dir__` (PEP 562). An override of a third-party base is not known without its `site-packages`.
- `self.name = ...` declares a field only when the class body, read whole, has no method of that name: a property setter is a use of the property.
- `getattr(self, f"_on_{kind}")` is a `syntactic` use of the members of the receiver's class whose names start with the literal part.
- A file the host cannot read as UTF-8 is `incomplete` (the host hands text, as it does for every language); the provider itself honours a PEP 263 coding cookie and a byte order mark when it reads a file.
- A use on a receiver of unknown type (an untyped parameter, `getattr`, a dynamic attribute) is a `heuristic` reference to every project member that bears the name, when at most eight do; a guessed call is stated as a `read`, so that no caller is counted by a guess. Third-party imports are `syntactic` (no `site-packages` lookup); the standard library is `semantic`.
- Syntax newer than the running interpreter, or any syntax error, is an `incomplete` entry (`line:col: message`); the file keeps an empty fragment. `.pyi` files, `testdata` and hidden directories get empty fragments.
- Only the options of the protocol exist: `[languages.python]` has no keys, and any key is an `incomplete` entry. The interpreter is the `python3` on `PATH`.

### Fences of host files

A `python`, `py`, `py3`, `python3` or `rusthon` fence of a Markdown file is a module of its own, analysed as `<dir>/.lighthouse-snippets/<file>.<n>/snippet.py`, that consumes the project from outside through the same import roots. A fence that is not valid Python is a notice. Names the prose defines are `heuristic` references to the project declarations that bear them, counted in one notice. The answer is in the coordinates of the fence; the host places it.

## Conformance

Goldens: `crates/lighthouse-rpc/tests/conformance/python`. Shared cases (the same name in every language plugin): `calls`, `comments`, `errors`, `extents`, `flow`, `generated`, `signatures`, `tests`, `visibility`. Own cases: `annotations`, `asyncs`, `imports`, `members`, `models`, `modulebody`, `namespaces`, `projects`, `references`, `roles`, `scopes`, `unicode`.

Not applicable: `events` (the provider reports no body events). Python has no counterpart of Go's `aliases`, `embedded`, `generics`, `layout`, `nomod`, `tags`, `wider` and `xtest`, so it has no case of those names.

## Build

`make plugins` copies the `lang_python` package to `target/plugins/lang-python`. `python3 -I scripts/wire.py` rewrites `lang_python/sdk/wire.py`.

## Tests

`python3 -I -m unittest discover -s tests -t .` from this directory (also under 3.13). `ruff format --check .` and `ruff check .` (rules `E`, `F`) lint the source. Protocol in [docs/plugin-protocol.md](../../docs/plugin-protocol.md).
