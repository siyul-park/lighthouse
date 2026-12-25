# Plugin protocol 0.25

The contract between Lighthouse, the host, and a plugin that runs as a process. It is for somebody who writes a plugin in any language.
A language plugin turns files into the code model, a model plugin answers questions about code; rules stay in the host.

The [schema](../protocol/schema/lighthouse-protocol.json) defines every type and wins where this text differs. MUST, SHOULD and MAY are used as in
RFC 2119.

## Start here

1. Write a [manifest](#manifest), `lighthouse-plugin.toml`, beside the program.
2. Answer `initialize` with the languages or models you offer, then `lighthouse/index` with one fragment for each file.
3. Name the plugin in the `lighthouse.toml` of a project, `{ id = "lang-x", path = "…" }`, and run `lighthouse check`.
4. Replay the [conformance](#conformance) cases.

There is a server loop with the wire types for Rust (`lighthouse_protocol::language::serve`), Go (`plugins/lang-go/sdk`), TypeScript
(`plugins/lang-typescript/src/sdk`) and Python (`plugins/lang-python/lang_python/sdk`).

## Transport

- JSON-RPC 2.0 over stdin and stdout, UTF-8, each message framed as in LSP: `Content-Length: <bytes>\r\n\r\n<body>`.
- stdout carries messages only. stderr is free text: the last 50 lines, 2 KiB each, are shown as notices.
- The process starts in the root of the project and in a process group of its own, which is killed as a whole.
- One request at a time: the next one is sent after the answer.
- Keys are lowerCamelCase. The bodies of other APIs and data such as `params` keep their own names. A receiver MUST ignore fields it does not know.

`protocolVersion` MUST be the same on both sides. A plugin that receives another one answers `initialize` with an error.

## Methods

| Method | Kind | HTTP twin |
| --- | --- | --- |
| `initialize` | request | none |
| `lighthouse/index` | request | none |
| `lighthouse/classify` | request | `POST /v1/systemone` |
| `lighthouse/train` | request | `POST /v1/fine_tuning/jobs` |
| `lighthouse/edit` | request | none |
| `shutdown` | request | none |
| `exit` | notification | none |

A method with an HTTP twin takes and returns the body of that API, so a server of the API can stand in for the plugin.

### `initialize`

```json
{ "protocolVersion": "0.25",
  "clientInfo": { "name": "lighthouse", "version": "0.1.0" },
  "workspaceFolders": [{ "uri": "file:///abs/root", "name": "root" }] }
```

There is one folder, the root of the project, as a percent-encoded `file://` URI. The answer:

```json
{ "protocolVersion": "0.25",
  "serverInfo": { "name": "lang-go", "version": "0.1.0" },
  "capabilities": {
    "languages": [{ "id": "go", "globs": ["**/*.go"], "priority": 0,
                    "conventions": { "testGlobs": ["**/*_test.go"],
                                     "testNaming": { "prefix": "Test", "snakeCase": false, "variants": true, "ancestors": false } },
                    "capabilities": ["semantic-references"] }] } }
```

`serverInfo.name` MUST be the id in the manifest. `capabilities.models` is described in [Models](#models). Each language states:

| Field | Meaning |
| --- | --- |
| `id`, `aliases` | its name, and the names a document gives it (those of GitHub Linguist); no two languages share one |
| `globs` | the files it claims: `*` and `?` stop at `/`, `**` spans directories. Of several languages the higher `priority` wins |
| `fallback` | it claims only files that no other language claims |
| `ignores` | lines of a `.gitignore` for files it does not claim although `globs` match; other languages still see them |
| `conventions.testGlobs` | its test files. The host decides by them alone and names the test files in each request |
| `conventions.testNaming` | how a test is named after what it tests: `prefix`; `snakeCase`; `variants`: `TestGet_Missing` is a second test of `Get`; `ancestors`: a test of an outer module counts for the inner ones. Without it, as in Go |
| `comments` | `lineComment`, `blockComment` (`[open, close]`), and `directive`, the text written before `lighthouse:` in a suppression. Without it the language has no directives |
| `units` | how files form units: by `directory`, `file` or `manifest` (the directory of the nearest file of that name). `settings` names files, and `env` variables, that decide how every file is read |
| `orderedDeclarations` | declarations run in the order they are written (Python, JavaScript), so a fix must not move one above what it needs |
| `capabilities` | what the plugin guarantees, below |

### Capabilities

A rule or a fix that needs a capability is not run for a language without it, and the report says so.

| Capability | Guarantees |
| --- | --- |
| `semantic-references` | references are resolved by types and scopes, not by names |
| `calls` | every call written with a name is stated, whoever declares its target |
| `complete-references` | every reference to a symbol is stated, so that a rename misses none. Of the languages here only CEL has it, so nothing else is renamed |
| `extent` | every declaration carries its `extent`; needed for fixes |
| `overlays` | the texts in `context.overlays` are analyzed instead of the files on disk; needed for fixes |
| `source-ast` | the plugin gives the [syntax tree](#syntax-trees) of a file |

The host adds `comments` itself, from the field of that name; a plugin MUST NOT list it.

### `lighthouse/index`

```json
{ "project": { "root": "/abs/root" },
  "units": [{ "id": "pkg",
              "files": [{ "path": "pkg/a.go", "digest": "<sha256 hex>" }] }],
  "files": ["pkg/a.go", "util/u.go"],
  "tests": [],
  "context": { "options": { "go": { "tags": ["integration"] } } } }
```

| Field | Meaning |
| --- | --- |
| `units` | what to analyze and answer for. A file has `sourceAst: true` when its tree is wanted. The unit `#regions` holds [regions](#regions-of-host-files) |
| `files` | every file of the language in the project, so that the plugin can read what other units declare |
| `tests` | which of the files and regions are tests |
| `context.options` | the tables `[spec.languages.<id>]`; an unknown key of the own table MUST be reported as `incomplete` |
| `context.overlays` | `{ path, text }`: the text stands in for the file, which MUST NOT be read from disk |

The answer is `{ units, notices, incomplete, timings? }`, with one entry for each unit:

| Field | Meaning |
| --- | --- |
| `id` | the unit |
| `fragments` | one for each file, sorted by path: `{ file, modules, symbols, references, functions, comments }`, see [Code model](#code-model). A file left out on purpose gets an empty one; a file without one is incomplete |
| `sources` | one [syntax tree](#syntax-trees) for each file that asked for it |
| `api` | a digest of what an importer can see of the unit, and of the `api` of what it imports. When in doubt, include more |
| `imports` | the ids of the units that were read for this one, or looked for and not found; `*` for all |
| `reads` | absolute paths of everything else the answer rests on: files outside the project or not in `files`, and directories, which count by the names in them |
| `incomplete` | `{ path?, reason }` for what could not be analyzed. The fragment may still hold what could |
| `notices` | messages that leave the analysis complete |

`file` is `{ path, stem?, syntactic?, attributes? }`. `stem` is the name without what the language reads as no part of it (`_linux` in Go). `syntactic` says that the
file was read from its source alone. `attributes` are native values, which the manifest MUST declare
([Where a value belongs](rule-pipeline.md#where-a-value-belongs)).

**The host keeps the answers.** It asks for a unit again when a file of it, a setting, the plugin or its options changed, when a path in `reads` changed, or when the `api` of a unit in
`imports` is another one. So a plugin keeps nothing itself, writes nothing, and gives the same answer whether it was asked for one unit or for all. An answer that rests on something it did not
state is used after that has changed.

**Nothing is dropped silently.** A file that does not parse, load or type-check is `incomplete`. The plugin does not filter paths, and does not say whether a file is generated: the host reads that
from the comments.

### `shutdown` and `exit`

`shutdown` is answered with `null`. After `exit` the plugin ends with code 0. When its input closes before `shutdown`, it ends with another code.

## Errors

| Code | Name | Meaning |
| --- | --- | --- |
| `-32700` | ParseError | the message cannot be read; the plugin then ends |
| `-32601` | MethodNotFound | an unknown method |
| `-32602` | InvalidParams | the params do not fit the method |
| `-32603` | InternalError | a defect of the plugin |
| `-32803` | RequestFailed | the plugin could not do the job; `data` is the error body of the API behind it |
| `-32002` | ServerNotInitialized | a request before `initialize` |

What the host makes of a failure:

| Failure | Result |
| --- | --- |
| an error as the answer to `lighthouse/index` | the units are incomplete; the plugin stays in use |
| a crash, a message that cannot be read, a symbol id of the wrong form, no answer in time (600 s, or `timeout` of the entry in `plugins`) | the units are incomplete, and the plugin is ended for this run |
| the same in `initialize` | no language of the plugin, and the run is incomplete |
| another protocol version, another id, a program that does not start | a configuration error, exit code 2 |
| a fragment nobody asked for | ignored, with a notice |
| a file with two fragments, or symbols of another file in it | the file is incomplete |

## Code model

### Modules and symbols

- Paths are relative to the project, with `/`. A **module** is a package, a directory or a namespace, named by its `path`. A module of tests has `testOf`, the module it tests.
- A **symbol id** identifies a declaration:

  ```text
  id   = module "::" { owner "::" } name "#" kind
  kind = function | method | type | field | variant | const | var | interface | test
  ```

  `owner` names the declarations around it, from the outside in. `module` holds no `::`. No two declarations share an id; variants of one declaration for different builds have the same id, and
  the host keeps the first. The field `owner` of a symbol is the id of what directly holds it.
- `visibility` is `public`, `internal` (inside the project) or `private`.
- In a language that runs statements when a module loads, they belong to a `function` named `<module>` without a body.
- `span` has a `line` and a `col` from 1, the column counted in bytes, and an exclusive `end`. Only `\n` ends a line. A byte order mark does not count.
- `extent` covers the tokens of the declaration, from its first attribute or decorator to its last token; the host widens it over the comments around it. One of several specs of a group has the tokens of
  its own. A symbol that shares its declaration with another, as in `var a, b = 1, 2`, has none.
- A test is a symbol of the kind `test`. It holds the calls in its body, closures included; the host derives its cases from them.

### References

`references` of a fragment is a list of `{ from, references }`: the module or the declaration that holds them, and the references in the order of the source. Each is
`{ kind, to, resolution, span, when?, external?, arguments? }`, one for each place that names something:

| `kind` | The name is |
| --- | --- |
| `call` | called, constructed or used as a decorator |
| `read` | used as a value |
| `write` | assigned, incremented or deleted |
| `type` | in the place of a type, a conversion, a literal of a type, or a base |
| `import` | imported; its target is a module |

| `resolution` | The target comes from |
| --- | --- |
| `semantic` | the types |
| `syntactic` | names alone |
| `heuristic` | a guess: the place may mean it |
| `unresolved` | nowhere: the name is stated as written |

- `to` is the path of a module, a symbol id, or an id without its kind, which the host resolves when exactly one symbol has it.
- `span` is the identifier, so that it can be renamed.
- `external: true` says that the target is declared outside the project: the standard library, a builtin, a dependency. The host does not look it up in the project.
- Only calls and imports are stated for targets outside the project. Such a call is named `<module>::<owner>::<name>` as far as that is known (`testing::T::Run`, `std::mem::swap`), else by the bare name
  (`panic`, `unwrap`, `println!`).
- A call of a value, such as a parameter that holds a function, names no declaration and is left out.
- A place states its target, or its guesses, or one `unresolved` call, never several of these. Guesses do not count as callers; guessed reads, writes and types do count as possible uses.
- `when` is `load` for what runs while the module loads, and `call`, the default, for what runs when its holder is called. A language with `orderedDeclarations` states it.
- `arguments` of a call are `{ constant?, function?, parameter? }` in order: whether the value is a constant, the span when it is a function literal, and the name of the parameter it is bound to.
  `parameter` is left out where the target is not resolved, the parameter has no name, or one argument binds several. The arguments of `f(a)(b)` are `[a, b]`.

That a type implements another is no reference but `implements` of its symbol.

### Method sets

In a language where types satisfy interfaces by their methods alone (Go), no unit can tell which types satisfy which interfaces. The plugin states the facts and the host decides. A key is any text
that is equal exactly when two methods are interchangeable.

| On | Field | Meaning |
| --- | --- | --- |
| a type | `provides` | the sorted keys of the methods a value of it has, embedded ones included |
| an interface | `requires` | the sorted keys of its methods |
| an interface | `implementable` | the host states `implements` for it |
| a method summary | `pending` | `{ key, carriers }`: it may implement an interface of a unit that was not read; `carriers` are the types that have it |

### Function summaries

A function, method or test has `body`, the position where its body starts, and `bodyEnd` when that is not the end of `span`. `functions` holds a summary for each one with a body. Fields that are 0 or empty are
left out:

| Field | Meaning |
| --- | --- |
| `maxNesting`, `statements`, `topLevel` | the deepest nesting, 0 for a flat body; all statements, the cases of a switch included; those directly in the body |
| `params`, `returns` | their number, the receiver left out |
| `signature` | `{ params, results }`, each a type `{ text, symbol?, exported? }`: as written, the type of the project it names, and whether that is exported |
| `forwardsTo` | the function to which the body, one call, passes everything on |
| `constructs` | it returns a new value of its owner |
| `implementation` | it implements a method that is declared elsewhere |
| `implements` | the id of that method, for a trait of the project |
| `flow` | the control flow, below |
| `events` | what it does with errors, below |

A field, and a type that is only another name, has `typeRef`, its type. `embedded` marks a field that is written without a name, as in Go. `optional: true` marks one that may be left out where its type is built:

| Language | Optional is |
| --- | --- |
| Go | a pointer, slice, map, function, channel or interface |
| Rust | an `Option`, a `Vec`, a map, or a field with `#[serde(default)]` |
| TypeScript | a field with `?`, or a union with `undefined` or `null` |
| Python | a field whose annotation allows `None`, or a dataclass field with a default |

`flow` lists the constructs in order, each with the number of constructs around it (`nesting`). A nested function adds to the nesting and states nothing itself.

| `kind` | Is |
| --- | --- |
| `if`, `else-if`, `else` | a branch; a conditional expression is an `if` |
| `switch` | also `match` and `select`; `arms` counts the arms but the default, `returning` says that every arm only returns |
| `loop` | any loop |
| `catch` | one handler |
| `jump` | `goto`, and a `break` or `continue` with a label |
| `logic` | a run of the same operator, `&&` or `\|\|`; `operators` counts them |
| `recursion` | a call of the function itself |
| `assert` | an assert statement |

An `if` or `else-if` also states `then`, when it has no `else` and one statement as its body: `return`, `break`, `continue`, `goto`, `throw` or `call`, with what is called or thrown in `to`.
`throw` is whatever raises: `throw`, `raise`, `panic`. An `else-if` has the nesting of its `if`.
`condition: "value"` says that a value is tested as it stands, and not a comparison or a negation.

The host computes cyclomatic complexity from this (1 and each `if`, `else-if`, `loop`, `catch`, arm and operator) and cognitive complexity after Campbell, SonarSource 2018.

`events` are `{ kind, span, detail?, operands?, assertsError? }`. Only Go has them:

| `kind` | Is | `detail` |
| --- | --- | --- |
| `error-compare` | `==`, `!=` or a `switch` on an `error`, other than with `nil`; `operands` names the variables | the error |
| `error-assert` | a type assertion or type switch on an `error`; `assertsError` says whether the type is an error | the type |
| `error-format` | `fmt.Errorf` with an `error` among its arguments | the verbs of those |

### Comments

`comments` holds the span of every comment as the lexer gives it: a line comment without its line end, a block comment with its markers, none joined. A docstring is a string and no comment. The
host joins them and attaches them to declarations, in the same way for every language:

1. Comments that stand alone on neighbouring lines and are of one kind are one comment.
2. A declaration is led by the comments directly above it, and trailed by one behind it on its last line. A blank line separates.
3. The last comment that leads a declaration documents it; a suppression directive is passed over.

## Syntax trees

Where a project selects code in documents ([Code inside documents](configuration.md#code-inside-documents)), the host needs the tree of the document. A plugin with `source-ast` returns `{ path, ast, mapping }` for each file with
`sourceAst: true`. It only parses and maps; the host selects.

`ast` is any JSON that keeps the structure of the document: YAML and TOML give plain values, Markdown its nodes. A programming language gives the nodes of its own parser, in source order:

| Field | On | Meaning |
| --- | --- | --- |
| `kind` | every node | the parser's name for it, such as `CallExpr` |
| `children` | a node that has some | the nodes in it |
| `name` | an identifier | as written |
| `text` | a string or a comment | its value; left out when the source does not fix it |
| `to` | a call | what it calls, spelled as in its reference |
| `arguments` | a call | its arguments, which are not among `children` |

`mapping` gives the place of the nodes, by JSON Pointer (RFC 6901):

| Field | Meaning |
| --- | --- |
| `range` | the bytes of the node, from and to |
| `textPointer` | where the text of the node is: a string in it or, for a YAML alias, elsewhere |
| `textMap` | segments from bytes of the value to bytes of the file, where the two differ, as after an escape |

A string with a `range` alone MUST be exactly those bytes. A place MUST NOT be guessed by searching for the text. A file whose tree cannot be given is `incomplete`.

### Regions of host files

A region is a text the host selected in a document: a fence, a value. It comes as a file in the unit `#regions`, `{ path, digest, region: { label, text, context } }`:

- `path` is `<dir>/.lighthouse-snippets/<file>.<n>`, which no disk has, and names the region in the answer. `label` names it for a person: `docs/guide.md:39`.
- `context` is what the project says of the region, such as `example`.
- The plugin answers one fragment for each region, with spans in the coordinates of `text`. What it adds to read the text, such as a `main` around statements, and lines that a page hides, declare
  nothing.
- A region that is not valid in its language is a notice, not `incomplete`: a document may show a broken example.

## Models

A plugin that offers models lists them in `capabilities.models`, in the shape of OpenAI's `ListModelResponse`. Each has `capabilities` (`classification`, `training`, `agent`: `{ supported }`),
`version`, which changes whenever its answers may, `cost`, 0 for one that is free, `deterministic` and `abstains`. The host goes by these and never by a name.

**`lighthouse/classify`** takes a System One body (<https://docs.typesafe.ai/api>) for one subject, `{ state, model, questions, options? }`:

- `state` is `{ language, file, text, attributes, neighbors }`: the code, its attributes, some callers and callees;
- `questions` holds, by rule id, `{ type: "noul", instructions: { requirement, prompt }, criteria: { true, false } }`; `true` means that the subject breaks the rule;
- `options` are those of the provider in `lighthouse.toml`, for the plugin and not for the service behind it.

The answer is `{ model, answers: { <rule id>: { type: "noul", noul } }, usage }`, where `noul` is the probability of `true`. An answer left out is an abstention.

**`lighthouse/train`** takes OpenAI's fine-tuning job. `training_file` is `sha256:<hex>`, a file `<datasets>/sha256/<hex>.jsonl` with one chat example on each line and `weight`, `group`, `rule`, `key` and
`attribution` beside its `messages`. `metadata` holds `rule`, `datasets` and `dir`, where the model is written. The answer is the finished `FineTuningJob`, with the model in `fine_tuned_model` as
`learned@sha256:<hex>` and a file of metrics first in `result_files`.

**`lighthouse/edit`** takes `{ model, prompt, dir }`: the agent changes the files in `dir`, a copy of the project, as `prompt` says. The answer is `{ said, events? }`; an event is
`{ tool, path?, pattern?, command? }` with `tool` one of `read`, `search`, `list`, `edit` and `run`. Each request has a process of its own in the [sandbox](programs.md#sandbox): it gets `initialize`,
`lighthouse/edit` and `shutdown` at once and ends.

A model that fails leaves its subjects to a reviewer; it never makes a run incomplete.

## Manifest

`lighthouse-plugin.toml` lies in the directory of the plugin (the [schema](../schema/plugin.schema.json) has every key):

```toml
apiVersion = "lighthouse/v1alpha1"
kind = "Plugin"

[metadata]
name = "lang-go"

[spec]
version = "0.2.0"
ignores = ["testdata/", "vendor/"]
versionFiles = [".go-version"]

[spec.runtime]
command = "./lang-go"
args = []

[spec.provides]
languages = ["go"]
```

| Key of `spec` | Meaning |
| --- | --- |
| `runtime` | the program: a relative path starts at the manifest, a bare name is looked up on `PATH` |
| `provides` | the `languages` and `models`; checked against `initialize` |
| `catalog` | the directory of the rules it brings, which are read without starting it |
| `attributes` | the native attributes it states: subject, field, description, schema, version, source |
| `ignores`, `generated` | as in the [configuration](configuration.md#leave-files-out) of a project, and merged with it |
| `versionFiles` | files a version manager reads to choose the toolchain |
| `env` | variables for the plugin and for every program Lighthouse runs, while the plugin is listed |

A plugin runs only when a project lists it, with your privileges and outside the sandbox. Where it is looked for is in [List the plugins](configuration.md#list-the-plugins).

## Conformance

`cargo test -p lighthouse-rpc` holds every bundled plugin to two sets of files:

- `crates/lighthouse-rpc/tests/conformance/<language>`: small projects, each with the exact answer to `lighthouse/index`. The cases `calls`, `comments`, `errors`, `extents`, `flow`, `generated`,
  `signatures`, `tests` and `visibility` exist for every language; a language that cannot run one says why in `tests/it/conformance.rs`.
- `protocol/conformance/*.json`: exchanges of messages, for the life cycle and the errors. `"$any"` stands for any value, `"$string"` for any string.

Every answer is also checked against the schema, and here a field the schema does not know is an error.

## Change the protocol

A change of the wire, also one that only adds a field, raises `protocolVersion` in `lighthouse-protocol`, writes the schema again and changes the four server loops in the same commit. A term of the code model is an enum of the
protocol, so a new kind is a change of the wire too.
