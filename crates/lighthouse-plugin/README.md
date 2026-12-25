# lighthouse-plugin

The traits a plugin implements, `Plugin`, `LanguageProvider`, `Checker`, `Fixer` and `CelLibrary`, and the `Registry` that holds them. It knows neither rules nor configuration.

- The bundled packs implement the traits directly, plugin processes through [rpc](../lighthouse-rpc/README.md). Nobody behind the registry can tell them apart.
- An id starts with the name of its plugin and is registered once.
- `Models` is how a check asks a model. `FAIL_AT` is the one place that says from which probability on a subject fails.

Tests: `cargo test -p lighthouse-plugin`.
