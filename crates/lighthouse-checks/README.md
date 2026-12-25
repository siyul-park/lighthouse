# lighthouse-checks

Makes the `check` and `fix` of a rule run: it compiles them into a `Checker` and a `Fixer`, computes the attributes they read, and registers the bundled packs. It knows no particular language and no plugin that runs as a process.

- `registry()` gives the plugins of the bundled packs; `Checks::new` makes one from any catalog, also from the rules of a project.
- A native attribute is declared in `src/native/table.rs`, which says where it comes from and what it costs ([Where a value belongs](../../docs/rule-pipeline.md#where-a-value-belongs)).
- `cel` and `command` checks run here. A `model` check only selects its subjects here; the engine asks.

Tests: `cargo test -p lighthouse-checks`.
