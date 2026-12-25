# lang-rust

The Rust language provider: reads sources with `syn`, resolves names through its own module tree, and speaks the plugin protocol on stdin and stdout.

## Role

**Layer.** Out-of-process plugin; depends on `lighthouse-protocol` and its own libraries, never on a host crate. It implements `lighthouse_protocol::language::LanguageProvider` and is served by `language::serve`.

**Pack.** The plugin also provides the rule pack `rust` (`rules/rust/`, named by `spec.catalog` in the manifest). The host reads it without starting the process, so listing `lang-rust` in `plugins` makes `rust/recommended` available to `extends`; `make plugins` copies `rules/` next to the binary.

## Modules

- `main.rs`: the entry; `provider.rs`: the `Provider` (manifest, `index`) and the packages of a request.
- `index.rs` (with `index/types.rs`): the fragment of one file; `cache.rs`: the fragment cache.
- `project.rs`, `project/cargo.rs`: the module tree of every crate target of the packages a request asks for and of those they depend on, and the packages from `Cargo.toml`.
- `names.rs`, `names/` (declare, resolve, query): what every module declares and imports, and path resolution.
- `functions.rs`: one function body, with `functions/references.rs` (calls and references), `functions/flow.rs` and `functions/signature.rs`.
- `extent.rs`, `visibility.rs`, `comments.rs`, `tests.rs`, `regions.rs`: the roles named after what they fill; `syntax.rs` and `macros.rs` are the syn helpers they share.
- `tree.rs`: the syntax tree of a file.

## Attributes and capabilities

| Attribute | Source |
| --- | --- |
| `modules` | one per module of every crate target, named by its path from the crate root |
| `symbols` | functions, methods, types, interfaces (traits), fields, variants, constants, variables (statics), tests; `extent`, `doc`, `optional` and `typeRef` of fields and type aliases; `body` |
| `references` | `call`, `read`, `write`, `type`, `import`, each at its identifier; `implements` on the symbol; `syntactic` or `heuristic` where names are not settled; every other call as written: `external` through `use` (`std::mem::swap`) or `unresolved` (a method by its name, a macro with its `!`) |
| `functions` | flow, nesting, statements, signature, `forwardsTo`, `implementation`, `constructs` |
| `tests` | `#[test]` and its framework variants, in unit and integration targets |
| `comments` | the span of every comment (the host reads the `@generated` header) |

Capabilities: `calls`, `extent`, `overlays`, `source-ast`.

- `source-ast` is the tree of the file as `syn::visit` walks it, with the strings of the tokens it does not ([the envelope](../../docs/plugin-protocol.md#the-syntax-tree-of-a-code-host)). A string that is not where the parser says makes the file incomplete.

## Project model

- Names are resolved syntactically and macros are never expanded, so references are a lower bound. A method called through a receiver of unknown type is a `heuristic` reference to every non-`pub` method of that name, which counting rules ignore; resolving it differently makes rules report code with unseen callers.
- Cargo is never run: no build script, no network, no lock file needed.
- The cache keys a file by its text and a digest of what other files and manifests contribute; a body edit re-analyzes one file, any other change misses everything.
- A file that does not parse is an `incomplete` entry.
- A change to the wire goes through protocol `VERSION` and the other providers in the same commit.

### Fences of host files

A Rust fence of a Markdown file is a unit of its own, as rustdoc reads a doctest: a crate that uses the crate around the file from outside, so `use <crate>::` paths are references to that crate's public symbols. The crate is the library of the nearest `Cargo.toml` with a `[package]`; without one only the standard library resolves.

- A fence that parses as items stays as it is; statements are the body of a `fn main`. The added `fn main` and rustdoc's hidden lines (a `#` alone or followed by a space; `##` shows a `#`) are compiled and declare nothing on the page: a symbol starting on one is left out with what names it, and what it or the added `fn main` calls is the module's. A reference on a hidden line stays.
- `context.crate = "<module file>"` makes the fence code inside that module, where `crate::` and `super::` resolve; its symbols live in a module of their own.
- A fence that is not valid Rust is a notice; one that uses names the project does not hold is counted in one notice and its references stay syntactic. Neither is a gap.
- `edition20xx` of the info string (`context.info`) sets the edition of a fence; a fence without it has the edition of the crate around it, 2015 without one. The `edition` attribute of the host file is the one its fences agree on, and fences that disagree are a notice. syn reads every edition the same.

## Conformance

Goldens: `crates/lighthouse-rpc/tests/conformance/rust`. Shared cases (the same name in every language plugin): `calls`, `comments`, `errors`, `extents`, `flow`, `generated`, `signatures`, `tests`, `visibility`. Own cases: `bins`, `editions`, `guesses`, `impls`, `layout`, `macros`, `modules`, `private-traits`, `reexports`, `traits`, `support`, `unpublished`, `workspace`.

## Build

`make plugins` builds `target/plugins/lang-rust` (`cargo build --release -p lang-rust`).

## Tests

`plugins/lang-rust/tests/it`; `cargo test -p lang-rust`. Protocol in [docs/plugin-protocol.md](../../docs/plugin-protocol.md).
