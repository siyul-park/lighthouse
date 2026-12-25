# Models

Lighthouse works without a model. With one, it can do two more things:

| Task | What the model does | Setting |
| --- | --- | --- |
| classify | says how probable it is that a piece of code breaks a rule | `classification` |
| edit | an agent changes the code to fix a finding | `agent` |

A rule never names a model: rules are shared, while the models at hand, their cost and what may leave the machine differ. The project, or
its user, says which model does what.

```toml
[spec]
plugins = ["lang-go", "model-http"]

[spec.models]
classification = "ollama/qwen3-coder:30b"
agent = "claude/sonnet"

[spec.models.providers.ollama]
protocol = "openai"
url = "http://localhost:11434/v1"
cost = 0
```

A model is `<provider>/<model>`, split at the first `/`. These tables may also stand in your own file for all projects, there without
`spec.` ([Settings of one machine](configuration.md#settings-of-one-machine)).

## Which subjects a model is asked about

A rule asks about the code its check cannot decide: the subjects for which `abstain` is true, or all of its `scope` with
`check: {type: model}` ([The rule model](rule-pipeline.md)). The question is the requirement of the rule, or its `prompt`, with its examples.

The answer is a probability. From 0.9 on, the subject is a finding, at most a `warn`, with the probability as its `confidence`. Below, the subject
is reported for `review`: nobody decided it, and it never changes the exit code. Answers are cached.

Models are asked in this order, each only about what the one before left open:

1. the model attached to the rule ([below](#train-a-model-on-your-judgments));
2. `classification` of the rule: `"design/feature-envy" = { level = "info", classification = "ollama/qwen3-coder:30b" }` in
   `[spec.rules]`;
3. `classification` in `[spec.models]`;
4. a person or an agent, through `lighthouse review list`.

Without a model for a rule, its open subjects are not collected, and one notice counts such rules. `--all-models` collects them for review,
and `--no-models` asks no model.

| Key of `[spec.models]` | Meaning | Default |
| --- | --- | --- |
| `budget` | requests one run may send to models with a `cost`; the rest is left for review. Such models are also asked only about the files a run reports | 200 |
| `routing` | where a request starts in a list of models: `ordered`, at the first, or `round-robin` | `ordered` |
| `explore` | the share of an attached model's fails that is sent on, so that somebody checks what it is surest of | 0.05 |

A list, `classification = ["a/x", "b/y"]`, names models that stand in for each other: the next one is asked when one *fails*, not when it is
unsure. A model that failed three times is left out for the rest of the run, with a notice.

## Providers

A provider has a name and one of three ways to reach it:

| Key | Reaches | Speaks |
| --- | --- | --- |
| `url` | a service over HTTP, by the plugin `model-http`, which `plugins` must list | `protocol`: `openai` or `typesafe` |
| `command` | a [program](programs.md) | `protocol = "typesafe"` to classify; no protocol for an agent |
| `plugin` | a listed plugin that offers models | [the wire protocol](plugin-protocol.md) |

`protocol = "openai"` or `"typesafe"` without `url` is that company's own service, with the key in `OPENAI_API_KEY` or `TYPESAFE_API_KEY`.

A chat model (`openai`) is asked for one word, and the probability is read from its `logprobs`. It must return them, so an agent such as
`claude -p` cannot classify, and a reasoning model needs room to think first:

```toml
[spec.models.providers.openrouter]
protocol = "openai"
url = "https://openrouter.ai/api/v1"
headers = { Authorization = "Bearer ${OPENROUTER_API_KEY}" }
body = { provider = { require_parameters = true }, reasoning = { effort = "low" }, max_tokens = 1024 }

[spec.models.providers.nvidia]
protocol = "openai"
url = "https://integrate.api.nvidia.com/v1"
headers = { Authorization = "Bearer ${NVIDIA_API_KEY}" }
body = { chat_template_kwargs = { enable_thinking = false } }
```

`${NAME}` is read from the environment and is never written to a log or a cache. `body` is merged into each request. `cost`, 1 unless said otherwise,
counts against the budget. `timeout` is that of one request, 2 minutes unless said otherwise.

A program that classifies reads a System One request on stdin and prints the response:

```toml
[spec.models.providers.script]
command = ["python3", "scripts/classify.py", "{model}"]
protocol = "typesafe"
```

```json
{"state": {"text": "func Save…"}, "model": "fast", "questions": {"design/exported-doc": {"instructions": {"prompt": "…"}}}}
{"model": "fast", "answers": {"design/exported-doc": {"type": "noul", "noul": 0.93}}}
```

`noul` is the probability that the subject breaks the rule. An answer left out leaves the subject open.

## Let an agent fix

An agent changes a copy of the project; Lighthouse checks the copy and takes over what holds. Three settings are needed: the agent, how to run it, and the rules it may
fix. Naming an agent alone permits nothing.

```toml
[spec.models]
agent = "claude/sonnet"

[spec.models.providers.claude]
command = ["claude", "-p", "--output-format", "text", "--permission-mode", "acceptEdits",
           "--allowedTools", "Read,Edit,Write,Glob,Grep", "--model", "{model}"]
env = { ANTHROPIC_API_KEY = "${ANTHROPIC_API_KEY}" }
sandbox = { network = ["api.anthropic.com"] }

[spec.fix]
rules = ["design/exported-doc", "testing/*"]
verify = [["go", "test", "./..."]]
```

`lighthouse check --fix` then shows the fixes of the agent with their diffs, and `--unsafe-fixes` writes them.

| Key of `[spec.fix]` | Meaning | Default |
| --- | --- | --- |
| `rules` | rules an agent may fix, ids or globs. A rule with a `cel` or `command` fix keeps that | none |
| `scope` | the widest change: `symbol`, `file`, `references` or `files` ([Fixes](fixer-spec.md#how-far-a-fix-may-go)) | `files` |
| `verify` | [programs](programs.md) that must pass with the fixes in place | none |
| `context` | tokens of code around the findings that the agent is given | 4000 |
| `unsafe` | write verified fixes without `--unsafe-fixes` | `false` |

`agent` in the entry of a rule in `[spec.rules]` names another agent for one rule, and `safety = "safe"` there writes its fixes without `--unsafe-fixes`.

### Run other agents

An agent is a `command` without a `protocol`: it gets its task on stdin and edits files in its working directory. It has a home of its
own, so it does not find your login: give it the key in `env`. It reaches only the hosts in `sandbox.network`.

```toml
[spec.models.providers.codex]
command = ["codex", "exec", "--sandbox", "workspace-write", "--model", "{model}", "-"]
env = { OPENAI_API_KEY = "${OPENAI_API_KEY}" }
sandbox = { network = ["api.openai.com"] }

[spec.models.providers.opencode]
command = ["opencode", "run", "--pure", "--model", "{model}"]
sandbox = { network = ["integrate.api.nvidia.com"] }

[spec.models.providers.opencode.env]
NVIDIA_API_KEY = "${NVIDIA_API_KEY}"
OPENCODE_DISABLE_PROJECT_CONFIG = "1"
OPENCODE_CONFIG_CONTENT = '''
{"permission": {"*": "deny", "read": "allow", "list": "allow", "glob": "allow", "grep": "allow", "edit": "allow"},
 "provider": {"nim": {"npm": "@ai-sdk/openai-compatible",
   "options": {"baseURL": "https://integrate.api.nvidia.com/v1", "apiKey": "{env:NVIDIA_API_KEY}"},
   "models": {"z-ai/glm-5.3": {}}}}}
'''
```

Give an agent the narrowest permission that lets it edit files, never a flag that skips its permissions or its sandbox.

### What happens in a run

1. The findings of one file with the same scope, at most 20, are one task. The task holds the rules with examples, the findings with their code,
   and the declarations and uses around them.
2. The agent works in a copy of the project that is a git repository of one commit and that holds the fixes accepted so far.
3. A change outside the scope, or to a file that is no part of the project, rejects the whole attempt. So do a file created or deleted.
4. The safe fixes of the rules are applied to what it changed, and the project is checked again. The change is kept when a finding it was asked about is gone and no file has more
   errors or warnings of any rule than before.
5. At the end the `verify` programs run. When one fails, the changes are undone from the newest on until all pass.

What the agent says is a note, never a verdict. The report gives, for each rule, how many findings were asked about, verified, written, shown and declined, with
the reason. A fix that was shown is written as it was, without asking again:

```sh
lighthouse check --fix --unsafe-fixes --fingerprint 74e4e58
```

A finding without a fix stays for review; `lighthouse review show <fingerprint>` prints the same task for whoever takes it.

### See what an agent did

With `events`, the report also says which files the agent read that its task did not give it, what it searched and how often it used each
tool. `events` maps the JSON lines the agent prints to these calls, in CEL. The directory [recipes](../recipes) holds the
providers of Claude Code, Codex, Gemini CLI and opencode with their `events`: copy one into your own file, and add `env` and
`sandbox` as above. The [schema](../schema/project.schema.json) describes each key (`EventsSpec`).

## Train a model on your judgments

Judgments are labels. When a rule has enough of them, a small model that runs on the machine can learn from them. It needs `model-local` in
`plugins`.

```sh
lighthouse rule eval design/prefer-method                                    # how good is the check now?
lighthouse model train design/prefer-method --model local/learned            # prints local/learned@sha256:<hex>
lighthouse model attach design/prefer-method --model local/learned@sha256:<hex>
```

- `rule eval` gives precision and recall with 95% intervals, measured on the judgments of people and on the examples, and whether they meet the policy: precision 0.9, or what
  `evaluation = { precision = …, recall = … }` of the rule says. `--audit 50` writes code the check did not flag to a table for you to
  label; without such labels recall is not known.
- `model train` learns from the judgments made under the present meaning of the rule. A person's counts 1.0, an agent's 0.7, a model's 0.5. `--from-model` adds the
  sure answers of another model. The first run downloads an embedding model. With fewer than 10 labels on either side, only their rate is learned.
- `model attach` grades the model as `rule eval --model` does, on labels it did not learn from, and refuses it when it misses the policy, loses recall, fails a valid
  example or decides nothing new. Nothing overrides that. `model detach` removes it.

What is attached is recorded in `judgments.jsonl`; the model itself is a file in `.lighthouse/models/`, which is not committed. In a new clone,
`lighthouse model rebuild` makes it again from the labels. Until then a check says so and goes on without it.
