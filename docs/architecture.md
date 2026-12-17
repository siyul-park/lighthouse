# Architecture

```text
 CLI ─ engine ─ config ─ reporters ─ store (.lighthouse/lighthouse.db)
          │      └─ fix orchestrator (the only writer)
   plugin registry ── in-process plugins: core, metrics, design, testing,
          │            lang-cel (CEL libraries and the embedded CEL language)
          │            and `local` (declarative rules of the project)
          │
   RPC host (lighthouse-rpc) ── language plugins as processes
          │                      plugins/lang-go (go/packages + go/types)
          │                      plugins/lang-rust (syn + own module resolution)
          │                      plugins/lang-typescript (TypeScript compiler API)
          │                      plugins/lang-python (ast + symtable, standard library)
          │                      plugins/lang-yaml, lang-toml, lang-markdown (syntax
          │                      trees of host files, for embedded regions)
   code model (UCM, lighthouse_model::ucm)
```

Every plugin has one directory, `plugins/<id>/`, with the same top level:
`lighthouse-plugin.toml` (the manifest: `metadata.name`, `spec.version`, `spec.runtime`
only for a process, `spec.catalog = "rules"` when it provides packs), `README.md`,
`rules/<pack>/` for its packs (with the pack's `sources.yaml`) and `labels/` for the
labels of its rules, and the implementation in its toolchain's standard layout. The
bundled plugins (`core`, `design`, `testing`, `lang-cel`) have no `runtime`: the binary compiles
them in and embeds the catalogs of the first three. A language plugin provides its language's
pack (`lang-go` provides `go`, `lang-rust` provides `rust`, `lang-markdown` provides `markdown`).

`plugins` in `lighthouse.toml` lists only external plugins, the code that runs as a process;
`extends` is what is enabled, and naming a preset `<pack>/<name>` loads the plugin that
provides the pack. The host reads the catalog of a listed plugin from its manifest without
starting the process, so a pack whose plugin is not listed is a configuration error that names
the plugin to list. A plugin that comes with the project is loaded together with its catalog.

The core knows no language and no rule. Languages arrive as providers that turn
files into the code model (UCM: symbols, edges, function summaries, tests);
analyzers and rules read only the UCM. In-process providers and out-of-process
plugins (see [plugin-protocol.md](plugin-protocol.md)) implement the same
`LanguageProvider` contract, which is project-level: the engine calls each
provider once with all of its files.

## Plugin kinds and manifests

A plugin is a contract boundary, not a process boundary: bundled Rust code and
out-of-process plugins satisfy the same traits. Every kind describes itself through
`manifest()`, a static data struct, and keeps behavior in separate methods, the way
`lighthouse-plugin.toml` describes a plugin process:

| Kind | Manifest | Behavior |
| --- | --- | --- |
| `Plugin` | `PluginManifest { id, version }` | `languages`, `analyzers`, `rules`, `fixers`, `cel_libraries` |
| `LanguageProvider` | `LanguageManifest { id, globs, conventions, capabilities, fallback, priority }` | `index` |
| `Analyzer` | `AnalyzerManifest { id, requires, scope }` | `run` |
| `Rule` | `RuleManifest { id, severity, scope, description, docs, analyzers, capabilities, applicability }` | `validate`, `check` |
| `Fixer` | `FixerManifest { id, requires }` | `fix` |
| `CelLibrary` | `CelLibraryManifest { id, version, functions }` (in-process only) | `register` |

The `initialize` result of a plugin process is its `PluginManifest` plus one
`LanguageManifest` per language, field for field (see
[plugin-protocol.md](plugin-protocol.md)).

Dependencies point down only (see [Crates](#crates)): `spec` and `plugin` never depend on each other, `plugin` knows no configuration, and protocol stays dependency-free.
The wire types are separate from the UCM: renaming a UCM field is not a
protocol change. The bridge from a catalog rule to the engine's `Rule` (`rule_manifest`, option
resolution) lives in `checks`; `spec` only describes. `engine` takes the catalog it runs
over, for the projects `extends` names and for which rules are in force.

## Analysis scope and report scope

They differ on purpose. `check [paths]`, `--changed` (working tree against HEAD,
untracked files included) and `--diff <base>` (since the merge base with `<base>`),
and later hook file scopes, only filter which diagnostics are reported. Analysis always
covers the whole project, because a rule about a function needs its callers, a
provider needs the whole package and build context, and a finding in one file may
depend on another. A gap anywhere in the analysis is reported whatever paths were
requested.

A file-level filter is all there is for now: a finding in a changed file is
reported even on a line the change did not touch. Which files belong to the
project is decided once, by the host, and every command that lists files
(check, the document scan, `spec validate`, the baseline of an edit, the copy a
fix runs in) uses that answer; unlike a report filter, it removes the files from
the analysis. A file is *ignored* when, in this order:

1. it is in `.git/`, or in the state directory but for `.lighthouse/rules/`
   (Lighthouse's own layout, the only built-in);
2. a `.gitignore` (nested ones, `.git/info/exclude`) keeps it out: the
   repository's own statement of "not ours". The user's global excludes are not
   read, so the project is the same on every machine;
3. a pattern of `ignores` keeps it out. `ignores` is a list of `.gitignore`
   lines, rooted at the project, in `lighthouse.toml`, in a shareable project
   (inherited through `extends`, extended first) and in a plugin manifest (the
   listed plugins' first: a plugin declares what its toolchain ignores, such as
   Go's `testdata/` and `vendor/`, Rust's `target/`, TypeScript's
   `node_modules/`, Python's `__pycache__/`, `site-packages/` and `.venv/`).
   Later patterns win, as in a `.gitignore`, so `!` brings a file back;
4. `.gitattributes` marks it `linguist-vendored`: third-party code is not the
   project's. (`linguist-generated` is a different thing: generated files stay
   in the project and rules skip them by `scope.generated`.) Nested
   `.gitattributes` files follow git: a pattern is relative to its file's
   directory, a deeper file overrides a shallower one, later lines win, and
   each attribute is decided on its own.

Hidden directories have no special rule: `.github/` workflows are project
files. Where a toolchain ignores them (Go), its language says so.

`ignores` also stands in a language's declaration (as ESLint's `ignores`
beside `files`), and then keeps a file from that language only: Go's `_*/`
and `.*/` leave `__tests__/` and `.github/` files to the other languages. The
host does not send such a file to that language's provider; the commands that
list the project's files (the check, validation, the baseline of an edit, the
copy of a fix) all use the project-level patterns above, from the same
sources. Providers receive the list and analyze what they are given; a provider that needs files
outside it for type information may read them but never reports on them.

## Generated code

Generated files stay in the project; rules skip them by `scope.generated`. The host decides
once, for every language, that a file is generated when one of these holds:

1. a pattern of `generated.files` names it (the syntax and the matcher of `ignores`);
2. `.gitattributes` marks it `linguist-generated` (nested files read as git does, deeper wins, later
   lines win);
3. a regular expression of `generated.markers` is found, unanchored, in a comment at its head: the
   comments of the file's fragment that end before its first symbol starts (all of them when it has no
   symbol), delimiters included. Providers report every comment of a file and decide nothing; a
   marker is not tied to a language, because generators write other languages' conventions (Go's
   `Code generated ... DO NOT EDIT.` is in protoc, buf and sqlc output of every language).

