# lang-yaml

YAML for Lighthouse: it parses files with `saphyr` and gives the host their [syntax tree](../../docs/plugin-protocol.md#syntax-trees), from which
[injections](../../docs/configuration.md#code-inside-documents) select code. It reports comments and no symbols.

- Values are those of the core schema of YAML 1.2. `.inf` and `.nan` stay text.
- The tree is `{"kind": "Stream", "documents": […]}`. An alias to a string points to its anchor.
- The parser drops comments, so `comments.rs` finds them in the text outside the values.
- A string that cannot be mapped to its exact bytes makes the file incomplete: a wrong place is worse than none.

Tests: `cargo test -p lang-yaml`.
