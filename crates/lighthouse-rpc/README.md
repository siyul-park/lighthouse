# lighthouse-rpc

The process-plugin adapter, wire to core. Layer L2. Never: engine.

Providers that run as processes: discovers and starts plugin processes, adapts them to `Plugin` and `ModelClient` over the protocol, and runs a model that is any program.

## Entry points

- `register`: starts every plugin `lighthouse.toml` lists and puts it in the `Registry`.
- `listed`: the manifests of the plugins a project lists, read without starting them; `search_dirs`, `discover`, `load`: finding and reading any `lighthouse-plugin.toml`.
- `RpcPlugin`: `connect` runs the handshake; `languages()` and the models it offers.
- `CommandModel`: a `ModelClient` over a program that reads System One on stdin (classification), or a brief as plain text (edit).
- `Provides`, `Runtime`, `PluginSpec`: the manifest kind; `descriptors()` gives its schema.

## Invariants

- Only listed plugins start; manifests of unlisted plugins are never run and, when broken, ignored.
- An id found in two places, or also built in, is an error and nothing starts.
- A process that crashes, times out or answers wrongly during `initialize` is `incomplete`, not a configuration error; later calls fail fast.
- `comments.rs` joins the comments a provider lexed, attaches them and draws the extents over them, for every language ([the rule](../../docs/plugin-protocol.md#comments)).
- `stamp.rs` tells one build of a plugin from another (its program, the files of its directory, the files of the project its arguments name): the one identity of what a plugin answered, in the graph, in the kept `initialize` and in a warm server. A command is stamped as the file the `PATH` of its process finds. A build that cannot be identified keeps no answer.
- `regions.rs` names the regions of host files on the wire and places each answer in its host file.
- `convert.rs` is the one place wire types become model types; the protocol `VERSION` and identity must match exactly.
- A `command` model runs a program, with your privileges, like a build script.

## Tests

`crates/lighthouse-rpc/tests/it`; `cargo test -p lighthouse-rpc` (builds the plugins it runs; without a Go toolchain the Go cases skip unless `CI` is set). Golden fixtures for both language plugins are in `tests/conformance`; regenerate with `UPDATE_GOLDEN=1 cargo test -p lighthouse-rpc conformance`.
