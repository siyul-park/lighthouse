# lighthouse-session

The composition root and the per-command wiring (check, fix, model, signal, hooks logic). Layer L4. Never: terminal I/O.

The operations every frontend shares, and the composition root that wires store, engine, checks, rpc, report and ml: load a project, check and remember it, fix, review, test and author rules, validate specs, evaluate and train models, write the agent skill.

**Depends on:** `lang-cel`, `lighthouse-checks`, `lighthouse-engine`, `lighthouse-ml`, `lighthouse-model`, `lighthouse-plugin`, `lighthouse-process`, `lighthouse-protocol`, `lighthouse-report`, `lighthouse-rpc`, `lighthouse-spec`, `lighthouse-store`.

## Entry points

- `Session::load`, `find_in`, `catalog`, `registry`: the configuration, the catalog layers and the plugins of a project, found from a directory without changing the process's. What of the user's own they read is the `environment::User` they are given.
- `check`, `Checked::render`, `Checked::report`, `fix::run`: run, narrow the report, remember the run.
- `Warm`: a project kept loaded, whose checks and fixes share one engine.
- `review::{list, show, history, prune, resolve}`: judgments through the store.
- `create_rule`, `replace_rule`, `test_rules`, `validate_paths`: authoring.
- `model::{eval, train, rebuild, attach, detach, list}`: models (they feed ml and convert store records for it). One store (the first repository's) keeps the datasets and models of a run over several.
- `baseline`: what a hook reports, the findings the agent's session introduced.
- `skill_for`, `pack_docs`, `configured_docs`, `contained`: the skill, the reference pages and the documents a project configures.

## Invariants

- Frontends call these functions and print; they hold no logic. The same judgment recorded through the CLI, MCP or a hook is the same record.
- Report scope (git changes, since) narrows the report, never the analysis.
- An authored rule is written to `.lighthouse/rules` only after its candidate layer loads and all its examples pass.
- The lib re-exports the types frontends need (including the ml request and result types), so a frontend imports no other workspace crate.

## Tests

No crate tests of its own: exercised end to end by `crates/lighthouse-cli/tests/it`; `cargo test -p lighthouse-cli`.
