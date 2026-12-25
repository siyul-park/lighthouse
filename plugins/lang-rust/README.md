# lang-rust

Rust for Lighthouse: it reads sources with `syn`, resolves names itself, and answers the [plugin protocol](../../docs/plugin-protocol.md). It never runs cargo or the compiler. It brings the pack `rust`.
What users see of it is in [Languages](../../docs/languages.md#rust).

- `project.rs` finds the packages, targets and modules, `names.rs` resolves paths, `functions.rs` reads a body, `index.rs` makes the fragment of a file.
- References are a lower bound. A method on a receiver of unknown type is a `heuristic` reference to the methods of that name, unless more than three private or eight `pub` ones share it. To resolve it in another way would make rules report code that has callers.
- A unit is a crate and imports all others: only an edit inside a function body leaves the other crates alone.
- The trait and its arguments are part of the id of a method (`m::Meters::From<f64>::from`), so that impls do not collide.
- A `#[cfg(test)]` module is a module of its own, with `testOf`.
- The strings in the tokens of a macro are in the syntax tree, also where nothing else of them parses.

## Code in documents

A fence is read as rustdoc reads a doctest: a crate that uses the library around the file from outside.

- Statements get a `fn main`. That and the lines rustdoc hides, which start with `#` and a space, declare nothing.
- `context.crate = "<module file>"` puts the fence inside that module.
- `edition20xx` in the info string sets the edition, else it is that of the crate.

## Tests

`cargo test -p lang-rust`. `crates/lighthouse-rpc/tests/conformance/rust` holds the expected answers (`cargo test -p lighthouse-rpc`).
