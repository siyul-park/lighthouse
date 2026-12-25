# lang-cel

CEL for Lighthouse, in two parts: the functions rules may call beyond those of the `cel` crate, and the language `cel`, which lets rules check the expressions in rule files. It is compiled into the binary.

- `libraries/` has one module for each library. A library registers exactly the functions its manifest lists; [CEL functions](../../docs/rules/cel-functions.md) is generated from the manifests.
- A function knows nothing of code or rules. What depends on a node is an [attribute](../../docs/rule-pipeline.md#attributes).
- `language/` indexes the regions injections select in YAML and TOML, never whole files. A project switches that on with `core/authoring` in `extends`.

Tests: `cargo test -p lang-cel`.
