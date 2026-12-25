# lighthouse-graph

Remembers results and knows when they no longer hold. It is the only cache of analysis in Lighthouse, and it knows nothing of rules or code; it depends on no other crate of the workspace.

A result is a `Query`: a pure function of `Input`s and of other queries. While it runs, the graph records what it reads. In the next `Revision` it runs again only when something it
read has another value; when it then gives the same value as before, whatever read it does not run. The model is that of Salsa and of the verifying traces of Bazel.

- `Graph` computes and answers; `commit` writes what is worth keeping to `graph.db`.
- An `Input` has a `Durability`: how rarely it changes. What rests on rarely changing inputs only is not even looked at.
- An input or a query keeps three earlier values besides the current one, so going back to one of those states runs nothing.
- A query must read everything through the graph. A clock, the environment or a file read directly makes it wrong without a sign.
- `db` opens the databases in `.lighthouse/cache/` and keeps them small.

Tests: `cargo test -p lighthouse-graph`.
