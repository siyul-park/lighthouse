# lighthouse-session

The operations on a project that every frontend offers, and the place where all other crates are wired together: load, check, fix, review, write rules, train models. It does not read arguments and does not print.

- `Session::load` reads the configuration, the rules and the plugins of a project.
- `Warm`: a project kept loaded, whose checks and fixes share one engine.
- `review`, `rules`, `model`, `signal` and `docs` hold the operations of the commands of those names.
- A judgment is the same record whether it comes from the command line, MCP or a hook.
- A rule is written only after it loads and all its examples pass.
- Frontends find the types they need here and import no lower crate for them.

Tests: `cargo test -p lighthouse-cli`, which runs the operations from end to end.
