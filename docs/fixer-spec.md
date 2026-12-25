# Fixer spec

The `fix:` block of a rule is declarative and selects one fixer *kind*; every kind
compiles into a provider of the single `Fixer` interface, the way declarative rules
compile into `Checker`, and bundled fixers are such specs registered by their plugin through
`Plugin::fixers()` under the rule's id. Local rules in `.lighthouse/rules/*.yaml` carry
a `fix:` too.

```yaml
fix:
  safety: safe            # safe | unsafe: the cap on what the fixer may claim
  priority: 0             # higher goes first when fixes overlap; default 0
  requires: [extent]      # optional provider capabilities; absent means declined
  # exactly one of:
  type: cel               # cel | command | model
  edits: >-               # CEL that returns a list of edits
    [move(object, after(request.finding.evidence.caller))]
  command: [gofmt, -s, -w, "{{ request.file.path }}"]   # a program (programs.md): no shell
  output: files           # files (the default: what it changed in a scratch copy) | stdout (the new text)
  stdin: none             # none | file; also env, timeout, success, sandbox
  scope: file             # symbol | file | references | files: how far it may change files (a command: file by default; cel and model: references)
  model:                  # an agent rewrites the extent of the finding; see models.md
    prompt: "Rename, do not delete."   # optional: added to the fix prompt
```

- **`cel`** is one CEL expression, `edits`, that returns a list of edits, as a Kubernetes
  MutatingAdmissionPolicy returns patches; an empty list proposes none. CEL never mutates: the
  six constructors `remove`, `add`, `replace`, `move`, `rename` and `reorder` (with the
  anchors `before`, `after`, `start` and `end`) build values that state edits over code-model
  nodes. The expression sees `request.finding` (`message`, `span`, `symbol`,
  `evidence`, `fingerprint`), `object` (the node of the finding, found again from it and built
  as the check built it, with the same attributes, and the fields the fix reads; a
  finding that cannot be traced to its node is an error, and a fix that reads `object` of a
  directive, a rule document, or a module or reference whose check sets an `identity` is
  refused when the catalog loads), `request.file`, `params` and the `variables.<name>` of the rule's check, so a
  fix never redefines what its check computed. Text is computed with CEL's strings. `requires` follows from the
  constructors called (`move`, `reorder`, `before` and `after` need `extent`; `rename` needs
  `complete-references`). The constructors and their parameters are generated into
  [rules/fix-operations.md](rules/fix-operations.md); what each means over the code
  model (the extent a move takes along, the group a removed `const` spec belongs to) lives in
  the lowering, not in per-rule code. `replace(symbol, ...)` and `remove(symbol)` need `extent`
  and are declined without it; `add` appends the end of line of the file it writes to.
  When `edits` and the variables it reaches read neither `object`, `request.module` nor
  `request.finding`, the fix is the file's: it is made once for all findings of the rule in a
  file, unless its `scope` is `symbol`. There is no key for this.
- **One fix, one preview.** Findings that one change fixes, such as those of a file's fix or of
  one run of an agent, are shown one preview, which says how many they are (`findings`); their
  `applied` entries have one `fix` number, counts of fixes count the change once, and the
  fingerprint of any of them applies it. A SARIF log carries it on the first of their results.
