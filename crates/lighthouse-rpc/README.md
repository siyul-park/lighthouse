# lighthouse-rpc

Starts the plugins a project lists and makes each one look like a plugin inside the binary. It does not know the engine.

- `register` finds, starts and registers them. A plugin that is not listed is never run.
- `convert` is the only place where types of the wire become types of the code model.
- `comments` joins and attaches comments, `regions` places the answers about code in documents: both alike for every language.
- `stamp` tells one build of a plugin from another. Kept answers hang on it; a build that cannot be told apart keeps none.
- `CommandModel` runs a program as a model.
- A plugin that fails while it starts leaves the run incomplete; one that cannot be started is an error of the configuration.

Tests: `cargo test -p lighthouse-rpc`. It builds the plugins and needs their toolchains. `UPDATE_GOLDEN=1 cargo test -p lighthouse-rpc conformance` writes the expected answers again; read the diff.
