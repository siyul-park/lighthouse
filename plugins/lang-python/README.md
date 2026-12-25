# lang-python

Python for Lighthouse: it parses files with the `ast` and `symtable` of the interpreter it runs in and answers the [plugin protocol](../../docs/plugin-protocol.md). It uses the standard library only, runs as
`python3 -I`, and never imports or executes the project. What users see of it is in [Languages](../../docs/languages.md#python).

- `sdk/` is the server loop and knows no language; `sdk/wire.py` is generated (`python3 -I scripts/wire.py`) and checked in. `project/` resolves scopes and imports. The files named after a field of a fragment fill
  that field.
- A use on a value of unknown type is a `heuristic` reference to each member of that name, when there are at most eight, and always a `read`: a guess makes no caller.
- `self.name = …` declares a field, unless the class has a method of that name, as a property setter has.
- `implementation` marks what overrides a class of the project, the standard library or the builtins. A base from another package is not known.
- `getattr(self, f"_on_{kind}")` uses each member whose name starts with `_on_`.
- A unit imports all others: only an edit inside a function body leaves the other files alone.

## Code in documents

A fence is a module that uses the project from outside. Everything in it is private unless it has an `__all__`.

## Tests

`python3 -I -m unittest discover -s tests -t .` here. `crates/lighthouse-rpc/tests/conformance/python` holds the expected answers (`cargo test -p lighthouse-rpc`).
