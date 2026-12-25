# AGENTS.md

Lighthouse turns a codebase's design decisions into executable rules and remembers the judgments made on their findings. It is unreleased: change formats and names outright, with no aliases, legacy readers or migrations.

## Commands

```sh
make plugins cli tools       # build what every check below runs; first step in a new worktree
make fast                    # after each step: what changed against main and what depends on it (BASE=<ref>)
make ci                      # the full gate, before a merge: test, lint, rules, docs
make test                    # every test suite
make lint                    # formatters, clippy, go vet, and Lighthouse on its own sources
make rules                   # every example of every rule
make docs                    # fails when a generated doc is stale
```

Focused checks:

```sh
cargo test -p lighthouse-spec --test it sources      # one crate, one area
(cd plugins/lang-go && go test ./...)
(cd plugins/lang-typescript && npm test)
(cd plugins/lang-python && python3 -I -m unittest discover -s tests -t .)
target/release/lighthouse check .
target/release/lighthouse rule test design/complexity
target/release/lighthouse docs generate --reference  # rewrite the generated docs, Lighthouse's own reference too
```

## Where to look

| Task | Read | Focused check |
| --- | --- | --- |
| Any change: steps, review, report | [docs/workflow.md](docs/workflow.md) | `make fast` |
| Design or test structure, and why | [docs/principles](docs/principles), then [docs/rules.md](docs/rules.md) | `lighthouse check .` |
| Which crate owns what, and why it is so | [docs/architecture.md](docs/architecture.md), then the `README.md` of the crate | `cargo test -p <crate>` |
| A rule, its check or examples | [docs/rule-pipeline.md](docs/rule-pipeline.md), [attributes](docs/rules/attributes.md), [CEL functions](docs/rules/cel-functions.md) | `lighthouse rule test <id>` |
| A value a rule needs | [Where a value belongs](docs/rule-pipeline.md#where-a-value-belongs) | `cargo test -p lighthouse-checks` |
| A fix | [docs/fixer-spec.md](docs/fixer-spec.md), [operations](docs/rules/fix-operations.md) | `cargo test -p lighthouse-engine` |
| Judgments, directives, the log | [docs/judgments.md](docs/judgments.md) | `cargo test -p lighthouse-store` |
| `lighthouse.toml` | [docs/configuration.md](docs/configuration.md) | `cargo test -p lighthouse-spec` |
| A language plugin or the wire | [docs/plugin-protocol.md](docs/plugin-protocol.md), [docs/languages.md](docs/languages.md), the plugin's `README.md` | `cargo test -p lighthouse-rpc` |
| Hooks, MCP, the skill | [docs/agents.md](docs/agents.md) | `cargo test -p lighthouse-cli` |
| External programs, the sandbox | [docs/programs.md](docs/programs.md) | `cargo test -p lighthouse-process` |
| Models | [docs/models.md](docs/models.md) | `cargo test -p lighthouse-ml` |
| A generated document, its template | [docs/templates.md](docs/templates.md) | `lighthouse docs check --reference` |

## Conventions

- One behavior has one implementation. Search for an existing owner and extend it before adding a symbol.
- The incremental graph (`lighthouse-graph`) is the only cache of analysis. Do not add another.
- Nothing falls back silently. What was not checked is reported as incomplete, never as passed.
- Fix a finding on this repository in the code, or fix the rule that is wrong. Do not add a `lighthouse:` directive, a suppression or an override.
- A rule's uid never changes, also when the rule is renamed. Changing its requirement, severity, scope or params expires its judgments: say so in the commit.
- Generated files change through their generator: `docs/rules.md` (`lighthouse docs generate`), `docs/cli.md`, `docs/mcp.md`, `docs/rules/`, `skills/lighthouse/SKILL.md` (`lighthouse docs generate --reference`) and `schema/` (`lighthouse schema --write schema`). The templates of the generated rule pages and of the skill are in `crates/lighthouse-report/src/docs/templates`.
- A change to the wire bumps the protocol version and updates every plugin's SDK in the same commit.
- Resource keys are lowerCamelCase; names an author defines and CEL reads (`params`, variables, attribute fields) are snake_case.
- Each document holds what its reader needs, once. Link to the owner of a statement instead of repeating it.

## Testing

Write the failing test first; the steps are in [docs/workflow.md](docs/workflow.md#test-first). Test through the public boundary. When you report a check, give the command and its output.

The tests need the toolchains of the plugins: the Go of `plugins/lang-go/.go-version`, Node 24 or newer with `npm`, and Python 3.11 or newer. A test that misses one fails and says which.

## Gotchas

- `lighthouse check` fails until `target/plugins` exists, because `lighthouse.toml` names the plugins there. Each worktree has its own.
- The pre-commit hook checks the staged files with the `lighthouse` on `PATH`. Enable it once per clone with `git config core.hooksPath .githooks`, and put this tree's build first: `export PATH="$PWD/target/release:$PWD/target/tools:$PATH"`.
- `make rules` and `make fast` fail on a skipped example. The examples need `lychee`, `markdownlint-cli2`, `prettier` and `ruff`; the versions CI uses, except ruff's, are in `.github/workflows/ci.yml`.
- Programs that rules run are sandboxed without network, so Go modules must already be cached. `make plugins tools` does that.
- The Go tools are pinned in `scripts/tools/go.mod` and installed into `target/tools`.

## Commits and pull requests

- Conventional commits: `feat`, `fix`, `refactor`, `docs`, `test`, `chore`, `perf`, `ci`.
- One pull request per change, squashed on merge; CI runs `make ci`.
- Do not bypass the hook or force-push.
