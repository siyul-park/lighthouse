# core

The bundled declarative plugin of the language-independent rules: size limits, source annotations, rule naming and the formats of configuration files. Its pack `core` is in `rules/core`; the code that runs its checks is in `lighthouse-checks`, and the plugin also provides the plain-text fallback language.

**Layer.** Bundled: it has no process, the binary embeds `rules/` and compiles the checks in.

## Entry points

- `lighthouse-plugin.toml`: the manifest; `catalog = "rules"` names the catalog.
- `rules/core/pack.yaml`: the pack and its sections; one directory per section holds the rules.
- `rules/core/authoring.yaml`: the shareable project `core/authoring`: where the CEL of Lighthouse's own resource files is (rules, packs, projects, recipes) as `injections`, and the `lang-yaml` and `lang-toml` plugins that host it. A project that writes rules extends it; `lighthouse init` and `rule create` add it.

## Invariants

- Rule ids (`core/<name>`) and uids never change: findings, judgments and docs links name them.
