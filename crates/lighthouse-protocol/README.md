# lighthouse-protocol

The wire between Lighthouse and its plugins: message types, framing, schema, and the loop a plugin in Rust runs. It depends on no other crate of the workspace, so a plugin needs only this one.

- [Plugin protocol](../../docs/plugin-protocol.md) is the specification, and says how to change it.
- `serve` runs a plugin; `language::LanguageProvider` is what a language implements, `HostProvider` what a document format does.
- `ROUTES` lists the methods.
- `hash`, `canonical` and `stats` are here because host and plugin must compute them alike, byte for byte.
- The bodies for models are those of the published APIs and are used as they are.

Tests: `cargo test -p lighthouse-protocol`.
