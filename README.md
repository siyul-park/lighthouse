# Lighthouse

**Lighthouse continuously turns codebase design decisions into executable rules.**

Every codebase runs on design decisions: which way dependencies point, who owns which
state, what a test may touch, when a helper deserves to exist. Most of them live in
review threads, style guides and people's heads. So they get made again, argued again
and broken again, by humans and by coding agents that forget everything when the
session ends.

Lighthouse remembers them. It records each rule with its reasons, applies it to
every later change, and turns the decisions that keep coming back into rules.

```text
 code ─▶ check ─▶ finding ─▶ review ─▶ judgment ─▶ memory
                                                    │
        every change ◀── rule ◀── rule proposal ◀── recurring decision
```

It is not another multi-language linter and not an AI reviewer. What it adds is time:
**design decisions remembered across every change, by every person and agent who touches
the code.**

## Rule Memory

A finding is a question: *does this code follow the rule?* When the answer is "yes,
on purpose", that answer is kept, so nobody is asked again.

```sh
lighthouse review resolve 395d1985afe8 --judgment fail --suppress intentional-exception \
  --reason "composition root wires every service"
```

- **Shared, not local.** Judgments and suppressions are appended to `.lighthouse/judgments.jsonl`, which
  is committed with the code (`merge=union`, so branches merge cleanly). Teammates and
  CI see the same judgments.
