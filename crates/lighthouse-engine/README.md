# lighthouse-engine

One run over a project: index the files, run the rules, apply the directives in the code, ask the models, make the fixes. It knows neither the store nor a language nor a rule: it is given the registry and the catalog.

- `Engine::check` gives a `Run`: findings, what is open for review, what is incomplete. `check_overlaid` does the same with some texts in memory.
- `Engine::fix` is the only code that writes to the project ([What happens to a fix](../../docs/fixer-spec.md#what-happens-to-a-fix)). It writes a file only if it still is what was read.
- `RuleTester` runs the examples of rules, each as a project of its own.
- Everything a result depends on is read through the [graph](../lighthouse-graph/README.md). What is read another way is not seen to change, and a stale result follows.
- `cache::Cache` keeps the answers of models and the shown fixes. In doubt it asks again.

Tests: `cargo test -p lighthouse-engine`.
