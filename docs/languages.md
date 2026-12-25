# Languages

This page says what Lighthouse knows of each language: what it needs, which options it has, and what it does not see. A rule is not run for a language that cannot
report what the rule reads; a notice says so.

| | Go | Rust | TypeScript, JavaScript | Python |
| --- | --- | --- | --- | --- |
| Plugin | `lang-go` | `lang-rust` | `lang-typescript` | `lang-python` |
| Needs | the `go` of the project | nothing | Node 24 or newer | `python3` 3.11 or newer |
| Reads code with | `go/packages`, `go/types` | `syn`, and name resolution of its own | the TypeScript compiler, 6.0.3, its own | `ast` and `symtable` |
| References are | exact: resolved by types | a lower bound: resolved by names | exact, as far as the types are known | exact where scopes, imports and annotations settle them |
| Runs code of the project | no | no | no | no |
| A test file is | `*_test.go` | in `tests/` or `benches/`, or `tests.rs` | `*.test.*`, `*.spec.*`, in `__tests__/` | `test_*.py`, `*_test.py`, `conftest.py`, in `tests/` or `test/` |
| A test is named | `TestGet`; `TestGet_Missing` is a second test of `Get` | `get` | by its title | `test_get` |
| Leaves out | `testdata/`, `vendor/`, names that start with `.` or `_` | `target/` | `node_modules/` | `__pycache__/`, `site-packages/`, `.venv/` |
| An edit checks again | the package; those that import it when what they see changes | the crate; all when more than the body of a function changes | the file; those that import it when what they see changes | the file; all when more than the body of a function changes |

YAML, TOML and Markdown (`lang-yaml`, `lang-toml`, `lang-markdown`) have no symbols. Rules about files and comments apply to them, and code inside them can be
checked with [injections](configuration.md#code-inside-documents). CEL is built in.

## Options

```toml
[spec.languages.go]
tags = ["integration"]
env = { GOOS = "linux" }

[spec.languages.rust]
unpublished = "public"
```

| Language | Option | Meaning | Default |
| --- | --- | --- | --- |
| Go | `tags` | build tags | none |
| Go | `env` | variables for `go`, such as `GOOS` | `GOTOOLCHAIN=local`: no toolchain is downloaded |
| Go | `go` | the `go` to use, a path or a name | the one on `PATH` |
| Go | `small_interfaces` | also count the implementations of interfaces with one method, which most types satisfy by accident | `false` |
| Rust | `unpublished` | what `pub` means in a library with `publish = false`: `public`, `internal`, or `auto`: public when another package of the project depends on it | `auto` |
| all | `testNaming` | how a test is named after what it tests: `prefix`, `snakeCase`, `variants`, `ancestors` | as in the table above |

TypeScript and Python read `tsconfig.json`, `jsconfig.json`, `package.json` and `pyproject.toml` and have no other option. An option that does not exist makes the check incomplete.

## Go

- One build is analyzed. Files it leaves out, for another `GOOS` for example, are named in a notice; set `env` or `tags` to see them.
- A project may hold several modules. As in a build, `go` downloads a module that is not in its cache; one it cannot get, offline for example, makes the check incomplete.
- Exported names are public, those below `internal/` are internal, and those of a `main` package are private.
- A package that does not type-check is incomplete.

## Rust

Lighthouse does not run cargo or the compiler. It follows `mod`, `use` and `impl` itself, which has limits:

- A method call is resolved when the type of its receiver is written in the code: `self`, a typed parameter or `let`, a field, the result of a function with a declared type.
  Otherwise the methods of that name count as possibly used, when at most three private ones, or eight `pub` ones, share the name.
- Macros are not expanded. Calls in the arguments of `println!`, `vec!` and the like are seen, those in `macro_rules!`, derives and `include!` are not; a notice counts them.
- Every `cfg` branch is read. A file that no target reaches is named in a notice.

`pub` is public when every module above it is, or a public `use` exports it; else it is internal. In binaries, tests, examples and benches everything is private.

## TypeScript and JavaScript

- A file belongs to the nearest `tsconfig.json` or `jsconfig.json`, else to a default project. JavaScript is analyzed whatever `allowJs` says. Install the packages of the
  project, or the types that come from them are unknown.
- A call on a value of type `any` or of a package without types is known by its name only.
- An exported name is public, or internal when `package.json` says `"private": true`.
- A syntax error makes the file incomplete; a type error does not.
- A `.d.ts` file is read for its types and has no symbols for rules; rules about whole files, such as `core/formatted`, still check it.

## Python

- A name is resolved through scopes, imports, classes and annotations. A use on a value of unknown type counts as a possible use of every member of that name, when there are at most eight.
- Imports resolve from the root of the project, from `src/`, from the package directories in `pyproject.toml`, and from above the package of the file.
- A name without a leading `_` is public. A static `__all__` decides for its module.
- Nested functions count as part of the function around them.
- A `.pyi` file has no symbols for rules; rules about whole files, such as `core/formatted`, still check it.