`generated` has the same shape (`files`, `markers`) in `lighthouse.toml`, in a plugin manifest
(`[spec.generated]`) and in a shareable project, and merges as the union over the listed plugins
and the `extends` chain. The defaults are the manifest of the bundled `core` plugin:
`Code generated .* DO NOT EDIT\.` (go.dev/s/generatedcode) and `@generated\b` (rustfmt, Meta); a
language plugin adds a marker only for a convention those miss (lang-go: the three-line header of
protoc-gen-gogo; lang-python: protoc's `*_pb2.py` header). TypeScript has none to add: the
generators of its ecosystem write `@generated` (protobuf-es, Relay) or the Go marker (ts-proto).

## Terms

| Term | Means |
| --- | --- |
| **rule** | What was decided and why: the catalog entry (`Rule`), with its severity, check, params, examples and fix. The one authored concept. |
| **compiled rule** | What the engine builds from a rule's `check`: the `Rule` trait, the rule ids that findings carry (a rule id is the id of its catalog rule). |
| **judgment** | A recorded label on one subject, as SARIF's `result.kind` says it: `pass`, `fail` or `notApplicable`. Not ground truth. It belongs to a rule's meaning version and is attributed (PROV `wasAttributedTo`, `generatedAtTime`). |
| **suppression** | A finding that is right and is left in place on purpose, as SARIF says it: `inSource` (a directive in the code: `lighthouse:disable-next-line <rule> -- <reason>` or another form) or `external` (recorded with a `fail`), with a `justification`; `status` is `accepted` unless said otherwise. |

## Resource model

Every spec document has one envelope, in the style of the Kubernetes resource
model, and is read from YAML, TOML or JSON alike (a YAML file may hold several
documents):

```yaml
apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: core/max-lines        # the id, `<namespace>/<kebab-name>`
  uid: 8a4f0a2c-6b57-4a8e-9a42-0d2f3b9f5c11   # identity, a UUID v4 assigned once
  annotations: {}
spec: { ... }
```

| Kind | Holds | Lives in |
| --- | --- | --- |
| `Rule` | a rule: `title context scope requirement status supersedes consequences severity params languages check fix provenance examples` | `plugins/<plugin>/rules/<pack>/<section>/<name>.yaml`, `.lighthouse/rules/` |
| `Attribute` | a named value computed for each node of one subject kind and read like a native: `subject field description params value languages` | `plugins/<plugin>/rules/<pack>/<section>/<name>.yaml`, `.lighthouse/rules/` |
| `Pack` | title, intro and the ordered sections, each listing its rules | `plugins/<plugin>/rules/<pack>/pack.yaml` |
| `SourceMap` | which rule covers each sentence the catalog came from, and where its reason is ([principles](principles/design.md), [workflow](workflow.md)) | `plugins/<plugin>/rules/<pack>/sources.yaml` |
| `Project` | `lighthouse.toml`: `plugins extends injections ignores versionFiles languages rules attributes overrides docs generated`; its `languages` and `docs` belong to the project that is run, whose documents are written by `docs generate` ([templates](templates.md)); also a shareable configuration, which `extends` names like an ESLint shareable config and which brings its `rules`, `attributes`, `overrides`, `injections`, `ignores`, `versionFiles`, `generated` files and `plugins` (the union of the `plugins`, `ignores`, `versionFiles` and `generated` files over the chain; a later `injections` entry of the same `id` replaces the earlier). `<pack>/recommended` and `<pack>/strict` are Projects derived from the rules (`strict` also switches on every kind of a rule whose `kinds` option enables only some by default); a catalog layer may hold more | project root, `.lighthouse/rules/` |
| `Plugin` | `lighthouse-plugin.toml`: `runtime {command, args}` and `provides` | plugin directory |
| `Judgment`, `Suppression` | records of the judgment log | `.lighthouse/judgments.jsonl` |

A rule's `metadata.uid` (Kubernetes `metadata.uid`) is its identity; the name is
only what people call it. It is a random UUID v4, assigned once and never derived from
the name, so renaming a rule touches no record: fingerprints and judgments are
seeded by the uid. `rule_create` assigns one, and `spec validate` asks for one and
refuses two rules with the same.

Conventions: resource keys are lowerCamelCase (`apiVersion`, `metadata.uid`, as in Kubernetes); names an author defines and CEL reads are snake_case (`params` keys such as `max_words`, `variables[].name`, an Attribute's `field`, map keys), durations are strings (`30s`), enums are lowercase kebab,
paths are relative with `/`. A rule belongs to the pack its id names and to
the section of that pack's file that lists it, so where the file lies carries no
meaning. `scope` is `{subject, generated, tests, examples}` (`generated: true` makes generated code a subject, default false; `tests: exclude|include|only`, default `exclude`, set explicitly where a rule is about tests or covers them; `examples: exclude|include|only`, default `include`, is the same for the code that documentation shows: a rule that needs a whole unit or the project graph sets `exclude`). The host tells generated code apart once (see [Generated code](#generated-code)) and the engine leaves out the subjects the scope excludes before any check runs, so no expression guards against `generated` or `test`. A project overrides the scope for one rule with `rules."<id>".generated = true|false`; there is no project-wide switch. A `cel` check's `select` defaults to the scope's subject. `params` is a JSON
Schema object (`type`, `default`, `description` per property, closed with
`additionalProperties: false`); `languages.<id>` holds the `params` values of one language and the `check` and `fix`
blocks that replace the rule's own for its files, as a whole: no field is taken from the rule's block, and a `check` block may be of another `type` (a `cel` or `model`
block selects the rule's `scope.subject`, since the meaning is shared). A rule with no `check` of its own gives one in every language it lists. A rule judged over the project takes only `command` blocks of languages; `model` and `rpc` fixes stay the rule's own; the fix blocks of a rule are all `cel` or all `command` and agree on `safety`, `priority` and `scope`. `check` and `fix` choose a provider by `type`: `check` is
`cel`, `command` or `model`; `fix` is `cel`, `command`, `model` or `rpc`, with the fields of its type
next to `safety` and `requires`, and no others.

The JSON Schema (2020-12) of each kind is generated from the Rust types into
`schema/` and checked in (`lighthouse schema [kind]` prints one, `--write DIR`
writes all; a test fails when the files are stale). Documents carry a
`# yaml-language-server: $schema=...` comment so editors validate them.
`lighthouse spec validate [paths]` checks each document against its schema and
against the others (extended projects and rules name things that exist, CEL compiles, examples are well formed; `--examples` also
runs them). Readers accept the current format only.

### Configuration layers

Meaning is shared; the environment is personal. The keys that decide findings, or what may change
the shared repository, are the project's alone (`lighthouse.toml`, committed): `plugins`,
`extends`, `injections`, `ignores`, `versionFiles`, `languages`, `overrides`, `generated`, `[fix]`, and per rule `level`, `params`,
`generated`, `evaluation` and `safety`. The keys that say how this machine computes and applies are the
environment: `[models]` (bindings, `providers`, `routing`, `budget`, `explore`),
`rules."<id>".classification` and `rules."<id>".agent`, `[fix] unsafe` and `[sandbox]`. They are read from four
layers, the later winning key by key:

| Layer | File |
| --- | --- |
| bundled | the defaults |
| project | `lighthouse.toml` |
| user | `$XDG_CONFIG_HOME/lighthouse/config.toml` (default `~/.config/lighthouse/config.toml`), every repository |
| local | `.lighthouse/local.toml`, this repository; `lighthouse init` adds it to `.gitignore` |

With `--config FILE` the project root is the current directory, so the local file is
`.lighthouse/local.toml` under it, not beside `FILE`. Git must not track the local file: when it does,
loading fails until it is untracked (`git rm --cached`). `config show` hides what may carry a secret
(the values of a provider's `env`, `headers`, `body` and `options`, and the userinfo and query of its
`url`; the `command` is shown as written), and errors in a personal file give its line and key but
never the text of the line.

The user and the local file are bare TOML with the environment keys only
([environment.schema.json](../schema/environment.schema.json)); a meaning key in either is a load
error that names the key and the file. A binding (a reference or a route list) is replaced, never
joined; a provider is replaced whole by a later layer that defines the same name. A rule a local
file binds must exist. Findings of deterministic checks are the same for everyone; only a model's answers can differ, and
they are cached by model. `lighthouse config show [--origin]` (MCP `config_show`) prints each
environment key with its effective value and, with `--origin`, the layer it came from, the way
`git config --show-origin` does; CI sees the project layer alone unless it writes the other files.

## Severity

A finding is `error`, `warn` or `info` (and a rule may be `off` in
configuration). A rule authors its severity (`severity: error|warn|info`); a rule without a `check` is documentation and yields no finding. A project's `level` changes what is reported and the exit code, never the authored severity. The same
three levels map to SARIF (`error`, `warning`, `note`). Exit code: `1` if any error;
a warning fails only with `--strict` or past `--max-warnings N`; `info` never
fails; an incomplete analysis is `3`.

Needing review follows the *authored* severity: `error` is definitive (no review, only a directive in the code suppresses it, its fix may be `safe`); `warn` and `info` are review tasks whatever level the configuration reports them at, until a judgment stands for them (`needs_review`: a non-error authored severity and no judgment).
`review list`, the MCP `review_list` tool, the JSON output and the hooks select by
that property. A compiled rule with no catalog entry is treated by its severity.

Hiding follows the same property, not the severity: a judgment can hide a finding of a
`warn` or `info` rule even when the project configured it as `error`, and never one
of an `error` rule even when configured as `warn`. So an agent is only asked for a
judgment that can take effect.

## Rules

Every external program (a command check or fix, a `[fix] verify` program, a model provider's command) is a
[program](programs.md) with one shape and one contract; this page keeps what is the rule's.

Every implemented rule belongs to a catalog rule whose `check` is
one provider of the union `cel | command | model`, with the common fields `requires` and `timeout`:

- `cel` is an expression over the code model (UCM), written in the rule, with the model as fields of the selected `object` (every field a rule may read of a node is a native the host or a provider observes, or an attribute a pack computes, and is listed in [Attributes](rules/attributes.md); one is built only for the expressions that read it, and a read of a field nothing defines is refused when the rule loads; the `conflicts` of a rule document are worked out by the engine only for a run in which a selected rule reads them: the rule's contradictions with the project's own rules, found by rendering the order rules in force for a language over every set of up to two declarations); intermediate values are the check's `variables`, which its fix sees too. They run in one CEL environment: the `cel` crate's standard library with its strings, lists, math and encoders extensions and optional syntax, exactly as shipped (`s.trim()`, `l.join(", ")`, `s.split(",")`, `math.greatest(a, b)`), the edit constructors of a fix, and the functions of the CEL libraries that plugins register (a plugin kind, `CelLibrary`: its manifest lists each function with its overloads, doc, example and the step of the precedence rule that admitted it, and the registry's union of the manifests is the one function catalog, listed in [CEL functions](rules/cel-functions.md)). The composition root builds the environment from the `cel` crate and every registered library and passes it on: the catalog loads and validates against it, and so do the checks, the fixes, the variables and the event mappings of a [model provider](models.md#what-an-agent-did); nothing keeps it in a global; a duplicate function across libraries is a load error, and so is a call of a function no library or the `cel` crate provides, or with arguments no overload takes. The bundled `lang-cel` plugin (`plugins/lang-cel`) provides the libraries our rules need beyond the crate, one module each.
  - A function node has a `role`, computed once for every rule, the first that fits: `test`, `implementation` (it satisfies an interface or trait), `constructor` (named by the language's `constructorPrefixes`, or a Rust associated function returning its owner), `entrypoint` (Go `main`/`init`, Rust `main` of a binary), then `method` or `function`. The test sub-role of a test-file declaration is `test_role`.
  - A limit option is declared `$ref: '#/$defs/limit'`: an integer for every role, or an object with `default` and one entry per role (`function method constructor implementation entrypoint test`), each an integer or null for no limit. The check reads the value for the object's role with `params.limits.params[?object.role].orValue(params.limits.params[?'default'].orValue(-1))` (an integer is for every role) and says it in its message (`NewServer needs 9 parameters`, `parse has 9 parameters`).
  - An expression sees four roots: `object` (the selected value), `variables.<name>` (the check's value variables), `params` (the rule's params as configured) and `request` (`request.file`, `request.module` (the module of the subject, absent where there is none: guard it with `has()`), `request.rule`, `request.language`, and in a fix `request.finding`).
  - Intermediate values are the check's `variables`, each evaluated in order and seen by the later ones, the message, the evidence and the fix. A variable has no parameters: a value used for several nodes is a per-file list the check indexes (`request.file.layout.places[at]`), an attribute, or a `cel.bind` at its use; a call of a function that does not exist is refused when the check is built, as is a variable name used twice. A variable that names no selected value (only `request.file`, `params` and variables like it) is computed once per file, however many nodes the file has, and only when an expression reads it; a variable that nothing reads, directly or through another, is not evaluated at all, and one that reads the selected value is found for a subject when an expression first reads it (the message and evidence are read only for a finding). Rules share a computed value through an `Attribute` (see [Attributes](rule-pipeline.md#attributes)), not through a pack: `design/layout` computes the layout of a file once, and `design/declaration-groups`, `design/top-down-order` and `design/vertical-distance` read it as `request.file.layout`, so the project sets the order once, with `[attributes."design/layout"]` and the `[[overrides]]` that match a file. A check that selects a node also sees `request.file` (its file, with `symbols` and `comments`) when it names it, and the order of siblings is `object.prev`, `object.next`, `request.file.symbols` and `list.indexOf`. The functions that order siblings, `list.misplaced()`, `list.anchors()` and `list.usersFirst()`, and `graph.reach`, what a list of uses reaches within a depth, are in the catalog like any other.
- `command` runs a [program](programs.md) whose result is findings: `output: lines` (the default; one finding per stdout line, with an optional `path:line[:col]:` prefix, and a line that is only a project path is a finding at line 1 of that file), `sarif` or `status`. `{{ request.file.path }}` runs it once per file, `{{ request.files }}` over batches of files, neither once; exit `0` and `1` ran (`success`), anything else is an execution error that leaves the analysis incomplete (exit 3). It runs with your privileges, like a build script: only check projects whose config you have read. A command runs in the project root, [sandboxed](#sandbox), under the one environment of every program (see [programs](programs.md#the-environment)). The sandbox protects it; a command that exits with an execution error, times out or prints more than the output cap leaves the analysis incomplete, never clean. `output: sarif` reads stdout as a SARIF log instead, which is how common linters are wrapped: see [wrapping linters](wrapping-linters.md).
- `model` asks the `classification` task of the model the project binds to the rule (`select` and `prompt` optional); a subject nothing decides stays a review task. It is not deterministic and caps the severity at `warn`.

One resolver, one block, one set of requirements, one environment: `RuleSpec::check_in(language)` and `fix_in(language)` give the block of a rule for a language, and the block answers what every consumer asks of it (`CheckBlock`, `FixBlock`: its name, its prompt, what it selects, whether a model is the only one to report, who serves a fix and how far it may go, and the CEL it evaluates) and what it needs (`Requirements`: a provider capability, a program under the sandbox, a model route for a task, or `Unserved`). `Environment::satisfies` of the engine says whether the project and the machine offer them, or every one unmet and why, in one order: the gate of a run, the descriptor, the fix run's decline, the tester and the review brief all ask it. Only the execution of a block (compiling a CEL check or fix, running the command blocks) and the reading of a rule file name the kind of a block; an architecture test keeps it so, and a new kind does not compile until its block answers every question.

A rule with no `check` is documentation. How a rule is checked is not part of what it means: the *meaning version* hashes requirement, severity, scope (with its applicability) and params, and the `check_revision` records the check on findings and judgments without ever expiring one.

```yaml
check:
  type: cel
  select: symbol            # symbol | function | edge | module | file | test
  where: 'object.kind == "var" && object.visibility != "private"'
  message: 'exported variable {{ object.name }} is mutable package state'
  evidence: { symbol: object.id }
```

`select` binds one variable of the same name (`func` for `function`, which CEL
reserves) with the fields of that kind: symbols have `id name kind visibility
owner owner_kind owner_visibility file line module lang documented test generated callers callees
references members`; functions add `statements top_level params returns
max_nesting tokens branches`; edges have `kind resolution from to` (each end with
`kind id module name`); modules `path name test_of files symbols lines dependents declares`; files `path
lang test generated lines symbols functions`; tests add `nesting style targets
target_count`. Absent values are empty strings, never null. `edge` and `module`
rules run once over the project, the others once per file. Projects add their
own rules as `.lighthouse/rules/*.yaml` (a `Rule` with id `local/<name>`
and a `cel` check), enabled through the `local` plugin of
`lighthouse.toml`. `lighthouse rule test [ids]` runs every example of the
bundled and local rules through the whole engine, in each language whose
plugin the configuration lists.

Language specifics stay out of the rules: provider attributes (symbols, owners,
visibility, spans, comments) are the same everywhere, and per-language option
defaults in the rule realize a rule per language; the context says what each language makes of it.

## Incomplete analysis

`Run.incomplete` is first-class: "not checked" never equals "passed".

- **Incomplete**: something inside the analysis scope or the requested scope was
  not analyzed. Unreadable files; files a language provider could not parse, load
  or type-check; a provider that crashed, timed out or sent malformed data; a
  walk error; a requested path outside the project root; a non-UTF-8 file claimed
  by a language provider (a Go source that is not UTF-8 does not compile).
- **Notice**: the analysis is complete but the user should know. A rule skipped
  because the language lacks a required capability; build-variant duplicates and
  ambiguous edge targets found while merging; files excluded by the configured
  build context; messages a plugin wrote to stderr; non-UTF-8 files claimed only by
  a fallback provider (binary data).

`lighthouse check` exits 3 when the analysis is incomplete, before findings are
evaluated; `--allow-incomplete` exits by findings only (for hooks that must not
block) and still prints the gaps. Text output prints `incomplete:` lines, JSON
output `{"incomplete": …}` lines, and SARIF sets the run's invocation to
`executionSuccessful: false` with one `toolExecutionNotification` per gap.
Text output ends with a `summary:` line of counts (errors, warnings, reviews,
incomplete) whenever there is anything to report. A configured plugin that starts
but crashes, times out or answers badly during `initialize` makes the run
incomplete; one that cannot start or speaks another protocol version or identity
is a configuration error. Running `check` executes the plugins the project's
config names, like build scripts (see
[plugin-protocol.md](plugin-protocol.md)).

Exit codes: 0 clean, 1 findings, 2 usage or runtime error (a configured plugin
that cannot start is one), 3 incomplete.

## Speed and determinism

A run does the work that is independent in parallel and the rest once. Language
providers index side by side (`lang-go` also loads its nested modules
concurrently); files are checked in parallel, each by every rule that applies to
it, and project-scope rules in parallel with them. What each step returns is
gathered in a fixed order (files in path order, rules in id order), so findings,
fingerprints and exit codes are the same on every run whatever the schedule;
fingerprint assignment runs after the findings are collected and
ordered. What several rules would compute alike is computed once per run and
shared through `Context::memo`: the base attributes of a symbol that CEL checks read, and
the versions of a rule that the store records with each finding. Set
`RAYON_NUM_THREADS=1` to run on one worker.

The host keeps what a provider derives, one result per unit of the language (a
package, a crate, a module), as the `fragment` input of the graph in
`.lighthouse/cache/`. The cache is local and derived: never committed, always safe to
delete, and bounded in size (oldest first). A unit is asked again only when its key
changes (its files, the provider's settings files, its identity and params) or when
the `api` of a unit it imported is no longer what it was; the provider does not keep
a result of its own. A run that finds every unit current starts no provider process,
and a warm run must answer exactly like a cold one, which the differential test checks
over random edits. The model is the build systems that proved it: Go's build action
IDs (a content hash of the inputs plus the export data of the dependencies, so a
dependent is rebuilt only when what it sees changed), rustc's incremental compilation
with the red-green "early cutoff" of Salsa (a dependent is not recomputed when an
input's output did not change) and Bazel's action cache. For the dependents the
"output" is the `api` a provider reports for a unit, its text without function bodies
or the like, so a body edit re-indexes one unit.

`lighthouse check --timings` prints where a run's time went to stderr, one
`timings:` line per phase: setup, read, each provider's index (and, under it, the phases
the provider reports of its own work), merge, each
analyzer, the rules (wall clock, then the five slowest rules summed over the
files they ran on), fingerprints, store, report and the total.

### Result cache

The model is that of Go's build cache, rustc's incremental compilation (Salsa's
early cutoff), ESLint `--cache` and Bazel's action cache: a result is kept under
a key of everything it was computed from, and any doubt is a miss. The cache is
`.lighthouse/cache/` (derived, never committed); `lighthouse-engine` (its `cache`
module, over rusqlite) owns `results.db`, a WAL SQLite table of model answers and
proposed fixes by key, and `graph.db`, the graph's store. Both are
`auto_vacuum = INCREMENTAL`: a commit returns a bounded number of free pages, so a
file shrinks as rows go. The whole directory, plugins' kept answers included, stays
under 256 MB (`LIGHTHOUSE_CACHE_LIMIT_MB`), kept by one function (`cache::fit`) that
a run calls at its end: under the limit it only sums file sizes; over it, it returns
free pages, deletes what plugins left that no run reads, then trims the graph
(retained states, then values of lower durability and the most bytes for the time first) and
last the model answers. `check --no-cache` (MCP `noCache`) bypasses it; `lighthouse cache
clean` deletes the whole directory, providers' subdirectories included.

A rule declares its **reach** (`checks::reach`, next to the attributes and functions it
describes; a test fails for an attribute or function without one): `local` (the
subject's own symbol, file and summary), `neighbors` (one edge, owner or member
away) or `global` (indexes and walks over the project). A rule's reach is the
greatest of what its expressions mention; project-scope rules and rules
that report at another symbol are global; directive and plugin rules are not
cached, nor is a command, except a bundled one that judges a file by its text
(local), or that formats files (`{{ request.files }}`, no environment): it reads the project
and is keyed on all of it, on the programs it runs (their file, their version,
the files that choose or configure them), and runs once for the files of a run. A key holds the build, plugins and language conventions, the rule
id, its check revision (a hash of the rule), the resolved params and
applicability, then by reach the file path and its slice digest (local), plus its
neighbor digest (neighbors), or the digest of the whole merged project (global).
The digests are computed once per run, in parallel per file, after the merge. A
hit returns the stored findings and notices; failed or incomplete rule runs are
never stored. Fingerprints, suppression and reporting run afterwards on the full set,
so a warm run prints what a cold one does, byte for byte.

What forces a rule to global reach, by the attribute its expressions read (a
command check is global too, and a rule that reports at another symbol):

| Attribute | Rules |
| --- | --- |
| `unit` | `design/complexity` |
| `homonyms` | `design/consistent-terms` |
| `parent` | `design/no-conjoined-modules` |
| `implementers` | `design/no-redundant-symbol` |
| `param_structs` | `design/signature-size` |
| `types` | `design/single-responsibility` |
| `placement` | `design/module-placement`, `design/file-placement`, `design/top-down-order`, `design/declaration-groups` |
| `owned` | `testing/file-layout`, `testing/owner-file` |
| `pair` | `testing/owner-file` |
| `tests` | `testing/no-duplicate-owner`, `testing/no-missing-owner` |
| `request.module.tests` | `testing/no-missing-owner` |
| `request.module.imports` | `testing/standard-assertions` |

Each of these reads an index or a walk over the project, so a file's edit can
change the findings in any other file; none is narrowed, because a narrower key
would have to be a digest of exactly what the index reads, and none of them
has one yet.

## Memory: findings, judgments and the feedback loop

Memory has two parts with different owners. **Sightings** (what `check` saw, when, with
which attributes) stay on one machine, in `.lighthouse/lighthouse.db` (SQLite, the
`lighthouse-store` crate). **Judgments** (and suppressions on findings) are shared
through a committed file, `.lighthouse/judgments.jsonl`, and the database holds a copy of
them that it rebuilds from the file. See [Shared judgments](#shared-judgments).

`lighthouse init` ignores `.lighthouse/*.db*` and marks the judgment log `merge=union`
in `.gitattributes`. A run is recorded by default whenever the project has a
`lighthouse.toml`; `--no-store` runs without reading or writing the store and applies no
judgments. A store that cannot be used never fails a check: the run goes on, says so on
stderr, and still applies the judgments it can read. The database uses WAL with
`synchronous=NORMAL`, writers take the write lock up front (`BEGIN IMMEDIATE`) and wait
for each other, and opening is serialized the same way, so a hook, a stop script and a
human can run at once. The database is a cache with one schema and no migrations: its
version is `PRAGMA user_version`, and a database of another version, or one that has tables
and no version, is emptied and filled again from the log (only the history of sightings is
lost). A file that is not a
database is named in the error and left where it is (move it aside; it is rebuilt from
the log).

The store is artifact-neutral: a finding's artifact is a path string and its locator is
JSON (`{"span": {...}}` for text, a JSON pointer or region id for other artifacts), and
evidence, attributes and params are JSON, so nothing in it is specific to code.

### Findings

`findings` has one row per fingerprint: rule, last severity and authored severity, path, locator,
owner symbol, `first_seen`, `resolved_at`, `inactive_at`, how often it came
back (`reopened`), and the last sighting: message, evidence, attributes, the params the rule
ran with, the Lighthouse and catalog versions, the meaning version of the rule and a digest of the evidence. The
attributes are what the analysis knew about the subject: language; for a symbol its kind,
visibility, owner, callers (split into same-module and other-module), callees, function
summary and the measures analyzers took (cognitive, cyclomatic, fan-in and fan-out,
size); for any other finding the file's size and the measures taken of the file. They are
kept per finding so a judgment can snapshot them without re-analyzing.

`sightings` has one narrow row per fingerprint: `last_seen`, and the commit and whether the
tracked files were dirty at that sighting. It is apart from `findings` because a run that
saw a finding again rewrites only this small row, not the finding with its evidence and
attributes. `meta` keeps the digest of the last recorded run and its time. A run whose digest
equals it (the same findings, scope, rules that ran and are enabled, and what it could
not check) reads and writes no finding: it moves the sightings of the findings that run
saw. A schema change clears both with the rest of the cache.

A run updates `findings` like this:

- every reported finding is inserted or refreshed, a resolved one is reopened;
- a finding that was open inside the run's *report scope* and rules and is absent now is
  marked resolved. `--changed` and `--diff` include deleted files in the scope, so what a
  deleted file had is resolved;
- nothing is resolved outside the report scope (`check src/a.rs`, `--changed`, `--diff`
  narrow it), for rules that did not run (`--rule`), or under a directory that holds a
  file the run could not analyze. A gap that cannot be placed (a language provider that
  failed) stops all resolving. "Not checked" never means "fixed";
- an open finding of a rule the configuration no longer enables becomes `inactive`: it
  is not open, not resolved, and listed with `review list --status inactive`. It is
  reactivated if the rule is enabled again.

`review prune [--older-than DAYS]` deletes resolved and inactive findings that nobody
judged; findings with judgments stay, because the judgments are labels.

### Fingerprints

A fingerprint is the rule's uid (not its name), the owner symbol's path (`module::owner::name#kind`) or the
file for file-level rules, and a whitespace-normalized snippet where the finding has
one. Line numbers are not part of it, so edits above a finding do not change its
identity. When findings of one rule in one file still share a fingerprint, the engine
tells them apart by the finding's symbol, or the symbol that encloses or precedes it,
and only the ones that still collide get an ordinal. Identities that rest on an ordinal
are marked in the attributes (`ordinal`), and `review resolve` warns about them: the ordinal
moves when an identical finding appears before it. A finding that stops colliding goes
back to its undistinguished fingerprint.

**Seeding by uid.** The rule's uid seeds the hash, so a rename moves no fingerprint
and no judgment. A compiled rule with no catalog entry (and so no uid) is seeded by its id.

### Meaning version

`meaningVersion` is the hash of a rule's normalized semantic content (requirement with
whitespace squashed, severity, scope, and the param types and defaults including each
language's values; never the `check`): the envelope, the labels, the file format and the
prose do not change it. A judgment belongs to the meaning version it was given under and
stops standing when the rule's moves.

### Judgments

A judgment is a recorded label on one finding (a subject): `pass` (the code conforms: a
false positive), `fail` (the finding is right) or `notApplicable` (the rule does not
apply here, a hint to narrow it). The first two label the check's conformance part, the
last its applicability part, and they are never mixed in metrics. A record holds the
finding's fingerprint, the rule's name then (kept to be read) and `ruleUid` (what
identifies it), `meaningVersion`, `checkRevision` (a hash of the `check`, recorded for
evaluation and never compared to expire a judgment), `modelVersion` (the model that decided the
finding and its program version, recorded the same way), `ruleHash` (the whole rule
definition), `catalogVersion`, the Lighthouse version, the judgment, a free-text `reason`,
`wasAttributedTo` (`{type: Person | SoftwareAgent, id}`), `generatedAtTime`, language,
scope, a digest of the evidence, a **snapshot** frozen at judgment time, and the commit.
The snapshot is one JSON object, versioned (`"v": 2`): message, path, locator, symbol,
evidence, attributes, params, severity, `authored` (the severity the rule authored), when
the finding was seen (`seenAt`), the commit and dirtiness at that sighting and the
Lighthouse version. The snapshot is the single owner of the frozen evidence.

A `fail` may go with a **suppression**: the finding is right and is left in place on
purpose. A suppression goes with a `fail` only. `review resolve --judgment fail --suppress
<justification>` by a person puts it where the finding is: when the finding's file is source
of a language that declares comments (not generated, not code embedded in a document, not
the interior of a Markdown paragraph), Lighthouse writes one new directive line
(`lighthouse:disable-next-line <rule> -- <justification>`, or `lighthouse:disable` for a
file-level finding) and appends the `fail` judgment alone: the directive is the record and
git blame its attribution. The write is verified first, by checking the project again with
the file as it would be: the directive must reach the finding and change nothing else (a
file at its line limit would start to report `core/max-lines`, so it is refused). A target
that cannot hold a directive, and a write that does not verify, record an `external`
suppression with status `accepted`, in the same transaction and the same breath as the
judgment, and the answer says why (`suppression.refused`). The log never holds an `inSource`
record: it refuses one at read.

| Judgment | Suppression | Effect |
| --- | --- | --- |
| `fail` | none | the finding is right; stays visible, no longer asks for review |
| `fail` | `external`, accepted | the finding is right and left in place; hidden while valid |
| `pass` | | a false positive; hidden while valid |
| `notApplicable` | | the rule does not apply; hidden while valid, flagged to narrow the rule |

The reviewer is `--attributed-to person|agent[:<id>]`, else `LIGHTHOUSE_ATTRIBUTED_TO`,
else a person and the name configured for the repository or `$USER`. `person` and `agent`
are the PROV classes `Person` and `SoftwareAgent`; another word is refused. Tools that
run reviews for an agent (hooks, an MCP server) set the variable, so `SoftwareAgent` is
recorded without the agent having to remember it. `review resolve --seen <last seen>` refuses the judgment when
the finding has been seen again since the reviewer read it, and the finding is read in the
same transaction that records the judgment. `review resolve` works without a readable
catalog: it warns, and the versions are left out.

**What a judgment does is derived**, never stored, from the judgment that stands for the
finding (the stronger attribution first, a person over an agent; then the later
`generatedAtTime`, then the record id; see [rule-pipeline](rule-pipeline.md#judgment-and-suppression)).
It is matched to the findings of the run by fingerprint, meaning version and evidence
digest, so it holds on a clone with an empty findings table. A hiding judgment (`pass`, `notApplicable`, or `fail`
with an accepted suppression) hides the finding only while it is valid:

- the finding is not an error: findings of `error` rules are decided by the rule,
  whatever severity they are configured at, so a judgment on one is recorded but never
  hides it, and `check` says so (`judged <judgment> - errors are definitive ...`);
- the meaning version of the rule is the one the judgment was given under (otherwise
  `judgment expired: rule changed`);
- the digest of the finding's normalized evidence is the one the judgment was given under
  (otherwise `judgment expired: evidence changed`).

An expired judgment leaves the finding in the report with a note, and asks for review
again. A `notApplicable` judgment also hides and is flagged as a hint to narrow the
rule: `review list --status narrowing` lists those. `check` prints how many findings
judgments hid.

**Labels** are what a judgment teaches later models about its rule: `fail` is
positive; `pass` and `notApplicable` are negative; a `fail` left in place by a suppression
is a separate target that says nothing about precision. A finding nobody judged has no
label and is never a negative.

## Shared judgments

Three things decide that a finding is not reported, with different lifetimes:

| | Lives in | Shared by | Holds while |
| --- | --- | --- | --- |
| Judgment, external suppression | `.lighthouse/judgments.jsonl` (committed) | git | the rule's meaning version and the finding's evidence are unchanged; never for errors |
| Source directive (`inSource` suppression) | a comment in the code | git, in the diff | the comment is there; reported when it suppresses nothing |
| Sighting history | `.lighthouse/lighthouse.db` (ignored) | nobody | it is a local cache |

**The judgment log** is the source of truth for judgments. `review resolve` appends one
line per record, a `Judgment` record of the resource model (`apiVersion`, `kind`,
`metadata.name` = the record's id, `spec` with camelCase keys; canonical, compact, keys
sorted, so diffs are one line) and, with `--suppress`, a `Suppression` record that names
the judgment's id, each with a single write and `fsync`, then updates the cache. The `id`
is a hash of the spec. No other kind is read: a line of another kind, an unknown
`apiVersion`, a line whose id does not match its content or one that is not valid stops
the store with the file and the line number, so a record is never skipped silently.
Opening the store imports the records the cache does not have and ignores the ones it has,
so the cache can always be deleted and rebuilt, a teammate's judgments apply as soon as
the log is pulled, and CI hides what developers hid. Two branches that both appended merge
by keeping both lines (`.gitattributes`: `merge=union`); the same record twice is one
record. The log is the only source of truth and the cache is derived from it: opening
the store (under the write lock, after reading the log) makes the cache hold exactly the
log's records and never writes to the log, so a branch switch or a removed line shows only
what the log there says. `review resolve` appends the judgment and its suppression in one
write, then updates the cache. A last line an interrupted write cut short is skipped with a
notice, and the next append cuts it off; a suppression that goes with no judgment of its
finding is ignored with a notice. Records are never edited by Lighthouse; a later or
stronger judgment replaces the standing of the finding.

**Source directives** put the decision next to the code it is about, where a reviewer
sees it change. They are directives in ESLint's forms, in a comment line that starts with
the marker (the description follows ESLint's ` -- `):

| Directive | Reaches |
| --- | --- |
| `lighthouse:disable-next-line <id>[, <id>] -- <reason>` | the symbol it documents, the line after it and its own line |
| `lighthouse:disable-line <id>[, <id>] -- <reason>` | its own line |
| `lighthouse:disable <id>[, <id>] -- <reason>` | from the comment to a matching `lighthouse:enable`, or to the end of the file; above the first symbol of a file, the whole file |
| `lighthouse:enable <id>[, <id>]` | ends the ranges of the named ids |

Ids are separated by commas and the reason follows ` -- `, as in ESLint
(`lighthouse:disable-next-line design/a, design/b -- why`). "The top of a file"
is above the first line that is neither blank nor a comment, so a header
comment may precede the directive and an import may not. A documentation
comment (`///`, `//!`, `/** */`) never holds a directive. A directive is a comment of the
language it is in, so the tokens are the language's own: `//` in Go, Rust and TypeScript, `#` in
Python, TOML and YAML, and in Markdown an HTML comment on a line of its own, above the block it is about
(`<!-- lighthouse:disable-next-line <id> -- <reason> -->`); an inline `<!-- … -- why -->` is not a comment
under GFM 0.29 (a comment's text does not contain `--`), and GitHub shows it as text. A language
that declares no comment syntax has no directive. The code a Markdown document embeds in a
fence is read with the syntax of its own language. `-next-line` counts
from the directive's own line; stacked directives each look at the line below
themselves, and only one on the last line of its comment reaches the symbol
declared there.

There is no form without ids. A directive applies at every severity, errors included,
because it is reviewed in the diff, and the report counts what it suppressed (`N allowed`);
it is a suppression of kind `inSource`, the same type a reviewer's `external` one has, and
SARIF lists the suppressed finding with it. The reason is required on every form that disables: a
directive without one is ignored and reported by the error rule
`core/allow-reason`. A directive or range whose rule no longer fires there, or is not
enabled, an `lighthouse:enable` that closes nothing, a directive that names no id and an id that
names no rule of the catalog (its own message, and no fix: nothing says what it should have been)
are reported by `core/no-unused-allow` so directives do not rot (when `--rule` leaves the
rule a directive names out of the run, nothing is said). A second `lighthouse:disable` of an id
inside its open range is redundant and reported the same way. Both rules belong to
the `core` pack, so `core/recommended` enables them; they are `cel` checks that `select: directive` (one subject per rule a directive names, with its `rule` (the rule of the catalog it names, absent when the catalog has none, so `has(object.rule)` says it is known), `rule_id` and `rule_ids` (the ids as written), `reason`, `used`, `settled`, `form`, `marker`, `closes`, and the place and extent of the directive), and the engine runs them after every other rule, because
whether a directive is used depends on every other rule's findings (`request.file.directives` is the same list, and a rule that reads it is judged after the rest and never cached). Prose that merely
mentions a marker mid-line is not a directive. The comments come from the language
providers, which report them with their text and the symbol they document; a comment
of several adjacent line comments may hold several directives, one per line.

### Agent output

`check --format json` groups findings by rule, then by file: a rule's
requirement and the expected structure once, then one entry per finding (location,
message, fingerprint prefix of at least 7 characters), as one JSON document that
validates against the `CheckReport` schema. See "Compact output" in [agents.md](agents.md).
`--detail full` gives one self-contained record per finding, which an agent can act on
without another lookup. The hooks print the same findings as one text block per finding
for the agent to read:

```text
design/no-panic  warn  src/lib.rs:2:7
  owner:       demo::run#function
  message:     .unwrap() can panic in run: return an error instead
  requirement: Production code SHOULD return errors instead of panicking or unwrapping fallible results, except for explicitly named Must constructors and entry points.
  context:     Panics and unwraps convert ordinary failures into process or task failure.
  evidence:    function=run kind=unwrap
  expected:    valid rust example `rust-result` (src/lib.rs), canonical
                 pub fn parse(text: &str) -> Result<u32, std::num::ParseIntError> { ... }
  fingerprint: 395d1985afe8
  resolve:     lighthouse review resolve 395d1985afe8 --judgment <pass|fail|notApplicable> [--suppress <justification>] [--reason <text>] --attributed-to agent:<id>
```

The requirement and context come from the catalog. The expected structure is a valid
example of the rule for the file's language, at most 12 lines and 600 characters,
chosen in this order, and the block says why: the example marked `canonical` (at most
one per language and kind, enforced by the catalog validation); a valid example whose name
or whose invalid counterpart's name mentions the kind or visibility of the finding's
symbol; the shortest valid example. Evidence
that repeats the owner symbol is left out and long values are cut. Fingerprints are
shown as 12-character prefixes, longer when two shown findings would collide, and the
store accepts any unambiguous prefix. Only findings that ask for review carry a
resolve command; the choices to make are the judgment, its suppression and its reason, listed once after the
blocks (`judgments:`) and in the summary record of the JSON. A finding reported although a
judgment exists says why in a `note`. `--limit N` prints the N most severe findings (errors
first, original order kept) and a `... N more` tail or a `truncated` record; the summary
always counts everything. Both formats end with a summary, printed for clean runs too,
with the incomplete, suppressed and allowed counts, so silence is never read as success.

## Fixing

A rule judges, a fixer proposes, the orchestrator executes. Rules never edit, fixers
never apply, the orchestrator never judges. `check` stays pure: a fix is computed on
demand, when `check --fix` or the MCP `fix` tool asks.

**One canonical fix per rule.** The catalog is the single source that says how a rule is
fixed: the optional `fix:` block of its rule (see [Fixer spec](fixer-spec.md)). The
resolution is deterministic, `finding.rule` to `rule.fix` to the fixer registered
under the rule's id; there is no list of competing fixers and no fallback chain.
`--fixer <id>` is an explicit override that must name a registered fixer; it replaces the
rule's fixer for the selected findings, whose proposals count as `unsafe`, and it
is the way to use a fixer for a rule that has no `fix:`. Documentation, `rule show` and the
skill show `fixable: safe|unsafe`.

**Edit operations, not a round-trip IR.** Fixers do not rewrite source and there is no
lift-transform-lower pipeline (that would need a code generator per language and lose
comments and formatting). A fixer answers with `EditOp`s (`lighthouse_model::ucm`) over code model (UCM) nodes, and the
orchestrator lowers them to text edits with the spans providers report:

| Operation | Meaning | Needs |
| --- | --- | --- |
| `Move { node, anchor: Before\|After(node) }` | relocate a declaration with its extent | `extent` |
| `Delete { node }` | remove a declaration with its extent | `extent` |
| `Reorder { owner, order }` | put declarations in this order within the places they occupy | `extent` |
| `Rename { symbol, name }` | rename at the declaration and every reference site | `reference-sites`, every reference edge semantic |
| `DeleteRange { file, span }` | remove text, such as a comment | none |
| `Replace { file, span, text }` | replace text; an empty range inserts | none |

`Symbol.extent` is the whole declaration (doc comments, attributes and annotations
included; a Go spec of a parenthesized group has its own lines) and `Edge.site` is the
span of the identifier at a reference: both are optional UCM fields reported by
providers that declare the capabilities `extent` and `reference-sites`. A fixer whose
required capability the file's provider lacks is declined before it is asked: never a
guess. Moves work on whole lines. A moved block keeps its blank-line separation, and the
text edit that removes it takes one adjacent blank line. A scan of brackets (comments,
strings and characters skipped) tells which container a declaration sits in: a move
needs both ends in the same one (the same file level, the same `impl` or class body), a
`reorder` sorts each container on its own. A member of a parenthesized group (Go's
`const ( ... )`, whose order can carry meaning) is never moved alone: a `reorder` moves
the group whole, from its first line, with the comments that lead it, to its closing
paren, and declines the file when the order would split it (its members are not listed
together and in file order, or one is not listed). A declaration that shares its lines
with other code is not moved alone (a block comment that opens after the closing brace
counts as code). The scan reads comments and strings the way the file's language does
(nested block comments and raw strings are Rust's; a backtick quotes in Go; an unknown
language is read like C), which is a heuristic that the re-check backs up. Line endings
follow the file: the dominant one (LF or CRLF) is used where an edit inserts a line.

A `Rename` is refused unless the provider declares `complete-references` (every
reference, in signatures, fields and receivers too, is an edge with a site), the symbol is
private to its unit, the new name is an identifier that is no keyword and collides with no
sibling declaration, and every reference edge is semantic and has a site. No bundled
provider declares `complete-references` yet (Go lacks sites in signatures, fields and
receivers, and Rust edges are syntactic), so a rename is declined everywhere for now; a
catalog that uses `rename` must list `complete-references` in `requires`.

**Containment.** Every file an operation or a command result names must be relative and
normalized (no `..`, not absolute), a non-generated file of the analyzed project, and
reached through no symlink; anything else is declined before any text is read.

**Safety.** A fix is `safe` or `unsafe`, whatever provider makes it (cel, command, rpc or
a model), and one function, `RuleSpec::fix_safety`, says which: `safe` only for a
deterministic fix of a rule that authors `error`; a model's fix, and any fix of a
`warn` or `info` rule, is `unsafe`. A fixer may claim less than that, never more. The project
has the last word per rule: `[rules."<id>"] safety = "safe" | "unsafe"` replaces the result
(`unsafe` wins when two layers disagree). One
permission writes a fix of any provider: a `safe` fix is written; an `unsafe` one is written
under `[fix] unsafe = true` or `--unsafe-fixes` (MCP `unsafeFixes: true`), and otherwise it is
verified in memory and reported as `previewed` with its diff, never written; `--no-unsafe-fixes`
(`unsafeFixes: false`) previews for one run what the project would write. Applying a
preview is `check --fix --unsafe-fixes --fingerprint <fp>` (the `fingerprints` of the `fix`
tool), naming all the findings the fix was made for: whoever made it, a preview is kept in
the result cache with the digests of the files it changes, and applying it writes exactly
that edit, never a fix made again and never a model asked again. A file that is not as it
was is a `conflict` and nothing is written; a preview that is not kept (`--no-cache`, or
never made) is declined as `unanswered`. A check shows the same previews, because it takes
the same verified path in a dry run. `--no-models` (MCP `noModels`) asks no model.
Every rule carries one descriptor, built in one place (`lighthouse_session::Fixing`),
that says who checks and who fixes, the safety, whether the fix runs and if not why (no agent
binding, sandbox unavailable, no budget, provider unavailable: one
`Environment` of the engine decides it, for the descriptor and for the fix run that declines
what cannot run), whether it is written or previewed, and the command line and tool call of the step that writes a
`safe` fix and previews an `unsafe` one; `rule list`, `rule show`,
the check groups, `review_show` and the hooks print it. `--fixer <id>`
(the `fixer` argument of the `fix` tool) names a registered fixer for the selected findings and
needs `--rule` or fingerprints.

**The orchestrator** (`lighthouse-engine`, the only component that writes) runs rounds,
at most five:

1. check the whole project with every enabled rule; a fix is refused (and reported as
   declined, with the gap) when a file it edits, or a file its rule reads by reach
   (`local`, `neighbors`, `global`), lies in the incomplete scope, because a fix that
   rests on a partial analysis is a guess; a gap with a path covers that file, one of a
   provider without a path covers that provider's files;
2. select the findings (paths, rules, fingerprints; never those a judgment hides),
   ask each one's fixer for a proposal, lower it, and keep the proposals that do not
   collide (the higher `fix.priority` first, then report order, and safety is no key: a fix
   the run may not write is set apart before and takes no span; a proposal with exactly the
   edits of a kept one is covered by it; one that lost an overlap is proposed again in the
   next round);
3. apply the edits to the texts **in memory** (a proposal whose own edits overlap is
   declined; an out-of-range or overlapping edit is an error, never a panic);
4. re-index and re-check **over overlays**: the engine reads the project with the
   candidate texts standing in for the files (protocol `context.overlays`; nothing is
   read from or written to those files), for the rules and analyzers as well as the language
   providers; a program that reads files is run in a copy of the project that holds the texts.
5. take the **safe follow-ups**: the safe fixes of the findings the change introduced in its files and in the files they are charged to (below)
   (the formatter's among them, `core/formatted`), in priority order, at most
   two passes, and check again. They become part of the fix, and so of its preview, when the
   fix is the only one that edits the file; in a file that several fixes of the round edit they
   cannot be told apart, and are reported as applied fixes of their own rule, marked
   `follow_up`, so that every change written belongs to one fix reported. The fixes the run
   may not write are verified in rounds in which none shares a file with another, so that a
   preview carries the follow-ups of its own change.
   A changed file is dropped, back to its text
   before the round, when its check got worse: more findings of error or warn severity for
   some rule in the file (counted per file and rule, as a model fix's verdict is), or a new
   gap in the analysis; so is every file of a fix that spans files, and every file whose
   follow-ups answered a dropped one. A finding new in a file the round did not change is
   charged by the reach of its rule: to nobody (`local`), to the changed files that hold the
   file's neighbours (`neighbors`), or to every changed file (`global`, or a rule that declares
   nothing); the files it is charged to get its safe fixes as follow-ups, and are verified
   and dropped with the change.
   Dropped fixes are reported as declined.

It stops when a round applies nothing (the fixpoint), when a round reaches a state
an earlier one had, or the texts of all files are those of an earlier round (fixes that undo
each other; the note names their rules). A run that does neither stops at 50 rounds and says so.
**Nothing touches the disk until the last round passed.** Then the write has two phases.
First every changed file's hash is checked against the text the run analyzed (recorded when
it was read), and a fix that spans a file that changed is skipped as a whole, all its files,
before anything is written; those fixes are declined as changed concurrently. Then each file
is written atomically (permissions kept), containment re-checked and the hash checked again
right before the rename; if a write still fails, the files already written are put back and
nothing counts as applied. A `--dry-run` never writes. A panic or Ctrl-C before the write
leaves the disk as it was: there is no journal to restore. Declined fixes accumulate over
the rounds without duplicates. A fix is declined, before its fixer is asked, in a file whose
provider does not declare the `overlays` capability. Language plugins never verify fixes themselves:
verification is the re-check on the code model (UCM). An applied fix is not recorded: it records what happened to this checkout, not a judgment.
The run that ends the fixing resolves the findings the fixes removed.

Bundled fixes: `design/declaration-groups` (a `move` of a declaration before the first one it
must precede, or a `reorder` of the file in the order of the declarations' places) and
`testing/file-layout` (a `reorder` of the file that puts the fixtures above, and the helpers below, the tests) are safe;
`design/vertical-distance` (a `move` next to the related symbol or the caller),
`design/no-noise-comment` and `core/no-unused-allow` (a `delete` of the comment or the
directive line) are unsafe. An `impl` block is not a symbol, so
reordering a Rust file cannot move one: such findings are declined and fixed by hand.
`lighthouse check .` on this repository is clean, and `check --fix` brought it there.

## Sandbox

Every external program Lighthouse runs through `lighthouse_process::run` runs in an OS sandbox
that no configuration of the program can loosen: Seatbelt (`sandbox-exec`) on macOS, bubblewrap
on Linux. Plugin processes (`rpc`), the version-control calls of `session` and test support are
outside it; a plugin the project brings (`.lighthouse/plugins`, or a `path` its `lighthouse.toml` names, wherever
it points) starts with the project. The policy has the shape of Anthropic's
sandbox-runtime:

- **Reads** are allowed everywhere except a fixed list of secrets: `~/.ssh`, `~/.gnupg`, `~/.aws`,
  `~/.azure`, `~/.config/gcloud`, `~/.kube`, `~/.docker/config.json`, `~/.config/gh`, `~/.netrc`,
  `~/.git-credentials`, `~/.npmrc`, `~/.pypirc`, `~/Library/Keychains`, `~/.config/lighthouse`,
  `~/.cargo/credentials(.toml)`, `~/.local/share/keyrings`, `~/.password-store`, `~/.config/op`,
  `~/.m2/settings.xml`, `~/.gem/credentials`, and in the project the `.env` files at its root and
  `.lighthouse/local.toml` (a scratch copy of the project leaves them out). Without `HOME` a
  sandboxed program is not run: the secrets cannot be located.
- **Writes** are allowed where the caller says: the scratch copy of a fix or verify run
  and a `TMPDIR` of the run's own, deleted with it; the user's cache directory for checks and
  verification, since linters keep their caches there. An agent also has a `HOME` and
  `XDG_*` of its own, empty, unless its provider sets them, so it never sees the credentials or
  settings of the user. `[sandbox] write` adds places for every program: paths below the
  project or, with `~/`, the home directory (`target`, `~/.cargo/registry`), never a secret.
- **Isolation.** On Linux the program sees empty `/run`, `/var/run` and, when the run needs nothing
  in it, `/tmp`, and the directory of `SSH_AUTH_SOCK`, so the Unix sockets of the user's other
  programs cannot be connected to. On macOS a program may look up only a short list of Mach
  services (users and groups, logging, notifications, per-user directories, certificate
  validation): not the keychain, Launch Services or the network daemons. It leads a session of its
  own and has no terminal.
- **Network** is off. A host-side HTTP proxy on the loopback lets through the hosts the project lists
  in `[sandbox] network` or a program lists in its own `sandbox.network` (a provider's, for an
  agent): `host`, `*.suffix` (below the suffix, not the suffix itself), each with an optional
  `:port` (a name alone is let through on 80 and 443 only; `*`, `*.com` and the like are refused at
  load). The proxy takes host names of plain characters, answers a plain request only when its
  `Host` agrees with the target, serves 64 clients at once and gives a connection 10 s to be made.
  The program finds the proxy in `HTTPS_PROXY`, `HTTP_PROXY` and `ALL_PROXY`; a request to
  another host is refused and the refusal added to the program's stderr. On Linux the namespace has
  no network at all: `lighthouse internal bridge` (hidden) runs inside it, listens on the loopback
  and relays to a Unix socket the host serves.
- **Fail closed.** When the backend is missing or does not work (no `bwrap`, user namespaces
  forbidden), the program is not run: a check leaves the analysis incomplete, a fix or an agent
  fails with "sandbox unavailable: `<reason>`; install bubblewrap, or set `[sandbox] enabled = false`".
  It never falls back to an unsandboxed run.

`[sandbox] enabled = false` is the one way out. It is an environment key, so it can come from any
layer, and every run of a project that has turned it off says "sandbox
off: programs run with your full access".

Known limits. The proxy lets a `CONNECT` through by the host it names and does not look at the TLS
that follows, so a listed host on a shared CDN can be fronted for another, as in sandbox-runtime.
Only the `.env` files at the root of the project are secrets; nested ones are not. The built-in
providers (`lang-go` runs `go env` and the Go toolchain) and the plugins of the user run
unsandboxed. Under bubblewrap an exit code from 129 to 192 reads as a signal. Certificate
validation on macOS goes through `trustd`, which fetches revocation data by itself.

## Fixer spec

The `fix:` block of a rule selects one fixer kind that compiles into a provider of the
single `Fixer` interface. The kinds, their operations and their testing are in
[fixer-spec.md](fixer-spec.md).

## Crates

Dependencies point down only, by the layer table in `lighthouse.toml`; the project configuration (`Project`, rule levels, overrides) is `spec::project`. Each crate has one role; its README carries its row and the entry points and invariants.

| Crate | L | Owns | Never |
| --- | --- | --- | --- |
| [protocol](../crates/lighthouse-protocol/README.md) | 0 | wire types, framing and schemas for plugins and models; also the hashes and folds that host and plugin must compute alike | any lighthouse crate |
| [process](../crates/lighthouse-process/README.md) | 0 | running a process: group, timeout, caps and the [sandbox](#sandbox) policy | what it runs |
| graph | 0 | the incremental query graph and its store, the only cache of analysis | any lighthouse crate |
| [model](../crates/lighthouse-model/README.md) | 0 | every data shape Lighthouse speaks, and how a document is read and stored | processes, network, the store |
| [plugin](../crates/lighthouse-plugin/README.md) | 1 | the plugin SPI (traits, manifests) and the Registry | spec and config |
| [logic](../crates/lighthouse-logic/README.md) | 1 | the rules of a catalog read as logic: queries that say when a rule fires and whether two rules agree | checks, engines and plugins |
| [spec](../crates/lighthouse-spec/README.md) | 1 | the kinds, the Catalog, the Project config and the CEL environment | plugins and libraries |
| [engine](../crates/lighthouse-engine/README.md) | 2 | the orchestration of one run: index, analyze, check, suppress inSource, fix rounds | store and frontends |
| [checks](../crates/lighthouse-checks/README.md) | 2 | the cel and command checks, the bundled pack plugins and the composition logic | a concrete plugin |
| [rpc](../crates/lighthouse-rpc/README.md) | 2 | the process-plugin adapter, wire to core | engine |
| [ml](../crates/lighthouse-ml/README.md) | 3 | the mlops host pipeline: labels, dataset, train, grade, attach | project and catalog |
| [report](../crates/lighthouse-report/README.md) | 3 | reporters, docs rendering and descriptors | store |
| [store](../crates/lighthouse-store/README.md) | 3 | the SQLite store: findings, judgments, signals and records | engine |
| [session](../crates/lighthouse-session/README.md) | 4 | the composition root and the per-command wiring (check, fix, model, signal, hooks logic) | terminal I/O |
| [cli](../crates/lighthouse-cli/README.md) | 5 | the argv and MCP surfaces, the terminal and hook adapters | logic beyond parsing and printing |
| [test-support](../crates/lighthouse-test-support/README.md) | dev | the shared test fixtures and the bundled composition for tests | production use |

- Plugins: [lang-rust](../plugins/lang-rust/README.md), [lang-go](../plugins/lang-go/README.md), [lang-typescript](../plugins/lang-typescript/README.md), [lang-python](../plugins/lang-python/README.md), [lang-yaml](../plugins/lang-yaml/README.md), [lang-toml](../plugins/lang-toml/README.md), [lang-markdown](../plugins/lang-markdown/README.md), [lang-cel](../plugins/lang-cel/README.md), [model-http](../plugins/model-http/README.md), [fake-model](../plugins/fake-model/README.md).

Each crate has one integration-test binary, `tests/it/main.rs` with a module per area.

The core never knows the code model (UCM): the modules of `model` other than `ucm`, and the `store`, `ml`, `report` and `session` crates, import nothing of `lighthouse_model::ucm`. A `forbidden` contract of `design/layers` in `lighthouse.toml` enforces it.

## Flows

Each flow is the path of one operation, as `crate::symbol`; a hop that only forwards is left out. Every edge points down.

- **check.** `cli::terminal` argv and `cli::surface::check::check` → `session::Session::load` (config, catalog, local rules) → `session::check` → `Session::engine` (starts the plugin processes through `rpc`) → `engine::Engine::check` (index, analyze, rules, inSource suppression) → `session::findings::remember` (store, external suppression) → `report::report` → the reply. `check --fix` loads the session once and runs the fix before the check.
- **fix.** `cli::surface::check::fix` → `session::fix::run` → `Session::engine` → `engine::Engine::fix` (propose, settle, write; every round verifies with `Engine::check` on in-memory overlays, and `Engine::fix` is the only writer) → `session::findings::remember` → the reply.
- **MCP.** `cli::mcp::server::call_tool` → `cli::surface::tools` (the tool of the name, its serde arguments) → the same `cli::surface` function the command calls. A tool is its command's twin: one function behind two argument parsers, kept equal by tests.
- **hooks.** `cli::terminal::hook::run` → `answer_event` → `session::check` of the edited file (`PreToolUse` records the baseline, `PostToolUse` diffs against it) and `session::signal` (`capture_prompt`, `capture_findings`, `stop_context`, `digest`) → the reply as agent context.
- **rule test.** `cli::surface::rule` → `session::rules::test_rules` → `Session::in_process_registry` → `engine::RuleTester::check` → `engine::ExampleRun::run_in`, one engine per example, because an engine owns its registry and each example is its own project.
- **model.** `cli::surface::model` → `session::model::{eval, train, attach, rebuild}` (project, records and the model client from the engine) → `ml::{eval, train, attach, rebuild}` (labels, dataset, grading; no project) → `session` writes the revision to the log through `store`.
- **signals.** `cli::terminal::hook` → `session::signal::capture_prompt` (strip, classify) → `store::Store::add_signal` → `Store::signals` (`SignalClass::SAID` is the one list of the classes worth surfacing) → `session::signal::{prompt_context, stop_context, digest}`.

Two suppressions, by design. The engine applies the suppressions written in the source (`lighthouse:disable` directives), which are part of the code being analyzed; the store applies the external ones (judgments in the judgment log), which belong to the project's memory. The first needs no store, so a run without one still honors directives.

The wire model is not the core model. A plugin's `index` result is converted in `rpc::convert` to the UCM, so a plugin in another language can change its wire types and the core can change the UCM without either breaking the other.

## Models

A model is the provider of a task, named `<provider>/<model>`, and a plugin kind beside language
providers. A task has one standard body: `classification` (TypeSafe System One), `embedding`
(OpenAI Embeddings) and `agent` (an agent session in a scratch copy). Chat Completions are not a task:
they are the logprobs adapter behind `classification`. Lighthouse generates nothing itself; a
model fix is an `agent`'s. The probability of a
classification comes from the model's own distribution, never from a number the model writes.

A project binds `classification` in layers chosen per rule, where an abstention falls through
to the next (the attached Revision, `rules."<id>".classification`, `[models] classification`, then a review
task); a layer may be a route of equivalent models that fails over on error or rotates. The
runtime, the wire, `model-http`, labels, datasets, `rule eval` and `model train` are in
[models.md](models.md).

## Frontends

The CLI, the MCP server and the agent hooks are frontends over one shared layer,
`lighthouse-session`: it loads a project (configuration, local rules, catalog),
runs a check and remembers it, records judgments, tests and authors rules, and
renders the agent skill. A frontend parses its own input and prints the result;
it holds no logic of its own, so a judgment recorded through MCP, the CLI or a
hook is the same record in the same log. Fixing is the same: `check --fix [--dry-run]
[--unsafe-fixes] [--fixer <id>]` and the MCP `fix` tool call one session operation.
Hooks never fix.

```text
 lighthouse-cli ── surface: the operations both frontends share (check [--fix], review, rule, ...)
                ├ cli: the terminal (docs, init --agent, hook claude-code, ...)
                └ mcp: `lighthouse mcp`, tools and resources over stdio (rmcp)
        └── lighthouse-session ── engine, ml, store, spec, checks, rpc, report
```

Rule authoring is gated: `rule_create` and `rule_update` build the candidate
local layer in memory, compile its rules and run every example through the whole
engine; the file under `.lighthouse/rules` is written (through a temporary name)
only when all of that passes, so a rejection leaves the project untouched.

The agent skill is generated from the catalog and the configuration
(`lighthouse docs generate --reference` writes `skills/lighthouse/SKILL.md`, and
`docs check --reference` covers it; `init --agent claude-code` writes the project's own copy): the loop,
rules of conduct, how to query rules, and a digest of the active rules.
See [agents.md](agents.md).

## Dogfooding

Lighthouse checks its own sources. The repository's `lighthouse.toml` enables the
bundled `core`, `design` and `testing` plugins with their recommended projects (`<plugin>/strict` adds the advice that is too noisy to recommend, such as `design/max-name-words`) and
the Go and Rust plugins built by `make plugins`, and `make lint` (part of `make ci`)
ends with `lighthouse check .`, which must exit 0: a finding is either fixed in the code, or it exposes a rule or
provider that is imprecise, and that is fixed instead of silenced. The only
overrides are for `crates/lighthouse-rpc/tests/conformance/**`, whose fixtures describe code on
purpose.

The Rust plugin resolves names syntactically, so its edges are a lower bound
(see the `lang-rust` section of [plugin-protocol.md](plugin-protocol.md)). Rules
that count callers therefore have to fail safe: a method called through a
receiver whose type is not written in the code is recorded as a possible use of
every non-`pub` method of that name (a `heuristic` edge that counting analyses
ignore), which keeps `design/no-redundant-symbol` from
reporting a method that has an unseen caller.
