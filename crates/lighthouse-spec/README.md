# lighthouse-spec

The kinds, the Catalog, the Project config and the CEL environment. Layer L1. Never: plugins and libraries.

The spec kinds (Rule, Pack, Project, check and fix specs, params schema) and the `Catalog` that loads, layers and validates them.

**Depends on:** `lighthouse-model`, `lighthouse-process`, `lighthouse-protocol`.

## Entry points

- `Catalog`: `bundled()`, `load`, `overlay` (the project layer over the bundled one), `load_local`.
- `Rule`, `Pack`, `Section`: the documents of the catalog; `Rule::reference()` gives the protocol `RuleRef`.
- `Check`, `CheckKind` (cel, command, rpc, model) and `Fix`, `FixKind`: how a rule is checked and fixed.
- `Config`: `lighthouse.toml` (rule levels, overrides, plugins, languages, model bindings).
- `descriptors()`: the JSON Schema of every kind defined here.

## Invariants

- The bundled catalog is compiled into the binary and must load; a rule that fails validation is an `Error`, never skipped.
- Spec only describes; the bridge from a catalog rule to the engine's `Rule` lives in checks.
- Kinds live here, their envelope and formats in model; docs rendering lives in report.
- A rule's meaning version hashes its requirement, severity, scope and params, never its `check`; changing those stops judgments from standing.

## Tests

`crates/lighthouse-spec/tests/it`, fixtures in `tests/sources`; `cargo test -p lighthouse-spec`.
