# Rule pipeline

Lighthouse is not a fixed rule pipeline. It is a rule evolution system: a **rule** is
the source of truth, and Lighthouse repeats **evidence → check → judgment → revision** on it.
This page defines that model with as few concepts as possible. The methods behind trained
classifiers and repository mining are in [learning.md](learning.md). The [roadmap](roadmap.md)
says what exists today (see [Status](#status)).

## Concepts

```text
 Rule ─┬─ meaning       what it demands             → meaning version
           └─ check         how it is evaluated now     → check revision
 Evidence                   what was observed
 Judgment                   pass | fail (conformance) or notApplicable (applicability)
 Suppression                why a fail is not acted on
 Revision                   an approved change to a rule, with its evaluation
```

| Concept | Is | Absorbs |
| --- | --- | --- |
| Rule | what was decided and why, and how it is evaluated (`Rule` resource) | guideline, pattern, proposal (a rule with `status: proposed`) |
| Evidence | what was observed, with provenance; carries no result | signal, snapshot, incident, mined edit |
| Judgment | a recorded result on one subject for one meaning version, drawn from evidence: conformance (`pass`/`fail`) or applicability (`notApplicable`) | label, example (an authored judgment on an example subject), audit and exploration samples |
| Suppression | a recorded reason not to act on a `fail` (SARIF suppression) | directive (`inSource`), intentional exception and won't-fix (`external`) |
| Revision | a change to a rule, with its evaluation and approval | promotion, demotion, narrowing, widening, model attachment |

**Meaning version and check revision are the central axis.**

- A judgment belongs to the meaning version it was made under. It holds while that version and its evidence are unchanged.
- The check revision of a finding hashes the check and the fix that apply in its language (the language's block, else the rule's own) and the attributes read there: editing the `go` block of a rule leaves the check revision of a Rust finding as it was.
- A new check revision (a better predicate, a retrained model, a narrower selector) never expires judgments, so a check improves without losing its history.
- A new meaning version never silently inherits judgments.
  - Older judgments may be reused only as evidence.
  - They become judgments for the new version only after revalidation: by a model, a person or an agent, or in bulk as one explicit, recorded approval that names the actor.

## Rule

A rule is a `Rule` resource committed with the catalog (see
[architecture](architecture.md)). Its fields, and nothing more:

| Group | Fields |
| --- | --- |
| Meaning (hashed into the meaning version) | `requirement` (RFC 2119 wording; an exception is in it when the sentence is wrong without it), `scope`, `severity`, `params`, `languages.<id>.params` |
| Record (ADR) | `title`, `context` (why), `consequences`, `status`, `supersedes` |
| Enforcement | `check` (optional; none = documentation), `fix` (optional) |
| Examples | `examples`: authored judgments (`valid`, `invalid`, `fixed`); an invalid example names the lines it fires on (`expect`, at least one; a `path` names the file when the example has several). With no model asked, `rule test` asserts the subjects a model would judge as selected and counts them in `review`, neither a pass nor a failure; `rule eval` measures their verdicts |
| Provenance | `provenance`: PROV `wasDerivedFrom` (papers, source documents, issues, signals) |

- `status` follows MADR: `proposed`, `accepted`, `rejected`, `deprecated`, `superseded`.
- `supersedes` is a list: one rule superseding several is a merge; several superseding one is a split.
- Grouping (pack, section) is the pack's `sections`, not spec fields. Preset membership is derived: `<pack>/recommended` holds each enforced rule whose check runs as a program, so not a model check, at its authored severity, unless the rule says `recommended: false` (a rule that reports nothing until a project turns it on), and `<pack>/strict` holds those too.

Severity belongs to the meaning. An authored `error` is *definitive*: it needs no judgment,
and only a suppression waives it. The word of the requirement follows the severity: `MUST` at
`error`, `SHOULD` at `warn` and `info`.

## Check

A check answers one question: *how is this rule evaluated on a subject now?* It has two
parts, and each answers a different question:

| Part | Question | Result |
| --- | --- | --- |
| selector (`select`, or the provider's own scope) | does the rule apply to this subject? | applicable, or `notApplicable` |
| evaluator | does the subject conform? | `pass` or `fail` |

A check is one provider, configured like every other provider in Lighthouse (fix,
verify):

- **`type`** names where evaluation happens: `cel` (an expression), `command` (a process) or `model` (the bound classification model).
- **Capabilities** in the manifest say how it behaves: `deterministic`, `abstains`, `cost`.

**Fix.** A rule's `fix` is `cel`, `command` or `model`. A command is a [program](programs.md), the same shape as a command check. A check or fix that differs by language gives a full block per language under `languages.<id>.check` and `languages.<id>.fix` (`core/formatted`: goimports and rustfmt), which replaces the rule's own for the files of that language, with no field taken from it; a file of a language with neither is not checked or fixed by it. A model fix is made by an agent that edits a scratch copy of the project (`[models] agent`) for the rules `[fix] rules` lists, within the scope `symbol` or `files`; with no agent bound the finding stays a review task carrying the brief. An agent's work is a guess, so it is kept only when the scope holds, the finding is gone, nothing of `warn` or `error` is new in the changed and referencing files and they are fully analyzed; `[fix] verify` programs must also pass over the fixed texts. A kept fix is written when `[fix] unsafe = true` or the run has `--unsafe-fixes`, and otherwise reported as a preview. Details: [models.md](models.md#fixes-by-a-model), [fixer-spec.md](fixer-spec.md).

A `select: reference` check whose `where` leads with `object.kind == '<kind>'` (the first conjunct of a chain of `&&`, nothing else) judges the references of that kind only, and builds no value for the others; any other form of `where` judges all, and so does a check a model abstains on.

A node holds the fields the expressions of its check read, and its `id`. A node taken whole, as a value of `evidence` or a side of `==`, therefore shows and compares those fields only; read a field to have it there. A model asked about a symbol is told every field of it but its relations, lists and body, whatever the rule reads.

A block of either kind says what it needs as one set of requirements (provider capabilities, a program, a model route, or nothing that serves it), and one environment says whether the project and the machine meet them; no consumer matches on the `type` for that. There are no profiles or tiers beyond that.

**Results and execution errors are different things.** A provider that runs and finds a
violation produces a `fail` result, which is a normal finding. An **execution error** (a
crash, a timeout, unparsable output) is not a result:

- From a deterministic provider, it leaves the analysis incomplete (exit 3). Nothing it would have covered can be called clean.
- From a non-deterministic provider, it skips the affected subjects with a notice; they stay `review`.

Execution errors are reported as SARIF tool execution notifications.

### Models

```yaml
check:
  type: model
```

That is the whole check for a rule the model should evaluate:

- **Question:** the rule's `requirement`. An optional `prompt` replaces it when the requirement reads badly as a question.
- **Shots:** the rule's examples.
- **Candidates:** the subjects in the rule's `scope`. An optional `where` (CEL over the selected value) narrows them; `select` names what the check looks at, as in a `cel` check. Only subjects of a file (a symbol, function, file, test, comment or event) can be judged: a model needs their source.
- **Output:** fixed by the task, so there is nothing to configure: the probability that the subject fails (TypeSafe System One's `noul`). The host maps it to `fail` or `review` (the SARIF result kinds) with one band per (model, rule): at or above `upper` it is a `fail`, at or below `lower` a `pass`, otherwise it is left to the next binding. Until `eval` has calibrated a band, `upper` is 0.9 and nothing is cleared. The cache keeps the raw probability, so a new band never invalidates it. There is no reason.

`type: model` is the same runtime as a `cel` check whose `where` is `false` and whose `abstain` is the model check's `where`. A `cel` check that can prove part of a rule says so in the same place:

```yaml
check:
  type: cel
  where: object.envy.count >= 3 && size(object.envy.others) == 0   # proven: a finding
  abstain: object.envy.count >= 2                                 # suspected: ask the bound model
  message: "{{ object.name }} depends on {{ object.envy.target_name }}'s members only"
```

`where` true is a `fail`; `where` false and `abstain` true is an **abstention**; anything else is a `pass`. Abstained subjects fall through the bindings below like a model's own abstention. A `fail` from a model is a finding with the check's own message, evidence, identity and fix, plus `evidence.confidence` and a `modelVersion` (`<provider>/<model>@<version>`) beside the evidence: the version of the program moves with its binary and environment, so it is recorded with the finding and the judgment and never compared to expire one. Its level is at most `warn`.

Models are one plugin kind, `Model`, with four tasks (`tasks` in the manifest), because each
task has its own call shape and standard body:

| Task | Call | Body | Built |
| --- | --- | --- | --- |
| `classification` | subject + rule (requirement or prompt, examples) → P(fail), or abstain | TypeSafe System One | yes |
| `embedding` | texts → vectors | OpenAI Embeddings | later; bound per project only |
| `agent` | an agent session in a scratch copy; changed files go through the verifier | Agent Client Protocol, or a headless CLI | with fixes by models |

`agent` is generative only. `classification` is not: its probability comes from the
model's own distribution (a classifier's score, a System One `noul`, the logprobs of a chat
model's answer token), so a verbalized number and an agent CLI are never classifiers.

How a model arrives at its distribution is its own business. A chat model with logprobs (read through Chat Completions, never to generate), a
jev-class System 1 model, or a classifier trained on the rule's judgments all serve
`classification` the same way.

**A rule never names a model.** Rules are shared through git and packs, while which
models exist (local or remote, allowed or not, at what cost) depends on the machine and the
project. A rule says what to ask; bindings say who answers. A **binding layer** is chosen per
rule, most specific first, and an **abstention falls through** to the next one (layers exist
only for `classification`; the other tasks bind once per project):

| Layer | Where | Set by |
| --- | --- | --- |
| 1. Trained for this rule | a `Revision` record in `judgments.jsonl` naming the model id and version; the artifact is local and rebuildable | Lighthouse trains on request (`lighthouse model train <rule>`); a person or agent approves the revision |
| 2. Project, per rule | `[rules."<id>"] classification = "…"` (one model or a route) | the project |
| 3. Project default | `[models] classification = "…"` (one model or a route), `embedding = "…"` | the project |
| 4. Agent | a review task | always available |

A model is named `<provider>/<model>`, split at the first `/`. A provider has two axes: the **protocol** it speaks (`protocol`: `openai`, `typesafe`, or a list in order of preference) and the **reach** to it, exactly one of `url` (HTTP, served by `model-http`), `command` (a stdio process) and `plugin` (an rpc plugin). The standard protocols are built in at their own service (`openai`: api.openai.com/v1, key in `OPENAI_API_KEY`; `typesafe`: api.typesafe.ai, key in `TYPESAFE_API_KEY`), so `protocol = "openai"` alone is a provider; any other service is one the project declares. OpenRouter, Ollama, vLLM and LM Studio speak the `openai` protocol:

```toml
[models]
classification = "openrouter/qwen/qwen3-coder:free"  # or a route: ["nvidia/nvidia/nemotron-3-super-120b-a12b", "openrouter/nvidia/nemotron-3-super-120b-a12b:free"]
routing = "ordered"               # or "round-robin" for a route of several
budget = 200                      # subjects per run put to models that cost; the rest stay `review`
explore = 0.05                   # share of an attached model's fails sent on to the next layer, to keep labels coming; 0 to 1

[models.providers.openrouter]     # a recipe: any OpenAI-compatible service; free models first
protocol = "openai"               # or a list: ["openai", "typesafe"]
url = "https://openrouter.ai/api/v1"
headers = { Authorization = "Bearer ${OPENROUTER_API_KEY}" }   # the key stays in the environment
cost = 1                          # counted against the budget = the daily free quota
# a model whose reasoning is forced needs room for it, and the answer is read past the reasoning tag
body = { provider = { require_parameters = true }, reasoning = { effort = "low" }, max_tokens = 1024 }

[models.providers.mercury]        # System One on OpenRouter: P(fail) from the model itself
protocol = "typesafe"
url = "https://openrouter.ai/api"
headers = { Authorization = "Bearer ${OPENROUTER_API_KEY}" }
cost = 1
# reference: mercury/inception/mercury-decide:free

[models.providers.ollama]         # a local one needs no key
protocol = "openai"
url = "http://localhost:11434/v1"
cost = 0

[models.providers.lmstudio]       # LM Studio; vLLM is the same at http://localhost:8000/v1
protocol = "openai"
url = "http://localhost:1234/v1"
cost = 0

[models.providers.nvidia]         # NVIDIA NIM: free, rate-limited; logprobs are rounded to 0.5 nats
protocol = "openai"
url = "https://integrate.api.nvidia.com/v1"
headers = { Authorization = "Bearer ${NVIDIA_API_KEY}" }
body = { chat_template_kwargs = { enable_thinking = false } }  # the first token is the answer
cost = 1
# reference: nvidia/nvidia/nemotron-3-super-120b-a12b, nvidia/nvidia/nemotron-3.5-lightning-30b-a3b

[models.providers.script]         # any program that reads System One's body and prints its response
protocol = "typesafe"
command = ["./scripts/classify", "{model}"]
# pointer = "/result"             # RFC 6901 pointer to the response inside an envelope
timeout = "120s"
# reference: script/fast

[models.providers.work]           # a plugin that offers models; its handshake says what it serves
plugin = "model-local"
# `local` is built in and needs no declaration: classification = "local/learned@sha256:<hex>"

[rules."design/no-redundant-qualifier"]
level = "info"
classification = "ollama/qwen3-coder:30b"  # a cheaper model for this rule only
evaluation = { precision = 0.9 }          # recall = 0.8 optional
```

- **How a chat model answers.** From its own distribution, never from a number it writes: the model is asked for one word, `true` if the subject violates the requirement and `false` if it complies (the names of the criteria in the prompt), with `logprobs`, `top_logprobs = 20`, `max_tokens = 1` and `temperature = 0`; P(fail) is p_true / (p_true + p_false) over the first answer token's top log probabilities, after trimming, lower-casing and stripping punctuation (the OpenAI Cookbook's classification recipe, renormalized over the labels as in Zhao et al., ICML 2021). The answer token is the first sampled token that is neither blank nor a closing reasoning tag such as `</think>`. Neither label among the top 20 is an abstention; a response without `logprobs` is a provider error ("the model returned no logprobs; it cannot serve classification"), so the route moves to its next model or the subject stays for review. Use a non-reasoning model, or one whose reasoning is merely forced: a model that reasons needs room for it, as in the `openrouter` recipe.
- **`body`** is a JSON object merged shallowly into every request body of an HTTP provider (the OpenAI SDK's `extra_body`); its keys override the body's own, `max_tokens` included. It carries service-specific parameters, such as OpenRouter's `provider.require_parameters`, without code for any service.
- **A route.** Layers and routes are different things: a layer moves on when its models *abstain*, a route moves on when a model *fails*. A binding is one reference or a list of equivalent ones; a list is one layer, and a layer is asked as one: its models are tried in turn.
  - `routing = "ordered"` (default) starts every request at the first model; `"round-robin"` starts consecutive requests at consecutive models, the others following in the order written, wrapping.
  - A request moves to the next model only when a model fails (an HTTP error including 429 and 5xx, a timeout, missing `logprobs`, unusable output) or the budget refuses a model that costs. An abstention or an unsure answer goes to the next layer, never the next model.
  - A model that fails 3 times in a run is skipped for the rest of it, with one notice (LiteLLM's `allowed_fails`). With every model out, the subject stays for review.
  - A kept answer of any model of the route is used before a request is sent; the model that answered is the one `modelVersion` and `eval`'s `scores[].model` name, and `eval` lists the run's notices per check, so a failing model is not silent.
- A `url` provider, and a bare `protocol`, is served by the `model-http` plugin, which must be listed in `plugins`; its `timeout` (default 120s) is the limit of one HTTP request, and a `plugin` provider has none. A `command` provider speaks `typesafe`: System One's body on stdin, the response on stdout, picked out of an envelope by `pointer` when it has one. It is a [program](programs.md) (no shell, its own process group, a time limit, a cap on output, the one environment plus the declared `env`). An answer that does not fit the shape is no answer, and the subject stays for review. A `command` without a protocol speaks plain text, which has no probability distribution: stdin is the brief, stdout the agent's notes, and it serves `agent` only, run in a scratch copy of the project; `protocol = "openai"` on a `command` is rejected. Binding a provider to a task it does not serve is a configuration error. Fixes by models are in [models.md](models.md#fixes-by-a-model) and, by the agent that edits, [models.md](models.md#the-agent-that-edits).
- The engine keys off the capabilities a model declares, never its name: `deterministic`, `abstains` and `cost`. The budget and the report scope (changed files, or everything with `--all-models`) limit only the models with a `cost` above 0; an answer is cached under the model, its version, the check's revision and the subject. A model that fails never makes a run incomplete (exit 3): its subjects stay for review.
- Subjects nothing decided (an abstention, an unsure answer, the budget spent, a failed model) are reported as SARIF results of kind `review`, in the report scope only, and as review tasks in the agent output, grouped. A run that records itself remembers them as findings, so `review list` shows them and the `resolve:` command it prints works; a run that records nothing (`--no-store`, a store that cannot be written) prints no `resolve:`. A directive covers such a subject as it covers a finding: the subject counts as allowed, and `--suppress` writes one for it. A run whose model check of a rule does not run (`--no-models`, no model bound) resolves nothing a model decided or was asked about that rule, and one that could not ask a subject (the budget spent, a failed model) leaves what is remembered of it, and its judgment, as they were. A directive of a rule whose model check did not run is not called unused. A rule whose model check did not run (no model is bound to it, or `--no-models`) is named once, with the count of such rules, in a notice; its subjects are not evaluated, so they are listed (kind `review`, "no model is bound") only when `--all-models` asks, and then the rule is not in the notice (`--no-models --all-models` lists the subjects and names no rule). Neither changes the exit code.
- `--record-model-labels` records what models fail as `Judgment`s attributed to the model (`<provider>/<model>@<version>`), so that training can reproduce them from `judgments.jsonl`. A person's judgment still wins.
- The layer-1 reader is in: a `Revision` record (`{rule, parent, meaningVersion, checkRevision, change, evaluation, approval, model}`, `approval` being PROV `wasAttributedTo`) binds its `model` to the rule before every other layer; one without a `model` unbinds it (a revision is a full snapshot, so a writer copies its parent's model). `lighthouse model attach` and `model detach` write it.
- `lighthouse rule eval <rule>` measures the check against the labels a person gave or an example shows (weight 1.0; an agent's or a model's label never grades): precision and FPR over conformance judgments, recall and FNR, the selector precision (the share of selected subjects not judged `notApplicable`, kept apart), coverage, the Brier score, the expected calibration error (ECE, 10 equal-width bins) and the AUROC of the probabilities models gave (over the labelled subjects they answered, counted beside them; abstentions are counted, not scored; the AUROC is null when a class is missing), and with `--check <file>` the agreement of a candidate check with the current one; every rate with a Wilson 95% interval. `--audit N` writes unflagged selected subjects to a table for a person to label, to measure recall. It counts the model calls and their cost, and gives a verdict against the policy by the point estimates, the intervals shown beside. The policy it is judged by (`evaluation`: a precision target, default 0.9, and an optional recall target) is project configuration, not a rule param, because params are meaning and a policy change must not move the meaning version.
- `lighthouse model train <rule>` collects the same labels (only judgments under the current meaning version, one label per subject, the strongest source winning: person and reviewed table 1.0, agent 0.7, model 0.5; never the labels of the model being trained), builds the subjects exactly as `classify` does (an example is not a row: the question shows it), and calls `lighthouse/train` on a model that learns. It writes the dataset to `.lighthouse/datasets/sha256/<hex>.jsonl` (see [models.md](models.md)) and nothing to `judgments.jsonl`.
- `lighthouse rule eval <rule> --model <ref>` grades a model as layer 1 beside the check: the base run leaves layer 1 out, and the model is asked only about the labelled subjects the check leaves for review, a P(fail) at or above `upper` turning them to `fail`. A model fitted on labels is not graded on them as it is: each label it learned from is graded by a refit on the other folds (the folds the trainer cross-validates by), so the answer is one the model never saw.
- `lighthouse model attach <rule> --model <ref>` runs that evaluation and appends a `Revision` only when the candidate meets the policy, loses no recall, newly fails none of the rule's valid examples and decides a labelled subject the check leaves for review; otherwise it exits 1 with the reasons and writes nothing, and nothing forces it. The revision records the numbers and the dataset the model learned from; `approval` is `--attributed-to`: the repository's git user or, through MCP, the agent.
- While a model is attached, `rule eval` grades it as layer 1 and proposes `detach` when it misses the policy. Nothing is written until `lighthouse model detach <rule>` appends a revision without a model; a proposal is never applied by itself.
- **`local`** is the built-in provider of the `model-local` plugin (cost 0, deterministic, never abstains), which must be listed in `plugins`. Its one model, `learned`, is trained from the labels, never prompted: `lighthouse model train <rule> --model local/learned` embeds the labelled subjects with EmbeddingGemma-300M, fits a rate, nearest neighbours (k = 5) and an L2 logistic regression, judges each by its out-of-fold Brier score (folds by file, so a file is never on both sides), keeps the simplest within one standard error of the best, and calibrates it by Platt scaling. Below 10 labels in a class only the rate is trained. The model is the file `.lighthouse/models/sha256/<hex>.json`, named by the digest of its canonical form (RFC 8785); `train` prints its card (rows, candidates with their scores, the chosen one, Brier, AUROC, the band of probabilities that is surely a fail or a pass) and the reference `local/learned@sha256:<hex>`. Bind that reference like any model (`classification = "local/learned@sha256:<hex>"`); a plain `local/learned` is an error telling to train first, and a missing or altered file is an error naming its path and the digest expected. Training the same dataset twice gives the same digest, and the answer cache keys on the digest. The first train downloads the embedder's weights (large, to `FASTEMBED_CACHE_DIR`, else `$XDG_CACHE_HOME/lighthouse/fastembed`, else `~/.cache/lighthouse/fastembed`); it is not done below 10 labels in a class, nor to classify with a rate.

- A cheap model that abstains in front of an expensive one is just layer 1 or 2 over layer 3. It is not a separate mechanism.
- If a layer-1 artifact is missing on a machine (a fresh clone, say), the model is skipped with a notice that names `lighthouse model rebuild`, and the case falls through; `check` never trains.
- `lighthouse model rebuild [<rule>...]` makes the missing artifacts of attached models again. It trains the model on the dataset its attaching revision names (`evaluation.trainingFile`), or on the dataset today's labels make when that file is gone and the digest is the same; a trainer that is not deterministic or does not learn is `not-rebuildable`, other labels are `labels-changed` and nothing is trained, a file or a training run with another digest is `differs` (nothing is deleted), and a model without a digest is `not-local`. It exits 1 unless every model is `present`, `rebuilt` or `not-local`.
- **Exploring.** A model that is surest of a fail would otherwise never be checked. A share `[models] explore` (default 0.05, a number from 0 to 1; anything else is a configuration error) of the subjects the attached model fails is treated as an abstention, so the layers below judge them and a person or agent can label them. A subject is in the share when the first 8 hex digits of sha256(`rule`, NUL, subject key), as a number out of 2^32, are below `explore`: the same subjects every run. Only the attached model, layer 1, is explored, and nothing changes where none is attached. A subject nothing below decides stays open with the reason `explored: <model> said fail at <confidence>`; one a lower layer fails carries `explored: {confidence}` in its evidence.
- `embedding` is bound only per project. Classifiers trained on embeddings record the embedding model in their version tuple, and changing the embedding model invalidates them.
- The order is about **cost and confidence**, not quality. A trained classifier approximates a boundary that has no faithful predicate; it is not a weaker deterministic rule.
- A deterministic check decides every subject it selects unless it abstains (`abstain`); abstained subjects fall through to the model bindings, like a model's abstention. Providers are never stacked.
- Deterministic evaluation is the **preferred** endpoint when the boundary can be expressed faithfully. It is not a required one: some rules stay model-evaluated for good.

## Attributes

An `Attribute` is a value derived from natives (and other attributes) for each node of one subject kind (`file`, `symbol`, `function` or `test`; comments and directives are not yet), which rules read as a field of that node: `request.file.layout`, `object.conventional_method`. It is the one place a value several rules need is computed.

- **Document.** `subject`, `field` (snake_case; no field of the node or of the kinds it covers, and none of `object id kind type params variables request`), `description`, `params` (as a rule's, without `from`), `value` and `languages.<id>` (`params` values and a `value` that replaces the block for that language, with no merge). A `value` is `{type: cel, variables, expression}`: the expression sees `object` (the node), `request`, `params` and `variables`, like a check, except `request.rule`: an attribute is the same whichever rule reads it, so a block that reads it is refused when it is loaded. An attribute may read other attributes; a cycle is refused and named.
- **Reading.** A rule names an attribute by reading its field; the catalog finds the reads by the origin of the value, never by a name that happens to be shared: `object.<field>` on a node of a covered kind, `request.file.<field>`, `request.module.<field>` (the module of the subject: a symbol's, a function's or a test's own, the file's first symbol's for a file, comment or directive, a module's itself; absent for an edge or a rule, or when the project has no such module, so `has(request.module)` guards it), or `<x>.<field>` on an element of a list of the file's nodes, but not what is read of `params`, of `variables` or of what runs over them. A read of an attribute is data: what is read beneath it is no field of the code model, and a name bound to the elements of an attribute's value or of the `params` is data too; a name bound to the elements of a variable is not, for a variable may hold nodes. Every origin is decided by one walk (`lighthouse_spec::Origins`) that both the catalog and the natives a check asks for use. A read of a field of a node that no native and no attribute defines for that kind of node is a load error; the registry of both is [Attributes](rules/attributes.md).
- **Evaluation.** An attribute is evaluated once for each file and id, in the incremental graph, whichever rules read it, and kept like any query: it is valued again only when the revision of its blocks (every language's block, what the attribute means and the CEL libraries they call), the params configured at that file or an attribute it read changed; an error makes the readers of the file incomplete and names the attribute and the file. An evaluation has no time limit: CEL calls nothing back while it evaluates, so none could stop it. `lighthouse check --timings` reports, for each attribute, its evaluations, the nodes valued, the memo hits (values asked that the graph already held) and the time. An attribute a subject has no value for leaves what reads it not applicable to the subject (see Absence).
- **Params.** `[attributes."<id>"] params = { ... }` in a project, `[[overrides]] attributes` for the files that match, `attributes: {<id>: {<param>: <value>}}` in an example; unknown ids, keys and wrongly typed values are refused when the configuration is read. The params of the attributes a rule reads, resolved at the file (defaults, the language's values, then the configuration), are part of the findings' variant, so changing one revalidates the findings of its readers, and configuring a param to its default changes nothing.
- **Versions.** A rule's meaning version adds, for each attribute with params that it reads directly or through another, its id, params schema, defaults and the values each language sets (an attribute without params is no part of it, and a rule that reads only those means what one that reads none means); never the configured values and never how the value is computed. The `checkRevision` of a finding adds, for each attribute the rule reads in the finding's language (directly or through the blocks that compute the others there), the block that computes it in that language: editing the rust block of an attribute leaves the `checkRevision` of a Go finding as it was. It also adds `(subject.field, version)` of every native a block reads, directly or through its attributes: a native's version moves with its shape or its extraction, and never enters the meaning. A rule that reads no attribute and no native hashes as before.
- **Nested reads.** A native's schema says what its value is: `{"$ref": "#/$defs/symbol"}` is a node of that subject (the elements of `callers`, `members` and `file.symbols`, the value of `owner`, `prev`, `next` and `function`), and an object with `properties` and `additionalProperties: false` lists its fields. A rule that reads a field of such a value is checked against the schema when it loads: `object.callers.exists(c, c.callers.exists(d, d.typo))` is refused as a field no native or attribute defines for `symbol`, at any depth, and `object.metrics.typo` as `field typo of symbol.metrics is not declared`. The value is followed through the fields it is read by, a name bound over a list of nodes, the list a `filter` keeps and an index; what a `map`, a literal or a variable holds has no schema and is not checked.
- **Related nodes.** A node a read reaches through a relation (`callers`, `callees`, `references`, `uses`, `members`, `implementers`, `owner`, `prev`, `next`, `file.symbols`) is a node like the one the check judges: it has its natives, its relations and the `cel` attributes the rule reads of it, each built only where an expression reads it, up to 8 hops from the node of the check (a rule that reads 9 deep is refused when it loads). A node reached twice at one hop is built once, so a cycle of calls ends where the reads end. The attribute of a related node is the value the graph holds for the file the node is in, and an attribute that reads itself through related nodes is refused like one that reads itself.
- **Absence.** An attribute that is not available for the language of a subject is absent on that subject, at run time and for each subject: a native is absent where it is not observed in the language (`file.blocks` of a Rust file), a `cel` attribute where it has no `value` for the language (neither the language's own nor the attribute's) or where its block reads one that is absent on the subject. Nothing is made up in its place for a language that has not the attribute: `has(object.blocks)` is false, and a branch that is not taken reads nothing. (A language that has a native whose list its provider leaves out when empty, such as `file.blocks` in Go, reads `[]`.) Only the error an expression returns decides: a missing key of a declared attribute the language has not, in an expression that reads it of a node (or in a variable it read), makes the judgment not applicable; a value, an unrelated error, or a key of a literal or of a field's value is never an absence. A check, a variable, an `abstain`, a message, an evidence, a fix or a model prompt that reads an attribute the subject has not is not applicable to it: it reports no finding and no failure, and the run says once, in its notices, what it did not apply to (`<rule>: not applicable to <language> subjects, which have no <attribute>`). Any other error of an expression keeps making the analysis incomplete. Only what is declared can be read (an undeclared name is refused when the rules load), so the error of a missing key that names a declared attribute of another language is never a mistake of the rule. A provider that lacks a capability a native needs is the static gate of the run, as for any requirement. A command line whose `{{ request.file.<name> }}` names a native the file's language has not is not applicable the same way, and the name is a read like any other (a native whose value is text, or the rule is refused when it loads). A rule whose blocks run in different suppression phases (one of them selects `directive`) runs in each phase and is not kept in the cache. `rule show` lists, for each language the rule has examples or blocks for, what it reads that the language has not (`May not apply: reads <attribute>, not available in <language>`), and `rule test` lists the same for its examples, which it runs all the same; both are information, never a refusal.

### Where a value belongs

A value is computed in one of three places. The number of rules that read it today is never a
criterion for a native.

| Place | Holds | Does not hold |
| --- | --- | --- |
| **Native** (a provider or the host) | what is there: a property, a relation or a published measure | a choice somebody could reasonably make differently |
| **`cel` attribute** | an interpretation with a name of its own, shared by rules | thresholds of one rule |
| **Rule** (`variables`, `where`, `params`) | the judgment: thresholds, exemptions, combinations, what to report | a value another rule computes too |

Ask in this order; the first answer that decides, decides.

1. **Does it judge?** It does if its definition needs any of: a threshold; an exemption; a
   preference or idiom; a name for what the code is *for* (role, smell, "conventional"), unless its
   citation defines it by form alone; a rule. If so it is not a native. Split it: the observations
   under it go through this procedure, the judgment goes to step 5. A project-wide lookup keyed by a
   judged pattern may stay in the host under the cost exception of step 3; the pattern is
   configuration, never a constant in the code.
2. **Is it one of three kinds?** If none, it is not a native.
   - **Observation**: a property or relation the parser, type checker, build configuration or text
     states directly.
   - **Measure**: a metric defined by a publication, computed as published, or with each departure
     stated in its description.
   - **Closure**: a general graph relation of unbounded depth over observations, which CEL cannot
     express.
3. **Can CEL compute it from existing natives?** Then it is not a native, except:
   - a published measure may be one;
   - a field that restates one part of another native of the same node, and the inverse of a
     relation, may be one;
   - a value whose CEL form breaks the [cost limit](#cost-of-a-value) may be one, with the
     measurement recorded beside it.
4. **Does it meet every requirement below?** If not, change it until it does. If it does, it is a
   native.
5. **A judgment or a value CEL computes** is a `cel` attribute if two rules read it or a
   publication names it; otherwise it is variables of its rule.

#### Requirements of a native

| | Requirement | Test |
| --- | --- | --- |
| R1 | **Defined without a rule.** One sentence says what it is; it names no rule, use or reason to want it | two people implementing it from the sentence alone give the same answer for the same code |
| R2 | **Cited.** The language specification, a compiler or LSP interface, an established code-query model (CodeQL), or the publication of the metric. A closure cites the relation it closes and states its condition. "Defined by Lighthouse" is accepted only for identity, position and layout (id, path, line, span, blank lines) and for Lighthouse's own objects (rule, directive) | the citation defines this concept, not a related one |
| R3 | **Complete.** It gives every case of the relation, not the ones today's rules want. Nothing is left out or marked for a reader. The one scope allowed is "code outside tests", stated in the description | no filter in the code is explained by a rule |
| R4 | **Same in every language.** One name, type and meaning; absent, not empty, where a language has no such concept | one conformance fixture per language that has it |
| R5 | **Smallest whole.** One concept per native; no object that collects unrelated keys for one reader | each key is part of the cited definition |
| R6 | **Computed when read**, through the graph | a run whose rules do not read it does not compute it |

#### Names and conventions

- A name pattern the **toolchain itself acts on** is an observation: `TestXxx` in a `_test.go` file
  (`go help testfunc`), `init`, exported identifiers in Go, `__init__`. So is a pattern of the test
  runner or generated-code marker that the language provider documents as the one it follows.
- A pattern people merely **follow** is an idiom, so it is judged: `New...` as a constructor,
  `is...` for booleans, test names that repeat the subject's name. The pattern is a param of a
  `cel` attribute; the provider may ship its language's default through `languages.<id>.params`,
  not through a native.
- A new param on an attribute moves the meaning of every rule that reads it. Introduce it together
  with a change that moves those meanings anyway, so that no judgment expires twice.

#### Cost of a value

- A change of where a value is computed adds no more than 5% in time or peak memory, cold and warm,
  on the repositories it is measured on.
- When the CEL form breaks the limit, first add the missing general relation or index; only then
  keep the value native under step 3.
- A design that was not measured names its fallback; the implementation measures and records which
  form was kept.
- Generality never excuses building values nobody reads (R6).

#### Enforcement

- Every native states its kind (observation, measure, closure) and its citation; a test refuses
  "defined by Lighthouse" outside the list of R2.
- A native kept under the cost exception of step 3 names its measurement in the registry; a test
  keeps the list of these exceptions, so that adding one shows in review.
- Review of a new or changed native goes through the procedure in order and records the answer of
  each step.

## Evidence

Evidence is what was observed. It carries no result. Every record (evidence, judgment,
suppression, revision, rule) has the same provenance, in W3C PROV-O terms:

- `wasAttributedTo`: the person or software agent (an agent, a model, a mining rule, Lighthouse);
- `wasDerivedFrom`: what it came from;
- `generatedAtTime`: when it was made.

There is no separate author, producer or reviewer field. The origins below are examples of
`wasDerivedFrom`, not a type.

| Origin | Examples | Judgments that may be drawn |
| --- | --- | --- |
| Intent | a person or agent decides up front | example judgments |
| Existing artifact | a convention, an ADR, a style guide, an external standard; an agent writes the rule (no importer) | example judgments |
| Existing tool rule | a golangci-lint, clippy, ruff or semgrep rule, or a script, wrapped by `command` | the tool's `fail` results, then judgments on them |
| Recorded history | judgments, suppressions, repeated fixes of one shape, review comments, agent-session corrections | judgments with the same polarity |
| Incident | a bug fix, postmortem, CI break or revert | the incident site `fail`, the fixed code `pass` |
| Repository mining | change direction in refactor-like commits; prevalence in the tree ([learning.md](learning.md)) | weak `fail` (before, outlier) and `pass` (after, dominant) |
| Snapshot | current metrics frozen as a budget | the baseline; the rule is a ratchet |
| Another project | an organisation catalog, a third-party pack | its examples (its other judgments never travel) |

- Lighthouse only *proposes* (`status: proposed`); a rule attributed to Lighthouse becomes `accepted` only by a person or agent.
- **Judgment strength** follows `wasAttributedTo`: person > agent > model > mining rule. A model's own outputs never train that model. A stronger judgment on the same subject and meaning version supersedes a weaker one. A check whose judgments are mostly weak is capped at `warn`/`info`.

Mining, grouping and similarity are evidence sources. The model holds without them:
intent → rule is a complete loop.

## Judgment and suppression

A **judgment** is a result on one subject, and it labels one of the check's two parts:

- `pass` and `fail` are **conformance** labels; they evaluate the evaluator;
- `notApplicable` is an **applicability** label; it evaluates the selector.

The values share one field because SARIF `result.kind` does the same, but they are never
mixed in metrics. A judgment is a recorded label, not ground truth.

A reviewer records one judgment on a finding, plus a suppression when the finding is
right but will not be acted on:

| Reviewer says | Judgment | Suppression |
| --- | --- | --- |
| the finding is right | `fail` | — |
| false positive | `pass` | — |
| the rule should not apply here (scope too broad) | `notApplicable` | — |
| the finding is right and stays (an intentional exception, the project allows it, won't fix), said by a person | `fail` | a directive written in the code when the target holds one and the write verifies (nothing in the log but the `fail`); else `external`, with a justification and the reason it is not in the code |
| `lighthouse:disable-next-line <rule> -- <reason>` (or `-line`, or a `lighthouse:disable` range) in code | — | `inSource`, with the reason; never a record of the log |
| `pass` or `notApplicable` | — | stays in the log: a directive says "the finding is right and stays" only |
| not sure yet | nothing is recorded (it stays `review`) | — |

A judgment carries `wasAttributedTo` (a `Person` or a `SoftwareAgent`) and `generatedAtTime`
(W3C PROV), and belongs to the rule's `meaningVersion`: it stops standing when that
moves.

**Which judgment stands.** Several judgments may exist for one subject. Among those given
under the rule's current `meaningVersion` the stronger attribution stands: a `Person`
over a `SoftwareAgent`, and an agent over a model. A weaker judgment is recorded but does
not replace a stronger one, so an agent cannot undo what a person decided. At equal strength
the later `generatedAtTime` stands, then the larger record id. `generatedAtTime` is the
clock of the machine that wrote the record, so two clones whose clocks differ by more than
the gap between their judgments can disagree about which is later; the record id only
makes the choice deterministic, it does not make it right. When no judgment was given under
the current meaning version, the same order picks one and it has expired: the finding is
reported again with a note. A judgment is matched to the findings a run sees by fingerprint,
meaning version and evidence digest, from the judgment log alone, so a clone that holds only
the log applies it. The two kinds are the only records of the judgment log; they are one line each, a
`Suppression` naming the id of the `Judgment` it goes with.

What a run **reports** uses SARIF results with their standard meaning:

- `fail` is a finding. A suppressed `fail` stays in SARIF with its suppression.
- `review` is a case nobody has decided yet.
- `notApplicable` is a subject outside the selector, or judged so.

Judgments also exist where no finding does. **Sampling** re-judges a fixed fraction of
subjects a check already decided, unflagged ones and confident ones alike, with a stronger
attribution. This gives recall and drift, not only precision.

A finding's identity (its fingerprint) is seeded by the rule's uid, so judgments survive
a rename; see [architecture](architecture.md#fingerprints).

Judgments and suppressions are appended to `.lighthouse/judgments.jsonl` (shared through git)
which every reader reads; SQLite keeps no copy. `lighthouse log compact` (planned, not built yet) is to fold expired and superseded records; the raw
history stays in git.

## Revision

A revision is a change to a rule: `{rule, parent, meaningVersion, checkRevision,
evaluation, approval, model}`.

- Authored edits to the YAML are revisions whose history is git.
- Rule-level model bindings, thresholds and approvals are `Revision` records in `judgments.jsonl`.
- Lighthouse proposes revisions; it never applies one without approval.

**The class of a change is derived, never declared or recorded.** The classification is inspired by Semantic
Versioning but is not SemVer: it says which version of the rule moved.

| Class | When | Examples | Evaluation | Judgments |
| --- | --- | --- | --- | --- |
| `major` | the meaning version changed | a stricter requirement, a new param default | required | reused only as evidence, revalidated |
| `minor` | only the check revision changed | replace `type: model` with a `cel` check, bind or retrain a rule-level model, narrow or widen a selector | required, against the current revision | kept |
| `patch` | neither changed | wording, rationale | none | kept |

**Evaluation** replays the candidate against the rule's judgments, examples included:

| Metric | Measured on |
| --- | --- |
| Precision, false-positive rate | conformance judgments (`pass`/`fail`) |
| Recall, false-negative rate | conformance judgments, sampled judgments |
| Selector precision | share of selected subjects not judged `notApplicable` |
| Coverage | models that abstain; what they do not cover is left for review |
| Agreement | the current revision, on the same subjects |

Each rule has an evaluation policy: its precision target and, optionally, a recall target.

Beyond change classes:

- **Status** follows the ADR lifecycle: `proposed → accepted | rejected`, `accepted → deprecated | superseded`. Split and merge are supersession, and the old judgments are reused only as evidence.
- Moving a rule between a project and a pack is packaging, not a change to the rule. Judgments never travel with it, and models are retrained locally.
- **Promotion** (a prompted model, then a trained one, then a deterministic check) is not a state. It is a sequence of `minor` revisions, each passing evaluation against the current one.

## Vocabulary

Names follow an existing standard wherever one fits, with the standard's meaning:

| Concept | Name | Standard |
| --- | --- | --- |
| Resource envelope | `apiVersion`, `kind`, `metadata`, `spec` | Kubernetes Resource Model |
| What was decided, and why: the catalog entry with its severity, check, params, examples and fix; the one authored concept | rule (`Rule`), with `title`, `status` (`proposed`/`accepted`/`rejected`/`deprecated`/`superseded`), `supersedes`, `consequences` | ADR (Nygard), MADR |
| What the engine builds from a rule's `check` and `fix` and runs; its findings carry the id of the catalog rule | `Checker`, `Fixer` | ruff `Checker` |
| What the engine knows of the code; the language of a file | code model (`CodeModel`); `language` | LSP `languageId` |
| Value a rule reads | attribute; native when the host observes it | none |
| Place in a file | `span`, `position` | none; LSP says `range` |
| Part of a file in another language | region | none |
| SHA-256 of content | `digest` | OCI |
| Requirement wording | MUST, SHOULD, MAY | RFC 2119 |
| Severity, and the counts of a run by it | `error`, `warn`, `info` | ESLint levels; mapped to SARIF `error`/`warning`/`note` and LSP Error/Warning/Information |
| Label on one subject: a judgment, not ground truth, of one meaning version of a rule, and attributed | `pass`, `fail`, `notApplicable`; `review` while open | SARIF `result.kind` |
| A finding that is right and left in place on purpose | `suppression` (`Suppression`): `inSource` (a directive such as `lighthouse:disable-next-line <rule> -- <reason>`) or `external` (recorded with a `fail`), with a `justification`; `status` is `accepted` unless said otherwise | SARIF suppression |
| Kept out of a report by a judgment; by a directive or the tool that found it | `suppressed`; `allowed` | none |
| The judgment on a finding and what it does to it now | `ruling`, with its `standing` | none |
| Where a finding stands in its life; how a run ended | `status` | none |
| Finding identity | `partialFingerprints` | SARIF 2.1.0 |
| Provenance | `wasAttributedTo` (a `Person` or `SoftwareAgent`), `wasDerivedFrom`, `generatedAtTime` | W3C PROV-O |
| Classifier outcome | decide or abstain | selective classification (reject option) |
| Model tasks; the answer of a classification | `classification`, `embedding`; `probability` | common ML task names (one call shape each) |
| Execution errors | tool execution notifications | SARIF `invocation` |
| Revision change class | `major`, `minor`, `patch` | inspired by Semantic Versioning |
| Evaluation | precision, recall, false-positive rate, coverage | classification metrics |
| Editor and provider protocol | `initialize`, `textDocument/*`, `window/logMessage`, capabilities in the manifest | Language Server Protocol |
| Params | JSON Schema 2020-12 | JSON Schema |

Lighthouse-specific terms remain only where no standard fits: rule, check, evidence,
judgment, meaning version and check revision.

## Open questions

- **Incident linking.** How a bug fix is recognised as design-relevant without an agent: commit message, linked issue, or test added with the fix?
- **Split detection.** What disagreement between clusters inside one rule justifies a split proposal?
- **Deprecation.** Is silence evidence that a rule is obsolete, or that it works?
- **Cross-project judgments.** Should any travel with a published rule? Default: no.
- **Session domain.** Rules about agent actions reuse this model, but their subjects are tool calls. Their labels and latency budget are still open.

## Status

| Part | State |
| --- | --- |
| Rules, packs, judgments, suppressions (reviewer-declared and in the code), `judgments.jsonl`, SQLite memory | done |
| `check` providers (`cel` with `abstain`, `command`, `model`), meaning version and check revision | done |
| `classification` with layered bindings (Revision, rule, project, agent), `provider/model` references, `model-http` (`openai` protocol) and `command` providers, answer cache, budget, SARIF `review` results, `rule eval`, the label collector, `model train` plumbing | done |
| Judgments and suppressions replace verdicts; naming alignment (`intent` → `context`, provenance fields) | done |
| Judgments on subjects, sampling, evaluation, `Revision` records, log compaction, snapshot budgets | Phase 3 |
| Evidence sources (grouping, mining) and revision proposals | Phase 4 (mining at `init` in Phase 5) |
| `Model` kind: `embedding`, trained layer-1 models, `model attach` | Phase 3, 7 |
