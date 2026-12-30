# Agents

A coding agent uses Lighthouse in three ways: it calls the MCP tools, hooks check its edits as it makes them, and a skill tells it how to work
with rules and judgments.

```sh
lighthouse init --agent claude-code
```

This sets up Claude Code in the project. It adds to files that exist, keeps what you wrote, and changes nothing when run again:

| File | Gets |
| --- | --- |
| `lighthouse.toml` | a default configuration, when there is none |
| `.mcp.json` | the server `lighthouse mcp` |
| `.claude/settings.json` | the hooks, and `LIGHTHOUSE_ATTRIBUTED_TO=agent:claude-code` |
| `.claude/skills/lighthouse/SKILL.md` | the skill, with the rules of the project |

`lighthouse` must be on the `PATH` of the agent. Any other agent that speaks MCP can start `lighthouse mcp`; the hooks are for Claude Code only.

A check runs the programs the configuration names, with your privileges inside the [sandbox](programs.md#sandbox). Let an agent check only projects whose configuration you
have read.

## The tools

Each tool is a command of the command line under another name: `rule_show` is `lighthouse rule show`, `fix` is `check --fix`. It takes the same options in camelCase and returns what
`--format json` prints. [mcp.md](mcp.md) lists all of them with their arguments.

The server reads the configuration and the rules at every call, so a new rule holds at once. It keeps one project loaded: a call that needs it waits while a `fix` runs, which can
take minutes when a model writes the fix.

A run that could not check something has the status `incomplete`, never `clean`.

### Read a report

`check` groups the findings by rule and says once what they share:

```json
{"status":"findings","counts":{"error":0,"warn":2,"review":2},
 "groups":[{"rule":"design/exported-doc","severity":"warn","review":true,
   "requirement":"…","expected":"…",
   "files":{"bar/bar.go":[["3:1","message","a1b2c3d"],["5:6","message","e4f5a6b",{"evidence":{}}]]}}],
 "resolve":"review_resolve {fingerprint, judgment, suppress?, reason?}"}
```

A finding is its place, its message and the start of its fingerprint, which the other tools accept. A fourth element holds what sets it apart from the group: its `evidence`, a `note` why a
judgment does not hide it, and `review`. At most 25 findings are shown (`limit`); `omitted` counts the rest. `detail: "full"` gives one complete record for each finding.

### Fix

A group whose rule has a fix says so in `fix`: who makes it, whether it is `safe`, and in `apply` the call that makes it. `fix` needs to be told what to fix, by `fingerprints`, `paths` or `rule`. It
writes safe fixes; it returns the others as `previews`, each with its diff and the call that writes exactly that. `dryRun` writes nothing.
A group with `brief: true` is fixed by hand: `review_show` gives the task. What happens in a fix is in [Fixes](fixer-spec.md#what-happens-to-a-fix).

### Ask before an edit

`rule_ask` takes an edit as a unified diff and says what it would do, without writing or remembering anything: `fired`, the findings it adds, `cleared`, those it removes, and a verdict.

| Verdict | Meaning |
| --- | --- |
| `forbidden` | an `error` or a `warn` is added |
| `permitted` | none is, by the rules that ran; `undecided` lists the rules that need a model |
| `unknown` | something could not be analyzed |

The diff may change files and add them in directories that exist. It may not rename or delete files, nor touch `.lighthouse/` or `lighthouse.toml`.

### Judge

`review_resolve` records a judgment ([Judgments](judgments.md)). An agent's suppression is a proposal that hides nothing until another reviewer accepts it with `review_accept`; an agent that
reviews passes a name of its own, such as `attributedTo: "agent:reviewer"`. Through MCP nobody is a `person`: a person's judgment outranks an agent's, so an agent must not make one.

### Write a rule

`rule_create` takes a [rule](rule-pipeline.md) and writes it to `.lighthouse/rules/`; `rule_update` replaces one. Both refuse a rule whose examples do not pass or that contradicts another rule, with the reason,
and then write nothing.

```json
{ "document": {
  "apiVersion": "lighthouse/v1alpha1",
  "kind": "Rule",
  "metadata": { "name": "local/short-notes" },
  "spec": {
    "title": "Notes stay short",
    "context": "Notes are read at a glance.",
    "scope": { "subject": "file" },
    "requirement": "A note file MUST NOT exceed three lines.",
    "severity": "error",
    "check": { "type": "cel", "where": "object.lines > 3",
               "message": "{{ object.path }} is too long", "evidence": { "path": "object.path" } },
    "examples": [
      { "name": "long", "language": "text", "kind": "invalid",
        "files": [{ "path": "a.txt", "body": "a\nb\nc\nd\n" }], "expect": [{ "line": 1 }] },
      { "name": "short", "language": "text", "kind": "valid",
        "files": [{ "path": "a.txt", "body": "a\n" }] } ] } } }
```

A new rule is `proposed` and reports nothing until a person sets `status: accepted` in its file. It runs when `local/recommended` is in `extends`, or `rules` names it. The reply names rules
that may already say the same.

`rule_check` compares a rule with those in force before it is written:

| Field | Says |
| --- | --- |
| `contradicts` | order rules that no arrangement of the code satisfies together, with the smallest example |
| `impliedBy` | rules that report every subject this one reports |
| `changed` | for a rule that exists: where the new version reports otherwise |
| `conflicts` | the conflicts its examples declare |

What it does not find is not proved: `bounded` and `incomplete` say how far it looked.

## The hooks

The hooks report what the session brought in, not what was there before, and never fix anything.

| Event | Does |
| --- | --- |
| before an edit | remembers the findings of the file, once a session |
| after an edit | gives the agent up to 5 new errors and warnings of that file |
| at the end of a turn | sends the agent back once, with up to 10 new errors or what could not be checked; other new findings are a note to the user |
| when you write a prompt | records a [signal](#signals) |
| at the start of a session | starts the [server](#the-server) |

Only the edit tools are watched: a file changed by a shell command is not. A directory without `lighthouse.toml` is left alone. When a check cannot run, the agent is told that nothing was checked. A hook that
fails never blocks the agent, and each has a time limit.

### The server

`lighthouse serve` keeps a project loaded, so that `check` and the hooks need not start its plugins each time. The first hook of a session starts it; it ends after 30 minutes without a command. The result is
the same without it. `lighthouse serve status` says whether it runs, `lighthouse serve stop` ends it, `--no-serve` or `LIGHTHOUSE_NO_SERVE=1` does without. It writes to
`.lighthouse/cache/serve.log`.

### Signals

What you say in a session is often a decision that no rule holds yet. The prompt hook records each prompt as a signal, with a class: `directive`, `correction`, `preference`, `none`, or `abstain` when it cannot tell.
What Claude Code puts into a prompt is not what you say: the message of another agent or task and a system notification are not recorded, and a block it inserts, such as `<system-reminder>`, is cut first.
New and resolved findings of the session are signals too. Signals stay in `.lighthouse/lighthouse.db`, which is not committed. A prompt is kept as an excerpt of at most 200 characters, without code
and with secrets removed, for 30 days.

```toml
[spec.signals]
surface = "on"        # shadow, the default, only records
retention = "30d"
```

With `on`, the agent is also told: that a prompt reads like a decision and which rules may already say it, which rules hold at the start of a session, and at the end of a turn which signals are open. A signal is settled by the
rule that comes of it, whose `provenance.wasDerivedFrom` names `signal:<id>`, or by `rule_signal_dismiss`. `lighthouse rule signals` lists the open ones.
