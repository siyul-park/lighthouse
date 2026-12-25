# Programs

Lighthouse runs external programs at four places: the check of a rule, the fix of a rule, the programs of `[fix] verify` and the command of a model provider. They are one thing, a **program**, with one shape, one way to run, one environment and one way to read the result. What differs between the places is which placeholders the command line may hold, which outputs make sense and when the program runs, and that is all the place decides.

## The shape

One schema, `$defs/program` in [rule.schema.json](../schema/rule.schema.json), is read at every place. A bare list of strings is a program that has only a `command`.

```toml
command = ["golangci-lint", "run", "--output.sarif.path", "/dev/stdout", "{{ request.files }}"]
env     = { GOFLAGS = "-mod=mod", NVIDIA_API_KEY = "${NVIDIA_API_KEY}" }
timeout = "2m"
stdin   = "none"      # none | file
cwd     = "root"      # root | file
output  = "sarif"     # lines | sarif | status | files | stdout
success = [0, 1]
sarif   = { rules = ["errcheck", "govet:*"], levels = ["error", "warning"], columns = "utf16CodeUnits" }
sandbox = { network = ["proxy.golang.org"], write = ["~/.cache/golangci-lint"] }
```

| Field | Meaning | Default |
| --- | --- | --- |
| `command` | The program and its arguments, run without a shell. | required |
| `env` | Variables besides the one allowlist ([environment](#the-environment)). A value may hold `${NAME}`: the user's variable ([credentials](#credentials)). | none |
| `matrix` | Only a check with `output: lines` or `status`: the name of a param of the rule, a list of objects that map variable names to strings (the shape of `strategy.matrix.include` of GitHub Actions). The program runs once for each item, with the item added to its `env`; a name `env` also has, or one `env` may not set (`LIGHTHOUSE_*`), is refused. Each finding's message starts with the item's `KEY=value` pairs, sorted and joined by spaces, then a colon and a space (`GOARCH=arm64 GOOS=linux: a.go:3: undefined: x`), so the same finding on two items has two fingerprints; an error names the item too. An empty list runs nothing and is clean. `{{ request.file.path }}` and `{{ request.files }}` work inside each run. The param must be declared in the rule's `params` as an `array` of `object` items with string values. | none |
| `timeout` | How long it may run. SIGTERM, a grace period, then SIGKILL, for the whole process group. | `2m`; `10m` for an agent and for a `[fix] verify` program |
| `stdin` | `none`, or `file`: the text of `{{ request.file.path }}`. | `none` |
| `cwd` | Where it runs: `root`, the project's root, or `file`, the directory of `{{ request.file.path }}`, for a tool that looks for its configuration from where it runs (`rustfmt` on stdin finds the `rustfmt.toml` nearest the file). `file` needs `stdin: file` or `{{ request.file.path }}` in the command, or is the check of a rule whose scope is `file`: a run has one file. A check of a rule of scope `file` that runs where its subject file is (`gcassert ./...` for a `go.mod`) keeps every finding it places in a file under that directory. Under `file`, `{{ request.file.path }}` is the file's name from its directory and a relative path the program prints (`path:line:` or a path alone) is relative to that directory. A file whose directory is not on disk (a buffer not saved yet) runs at the root. | `root` |
| `batch` | Only a bundled check with `stdin: file` and `independent`: the command that tells many files at once, with `{{ request.files }}`, run at the root for the files of a run that have no stored findings; `command` runs for the one file an edit changed. Files the run names beyond the ones it was given are left out, and a file it names is run alone with `command`, not answered from the batch: a tool that follows `mod` reaches a module through its parent, under the parent's configuration (a `rustfmt.toml` in a module directory), so what it names is a guess; what it does not name is clean. | none |
| `output` | What it prints, which decides the result ([results](#results)). | `lines` for a check, `files` for a fix, `status` for a verify program, `stdout` for a provider |
| `stream` | The stream that holds what it found: `stdout`, or `stderr`, where `go vet`, `go build` and `gcassert` print. Only with `output: lines` or `status` in a check. Under `lines` on `stderr` only a line that places itself in a file of the project (`path:line[:col]:`, or only the path) is a finding; every other line (`# pkg`, `See /tmp/x.log for full output.`) is the program's chatter and is ignored; an exit code other than `0` with no such line is an error, with the tail of stderr, not a clean run. Under `status`, an exit code outside `success` with nothing on the named stream is an error too. | `stdout`; for `status`, stderr, or stdout when stderr is empty |
| `success` | The exit codes that mean the program ran. Any other code, a signal or a timeout is an error, never a clean result. | `[0, 1]` for `lines` and `sarif` (linters exit 1 with findings), `[0]` otherwise |
| `independent` | What the program finds in a file depends on that file and the program's configuration alone (`gofmt -l`, `markdownlint-cli2`), not so for a program that follows what a file names (`rustfmt` given the file as an argument follows its `mod` declarations, so it is not `independent` that way; `rustfmt` given the text on stdin does not, and is; `lychee` and links). Only with `{{ request.files }}` or `{{ request.file.path }}`. A check that is `independent` keeps the findings of a file while the file, the program and its configuration are as they were, and over `{{ request.files }}` runs once for the files of a run that have no stored findings and tells each its findings. | `false` |
| `follows` | The program reads what a file names besides the file (`lychee` and the files its links point to). Only with `{{ request.files }}` or `{{ request.file.path }}`, and not with `independent`. A check that follows keeps the findings of a file while the project's files, the text of its files of the same language, the program and its configuration are as they were. | `false` |
| `reads` | Only a check that is neither `independent` nor `follows`: the files of the project the program reads, as globs of project-relative paths ([reading](#what-a-program-reads)). | none: any file |
| `sarif` | How a SARIF log is read, under SARIF's names: `rules` (globs over `ruleId`), `levels`, `columns` (`utf16CodeUnits`, `unicodeCodePoints`, `bytes`). Only with `output: sarif`. | every result |
| `sandbox` | What the program may reach besides the project's `[sandbox]`: `network` (hosts) and `write` (places). Its lists are added to the project's. | none |

A check adds `files`, globs of the project-relative paths the program is run for; a fix adds `scope`, `safety`, `priority` ([fixer spec](fixer-spec.md)).

## Results

`output` says what the program prints, and so what its result is. There is no role field.

| Result | `output` | Read as |
| --- | --- | --- |
| findings | `lines` | one finding per non-blank stdout line (stderr under `stream: stderr`, where only the lines that place themselves in a project file count). A leading `path:line[:col]:` places it. A line that is only the path of a project file, as `gofmt -l`, `rustfmt -l` and `prettier --list-different` print (or `<stdin>`, as `rustfmt -l` prints for the text on stdin, which names the file the program was run for), places it at line 1 of that file with the rule's title as the message, once however often the tool names the file. Any other line attaches to the file the program was run for, or to the project. |
| | `sarif` | one finding per SARIF result, filtered by `sarif`. See [wrapping linters](wrapping-linters.md). |
| | `status` | one finding when the exit code is not in `success`. A program that only passes or fails is a check whose one finding is the failure, so what it printed does not identify the finding (the program and the values of its `matrix` item do, with the file). What it printed on its `stream`, or on both without one, with the files of the project named from the root, is the evidence, so a judgment expires when the program says something else; the end of it is the message. |
| changes | `files` | the files the program changed in its scratch copy of the project |
| | `stdout` | stdout is the new text of `{{ request.file.path }}`: a filter (`stdin: file`), which needs no copy of the project |

A program that cannot start, outlives its timeout, exits with a code outside `success` or prints more than the output cap is an **error**: a check leaves the analysis incomplete (exit 3), a fix is declined with the tail of stderr as the reason, a verify program withdraws nothing it was not asked to. So is a check under `lines` or `sarif` that exits with a code in `success` other than `0` and reports nothing: a linter that exits 1 with no finding, as `rustfmt` does on a file it cannot parse, did not run clean. `status` is exempt, for its code is its result. An empty set of changes is `unchanged`, with what the program said as the reason; that is how any fixer, a command or an agent, declines.

## Where a program is bound

| Place | Result | Chosen by | Runs |
| --- | --- | --- | --- |
| rule `check: {type: command}` | findings | the rule | once per file (`{{ request.file.path }}`), per batch of files (`{{ request.files }}`), or once over the project |
| rule `fix: {type: command}` | changes | the rule | per finding, in a fix round |
| rule `fix: {type: model}` | changes | the project binds the agent: `[models] agent`, `rules."<id>".agent` | per batch of findings of a file, in a fix round |
| `[fix] verify = [program, …]` | findings (`lines` or `status`) | the project | once per fix run, after the rounds; a failure rolls the newest run of an agent back, and the next, until it passes; their findings are declined |
| `[models.providers.<n>] command` | an answer (a `protocol`), or changes (an agent: no `protocol`) | the project or the user | per classification request, or per fix |

The rule says *what* runs it (`check` and `fix` have the same types: `cel`, `command`, `model`); the project binds *which* model or agent. A bundled rule cannot name the user's agent, model or credentials.

## The command line

No shell: the first element is the program, found on `PATH` or, when it has a `/`, relative to the project root.

- **Placeholders** fill whole arguments, never part of one, so a value cannot grow into an option; a value that starts with `-` is refused. A placeholder the place does not accept is refused when the project loads. One set exists everywhere:

  | Placeholder | Is | Accepted by |
  | --- | --- | --- |
  | `{{ request.file.path }}` | the project-relative path of one file | check, fix |
  | `{{ request.files }}` | as many paths as the argument list allows, over as many runs as it takes | check |
  | `{{ request.file.<attribute> }}` | what the provider of the file's language states of it under that name (`{{ request.file.edition }}`, the edition of the Rust crate that holds it) | check, fix |
  | `{{ request.finding.line }}`, `{{ request.finding.symbol }}` | where the finding is and the symbol it is about | fix |
  | `{{ request.rule.id }}` | the id of the rule | check, fix |
  | `{model}` | the model part of the reference | provider |

- **An attribute of a file** is read from the provider that indexed it. In a check with `{{ request.files }}` the files are run in groups that share the value, one group per value, so a run has one; in a check with `{{ request.file.path }}` and in a fix it is the value of the file. A file whose provider states no such attribute is an error that names the file and the attribute, never a run without a value. A check names `{{ request.file.<attribute> }}` only beside `{{ request.file.path }}` or `{{ request.files }}`.
- **Batching follows the placeholders.** `{{ request.files }}` runs over many files per run (the batch of a bundled check is split into parts of at least 64 files when it is large, and the programs of all batches run side by side, at most one for each thread), `{{ request.file.path }}` once per file, neither once over the project. A rule whose scope is `file` is run for one file at a time. What a program is told is kept as the [result cache](architecture.md#result-cache) says.
- **A program per language.** A rule's `languages.<id>.check` and `languages.<id>.fix` are full blocks (`type: command`, `command`, and the rest) that replace the rule's own `check` and `fix` for the files of that language: nothing is taken from the rule's block, not `files`, `independent` or `safety`. A file runs the block of its language (the language of its provider, not of an embedded source), else the rule's own, else is skipped; a rule with no `check` of its own needs one in every language it lists. The blocks may differ in `type` (a `command` for Go on a `cel` rule), and the fix blocks of a rule are all `cel` or all `command` (a `model` fix stays the rule's own) and agree on `safety`, `priority` and `scope`, since the plan has one of each per rule. A rule judged over the project (`scope.subject: project`) takes only `command` blocks of languages, beside a `command` check or none of its own. `core/formatted` is such a rule.
- A program the project or a plugin names runs with your privileges, like a build script: only check projects whose config you have read. A plugin the project names by a `path`, wherever it points, is one of them, as is a plugin of the user's plugin directory.

## What a program reads

A check that is neither bundled nor `independent` nor `follows` may read any file, so any edit runs it again. One that says what it `reads` runs again only when a listed file that matches, or lies directly in a directory a language provider says it read, changes, appears or goes, or when what the providers say they read does. The declaration is trusted, as `independent` is: nothing watches what the program reads. A file the project does not list (ignored, `vendor/`) is not in the key unless a provider states it: a rule that runs `! grep BAD gen.txt` stays clean after `BAD` is written to an ignored `gen.txt`, with or without `reads`, until `check --no-cache`.

## The environment

One allowlist, at every place: `PATH`, `USER`, `LOGNAME`, `LANG`, then `HOME` and `TMPDIR`, then the `env` of the loaded plugins' manifests, then the program's own `env` (which overrides a plugin's), then `LIGHTHOUSE_RULE`, `LIGHTHOUSE_PARAMS` and `LIGHTHOUSE_API_VERSION` where a rule is involved. An agent has a `HOME` and `XDG_*` of its own, empty, so it never sees the user's credentials or settings; every other program keeps the user's. A plugin's `[spec] env` is static (no `${NAME}`), never `LIGHTHOUSE_*` or a forwarded name, and two plugins may not give one name two values; a change of it makes stored findings stale.

## Credentials

A key reaches a program in the channel of its reach, with one rule: `${NAME}` is the user's variable `NAME`, with no default and no nesting.

- A program: `env = { NVIDIA_API_KEY = "${NVIDIA_API_KEY}" }`.
- An HTTP provider: `headers = { Authorization = "Bearer ${OPENROUTER_API_KEY}" }`, any scheme (`x-api-key`, `api-key`), plus `body` merged into each request body. At the service a `protocol` names, the header has a default: `openai` sends `Authorization: Bearer ${OPENAI_API_KEY}`, `typesafe` `Bearer ${TYPESAFE_API_KEY}`.
- `${NAME}` expands only in `env` and `headers` values, never in `command`, so a secret is in no argv. The expanded value is never written into a note, a log or a cache key: the key holds the name and a hash of the value, and what a program echoes, on stdout or stderr, is scrubbed to `${NAME}` before it becomes a finding, a note, a notice or an error. A fix that prints the new text of a file (`output: stdout`) is not scrubbed there: its stdout is data, not a message. An unset variable is an error that names the variable.

## Sandbox and the network

Every program runs in the [OS sandbox](architecture.md#sandbox). It reads everything but secrets, writes only its own places, and reaches only the hosts listed. The project's `[sandbox] network` and `write` apply to every program; a program's own `sandbox` lists are added, so a provider's hosts do not widen a check's. A program is **remote** when the hosts it may reach, the project's `[sandbox] network` and its own `sandbox.network` together, are not empty, or its provider's `url` is not loopback: what leaves the machine is what reaches a host. A `url` is loopback when its host is exactly `localhost` or an IP address in `127.0.0.0/8` or `::1`; `127.attacker.example` is not. A remote provider is the one a budget and routing apply to. On macOS, Seatbelt blocks FSEvents, so the file watchers inside agents fail harmlessly. Known limit on macOS: there is no PID namespace, so a program that starts a daemon with `setsid` leaves the process group, and the timeout does not kill it; on Linux the namespace takes it down with the program.

## One path for a change

A command fix and an agent change files by the same path.

1. **A scratch copy** of the project, secrets excluded, with the fixed texts of the run in place of their files, as a repository with one commit of that state: a tool finds its root, `git diff` works, and an agent that refuses to run outside a repository runs. The copy holds the files the project's own ignore files let through, not those of the user's global excludes, so it does not depend on one machine; git runs in it with every `GIT_*` variable cleared and `-C` the copy, so an inherited `GIT_DIR` never reaches the user's repository. Clones are copy-on-write where the file system has them. A filter (`stdin: file`, `output: stdout`) needs no copy.
2. **One collection** of what changed in it against the texts it started from.
3. **One scope check**, `file` (the finding's file; the default of a command fix), `symbol`, `references` or `files` ([fixer spec](fixer-spec.md)). A change outside it rejects the whole attempt.
4. **One outcome mapping** to the classes `unchanged`, `out-of-scope`, `failed`, `timeout`, `introduced`, `conflict`.

Then the orchestrator applies the change in memory, re-checks it, adds the safe fixes of what it introduced, and writes only what the checks accept ([architecture](architecture.md#fixing)).

Programs at a rule and at verify are deterministic by contract. Agents are not: they go through routes, budget, failover and the edit cache ([models](models.md)).
