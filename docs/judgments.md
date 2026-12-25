# Judgments

A finding is a question: does this code follow the rule? A judgment is the answer. It is kept with
its reason in `.lighthouse/judgments.jsonl`, which is committed with the code, so that the question is
asked once.

## Judge a finding

```sh
lighthouse review list                       # the findings, each with its fingerprint
lighthouse review show 74e4e58               # one of them in full
lighthouse review resolve 74e4e58 --judgment pass --reason "the name says it all"
```

| You think | `--judgment` |
| --- | --- |
| the finding is right, and will be fixed | `fail` |
| the finding is right, and the code stays as it is | `fail --suppress "<why>"` |
| the finding is wrong | `pass` |
| the rule should not look at this code at all | `notApplicable` |

`lighthouse review list --status narrowing` lists what was judged `notApplicable`: code the rule
should be narrowed to leave out.

## Suppress it in the code

With `--suppress`, a person's answer is written where the code is, as a comment that is reviewed in
the diff:

```go,ignore
//lighthouse:disable-next-line design/exported-doc -- the name says it all
func Save(path, text string) error {
```

You can write it by hand. The forms are those of ESLint:

| Directive | Reaches |
| --- | --- |
| `lighthouse:disable-next-line <rule>, … -- <reason>` | the next line and the declaration it documents |
| `lighthouse:disable-line <rule>, … -- <reason>` | its own line |
| `lighthouse:disable <rule>, … -- <reason>` | up to `lighthouse:enable <rule>`, or the end of the file; at the top of a file, all of it |

- It is a comment of the language of the file. In Markdown it is an HTML comment on a line of its own,
  `<!-- lighthouse:disable-next-line <rule> -- <reason> -->`. A documentation comment holds none.
- It names its rules and gives a reason; one without a reason is ignored and reported
  (`core/directive-reason`).
- One that suppresses nothing any more is reported (`core/no-unused-directive`).

Where the file cannot hold a directive, or adding the line would change another finding, the
suppression goes into the log, and the answer says why.

## What a judgment does

`pass`, `notApplicable` and a suppressed `fail` keep the finding out of the report. A `fail` alone
leaves it there and stops asking for a review.

A judgment holds while the question is the same. It expires, and the finding comes back with a note, when

- the rule changes its meaning: its requirement, severity, scope or params. A new check for the same meaning
  changes nothing;
- the evidence of the finding changes.

Moving the code within its file or renaming the rule does not matter.

**An error is not a matter of judgment.** A judgment on a finding of a rule written with severity
`error` is recorded and does not hide it; only a directive in the code does. Findings of rules written with
`warn` or `info` can be hidden, at whatever level the project reports them.

When several judgments stand on one finding, a person's wins over an agent's, and an agent's over a model's;
between equals the later one wins.

## Suppressions an agent proposes

An agent cannot put a finding aside on its own. Its `fail` with a suppression is a proposal: the finding
stays in the report until somebody else accepts it, a person or an agent of another name.

```sh
lighthouse review list --status proposed
lighthouse review accept 74e4e58
```

Who judges is said by `--attributed-to person|agent[:<id>]`, else by `LIGHTHOUSE_ATTRIBUTED_TO`, else
it is the person configured in git. It is a statement, not a proof: it prevents a slip, not a fraud.

## The files

| File | Holds | Shared |
| --- | --- | --- |
| `.lighthouse/judgments.jsonl` | the judgments and suppressions, and the models attached to rules | committed |
| `.lighthouse/lighthouse.db` | what earlier checks saw: when a finding first appeared, when it went away | ignored; may be deleted |

One record is one line, and no line is ever changed, so branches merge by keeping the lines of both.
`lighthouse init` tells git so (`merge=union`). A record carries a copy of what was judged: the message,
the evidence, the measures of the code, the params of the rule and the commit.
`lighthouse review history <fingerprint>` shows all judgments of a finding.

A check records the findings it saw and marks as resolved those that are gone, but only where it looked:
nothing is resolved for files it did not report, rules it did not run or parts it could not analyze.
`--no-store` neither records nor applies judgments. `lighthouse review prune` deletes resolved findings that
nobody judged.
