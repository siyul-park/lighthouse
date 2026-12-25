# The rule model

A rule says what is required and why, and how a violation is found. This page explains its parts to
somebody who writes one. The keys are described in the [schema](../schema/rule.schema.json), which an
editor reads from the first line `rule create` writes.

## A rule

```yaml
apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: local/env-in-config
spec:
  title: Only the config package reads the environment
  context: A setting read in two places gets two defaults.
  scope: { subject: reference }
  requirement: Code outside the package `config` MUST NOT read environment variables.
  status: accepted
  severity: error
  languages: { go: {} }
  check:
    type: cel
    where: >-
      object.kind == 'call' && object.to.qualified_name == 'os::Getenv'
      && object.from.module != 'config'
    message: "{{ object.from.name }} reads the environment: take the value from config"
  examples:
  - name: read-in-server
    language: go
    kind: invalid
    files:
    - path: server/server.go
      body: |
        package server

        import "os"

        // Addr is where the server listens.
        func Addr() string { return os.Getenv("ADDR") }
    expect: [{ line: 6 }]
  - name: read-in-config
    language: go
    kind: valid
    files:
    - path: config/config.go
      body: |
        package config

        import "os"

        // Addr is where the server listens.
        func Addr() string { return os.Getenv("ADDR") }
```

```sh
lighthouse rule create rule.yaml            # writes .lighthouse/rules/env-in-config.yaml
lighthouse rule test local/env-in-config    # runs its examples again
```

`rule create` writes the file only when the rule loads, every example gives what it says, no other rule
in force reports the valid ones, and the rule contradicts no other. It gives the rule its `uid`. Then
switch the project's rules on: `extends = [..., "local/recommended"]`.

A document without a `status` is written as `proposed`. A proposed rule is not checked until
somebody sets it to `accepted`.

## What a rule means

`requirement`, `scope`, `severity` and `params`, with the params of its languages, are the **meaning**
of a rule. A judgment is given on a meaning: when one of them changes, the judgments of the rule
expire. Everything else, the check above all, can change freely.

- **`requirement`** is one sentence with MUST for an `error` and SHOULD for `warn` and `info`. An exception belongs in it
  when the sentence is wrong without it.
- **`scope`** is what the rule is about: `subject` is `file`, `symbol`, `function`, `test`, `reference`, `module`,
  `comment`, `directive`, `event`, `rule` or `project`. Generated code and tests are left out, examples in documents are not; `generated`, `tests` and
  `examples` change that.
- **`severity`** says who decides. `error` is definitive: only a directive in the code puts a finding
  aside. `warn` and `info` ask for a [judgment](judgments.md).
- **`params`** is a JSON Schema of what a project may tune, each with a default.

`title`, `context` and `consequences` are for the reader. `supersedes` names the rules this one replaces.
A rule without a `check` is documentation. The `uid` is the identity of a rule: renaming it loses
nothing.

`languages` lists the languages a rule applies to; without it, all. An entry can give params of its own, and a
`check` or `fix` that replaces the rule's whole block for the files of that language.

## How a rule is checked

| `check.type` | Finds a violation by | Use it for |
| --- | --- | --- |
| `cel` | an expression over the code model | what the structure of the code shows |
| `command` | running a [program](programs.md) | what a tool already finds; see [Wrapping a linter](wrapping-linters.md) |
| `model` | asking a [model](models.md) | what only a reader can tell; `warn` at most |

A `cel` check visits every node its `select` names (by default the subject of the scope) and reports
those for which `where` is true. An expression sees

- `object`, the node;
- `request.file`, the file it is in, and `request.module`, the module of a symbol, function, test or
  file (`has(request.module)` guards it);
- `params`, as the project set them;
- `variables`, the named values of the check, each of which sees the ones before it. `message`,
  `evidence` and the fix see them too.

The fields of each node are listed in [Attributes](rules/attributes.md) and the functions in
[CEL functions](rules/cel-functions.md). A field or function that does not exist is refused when the rule
loads. A field that the language of a node does not have makes the check not applicable to that node, and the run
says so; `has()` avoids it.

**Suspecting.** When code can show that something is suspicious but not that it is wrong, `abstain` holds
the suspicion. Where `where` is false and `abstain` is true, a model is asked, and without one the
subject is left to a reviewer:

```yaml
check:
  type: cel
  select: function
  where: object.statements > 60      # proven: a finding
  abstain: object.statements > 30    # suspected: ask
  message: "`{{ object.name }}` does more than one thing"
```

**Failing.** A check that cannot run, because of a crash, a timeout or output nobody can read, is no result: the
analysis is incomplete. A model that fails leaves its subjects to a reviewer.