- **Text written into a region of a host** (a fence, a scalar) is written with what stands before the declaration of the region on every line: indentation and `>`. A fix of several lines is declined when that is anything else (the region starts inside a line, as in a quoted scalar or a TOML string), when the host folds or rewrites the lines of a region of that language (a quoted scalar over several lines, YAML's `>`), or when no declaration of the region holds the place. A `>` block of one line of code has no fold to see and is not told apart, and an indented outermost declaration passes its own indentation on.
- **An `impl` moves with its type.** A Rust `impl` block that holds a listed member is one declaration of the file, placed where its first member is, with its comments and attributes, so a `reorder` never puts a type below it. One that holds a hidden member stays, and so does a type such an `impl` follows. An `impl` that holds no listed member, such as `impl Marker for Row {}`, moves with the type or block it follows right below, and nothing is put between them; one elsewhere in the file stays where it is.
- **The moves of one fix are one change**, made over the file as it is: what goes after a
  declaration goes along with it, and what goes after several comes after the last of them. A
  declaration that cannot move stays, saying why, and the others are moved; so do those that go
  after one another. A type with members in an `impl` beside it stays.
- **What is hidden is not moved.** A `move` or a `reorder` leaves in place a declaration about
  which a finding of the rule is hidden, by a directive or a judgment, in any file and for the rest
  of the run, also when the finding ends because its neighbours moved. A `reorder` keeps the specs
  grouped with it too, and leaves in place one that the order puts before a declaration of its
  owner in an earlier block, saying why.
- **A kept preview is applied as it was shown, or nothing is.** An application writes nothing, and
  says why, when the findings it names were not all shown the same change, or
  when a change shown is also for a finding that a directive or a judgment hides since. When a later
  preview replaces the change of all the named findings, that later one is what was shown last, and
  the command applies the last shown change.
- **Scope** is one value for a `cel` and a `model` fix: `symbol` (the extent of the finding),
  `file` (its file), `references` (the default: its file and the files that refer to the symbols
  the change touches, transitively, so a changed signature comes with its callers, and a caller
  whose own signature changes with its callers) or `files` (any indexed file). A rule
  narrows `[fix] scope`, the project never widens it. A change outside the scope is declined
  `out-of-scope`, naming the file and the reason; the re-check covers the changed files and the
  files that refer to them.
- **`model`** is a fix by an agent that edits, not a derivation. A rule has one when it is
  listed in `[fix] rules` and `[models] agent` is bound, whether it says `fix: {type: model}`
  (optionally with `prompt` and a `scope`) or has a check and no
  fix of its own. Without an `agent` binding the finding stays a review task carrying the brief.
  The agent runs in a scratch copy of the project, once per file; each changed file is a
  whole-file `Replace`, `unsafe` unless the project says `[rules."<id>"] safety = "safe"` for the rule
  (`safety: safe` in the rule itself is refused). The orchestrator
  keeps it only if the scope holds, the finding is gone, nothing of `warn` or `error` is new in the
  changed and referencing files and they are fully analyzed, then writes it (`[fix] unsafe = true`,
  or `--unsafe-fixes`) or reports a preview; `--no-unsafe-fixes` previews it for one run, and
  `[fix] verify` programs must pass over the fixed texts first. The analysis check shows that the
  code can still be analyzed, not that it builds: name a build as a verify program for that.
  Examples need no `fixed` for it.
  See [models.md](models.md#fixes-by-a-model) and [models.md](models.md#the-agent-that-edits).
- **`command`** is a program ([programs.md](programs.md): the shape, the environment, the
  placeholders, the exit codes) run for one finding. Its result
  is changes: `output: files` (the default) takes what it changed in a scratch copy of the project,
  `output: stdout` with `stdin: file` makes it a filter, which writes the new text of `{{ request.file.path }}` and
  needs no copy. It goes the way an agent's change goes: one scratch copy, one collection of what
  changed, one scope check and one mapping to the classes (`scope` is `file` unless the rule
  says otherwise; a filter is always `file`). A change that stays within the scope is the
  proposal; a run that changed no file declines the finding with what the program said (stderr) as the
  reason; an exit code outside `success`, a signal or a timeout fails it. `{{ request.file.path }}`,
  `{{ request.finding.line }}`, `{{ request.finding.symbol }}` and `{{ request.rule.id }}` fill whole arguments; the finding is in `LIGHTHOUSE_RULE` as JSON and the
  rule's params in `LIGHTHOUSE_PARAMS`. The result goes through the same containment, verify and
  rollback as any other fix.
  **Programs run with your privileges.** Programs (command fixes and checks, plugins, command providers and `[fix] verify`) run as the project's own, whoever wrote them, like build scripts: only check projects whose config you have read. The repository cannot grant anything itself: no setting in `lighthouse.toml` changes that. A program named by a relative path is the project's own, run from the project root; programs outside the project (`gofmt`, `rustfmt`) run by command line.
- **Validation** (every load of a plugin's or a project's catalog; the bundled one in the build's tests): exactly one kind; a rule
  with an implementation; `safe` only on rules that author `error`; every CEL expression and
  template compiles; operation parameters are well-typed (one of `before`/`after`, `node`
  or `file` and `span`); a command is a valid program (a program, known placeholders, an output it may have);
  `rename` lists `complete-references`; placeholders fill whole arguments; and the rule has an invalid example with
  `fixed`. The workspace tests also check that every bundled `fix` has its rule and a
  registered fixer, that every `reorder` key is registered and that the `requires` list
  covers what the operations need.
- **Priority.** When fixes overlap in a round, the one with the higher `priority` is taken and the
  others are proposed again in the next round; a tie goes by the order of the findings. Safety is no
  key: a fix the run may not write takes no span, so it never blocks one that is written. Content
  fixes have the default `0`; the formatters have `-100`, so they never win an overlap and
  formatting follows the fix that won.
- **Safe follow-ups.** Whoever makes a fix, a rule, a command or an agent, it is judged on its change
  plus the safe fixes of the findings that change introduced in its files, applied in priority order
  in at most two passes. Those fixes become part of the fix and its preview, so unformatted output of a
  reorder or an agent is formatted and not declined as `introduced`; the rule holds for any safe
  cleanup. In a file that several fixes of a round edit they cannot be told apart, and each is
  reported as an applied fix of its own rule (`followUp: true`, `(follow-up)` in the text), so
  that every change written belongs to exactly one fix. A preview is made in a round of its own
  where another would edit its file, so it carries the follow-ups of its own change. A finding no safe fix clears still counts against the change. A run that names its own
  `--fixer` settles nothing.
- **The formatter is a rule.** `core/formatted` (severity `error`) has one program per language
  under `languages.<id>`, chosen, as every program is, by the language the file is written in and
  not by that of its regions, for the program reads the file itself. It checks with the tool's list
  mode (`gofmt -l`, `rustfmt --check -l`) and fixes with the tool as a filter (`stdin: file`,
  `output: stdout`, `safe`, `priority: -100`); the Rust one runs with the edition of the crate that
  holds each file (`{{ request.file.edition }}`, which the Rust provider states: the nearest
  package's, in its manifest or in the workspace it inherits from, else Cargo's default, 2015;
  `cargo fmt` formats every target, not the files it is given, and needs a manifest at the root). They are in the recommended sets of
  the language packs. To use another formatter, switch the rule off and add a
  rule of the project that names it.
- **Testing:** an invalid example may carry `fixed:`, the new text of each file that
  changes. `lighthouse rule test` applies the fix to the example (unsafe ones too),
  asserts the files equal `fixed` (a final newline aside), checks that the rule no longer
  fires and that applying the fix again changes nothing. `rule_create` and `rule_update`
  run the same examples in their gate.
