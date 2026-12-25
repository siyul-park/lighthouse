# lighthouse-store

Remembers: the judgments in a log that is committed, and in a local SQLite database what checks saw and what sessions said. It does not know the engine.

- `Store` opens both, records a run and answers queries.
- `.lighthouse/judgments.jsonl` is the only record of a judgment. Lines are only added, only by `Store`, under its lock.
- `.lighthouse/lighthouse.db` can be deleted. A database with another schema version is emptied; there are no migrations.
- `Standing` says whether a judgment holds for a finding ([What a judgment does](../../docs/judgments.md#what-a-judgment-does)).

Tests: `cargo test -p lighthouse-store`.
