# lighthouse-store

The SQLite store: findings, judgments, signals and records. Layer L3. Never: engine.

The quality store: findings with their history in a local SQLite cache, and the judgments, suppressions and revisions on them in a committed, append-only judgment log.

**Depends on:** `lighthouse-model`, `lighthouse-protocol`.

## Entry points

- `Store`: open, record a run, query findings.
- `FindingRecord`, `Standing`, `StatusFilter`: a finding and whether a judgment stands on it.
- `NewJudgment`, `JudgmentRecord`, `SuppressionRecord`: what is recorded.
- `Records`: what the log (`.lighthouse/judgments.jsonl`) holds.
- `descriptors()`: schemas of the log records.

## Invariants

- The log is the only record of a judgment; the database (`.lighthouse/lighthouse.db`) holds what runs saw, not the judgments. One schema, no migrations: a database of another version is emptied, and what runs saw is gathered again.
- The log is append-only and committed with `merge=union`, so branches merge cleanly. Only `Store` writes it, under its write lock; `git` takes no lock.
- A judgment stands only under the meaning version it was given under; errors are never hidden by a judgment.
- Labels for learning: `fail` is positive, `pass` and `notApplicable` are negative, a `fail` kept by a suppression is its own target, an unjudged finding has none.

## Tests

`crates/lighthouse-store/tests/it`; `cargo test -p lighthouse-store`. Memory model in [docs/architecture.md](../../docs/architecture.md#memory-findings-judgments-and-the-feedback-loop).
