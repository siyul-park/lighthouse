# lighthouse-checks

The cel and command checks, the bundled pack plugins and the composition logic. Layer L2. Never: a concrete plugin.

The checks of the bundled rule packs and the machinery that compiles a rule's `check` and `fix` into a `Checker` and a `Fixer`.

**Depends on:** `lighthouse-model`, `lighthouse-plugin`, `lighthouse-process`, `lighthouse-protocol`, `lighthouse-spec`.

## Entry points

- `registry()`: one `Declarative` plugin per pack of the bundled catalog.
- `Declarative::from_catalog`: the rules and fixers of one pack (also used for the project's own layer).
- `reach`: how far a rule's attributes and functions reach, which keys the result cache.
- `metrics`, `layout`: the measures of a function; the declaration order and owner vocabulary the ordering checks share.
- `command`: wrapped linters (SARIF in, findings out).
- `probe`: test hook, hidden from the docs.

## Invariants

- A rule's `Reach` is the greatest of what its expressions mention. An attribute or function missing from `reach.rs` fails a test; declaring one too narrow means a stale cached result.
- A `cel` check selects a subject kind (`symbol`, `function`, `reference`, `module`, `file`, `test`) and flags it when `where` is true; severity, scope and evidence come from the rule.
- Check kinds `cel` and `command` run here; `model` is agent review.
- Plugin and rule ids are the packs' own; `registry()` refuses an invalid bundled plugin.

## Tests

`crates/lighthouse-checks/tests/it`; `cargo test -p lighthouse-checks`.
