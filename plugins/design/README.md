# design

The bundled declarative plugin of the design decisions: naming, functions, types and APIs, errors, comments, file order, dependency direction and concurrency. Its pack `design` is in `rules/design`, with the source map of the rules (`sources.yaml`) and the labels the local models learn from (`labels/`); the code that runs its checks is in `lighthouse-checks`.

**Layer.** Bundled: it has no process, the binary embeds `rules/` and compiles the checks in.

## Entry points

- `lighthouse-plugin.toml`: the manifest; `catalog = "rules"` names the catalog.
- `rules/design/pack.yaml`: the pack and its sections.
- `rules/design/sources.yaml`: the sentences the rules came from, each with its rules and the principles section that gives the reason, or why it has none.
- `labels/<name>.tsv`: reviewed findings per rule (`fingerprint repo location verdict reason`).

## Invariants

- Rule ids (`design/<name>`) and uids never change.
