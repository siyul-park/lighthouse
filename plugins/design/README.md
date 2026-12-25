# design

The pack `design`: naming, functions, types, errors, comments, order in files, dependencies and concurrency. It is compiled into the binary and has no code of its own; the checks run in
[lighthouse-checks](../../crates/lighthouse-checks/README.md). The rules are listed in [Rules](../../docs/rules.md).

- `rules/design/pack.yaml` lists the sections and their rules.
- `rules/design/sources.yaml` says for each sentence the rules came from which rule covers it and which section of the [principles](../../docs/principles) gives the reason.
- `labels/<rule>.tsv` holds reviewed findings, by which `lighthouse rule eval` measures the rule.

A `uid` never changes: findings and judgments hang on it.

Tests: `lighthouse rule test 'design/*'`.
