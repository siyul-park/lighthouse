# lang-toml

TOML for Lighthouse: it parses files with `toml_edit` and gives the host their [syntax tree](../../docs/plugin-protocol.md#syntax-trees), from which
[injections](../../docs/configuration.md#code-inside-documents) select code. It reports comments and no symbols.

- The tree is the root table. A date, `inf` and `nan` are strings of their source text.
- Comments come from the decorations `toml_edit` keeps.
- A string that cannot be mapped to its exact bytes makes the file incomplete: a wrong place is worse than none.

Tests: `cargo test -p lang-toml`.
