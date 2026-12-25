# Architecture

This page is for somebody who changes Lighthouse itself. It says which parts there are, what each one owns, the path of the main
operations, and why a few things are as they are. What a user sees is described in the other pages.

```mermaid
flowchart LR
  F["command line, MCP, hooks<br/>(cli)"] --> S["one project<br/>(session)"]
  S --> E["one run<br/>(engine)"]
  S --> M["judgments and history<br/>(store)"]
  E --> C["rules<br/>(checks)"]
  E --> G["kept results<br/>(graph)"]
  E --> R["plugin adapter<br/>(rpc)"]
  R -.->|JSON-RPC| L["language and model plugins<br/>(processes)"]
```

The core knows no language and no rule. A language plugin turns files into the **code model**: symbols, references, calls, comments and tests. Rules read only that
model, so one rule holds for every language that reports what it needs. Rules are data, YAML in the `rules/` of a plugin or of the project.

## Crates

A crate depends only on crates of a lower layer; `design/layers` in `lighthouse.toml` enforces it.

| Crate | Layer | Owns | Never |
| --- | --- | --- | --- |
| [protocol](../crates/lighthouse-protocol/README.md) | 0 | the wire types, framing and schemas of plugins, and the hashes host and plugin must compute alike | any Lighthouse crate |
| [process](../crates/lighthouse-process/README.md) | 0 | running a program: group, timeout, output cap, [sandbox](programs.md#sandbox) | what it runs |
| [graph](../crates/lighthouse-graph/README.md) | 0 | the incremental query graph, the only cache of analysis | any Lighthouse crate |
| [model](../crates/lighthouse-model/README.md) | 0 | the data shapes: code model, findings, judgments, documents | processes, network, the store |
| [plugin](../crates/lighthouse-plugin/README.md) | 1 | the traits a plugin implements, and the registry | rules and configuration |
| [spec](../crates/lighthouse-spec/README.md) | 1 | rules, catalog, project configuration, the CEL environment | plugins |
| [engine](../crates/lighthouse-engine/README.md) | 2 | one run: index, analyze, check, suppress in the source, fix | the store and the frontends |
| [checks](../crates/lighthouse-checks/README.md) | 2 | `cel` and `command` checks, the native attributes, the bundled packs | a particular plugin |
| [rpc](../crates/lighthouse-rpc/README.md) | 2 | plugin processes, and the conversion of the wire to the code model | the engine |
| [ml](../crates/lighthouse-ml/README.md) | 3 | labels, datasets, training, grading | the project and the catalog |
| [report](../crates/lighthouse-report/README.md) | 3 | text, JSON, SARIF and the generated documents | the store |
| [store](../crates/lighthouse-store/README.md) | 3 | the judgment log and the database of findings and signals | the engine |
| [session](../crates/lighthouse-session/README.md) | 4 | the operations on a project, and wiring the rest together | terminal input and output |
| [cli](../crates/lighthouse-cli/README.md) | 5 | the command line, MCP, the hooks and the server | logic beyond parsing and printing |
| [test-support](../crates/lighthouse-test-support/README.md) | tests | fixtures shared by tests | use outside tests |

The store, the reports, the learning and the session import nothing of the code model (`lighthouse_model::ucm`): they know findings and subjects, not code.

## Plugins

A plugin is a directory `plugins/<id>/` with a manifest, `lighthouse-plugin.toml`. `rules/<pack>/` holds its rules and `labels/` the reviewed findings that measure them.

| Plugins | Run |
| --- | --- |
| `core`, `design`, `testing`, `lang-cel` | inside the binary |
| `lang-go`, `lang-rust`, `lang-typescript`, `lang-python`, `lang-yaml`, `lang-toml`, `lang-markdown` | as a process, when a project lists them |
| `model-http`, `model-local` | as a process, when a project lists them |
| `fake-model` | in tests |

Both sorts implement the same traits, so the engine does not know which it has. A process speaks the [wire protocol](plugin-protocol.md). Its wire types are not the code model: `rpc` converts them,
so that either can change without the other.

## The main paths

- **Check.** `cli::surface::check` → `session::Warm::check` (loads the project: configuration, catalog, local rules) → `Session::engine_kept` (starts the plugins) →
  `engine::Engine::check` (index, merge, rules, directives) → `session::findings::remember` (history, judgments) → `report`.
- **Fix.** `cli::surface::check::fix` → `session::Warm::fix`, over the engine of the checks → `engine::Engine::fix` (propose, settle, write). Each round is a check over texts
  in memory, and only this function writes to the project.
- **MCP.** `cli::mcp::server::call_tool` → `cli::surface::tools` → the function the command calls. A tool and its command are one function behind two parsers of arguments.
- **Hooks.** `cli::terminal::hook::run` → `session::Warm::check` of the edited file, compared with what was there before the edit, and `session::signal`.
- **Rule tests.** `cli::surface::rule` → `session::rules::test_rules` → `engine::RuleTester`. Each example is a project of its own, with an engine of its own.
- **Models.** `cli::surface::model` → `session::model` → `ml`; `session` writes the revision to the log.

## Why it is so

**The whole project is analyzed, whatever is reported.** A rule about a function needs its callers, and a finding in one file may come from another. Paths, `--changed` and `--diff`
narrow the report only.

**Not checked is not passed.** What a plugin, a program or a parser could not do is carried through every layer as `incomplete` and ends in exit code 3. A finding is not marked
resolved where the run did not look.

**One cache, by dependency.** The findings of a rule over a file are a node of the graph. While it runs, the graph records what it reads: the model, the texts, the configuration, the plugins and the
program it starts. When nothing of that changed, it does not run again. An edit whose effect stops early, such as a change in the body of a function, reaches only what read the body.
The model is that of Salsa and of Bazel. A warm run gives the same report as a cold one, byte for byte; a test with random edits holds it to that. What the graph cannot observe is
not kept: a program that reads more than it [declares](programs.md#what-a-check-reads), or takes a variable of your environment, or a rule that did not finish. The answers of models and shown fixes are kept beside the graph, by
the digest of the question. All of `.lighthouse/cache/` may be deleted at any time; it keeps itself under 256 MB (`LIGHTHOUSE_CACHE_LIMIT_MB`).

**The same answer on every run.** Files and rules are checked in parallel and gathered in a fixed order. `lighthouse check --timings` shows where the time goes.

**A rule is known by its `uid`.** Its name can change without losing a judgment. Judgments belong to a [meaning](rule-pipeline.md#what-a-rule-means), not to a check, so a check can be
improved without asking people again.

**A finding is known by its fingerprint:** the `uid` of its rule, the symbol it is about, and its code with the white space evened out. Line numbers are no part of it. Findings that are alike in all of that are told apart
by the symbols around them, and last by their order; `review resolve` warns of such a one, because its fingerprint can move.

**Two kinds of suppression.** A directive is part of the code, so the engine applies it, also in a run without a store. A suppression in the log belongs to the memory of the project, so the store does.

**The log is shared, the database is not.** Judgments are lines in a file that git merges. The database holds what one machine saw; a new version of its schema empties it.

**Lighthouse checks itself.** `make lint` ends with `lighthouse check .`. A finding there is fixed in the code, or shows a rule that is wrong, which is then corrected; it is never put aside.
