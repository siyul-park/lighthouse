# Wrapping a linter

A linter that writes SARIF 2.1.0 is wrapped, not rewritten: a `command` check names the program with
`output: sarif`, and Lighthouse turns each result into a finding. The bundled rules that wrap a tool (`go/compiler-assertions`,
`markdown/links`) do not install it: a missing tool leaves the analysis incomplete. A linter of your own is a
rule of the project (`.lighthouse/rules`); its command runs with your privileges, like any program of the project (see [architecture](architecture.md#rules)). The command is a program like
every other ([programs](programs.md)): this page is only what is particular to SARIF.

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
      columns: bytes                  # golangci-lint counts bytes and omits columnKind
```

## Reading

- **Exit codes** are `success`, `[0, 1]` unless the program says otherwise. The log is read after a clean code as
  well as a findings code, for tools that always exit 0 (a `sh -c 'cargo clippy --message-format=json |
  clippy-sarif'` pipeline exits with its last command). Another code is an error.
- **Incomplete, never clean.** No output at all, output that is not a SARIF log, a log of another version than
  2.1.0, and a findings code over a log with no result each leave the analysis incomplete (exit 3), with the start
  of stderr in the message. Only a log that was read and holds no result is clean.
- **`sarif`** keeps the results whose `ruleId` matches one of `rules` and whose `level` is one of `levels` (a
  result without a level is a `warning`); both default to everything. Globs are those of module paths: `*` is a run
  of characters inside one segment, `/` and `::` separate segments, `**` spans segments. `sarif` is refused
  without `output: sarif`.
- **Location.** The first location is used. `uri` is resolved against `uriBaseId` and `originalUriBaseIds`
  (following up to four bases), or read as a `file:` URI (`file:///a`, `file://localhost/a`, `file:/a`), or taken
  relative to the project root, which is what a tool that writes plain relative paths means. A `#` or `?` suffix
  is cut, `%XX` escapes are decoded, and `.` and `..` segments are folded. A result without a location is about
  the project.
- **Dropped results.** A result in a file the project does not have is dropped, and the run says so in a notice
  with the count and the first path.
- **Columns** are one-based and converted to byte columns. The unit is, in order: `sarif.columns`
  (`utf16CodeUnits | unicodeCodePoints | bytes`), the run's `columnKind`, then UTF-16 code units. SARIF names the
  two kinds in §3.14.27 and requires `columnKind` from a producer that processes text and reports results, but
  gives no default for a log that omits it, so the last step is Lighthouse's choice, and golangci-lint, which
  omits it, needs `columns: bytes`. If a file cannot be read to convert, its results start at column 1 and a
  notice names the first such file.
- **Message** is `message.text`, else the rule's `messageStrings[message.id]` with its `{n}` arguments filled,
  else the rule id. `ruleIndex` is the position in `tool.driver.rules`; a negative value means none.
- **Severity** is the rule's; the tool's `level`, `ruleId`, name and `helpUri` are evidence.
- **Suppressions.** A result with a `suppression` whose `status` is `accepted` (or absent: §3.35.3 gives no
  default) is the tool's own (`//nolint`, an attribute). It is reported as a suppression of its kind (`inSource` or
  `external`) with the tool's justification: hidden like a directive, visible in SARIF output. Tools that leave
  such results out of the log, as golangci-lint does, show nothing.
- **Identity** is the rule, the innermost project symbol that contains the start (else the file) and the message
  with each run of digits replaced by `#`. Names stay, so two findings about different callees in one place are
  different findings. The tool's `partialFingerprints` are not used: most hash the line text, which moves more
  often than a symbol does.

## A tool without SARIF

A tool that prints `path:line[:col]: message` on stderr, as `go vet` does, is wrapped with `output: lines` and
`stream: stderr`: `command: [go, vet, ./...]`. A line that places itself in a project file is a finding; the
rest (`# pkg` headers) is ignored, and an exit code other than `0` with no such line leaves the analysis
incomplete.

## A question of form

No rule reads a syntax tree. A question of form is asked as follows:

| Question | Use |
| --- | --- |
| Who calls what, with which arguments, inside which call | `select: reference`: `to.qualified_name`, `arguments`, `enclosing` |
| Size, nesting, branches, parameters, types | natives of the function |
| The text of a line or a comment | `request.file.text`, `object.text` |
| Shape alone (a `defer` in a loop, an operator, a missing `else`) | a `command` check that wraps ast-grep or Semgrep, SARIF output |
| Shape joined with types | the language's own linter (go-errorlint, clippy, typescript-eslint), wrapped |

A wrapped tool's match cannot be joined with `request.module` or a symbol's natives in one
expression.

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

## Verified against the tools' documentation

- golangci-lint v2 writes SARIF with `--output.sarif.path=stdout` (or a file path), v1 with `--out-format sarif`
  (the migration guide: "Previously 'sarif'" is `--output.sarif.path`,
  <https://github.com/golangci/golangci-lint/blob/main/docs/content/docs/product/migration-guide.md>). It exits
  `1` when it found issues (`--issues-exit-code`, default 1; a timeout is 4;
  <https://github.com/golangci/golangci-lint/blob/main/pkg/commands/run.go>). Run with v2.12.2, a result has
  `ruleId` (the linter), `level`, `message.text`, a relative `uri` without `uriBaseId` and `startLine` /
  `startColumn` in bytes, with no `columnKind`; stdout holds only the log. It keeps
  its cache in the user's cache directory, where a check may write, and nowhere else outside the temporary
  directory of its run.
- Clippy has no SARIF output of its own: `cargo clippy --message-format=json | clippy-sarif`
  (<https://github.com/psastras/sarif-rs>). It builds in `target` and reads the registry, so a
  project that wraps it says `[sandbox] write = ["target", "~/.cargo/registry", "~/.cargo/git"]`.
- ast-grep 0.51.4, run as the check above: `scan --inline-rules` with `--format sarif` writes SARIF
  2.1.0 with `columnKind` `unicodeCodePoints` and exits `0` for findings of severity `warning`. It
  flags a `defer` directly in a loop and not one in a function literal inside the loop.
- SARIF 2.1.0
  (<https://docs.oasis-open.org/sarif/sarif/v2.1.0/errata01/os/sarif-v2.1.0-errata01-os-complete.html>):
  `columnKind` §3.14.27, `originalUriBaseIds` §3.14.14, `uriBaseId` resolution §3.4.4, `suppression` §3.35.
