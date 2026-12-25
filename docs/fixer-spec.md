# Fixes

A rule can say how its findings are fixed, in its `fix` block. `lighthouse check --fix` makes the
fixes, checks the result and writes only what holds. This page explains the block to somebody who writes a rule,
and what happens to a fix.

```yaml
fix:
  type: cel               # cel | command | model
  safety: unsafe          # safe | unsafe
  edits: "[move(object, after(request.finding.evidence.caller))]"
```

| `type` | Makes the fix by | Use it for |
| --- | --- | --- |
| `cel` | an expression that gives a list of edits | what the code model can say: move, remove, insert |
| `command` | a [program](programs.md) | a formatter, or a tool with a fix of its own |
| `model` | an [agent](models.md#let-an-agent-fix) the project chose | what needs judgment |

A rule has one fix, or one for each language in `languages.<id>.fix`.

## Safe and unsafe

A `safe` fix keeps the meaning of the program and is written by `--fix`. An `unsafe` one is shown with its diff,
and written with `--unsafe-fixes`. Only a `cel` or `command` fix of a rule with severity `error` can be `safe`:
where a finding is open to judgment, so is its fix.

A project has the last word on one rule, and on all:

```toml
[spec.rules]
"design/exported-doc" = { level = "warn", safety = "safe" }   # write the fixes of this rule

[spec.fix]
unsafe = true                                                 # write every verified fix
```

`--no-unsafe-fixes` shows them for one run whatever the project says. A shown fix is applied as it was
shown, by the fingerprint of a finding it is for:

```sh
lighthouse check --fix --unsafe-fixes --fingerprint 74e4e58
```

It is refused when a file it changes is no longer what it was.

## Write a `cel` fix

`edits` gives a list of edits; an empty list proposes nothing. The constructors, `remove`, `add`, `replace`,
`move`, `rename` and `reorder`, are described in [Fix operations](rules/fix-operations.md). The expression sees
`request.finding`, `object`, `request.file`, `params` and the `variables` of the check, so it need not compute anything again.

An edit names a declaration and not lines: moving it takes its comments and attributes along, and in Rust an `impl` block
goes with its type. What cannot be moved stays, and the reason is reported.

An expression that does not read `object`, `request.module` or `request.finding` is one fix for the whole file: it is made and
shown once for all findings of the rule there.

## Write a `command` fix

With `output: files`, the default, the program changes files in a copy of the project. With `stdin: file` and
`output: stdout` it is a filter: it reads the file and prints the new one, which costs much less.

```yaml
fix:
  type: command
  safety: safe
  priority: -100
  command: [goimports, -format-only]
  stdin: file
  output: stdout
```

## How far a fix may go

`scope` limits what a fix may change; a change outside it is refused.

| `scope` | May change | Default of |
| --- | --- | --- |
| `symbol` | the declaration of the finding | |
| `file` | its file | `command` |
| `references` | its file, and the files that refer to what the fix changes, and so on | `cel`, `model` |
| `files` | any file of the project | |

For a fix by an agent, `[spec.fix] scope` is a second limit: the narrower of the two holds.

## Test a fix

An `invalid` example with `fixed`, the text of each file afterwards, tests the fix: `rule test` applies it, compares,
and checks that the finding is gone and that fixing again changes nothing. A `cel` or `command` fix needs one.

## What happens to a fix

1. The project is checked. A fix is not made where the analysis is incomplete, or for a finding that a
   judgment or a directive hides.
2. The fixes that do not overlap are applied in memory. Where two overlap, the one with the higher `priority` goes first, and the
   other is made again in the next round. Formatters have `-100`, so that they come last.
3. The project is checked again. The safe fixes of what the change itself brought in, its formatting
   for example, become part of it.
4. A file with more errors or warnings of any rule than before, or with a part that can no longer be analyzed, goes back to
   what it was, with every file of the same fix.
5. This repeats until nothing is left to fix, at most 50 times.
6. Only then are files written, each only if it is still what was read.

`check --fix` ends with the report of what is left. `--dry-run` prints the diff and writes nothing. A
fix that was not made is listed with its reason.
