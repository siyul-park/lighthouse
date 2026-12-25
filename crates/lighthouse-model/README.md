# lighthouse-model

The data shapes all crates share, and how a document is read and written. It has no process, no network, no store, and knows no rule.

- `ucm` is the code model: project, symbol, reference, fragment, and the edits of a fix. `Project::merge` joins the fragments of the plugins.
- Outside `ucm` nothing knows the code model: findings, fingerprints, judgments, suppressions, positions and exit codes.
- `Resource` is the envelope of every document, `apiVersion`, `kind`, `metadata`, `spec`; the kinds themselves are defined in spec, store and rpc.
- `write_atomic` is the one way to write a file: readers see the old one or the new one, and it refuses a symbolic link.
- Changing how a `Fingerprint` is computed orphans every finding and judgment there is.
- Terms such as `SymbolKind` are those of the [protocol](../lighthouse-protocol/README.md); a new one changes the wire.

Tests: `cargo test -p lighthouse-model`.
