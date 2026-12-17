# testing

The bundled declarative plugin of the testing rules: the public boundary, test organization and evidence. Its pack `testing` is in `rules/testing`, with the source map of its rules (`sources.yaml`) and the labels the local models learn from (`labels/`); the code that runs its checks is in `lighthouse-checks`.

**Layer.** Bundled: it has no process, the binary embeds `rules/` and compiles the checks in.

## Entry points

- `lighthouse-plugin.toml`: the manifest; `catalog = "rules"` names the catalog.
- `rules/testing/pack.yaml`: the pack and its sections.
- `rules/testing/sources.yaml`: the sentences the rules came from, each with its rules and the principles section that gives the reason, or why it has none.
- `labels/<name>.tsv`: reviewed findings per rule.

## Invariants

- Rule ids (`testing/<name>`) and uids never change.