- **At the code, when it belongs there.** `--suppress` by a person writes the directive in
  the code when the file is source of a language that declares comments and the write
  verifies (the project checked again with the directive changes nothing else); otherwise
  it is recorded in the log, and the answer says which and why. A decision about one place can be
  written where it happens and reviewed in the diff:
  `// lighthouse:disable-next-line design/complexity -- composition root wires every service`
  (ESLint's directive forms; `-line`, and `lighthouse:disable` / `lighthouse:enable` ranges too).
  Directives that stop matching anything are reported, so they cannot rot.
- **Valid while it still applies.** A judgment holds while the rule's meaning and the
  finding's evidence stay the same. Change the code materially or redefine the rule, and
  the question comes back. Errors are never hidden by a judgment, only by a
  directive in the code, reviewed in the diff; `warn` and `info` findings can be, at any level.
- **Evidence kept.** Every judgment stores a snapshot of what was judged: metrics, symbol
  shape, rule params, commit. That history is what later turns decisions into rules.

## Rule Catalog

Each rule has one canonical specification. The checks, the rendered docs
([docs/rules.md](docs/rules.md)) and the guidance agents read are all generated from it,
so docs, linter and agent cannot disagree.

```yaml
apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: design/no-redundant-symbol
spec:
  title: Inline single-use wrappers
  context: A forwarding wrapper adds a name without adding meaning.
  scope: { subject: symbol }
  requirement: >-
    A simple single-use wrapper SHOULD be inlined unless its name expresses a
    real policy or mechanic.
  severity: warn             # error: definitive · warn, info: a reviewer's judgment may hide it
  check:                     # cel | command | rpc | model
    type: cel
    select: function
    where: object.func.forwards_only
    message: 'private helper {{ object.name }} is a single-use forwarding wrapper'
  examples: [...]            # executable valid/invalid fixtures, per language
```

A rule states its context once; each language realizes it in its own terms. Rules can
be built in, written as CEL expressions over the code model, or added per project under
`.lighthouse/rules/`; the project that writes rules of its own extends `core/authoring`, which
says where the CEL of Lighthouse's resource files is (`lighthouse init` and `rule create` add it).
Every rule ships executable examples, and `lighthouse rule test` runs them, each in a project
of its own, so the same answer in any project; an example that cannot run here (a plugin that is not
available, a command that is not installed) is reported as skipped. Every spec document, `lighthouse.toml` included, has a JSON Schema in [schema/](schema).

Precision comes before recall. A design rule that cries wolf gets ignored, so heuristics
default to high thresholds, judgment calls become `info` review tasks instead of errors, and
each rule's precision is measured from its judgments.

## Rule Evolution

When structurally similar code keeps receiving the same judgment and no rule covers it,
or a rule keeps being rejected in the same way, Lighthouse proposes a change: a new rule,
a wider one, or a narrower one. A proposal carries the occurrences, the judgments and
generated valid/invalid examples. It must pass every existing fixture before anyone
approves it. Nothing is enabled automatically.

Rules aim to be deterministic and explicit. Statistical and language models
assist, by finding similar code, estimating confidence and ranking proposals, but they
do not replace the rule. The same evaluation pipeline is exposed to agents, so an agent
writing a rule tests it exactly the way Lighthouse does.

## In an agent's loop

A hook runs `lighthouse check` on what the agent just changed and returns feedback the
agent can act on:

```text
design/no-panic  warn  src/lib.rs:2:7
  owner:       demo::run#function
  message:     .unwrap() can panic in run: return an error instead
  requirement: Production code SHOULD return errors instead of panicking or unwrapping fallible results, except for explicitly named Must constructors and entry points.
  context:     Panics and unwraps convert ordinary failures into process or task failure.
  evidence:    function=run kind=unwrap
  expected:    canonical rust example (src/lib.rs)
                 pub fn parse(text: &str) -> Result<u32, std::num::ParseIntError> { text.parse() }
  fingerprint: 395d1985afe8
```

The agent fixes it, or records why not. Either way the decision is kept.

## Why not another linter

| | Linters | Agent-time scanners | Lighthouse |
| --- | --- | --- | --- |
| Checks code against rules | yes | yes | yes |
| Runs while an agent writes | no | yes | yes |
| Design-level structure (ownership, dependency direction, cohesion, test contracts) | rarely | rarely | the focus |
| Remembers every review decision, shared through git | no | no | yes |
| Turns recurring decisions into new or tighter rules | no | no | yes |
| Rules, docs and agent guidance from one source | no | no | yes |

## Quick start

Install a release or build from source: [docs/install.md](docs/install.md).

```sh
cargo install --path crates/lighthouse-cli   # the `lighthouse` binary
make plugins                                  # language plugins into target/plugins/

lighthouse init                               # writes lighthouse.toml
lighthouse check                              # analyze the project
lighthouse check --changed --format json      # what the working tree changed, for an agent
lighthouse rule show design/no-redundant-symbol  # context, requirement, examples
lighthouse review list                        # findings Lighthouse remembers
lighthouse rule test                      # run every rule's examples
```

A minimal `lighthouse.toml` for a Go project:

```toml
apiVersion = "lighthouse/v1alpha1"
kind = "Project"
metadata = { name = "demo" }

[spec]
plugins = [{ id = "lang-go", path = "target/plugins/lang-go" }]
extends = ["design/recommended", "go/recommended"]

[spec.rules]
"design/signature-size" = { level = "warn", params = { limits = { params = { default = 6, constructor = 8 } } } }
```

Exit codes: `0` clean, `1` an error (a warning too with `--strict` or `--max-warnings N`), `2` usage or configuration error, `3` analysis
incomplete. "Not checked" never counts as "passed".

## Built from plugins

The core only coordinates. Every capability is a plugin kind with one interface and
any number of providers: languages, analyzers, rules, fixers and models. Bundled capabilities use the same contracts as third-party ones. A plugin is a
contract boundary, not necessarily a process: language plugins run as separate
processes written in their own language (the Go plugin uses `go/packages` and
`go/types`) and speak a small [JSON-RPC protocol](docs/plugin-protocol.md), so supporting
a new language never requires Rust.

Every plugin lives in `plugins/<id>/` with the same top level: `lighthouse-plugin.toml`,
`README.md`, `rules/<pack>/` when it provides packs, and its implementation. In
`lighthouse.toml`, `plugins` lists only the external ones (the code that runs as a process)
and `extends` is what is enabled: naming `go/recommended` loads the plugin that provides the
pack `go`, `lang-go`. The bundled plugins (`core`, `design`, `testing`, `lang-cel`) are always
there and are never listed.

Code is the first domain. The engine is built around artifacts and rules, so
documents and design files can follow.

## Status

| Area | Available now | Next |
| --- | --- | --- |
| Rule Memory | committed judgment log, expiring judgments with evidence snapshots, source directives, finding history | |
| Rule Catalog | `design` and `testing` packs, generated docs, JSON Schemas, SARIF, shareable projects, CEL checks, `rule test` | more executable examples |
| Rule Evolution | `rule ask`, `rule check`, session signals | rule index and similarity, coverage analysis, rule proposals |
| Rules | complexity, coupling, docs, wrappers, declaration order and layout, naming, banners, test contracts, dependency direction | cohesion, clones |
| Languages | Go, Rust, TypeScript, Python; YAML, TOML, Markdown as hosts of embedded code | |
| Fixing | verified `cel` and `command` fixes, fixes by an agent | |
| Editors | | LSP server |

## Documentation

- [Rule catalog, rendered](docs/rules.md): the rules of this project by section, and a page for each rule
- [Document templates](docs/templates.md): generate your own document of the rules from a template
- [Architecture](docs/architecture.md): code model, scopes, incomplete analysis, memory and shared judgments
- [Plugin protocol](docs/plugin-protocol.md): writing a language plugin in any language
- [Wrapping linters](docs/wrapping-linters.md): turning a linter's SARIF output into findings
- [Baseline](docs/baseline.md): precision, timings and findings on the reference repositories
- [Roadmap](docs/roadmap.md): what is done, what comes next, and why
- [Rule pipeline](docs/rule-pipeline.md): the rule model: meaning, check, evidence, judgment, revision
- [Learning](docs/learning.md): methods behind learned checks and repository mining
- [Principles](docs/principles): why the design and testing rules ask what they ask
- [Workflow](docs/workflow.md): the steps of a change, from the first test to the report
- [Agents](docs/agents.md): the MCP server, hooks and skill
- [Programs](docs/programs.md): the external programs rules run and their sandbox
- [Models](docs/models.md): model plugins for classification and training

Development: `make test` builds the plugins and runs the test suites, `make lint` runs
formatters, clippy, `go vet` and Lighthouse on its own sources, and `make ci` runs these, every
rule example and the docs check.
