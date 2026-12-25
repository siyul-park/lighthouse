# Lighthouse

**Lighthouse remembers the design decisions of a codebase and checks every change against them.**

Every codebase runs on design decisions: which way dependencies point, who owns which state, what a
test may touch, when a helper deserves to exist. Most of them live in review threads and in people's
heads, so they are made, argued and broken again, by people and by coding agents that forget
everything when a session ends.

Lighthouse writes a decision down as a **rule**: what is required, why, and the check that finds a
violation. A **finding** asks whether the code follows the rule. The answer is a **judgment**, which
is committed with the code, so nobody is asked twice.

```text
change ──▶ check ──▶ finding ──▶ fix the code
             ▲          │
             │          └─▶ judge it ──▶ .lighthouse/judgments.jsonl
             └──────────────────────────────┘
```

It reads Go, Rust, TypeScript, JavaScript and Python, and the code inside Markdown, YAML and TOML.
It is unreleased: formats and names change without notice.

## Quick start

You need [rustup](https://rustup.rs), Go, Node 24 with npm, and Python 3.11. Build Lighthouse, which
takes some minutes, and put it on your `PATH`:

```sh
git clone https://github.com/siyul-park/lighthouse && cd lighthouse
make plugins cli
export PATH="$PWD/target/release:$PATH"
```

In your own project, write a configuration:

```sh
cd path/to/your/project
lighthouse init
```

Name your language and the rules you want in the `lighthouse.toml` it wrote. For Go:

```toml
apiVersion = "lighthouse/v1alpha1"
kind = "Project"

[metadata]
name = "demo"

[spec]
plugins = ["lang-go"]
extends = ["core/recommended", "design/recommended", "testing/recommended", "go/recommended"]
```

The other languages are `lang-rust`, `lang-typescript` and `lang-python`; they have no rules of their
own to extend. The formatter of the language must be on your `PATH`: for Go, `goimports`
(`go install golang.org/x/tools/cmd/goimports@latest`). Then check it:

```console
$ lighthouse check
store.go:14:1: warn design/exported-doc: exported function Save must have a doc comment
summary: 0 error, 1 warn, 0 info, 0 incomplete
```

Fix the code, or say why it is right. `review list` shows the fingerprint of each finding:

```console
$ lighthouse review resolve 74e4e58 --judgment pass --reason "the name says it all"
recorded pass for 74e4e58 design/exported-doc
later checks keep this finding out of the report while its rule and evidence stay as they are; `lighthouse review list --status suppressed` lists it
```

The next check no longer reports it. Commit `.lighthouse/judgments.jsonl` and your team and CI
get the same answer. When the rule or the code it judged changes, the question comes back.

## What next

| To | Read |
| --- | --- |
| install a prebuilt archive, or run it in CI | [Install](docs/install.md) |
| choose rules, change a limit, leave files out | [Configuration](docs/configuration.md) |
| judge a finding, or suppress it in the code | [Judgments](docs/judgments.md) |
| let a coding agent use it | [Agents](docs/agents.md): `lighthouse init --agent claude-code` |
| see what the bundled rules require | [Rules](docs/rules.md) |
| write a rule for your project | [The rule model](docs/rule-pipeline.md) |
| turn a linter you already run into a rule | [Wrapping a linter](docs/wrapping-linters.md) |
| let a rule fix what it finds | [Fixes](docs/fixer-spec.md) |
| let a model judge or fix | [Models](docs/models.md) |
| run a program from a rule, and its sandbox | [Programs](docs/programs.md) |
| generate a document of your rules | [Document templates](docs/templates.md) |
| look up a command or a tool | [Commands](docs/cli.md), [MCP tools](docs/mcp.md) |
| add a language | [Plugin protocol](docs/plugin-protocol.md), [Languages](docs/languages.md) |
| work on Lighthouse | [AGENTS.md](AGENTS.md), [Architecture](docs/architecture.md) |
