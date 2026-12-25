# core

The pack `core`: rules that need no knowledge of code, on file size, suppressions, rule files and formatting. It is compiled into the binary and has no code of its own; the checks run in
[lighthouse-checks](../../crates/lighthouse-checks/README.md). The rules are listed in [Rules](../../docs/rules.md).

- `rules/core/pack.yaml` lists the sections and their rules.
- `rules/core/authoring.yaml` is the shared configuration `core/authoring`, for projects that write rules: it checks the CEL in their rule files. `lighthouse rule create` adds it to `extends`.

A `uid` never changes: findings and judgments hang on it.

Tests: `lighthouse rule test 'core/*'`.