A check needs what it reads: a rule that reads calls is not run for a language whose plugin does not
report them, with a notice. `requires` adds a [capability](plugin-protocol.md#capabilities) the expressions do not show.

## Examples

An example is a small project and what the rule must say about it: nothing for `valid`, the lines of
`expect` for `invalid`. `fixed` holds the files after the rule's [fix](fixer-spec.md). `params` and
`attributes` set values for one example. `conflicts` names other rules the example is known to break; any other finding
fails the test. `canonical` marks the example that agents are shown.

`rule test` runs an example like a project of its own. One that needs a program or plugin that is missing is reported as
skipped. What only a model could decide is counted as `review`.

## Several rules together

`rule check <file or id>` says whether a rule holds together with those in force: which rules it
contradicts, with the smallest code that shows it, which of them report the same subjects, and what the
search did not cover. `rule create` and `rule update` refuse a new contradiction. `supersedes` settles one.

## Attributes

An `Attribute` is a value that several rules read as a field of a node, computed in CEL once:

```yaml
apiVersion: lighthouse/v1alpha1
kind: Attribute
metadata:
  name: design/data-only
spec:
  subject: symbol
  field: data_only
  description: A type that declares no method (Fowler, "Data Class").
  value:
    type: cel
    expression: object.kind == 'type' && !object.members.exists(m, m.kind == 'method')
```

- A rule reads it as `object.data_only`, or of any other node of that kind, such as a caller.
- It sees `object`, `request` (but not `request.rule`), `params` and its own `variables`, and may read other attributes, but not itself.
- `languages.<id>` gives it params or another `value` for one language. Where it has no value it is
  absent, like a field the language does not have.
- A project sets its params with `[spec.attributes."<id>"]`. They are part of the meaning of the rules
  that read it; how the value is computed is not.

## Where a value belongs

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

### Requirements of a native

| | Requirement | Test |
| --- | --- | --- |
| R1 | **Defined without a rule.** One sentence says what it is; it names no rule, use or reason to want it | two people implementing it from the sentence alone give the same answer for the same code |
| R2 | **Cited.** The language specification, a compiler or LSP interface, an established code-query model (CodeQL), or the publication of the metric. A closure cites the relation it closes and states its condition. "Defined by Lighthouse" is accepted only for identity, position and layout (id, path, line, span, blank lines) and for Lighthouse's own objects (rule, directive) | the citation defines this concept, not a related one |
| R3 | **Complete.** It gives every case of the relation, not the ones today's rules want. Nothing is left out or marked for a reader. The one scope allowed is "code outside tests", stated in the description | no filter in the code is explained by a rule |
| R4 | **Same in every language.** One name, type and meaning; absent, not empty, where a language has no such concept | one conformance fixture per language that has it |
| R5 | **Smallest whole.** One concept per native; no object that collects unrelated keys for one reader | each key is part of the cited definition |
| R6 | **Computed when read**, through the graph | a run whose rules do not read it does not compute it |

### Names and conventions

- A name pattern the **toolchain itself acts on** is an observation: `TestXxx` in a `_test.go` file
  (`go help testfunc`), `init`, exported identifiers in Go, `__init__`. So is a pattern of the test
  runner or generated-code marker that the language provider documents as the one it follows.
- A pattern people merely **follow** is an idiom, so it is judged: `New...` as a constructor,
  `is...` for booleans, test names that repeat the subject's name. The pattern is a param of a
  `cel` attribute; the provider may ship its language's default through `languages.<id>.params`,
  not through a native.
- A new param on an attribute moves the meaning of every rule that reads it. Introduce it together
  with a change that moves those meanings anyway, so that no judgment expires twice.

### Cost of a value

- A change of where a value is computed adds no more than 5% in time or peak memory, cold and warm,
  on the repositories it is measured on.
- When the CEL form breaks the limit, first add the missing general relation or index; only then
  keep the value native under step 3.
- A design that was not measured names its fallback; the implementation measures and records which
  form was kept.
- Generality never excuses building values nobody reads (R6).

### Enforcement

- Every native states its kind (observation, measure, closure) and its citation; a test refuses
  "defined by Lighthouse" outside the list of R2.
- A native kept under the cost exception of step 3 names its measurement in the registry; a test
  keeps the list of these exceptions, so that adding one shows in review.
- Review of a new or changed native goes through the procedure in order and records the answer of
  each step.

## Vocabulary

A name follows a standard where one fits, with the meaning it has there.

| Concept | Name | Standard |
| --- | --- | --- |
| Envelope of every document | `apiVersion`, `kind`, `metadata`, `spec` | Kubernetes resource model |
| What was decided and why | rule; `status`, `supersedes`, `consequences` | architecture decision records (Nygard, MADR) |
| Wording of a requirement | MUST, SHOULD, MAY | RFC 2119 |
| Severity | `error`, `warn`, `info` | ESLint; in SARIF `error`, `warning`, `note` |
| Answer to a finding | judgment: `pass`, `fail`, `notApplicable`; `review` while open | SARIF `result.kind` |
| A finding that is right and stays | suppression: `inSource` or `external`, with a `justification` | SARIF |
| Identity of a finding | fingerprint | SARIF `partialFingerprints` |
| Who said it, from what, when | `wasAttributedTo`, `wasDerivedFrom`, `generatedAtTime` | W3C PROV-O |
| What a rule means, and how it is checked, as a version | meaning version, check revision | Lighthouse's own |
| Something that was not checked | incomplete | Lighthouse's own |
| What the engine knows of the code | code model; `language` | LSP `languageId` |
| Value a rule reads | attribute; native when the host or a plugin observes it | Lighthouse's own |
| Place in a file | `span`, `position`; `extent` for a whole declaration | Lighthouse's own |
| Part of a file in another language | region, selected by an injection in a host file | tree-sitter |
| SHA-256 of a content | digest | OCI |
| What the engine runs for a rule | `Checker`, `Fixer` | ruff |
| Tasks of a model; its answer | `classification`, `agent`; `probability` | common names of ML |
| A model that does not decide | abstains | selective classification |
| Tunable values of a rule | `params`, a JSON Schema | JSON Schema 2020-12 |
