# Wrapping a linter

A linter you already use can report through Lighthouse: its findings are then judged, suppressed and shown like all others. If it writes SARIF 2.1.0, a rule names the
[program](programs.md) and says what to read:

```yaml
spec:
  scope: { subject: project }
  severity: error
  check:
    type: command
    command: [golangci-lint, run, --output.sarif.path=stdout, --show-stats=false, ./...]
    output: sarif
    sarif:
      rules: [errcheck, staticcheck]
      levels: [error, warning]
      columns: bytes
```

A tool that prints `path:line[:col]: message` needs no `sarif`: `output: lines`, and `stream: stderr` for one like `go vet` that prints there. Lines of another form are ignored.

Lighthouse does not install the tool. When it is missing, the check is incomplete.

## Choose what to read

| Key of `sarif` | Meaning | Default |
| --- | --- | --- |
| `rules` | globs over the ids of the tool's rules: `*` stays within a segment, `/` and `::` separate segments, `**` spans them | all |
| `levels` | the levels to take; a result without one is a `warning` | all |
| `columns` | what a column counts: `utf16CodeUnits`, `unicodeCodePoints` or `bytes` | what the tool says, else UTF-16 |

golangci-lint counts bytes and does not say so, which is why it needs `columns: bytes`.

## What becomes of a result

- **Severity** is that of your rule. The level, the rule id and the help link of the tool are kept as evidence.
- **Place** is the first location, relative to the project. A result in a file that is not part of the project is dropped, and a notice counts them. One without a place is about the project.
- **Identity** is your rule, the symbol around the place, and the message without its numbers. So a finding keeps its judgment when lines move, and two messages that name different things are two findings.
- **A suppression of the tool**, such as `//nolint`, counts when the tool writes it to the log; golangci-lint leaves such results out.
- **Exit codes** 0 and 1 mean that the tool ran; `success` names others.
- **Never clean by mistake.** No output, output that is no SARIF 2.1.0, or a code that says "found something" with an empty log make the check incomplete.

## Examples of tools

| Tool | Command | Needs |
| --- | --- | --- |
| golangci-lint 2 | as above | |
| Clippy | `sh -c "cargo clippy --message-format=json \| clippy-sarif"` ([sarif-rs](https://github.com/psastras/sarif-rs)) | `[spec.sandbox] write = ["target", "~/.cargo/registry", "~/.cargo/git"]` |
| ast-grep | `ast-grep scan --format sarif --inline-rules <rule>` | |

## Check the shape of code

A rule cannot read a syntax tree. What it can ask for, and what to use for the rest:

| Question | Use |
| --- | --- |
| who calls what, with which arguments, inside which call | a `cel` check with `select: reference` |
| size, nesting, parameters, types | the [attributes](rules/attributes.md) of a function |
| the text of a line or a comment | `request.file.text`, `object.text` |
| shape alone, such as a `defer` in a loop | ast-grep or Semgrep, wrapped |
| shape together with types | the linter of the language, wrapped |

```yaml
spec:
  scope: { subject: project }
  severity: warn
  check:
    type: command
    command:
    - ast-grep
    - scan
    - --format
    - sarif
    - --inline-rules
    - |
      id: no-defer-in-loop
      language: go
      severity: warning
      message: defer runs when the function returns, not at the end of an iteration
      rule:
        kind: defer_statement
        inside:
          kind: for_statement
          stopBy:
            kind: func_literal
    output: sarif
```
