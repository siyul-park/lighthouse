# lighthouse-spec

Reads and checks the documents people write: rules, attributes, packs and `lighthouse.toml`. It describes how a rule is checked and does not check anything; it knows no plugin.

- `Catalog` holds the rules in force: the bundled ones, those of the plugins, and over them those of the project.
- `Config` is `lighthouse.toml` with the settings of the machine.
- A document that is wrong is an error and is never skipped. The bundled rules are checked by the tests, not in each run.
- The meaning version of a rule is computed here. What enters it decides which judgments expire ([What a rule means](../../docs/rule-pipeline.md#what-a-rule-means)).
- `sources.yaml` names headings of `docs/principles` and `docs/workflow.md`; a test fails when one is gone.

Tests: `cargo test -p lighthouse-spec`.
