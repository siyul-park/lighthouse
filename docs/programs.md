# Programs

Lighthouse runs a program to check a rule, to fix one, to verify fixes, and as a model provider. It is
described in the same way at each place, and runs in a sandbox. This page is the reference of that
description.

```toml
command = ["golangci-lint", "run", "--output.sarif.path=stdout", "--show-stats=false", "./..."]
env     = { GOFLAGS = "-mod=mod" }
timeout = "2m"
output  = "sarif"
sandbox = { network = ["proxy.golang.org"], write = ["~/.cache/golangci-lint"] }
```

## Where a program stands

| Place | Runs | Gives |
| --- | --- | --- |
| `check: { type: command }` of a rule | once per file, once over a list of files, or once over the project | findings |
| `fix: { type: command }` of a rule | for a finding | changes |
| `[spec.fix] verify` | once, after the fixes by an agent | findings; one withdraws the newest fix, then the one before |
| `[spec.models.providers.<name>] command` | for a question, or for a fix | an answer, or changes |

## Fields

| Field | Meaning | Default |
| --- | --- | --- |
| `command` | the program and its arguments; there is no shell. A bare name is found on `PATH`, one with a `/` from the project root | required; a list alone is a program with only a `command` |
| `env` | variables it gets besides [the common ones](#environment) | none |
| `timeout` | how long it may run; then its whole process group is ended | `2m`; `10m` for an agent and for `verify` |
| `stdin` | `none`, or `file`: the text of the file it runs for | `none` |
| `cwd` | `root`, or `file`: the directory of the file it runs for, for a tool that looks for its configuration there | `root` |
| `output` | what it prints: [the results](#results) | `lines` for a check, `files` for a fix, `status` for `verify`, `stdout` for a provider |
| `stream` | `stdout` or `stderr`, for `lines` and `status` of a check | `stdout`; for `status`, stderr unless it is empty |
| `success` | the exit codes that mean it ran | `[0, 1]` for `lines` and `sarif`, else `[0]` |
| `sarif` | which results to take: `rules`, `levels`, `columns` ([Wrapping a linter](wrapping-linters.md)) | all |
| `matrix` | a param of the rule, a list of tables of variables: the program runs once with each, and its findings begin with the values | none |
| `files` | globs of the files a check runs for | the files of the rule's scope |
| `independent`, `follows`, `reads` | [what it reads](#what-a-check-reads) | any file |
| `batch` | for a bundled check only: the command for many files at once, beside a `command` that reads one file on stdin | none |
| `sandbox` | `network` and `write`, added to those of the project | none |

A fix also has `scope`, `safety` and `priority` ([Fixes](fixer-spec.md)).

## Placeholders

A placeholder is a whole argument, never a part of one, and a value that starts with `-` is refused.

| Placeholder | Is | In |
| --- | --- | --- |
| `{{ request.file.path }}` | one file: the program runs once per file | check, fix |
| `{{ request.files }}` | many files: the program runs as often as the argument list requires | check |
| `{{ request.file.<attribute> }}` | what the language plugin says of the file, such as `edition`; files with different values are not run together | check, fix |
| `{{ request.finding.line }}`, `{{ request.finding.symbol }}` | where the finding is | fix |
| `{{ request.rule.id }}` | the rule | check, fix |
| `{model}` | the model | provider |

A check with none of the first two runs once over the project.

## Results

| `output` | Read as |
| --- | --- |
| `lines` | each line is a finding. `path:line[:col]:` in front places it; a line that is only the path of a project file stands for line 1 of it. On `stderr`, only lines that name a place in a project file count |
| `sarif` | each result of a SARIF 2.1.0 log is a finding |
| `status` | an exit code outside `success` is the one finding; what was printed is its evidence |
| `files` | the files it changed in its copy of the project are the fix |
| `stdout` | what it prints is the new text of the file. With `stdin = "file"` it needs no copy of the project |

A program that cannot start, runs out of time, prints too much or exits with another code did not
run: a check leaves the analysis incomplete, a fix is declined with the end of its stderr. So does a check with
`lines` or `sarif` that exits with other than 0 and reports nothing. A fix that changes nothing is declined with what it said.

## What a check reads

What a program answered is kept until something it may have read changes. Lighthouse cannot see what it
reads, so the rule says it, and is believed. Of a check that is neither bundled nor says `independent` or
`follows`, only a clean answer is kept: one that found something runs again every time.

| The rule says | Runs again when |
| --- | --- |
| nothing | any file of the project changes |
| `reads: ["go.mod", "**/*.go"]` | one of these files changes, comes or goes, or what the language plugins read |
| `follows: true`: it also reads what a file names, as a link checker does | the file, a file of the same language, or the list of files changes |
| `independent: true`: the result of a file depends on that file and the tool's configuration | that file changes |

The program itself and the files that configure it always count. A file the project leaves out does not,
unless a language plugin says that it read it. `check --no-cache` runs everything.

## Environment

Every program gets `PATH`, `USER`, `LOGNAME`, `LANG`, `HOME` and `TMPDIR`, then the `env` of the listed plugins, then
its own `env`. For a rule there are also `LIGHTHOUSE_RULE`, the finding or rule as JSON, `LIGHTHOUSE_PARAMS`, and `LIGHTHOUSE_API_VERSION`, the version of their form. An
agent gets an empty `HOME` of its own.

`${NAME}` in a value of `env`, or of the `headers` of a provider, is your variable `NAME`. It is not
expanded anywhere else, so that no secret is on a command line. In messages and logs the value is replaced by `${NAME}`.
A variable that is not set is an error.

## Sandbox

Every program runs in a sandbox of the operating system: Seatbelt on macOS, bubblewrap on Linux.

- **It reads** everything but known places of secrets: the credentials of ssh, gpg, cloud, git and package tools and the keychains below
  your home directory, and the project's own `.env` files and `.lighthouse/local.toml`.
- **It writes** a temporary directory of its own and, for a fix, a copy of the project; a check also writes your cache directory.
- **It reaches no network**, except through a proxy that lets only listed hosts through.

```toml
[spec.sandbox]
network = ["proxy.golang.org", "*.example.com:8443"]   # a name alone means ports 80 and 443
write = ["target", "~/.cargo/registry"]
```

These hold for every program of the project. When the sandbox is not available, the program is not
run, and the analysis is incomplete. `enabled = false` turns it off, and every run says so.

Not in the sandbox are the plugins, and what they run, such as `go`. They start with your privileges,
like a build script: check only projects whose configuration you have read.

Known limits:

- The proxy trusts the name of a host and does not look into TLS, so one host behind a shared CDN can stand in for another.
- Only the `.env` files at the root of the project are secret.
- On macOS a program that starts a daemon with `setsid` outlives its timeout, and file watchers get no events.
- On Linux an exit code from 129 to 192 reads as a signal.
