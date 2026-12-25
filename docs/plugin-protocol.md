# Plugin protocol 0.25

Normative contract between Lighthouse (the host) and a language plugin: a
separate process that analyzes source in its own language with native tools.
Rules stay in the host; a plugin only turns files into
the code model. The wire types are defined by
[`protocol/schema/lighthouse-protocol.json`](../protocol/schema/lighthouse-protocol.json),
generated from the `lighthouse-protocol` crate and checked in; where this text
and the schema disagree, the schema wins. The wire model is separate from the
host's internal model (positions and spans excepted, which are one type in both):
internal changes are not protocol changes.

Key words MUST, SHOULD and MAY are used as in RFC 2119.

## Transport

- stdio of the plugin process; the host starts it with the project root as
  working directory, in its own process group (unix) so a timeout or crash
  takes grandchildren down too.
- JSON-RPC 2.0 messages, UTF-8, each framed as in LSP:
  `Content-Length: <bytes>\r\n\r\n<body>`. Other headers are ignored.
- stdout carries messages only; the host ignores notifications and unsolicited
  messages. stderr is free text; the host keeps the last 50 lines, cut to 2 KiB
  each, and shows them as notices with a count of dropped lines. Writes to the
  plugin never block the host past a request's deadline.
- Requests are answered in order, one at a time. A host never sends a request
  before the previous response arrived.

## Versioning

`protocolVersion` is `"0.25"`. Host and plugin MUST agree exactly; a plugin that
receives another version answers `initialize` with an error, a host that
receives another version refuses the plugin. Receivers MUST ignore unknown
fields. Every key of a message is lowerCamelCase, as in LSP (`protocolVersion`,
`workspaceFolders`, `maxNesting`); enum values keep the case they have. The objects
that are OpenAI's keep the names of its API (see "Model methods"), and keys that are
data (`params`, the names of attributes) keep the names their author gave them.

`extent` on symbols and the capability `extent` are optional: a plugin that sends
none of them remains valid, and hosts ignore what they do not know. They make
fixes possible (see "Fixing" in [architecture.md](architecture.md)).

`context.overlays` is real: a list of `{ path, text }` that stand in for requested
files. A provider MUST analyze the overlay text instead of the file on disk for those
paths and MUST NOT read the disk for them; the files on disk are never touched. A fix
run verifies candidate edits this way, and writes only after they pass. `lang-go`
passes them to `go/packages` as its `Overlay`, `lang-rust` reads them in place of the
files.

The protocol indexes by unit. A request carries `units`: each is the files of one unit of the language (`files`, with `sourceAst` asking for the selectable AST of a file) or, in the unit with the id `#regions`, the regions the core selected in host files, each a file with a `region` (see "Regions of host files"). A region that is not valid in its language is a notice; a provider MUST reject one it cannot analyze otherwise as incomplete rather than silently dropping it.

The host keeps each answer: a run sends a provider only the units whose key changed (their files, the provider's settings files, its identity), or whose `imports` moved: a unit lists the units whose `api` it read, and is asked again when one of those `api` is no longer what it was when the unit was answered. A run with every unit current starts no provider process. A provider keeps nothing between requests; it answers from what the request holds and from the disk.

The `sourceAst` flag is per file, so a batch requests ASTs only where an injection's file globs match. Providers that advertise the `source-ast` capability MUST return one `Source` per requested file, with `path`, provider-defined serialized `ast`, and a separate `mapping` keyed by canonical JSON Pointer. Each mapping entry can carry a half-open UTF-8 byte `range`, a `textPointer` to the source-text scalar of a node, or of a string whose text is elsewhere, and optional `textMap` segments from extracted-text bytes to original-host bytes. ASTs retain the parser/provider's structural shape; locations live in the sidecar rather than injected into every node. A file whose tree cannot be given is `incomplete` for the injections; the rest of what its unit answers is kept. Providers parse and map only: they do not receive or interpret `spec.injections`, selector filters, destination keys, or `context`. The shared core evaluates selectors, filters and context projections, validates mappings, resolves the destination provider key, and forwards each selected region through the same `lighthouse/index` method. Injections are core configuration and are not transported through provider context.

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

The table is `ROUTES` of `lighthouse-protocol`; a test fails when they differ. A method with an
HTTP twin takes and returns that API's body, so a server that speaks the API can stand in for the
plugin. A future method, added with its first consumer: `lighthouse/embed` (`POST
/v1/embeddings`).

### `initialize` (request)

The shape is MCP's, with LSP's names for the workspace. Params:

```json
{ "protocolVersion": "0.25",
  "clientInfo": { "name": "lighthouse", "version": "0.1.0" },
  "workspaceFolders": [{ "uri": "file:///abs/root", "name": "root" }] }
```

`workspaceFolders` holds exactly one folder for now: the project root, as a `file://` URI
percent-encoded as RFC 8089 and RFC 3986 say. A plugin turns the URI back into a path (`url`
in Rust, `net/url` in Go) and refuses anything else. Result:

```json
{ "protocolVersion": "0.25",
  "serverInfo": { "name": "lang-go", "version": "0.1.0" },
  "capabilities": {
    "languages": [{ "id": "go", "globs": ["**/*.go"], "priority": 0,
                    "conventions": { "testGlobs": ["**/*_test.go"],
                                     "testNaming": { "prefix": "Test", "snakeCase": false, "variants": true, "ancestors": false } },
                    "capabilities": ["semantic-references"] }] } }
```

- `serverInfo.name` MUST equal the `id` of the plugin's manifest. `clientInfo` and `serverInfo`
  are one type, MCP's `Implementation`.
- `capabilities.models` (see "Model methods") is omitted when the plugin offers none.
- `globs` select project-relative files (`*` and `?` stop at `/`; a `**`
  component spans directories). Of several languages matching a file, the higher
  `priority` wins, then registration order; a `fallback: true` language only
  claims files no other language claims.
- `ignores` (optional) are gitignore lines, rooted at the project, of files the language does not
  claim although its `globs` match (Go: `_*/`, `.*/`). They are the plugin manifest's `ignores`
  scoped to this language; another language still sees those files.
- `conventions.testGlobs` mark test files for the whole host: rules skip or
  target them by this flag. The host alone reads them: an index request names the
  test files (`tests`), and a provider MUST NOT decide it from a name of its own
  (a test file that its language defines, as Go's `_test.go`, is that language's).
- `conventions.testNaming` is how a top-level test is named after the public symbol it
  owns, for `testing/no-missing-owner` and `testing/no-duplicate-owner`: `prefix` (`Test` in Go, none in Rust; a test without it is
  no owner), `snakeCase` (names compared in snake case, as Rust tests are written),
  `variants` (`TestGet_Missing` is a second owner of `Get`, not a case of it) and
  `ancestors` (the tests of a module that tests an ancestor module count for the nested
  one: the integration tests of a crate test all of it). A provider that declares none
  has Go's convention. A project replaces any part in
  `[languages.<id>] testNaming = { prefix, snakeCase, variants, ancestors }`.
- Each entry of `capabilities.languages` is the language's **language manifest**
  (`LanguageManifest`): `id`, `aliases` (the names a document gives the language, in any case; no two languages of a registry share one), `globs`, `ignores`, `priority`, `fallback`, `conventions`, `comments`, `capabilities` and
  `orderedDeclarations` and `units`. It is what the host's `LanguageProvider::manifest()` returns, field
  for field; the plugin's own identity (`serverInfo`) is the plugin manifest.
- The `capabilities` of a language list what its provider guarantees. `semantic-references`: the
  references of the language (`call`, `read`, `write`, `type`) are resolved by the
  language's own semantic analysis (types, scopes), not by name matching. A rule
  that requires a capability is skipped, with a notice, for languages without it.
  `calls`: every call written with a name is a reference, whoever declares what it calls
  (see "References"). A rule about calls to the standard library or to a dependency
  (`design/no-panic`) requires it, so a language without it is not applicable, with a
  notice, and never clean.
  `overlays`: the provider analyzes the `overlays` of an index request instead of the
  files on disk; a host declines fixes in files of a provider without it (bundled
  providers declare it).
  `source-ast`: the provider can expose its serialized AST and per-pointer `mapping`
  when `sourceAst` is requested. The provider parses and maps; core evaluates selectors,
  filters and context projections.
  `complete-references`: every reference to a symbol, in signatures, fields and
  receivers too, is stated, so a rename cannot miss one; no bundled
  provider declares it yet.
  `extent`: every declaration symbol carries its `extent`. A fix that needs a capability
  the file's provider lacks is declined, never guessed.
  `comments`: the language declares its comment syntax. It is derived by the host from
  the `comments` of the manifest and is not a value a plugin lists: a manifest that lists it is refused.
  Hosts ignore capability names they do not know. A provider without
  `semantic-references` is syntactic: its references come from names (and, where marked,
  guesses), which makes its caller and reference sets lower bounds; no separate
  capability announces that.
- `comments` is the comment syntax of the language, in the shape of VS Code's language
  configuration (`comments.lineComment`, `comments.blockComment`): `lineComment` is the
  token that starts a comment to the end of the line, `blockComment` the pair
  `[open, close]` of a comment that may span lines, and `directive` the exact text the host
  writes before `lighthouse:` when it adds a suppression directive (by default the line
  token and a space, else the block open and a space, and a space and the close after it;
  Go declares `//`, because godoc leaves out only the tight `//lighthouse:`). The host
  reads suppression directives from the comments of a language that declares a token
  and from no other. There is one line token and one block pair at most.
- `units` is how the host groups the files of the language into units: `by` is `directory`
  (a Go package), `file` (a module) or `manifest` (the directory of the nearest file named
  `manifest`, a crate). `settings` names the files that decide how every file is read
  (`go.mod`, `tsconfig.json`) and `env` the environment variables that do (`GOOS`): their
  content and values are part of the key of every unit, as are the plugin's identity, the
  options of the language and its globs. A provider is not asked how to group.
- `orderedDeclarations` (default false) says the language evaluates the declarations of a
  file in the order they are written (Python, JavaScript, TypeScript; Go and Rust have
  order-free package scope). The host then never moves a declaration above a binding that
  code needs as the file loads (see `when` of a reference), and rejects a fix that does.

### The syntax tree of a code host

A programming language gives the tree of its own parser, walked by that parser's generic
visitor, with every node in one envelope:

| Field | On | Meaning |
| --- | --- | --- |
| `kind` | every node | the parser's own name, as `CallExpr` |
| `children` | a node that has some | in source order |
| `name` | an identifier | as written |
| `text` | a string or a comment | its value, what the program reads, never its token; absent when the source does not fix it |
| `to` | a call | what it calls, spelled as the `to` of its reference; absent without one |
| `arguments` | a call that has some | its arguments in order; they are not among `children` |

A node has no field names, operators or number values: the tree says which nodes there are and in
what order. YAML and TOML stay the plain values of their documents, and Markdown keeps its nodes.

Only strings and comments have places in `mapping`. A node with `text` has an entry with its
`range` and a `textPointer` to `<node>/text`, whose entry has the `range` of the content, without
quotes or comment marks, and, when those bytes are not the value, a `textMap` with one segment for
each escape or line end the host writes otherwise. A string that the source does not fix, as a
concatenation, has an entry with its `range` alone, so that a message can name its line: selecting
it is an error of that candidate, and no other. Line ends of two bytes are one `\n` of a value. So
is a string whose value is no text, as bytes that are not UTF-8 or half of a surrogate pair.

The `to` of a call is the `to` of the reference the provider states at the name of the callee. A
comment is a node where the parser's visitor gives one. A file that does not parse has no tree, and
one that is not UTF-8, or holds a string elsewhere than the parser says, is `incomplete`.

### Common source selection

A provider that advertises `source-ast` supports the shared AST contract. For each
file input whose `sourceAst` is true, the provider MUST return a `Source` in
`IndexResult.sources`. The flag belongs to each file input, not to the whole IndexParams
batch. Each record holds the physical path, a provider-defined JSON-compatible AST with
its original structure, and a separate `mapping` from canonical RFC 6901 JSON Pointers to
source metadata. Each entry may contain a half-open UTF-8 byte `range`, a
`textPointer` targeting a string scalar, and an optional `textMap` of extracted-text
ranges to host-source ranges. Entries do not repeat their pointer; the pointer is the map
key. Mapping ranges MUST be validated against the actual host text and MUST NOT be guessed
by searching for equal source strings. A string with a `range` and no `textMap` (nor `textPointer`)
MUST be the bytes of its `range`.

A `textPointer` names a string inside the node's subtree, except on a string that has no
text of its own in the file, as a YAML alias. Its entry has no `range` and no `textMap`, and
its `textPointer` names the string of the same value that holds the text, which MUST have a
`range` of its own. The host takes the range and the `textMap` from that entry and makes the
region with the `node_pointer` and the context of the string that was selected, so it is
checked in its own place on that text. A finding that two such regions report alike (rule,
file, span and message) is reported once. A selected string with no entry is an error.

The provider may expose several independent logical roots below one AST root, such as a
YAML stream with a `documents` array. Selectors and identity resolution remain core-owned;
identity values are scoped to the selected logical root when the root AST contains multiple
documents. Each physical file is represented once even when multiple injections select
regions from it.

The core owns selector parsing and evaluation. `select` and `languageFrom` use the same
bounded path/filter grammar: `$`, named and quoted keys, lists of them (`['select','each']`, RFC 9535 section 2.3.2), numeric indices, dot-wildcard and array-wildcard,
the descendant segment `..` (as in RFC 9535 section 2.5.2: the next selector applies to the value and to every
value below it, parents first), the filter `?( )` with equality/inequality predicates, conjunction and
disjunction. The filter is this grammar's own, not the RFC's filter expression: it has no existence tests, no
function extensions and no comparison but `==` and `!=`. `!=` holds when no selected
value equals the operand, so a path that selects nothing satisfies it
(`@.attributes[*] != "ignore"` is true of a block with no attributes). A tree whose blocks nest,
such as Markdown, needs the descendant segment to reach a block at any depth. The host provider does not get the
injections and must not implement a private selection mode. An injection names the destination in one of two ways: `language`, a fixed provider id or alias, or `languageFrom`,
a region-relative selector for the name the document gives the language (a fence's `lang`). The name is one
of the `aliases` of a provider's manifest, in any case (`Go`, `golang` and `go` are the language `go`; a
manifest's aliases are the names GitHub Linguist lists); a candidate whose name is absent, not unique or
unknown to the enabled providers is text, and nothing is said of it. The core resolves `context`
projections and declaration context before it creates source-region inputs.

#### Regions of host files

A region is a text an injection selected in a host file: a fence, a scalar. On the wire it is a
file of its own, `{ path, digest, region: { label, text, context } }`:

- `path` is `<dir>/.lighthouse-snippets/<file>.<n>`, which no disk has: `n` counts, from 1 and in
  source order, the regions of that host file sent to that language. An answer names the region by
  it (`fragment.file.path`, `symbol.file`, `incomplete.path`).
- `label` is how a message to a person names it: the host file and the line the region starts in
  (`docs/guide.md:39`).
- `digest` is that of `text`, and `context` is what the injection says of the region.

A provider answers exactly one fragment per region, also for one that is empty or not valid, with
every span in the coordinates of `text`. It leaves out what it added to read the text (a wrapper)
and the declarations its language hides: code a page hides declares nothing on the page, and a
reference on a hidden line stays. The test regions' paths are listed in `tests`; `files` lists no
region. The host maps each span back to the host file, merges the fragments of one host file and
keeps the attributes its regions agree on. A span that lies outside the region's text is the
provider's defect: that region is incomplete, the others are kept. The same `index` method serves
files and regions.

### `lighthouse/index` (request)

Params:

```json
{ "project": { "root": "/abs/root" }, "language": "go",
  "units": [{ "id": "pkg",
              "files": [{ "path": "pkg/a.go", "digest": "<sha256 hex>" }] }],
  "files": ["pkg/a.go", "util/u.go"],
  "tests": [],
  "context": { "options": { "go": { "tags": ["integration"] } } } }
```

`units` holds the units the host needs answered: for a unit of files, its `id` (see `units` of the manifest; `.` is the root), and its `files` (project-relative, slash-separated paths with the SHA-256 of the content as `digest`, and `sourceAst` where the AST is wanted, sorted by path); for the regions the core selected, a unit with the id `#regions` whose `files` are the regions. `files` lists every file of the language in the project, so a provider can read what the other units declare; the files of `units` are the ones it must analyze and answer for. `tests` holds the paths of `files`, and of the regions of host files, that are tests. A provider reads from disk, loads what its toolchain needs to analyze them (Go: one `packages.Load` per module), and never narrows analysis to the files a user asked to see; reporting is the host's concern.
`context.options` holds the `spec.languages.<id>` tables of `lighthouse.toml`
for every language, as JSON; a provider reads its own entry and MUST reject
unknown keys in it (as an `incomplete` entry, see below).

A provider keeps nothing between requests and writes nothing to the project or to a directory of its own: what the host keeps of an answer is the unit result below. A provider answers the same whether it was sent every unit or one.

Result `{ units, notices, incomplete, timings? }`: `notices` and `incomplete` are those of the run as a whole (a failure to start, an option it refuses); the rest is per unit. Each of `units` is `{ id, fragments, sources, api, imports, reads, notices, incomplete }`:

- `fragments`: one per analyzed file of the unit, sorted by path, each
  `{ file: { path, stem?, syntactic?, attributes? }, modules, symbols, references, functions, comments }`;
  `attributes` is what the provider says of the file by name, as JSON values. Each is a native the plugin's
  manifest declares in `[[spec.attributes]]` (subject, field, description, JSON Schema, version, citation, kind: [where a value belongs](rule-pipeline.md#where-a-value-belongs)), and
  the host refuses a result that names an attribute the manifest does not declare or whose value does not have the
  declared shape. A rule reads one as `request.file.<name>`, and a program as
  `{{ request.file.<name> }}` ([programs](programs.md#the-command-line)); the Rust provider states the `edition` of
  the crate that holds each file, the Go provider the `blocks` of a file. `stem` is the
  name of the file without the extension and without what its language reads as no part of the name (Go's
  build constraint suffixes), and `syntactic` says the provider read the file from its source alone.
  What the host states of a file is typed on the file, not among its `attributes`: `ordered`, `regions` and
  `analysis_language` (and the `stem` and `syntactic` a provider states on `FileInfo`), so `attributes` holds the
  natives of the manifests alone.
  A rule can read the natives of the plugins the project lists: their manifests join the registry when the
  project loads, for the rules of the packs they ship and for the project's own rules alike, and a native read
  without its plugin fails to load. The manifests of `lang-go` and `lang-rust` are compiled in, because the
  bundled catalog reads their natives before any project is known. A native two sources declare with one schema
  is held once; with two schemas it is a load error that names both.
  A requested file with no fragment is incomplete. Files the provider
  deliberately skips (excluded by the build context) get an empty
  fragment. A provider never says whether a file is generated:
  it reports every comment of the file, with its span, and the host reads the markers
  (`generated.markers`, unanchored regular expressions, one list for every language) in the comments
  that end before the file's first symbol; see [architecture](architecture.md#generated-code). It never filters paths: the host sends the files of the
  project (see `ignores`), and `testdata`, `vendor`, the directories a language ignores and the like
  are left out there.
- `api`: a hash of what an importer can see of the unit, and of the `api` of what it imports, so that it composes: exported declarations and their types, not bodies. An edit that leaves `api` as it was is cut off: the importers keep their results. It is better to move `api` too often than once too seldom; a provider that cannot tell what an importer reads of a unit gives its whole text.
- `imports`: the ids of the units the analysis of this one read, and of those it looked for and did not find, sorted; `*` stands for every unit, when what any other declares is read (a name looked up in the whole project). The host asks the unit again when the `api` of one of them is not what it was; a unit the project does not hold has the `api` `""`, so a file that appears or goes moves it. A unit of regions is read against the whole project: the host takes `*` for it, whatever is answered.
- `reads`: absolute paths of what the answer depended on that neither the unit's files nor its settings
  hold: files outside the project, files of the project that `files` does not list (ignored, vendored), and
  directories, which count by the names they hold (a path that is not there counts too). The host records
  them with the answer and asks the unit again when one changed. A provider states every such read: an
  answer that depends on one it did not state is kept after it stopped being true.
- `notices`: messages about the unit that leave the analysis complete (for example files
  excluded by build constraints); the host shows them again when it takes the unit as it is.
- `sources`: provider-defined `Source` records for file inputs with `sourceAst = true`.
  Such requests are accepted only from providers advertising `source-ast`; the core
  evaluates selection rules and later sends chosen regions to a destination provider.
- `incomplete`: `{ path?, reason }` for every file, or without `path` every
  scope, that could not be analyzed fully: load, parse and type errors, missing
  dependencies. A file listed here MAY still have a fragment with what could be
  recovered. Never drop a gap silently: "not checked" is not "passed". An answer is kept, its units' `incomplete` entries with it, and a unit is asked again as any other is: when its files, its `reads` or an imported `api` changed. A provider states in `reads` whatever a gap waits for. Only the units of a request whose result itself had a notice or an `incomplete` entry are asked again on every run.
- `timings`: optional `{ phase, micros }` entries, in the order the phases ran, saying where the
  provider's own time went (the Go provider: `plan`, `load`, `analyse`, `serialise`). The
  host prints them under `check --timings` as `index <language>: <phase> <ms>, ...`; they change
  nothing in the analysis, and a result is compared without them.

### `shutdown` (request) and `exit` (notification)

`shutdown` is answered with `null`; the plugin then waits for `exit` and
terminates with code 0. A plugin whose input closes before `shutdown` was
answered terminates with a non-zero code; input that closes after `shutdown` (a
host that went away) is a clean stop for providers built on the Rust server loop,
and tolerated by hosts.

### Model methods

Lighthouse defines no model API of its own: each method takes the body of a published API,
verbatim, with that API's own field names.

A plugin may offer models instead of, or besides, languages. `initialize` lists them in
`capabilities.models`, a `ListModelResponse` with the OpenAI list shape `{object: "list", data: [Model]}`.
Each `Model` has OpenAI's `{id, object, created, owned_by}`, capabilities
`{classification | embedding | training: {supported}}`, and Lighthouse's `version` (changes
whenever answers for the same input may), `cost` (0 for a model that runs locally for free),
`deterministic` and `abstains`. The manifest lists the same ids in `provides.models`. The host
keys behaviour off these capabilities, never off names.

`lighthouse/classify` takes the body of TypeSafe's System One API (`POST /v1/systemone`),
<https://docs.typesafe.ai/api>, for one subject: `{state, model, questions, options?}`. `options`
holds provider configuration and is omitted when empty. HTTP clients remove it before sending the
System One body to the API.

- `state` is `{language, file, text, attributes, neighbors}`: the subject's source by extent, the attributes
  the check computed, and a few callers and callees.
- `questions` is keyed by rule id; each is `{type: "noul", instructions: {requirement, prompt},
  criteria: {true: {meaning, examples}, false: {meaning, examples}}}`. `true` means the subject
  fails the rule, and its examples are the rule's invalid examples; `false` means it
  passes, with the valid ones.
- `model` is the part of the reference after the provider (`openrouter/qwen/qwen3-coder:free`
  sends `qwen/qwen3-coder:free`). Beside System One's body (`SystemOneRequest`) Lighthouse sends
  `options`, the provider's `options`, for a plugin that needs them (`protocol`, `url`, `headers`, `body`);
  they are never part of the body a remote server gets.

It answers `{model, answers: {<rule id>: {type: "noul", noul}}, usage}`: `noul` is the
probability that the subject fails. There is no reason. The host maps it, the same for every
model: at or above the band's `upper` the subject fails (0.9 until `eval` calibrates one);
otherwise it is left to review. A model that has not been calibrated never clears a subject. The confidence is
max(p, 1 - p).

`lighthouse/train` takes OpenAI's fine-tuning job body (`POST /v1/fine_tuning/jobs`):
`{model, training_file, validation_file?, method: {type: "supervised", supervised:
{hyperparameters}}, seed, suffix?, metadata}`, and answers the final `FineTuningJob`. Here
`training_file` is the digest `sha256:<hex>` of a JSON Lines file in the host's dataset store,
`<datasets>/sha256/<hex>.jsonl`: one OpenAI chat fine-tuning line per subject (`messages`: the
system and user prompts and the assistant's `{type, noul}`), in canonical JSON, with `weight`,
`group`, `rule`, `key` and `attribution` beside them. `metadata` carries the `rule`, the
`datasets` directory and the `dir` the host owns for the artifact. A successful job
has `status: "succeeded"`, `fine_tuned_model: "learned@sha256:<hex>"` (or
`general@sha256:<hex>`, the artifact reference) and, as its first
`result_files` entry, a JSON file of the metrics. The same `seed` is the same request.

`lighthouse/edit` runs an agent: `{model, prompt, dir}` asks the model to change the files of the
directory `dir` as the prompt says, and answers `{said, events?}`. Only a model whose capabilities say
`agent: {supported: true}` serves it. `dir` is a scratch copy of the project that the host verifies
and deletes. The host does not send the request to the process it keeps for the other methods: for
each request it starts a process of the plugin of its own, sandboxed like a `command` agent (it writes
`dir` and its own `HOME`, reaches the hosts of the project's `[sandbox]`, and has no secret in its
environment), tells it `initialize`, `lighthouse/edit` and `shutdown` in one go and reads the answers
when it exits. `events` is what the agent did, when its harness tells: a list of `{tool, path?,
pattern?, command?}` with `tool` one of `read`, `search`, `list`, `edit`, `run`, and paths absolute or
relative to `dir`. The host reads them leniently: an event of another tool, or a malformed one, is
skipped and counted, never a failure of the plugin; at most 10 000 are kept; paths are made relative to
`dir`, and one outside it is dropped and marked; after the run the path of a `read` is kept only if it
names an existing file of `dir` (of a `search`, a file or directory), else the event stays without it; a
path through a symbolic link, and a `pattern` that is an absolute path outside `dir`, are marked like a
path outside. `said` is cut to its last 2 KB with secrets hidden. The host
reports them (see [models.md](models.md#what-an-agent-did)) and decides nothing by them.

Errors are JSON-RPC errors; `data` carries the error body of the API reused (OpenAI's
`{error: {message, type, param, code}}`, or TypeSafe's status code). Calls are retried with
backoff on 429, 503 and 529. A model that fails leaves its subjects to review.

## Errors and failure handling

A response MAY carry a JSON-RPC `error`, with the codes of JSON-RPC and LSP:

| Code | Name | Meaning |
| --- | --- | --- |
| `-32700` | ParseError | malformed input (the plugin then stops) |
| `-32601` | MethodNotFound | unknown method |
| `-32602` | InvalidParams | the params do not fit the method |
| `-32603` | InternalError | a panic or a broken invariant of the plugin |
| `-32803` | RequestFailed | the request was valid and the plugin could not do the job; `data` is the error body of the API behind it, verbatim |
| `-32002` | ServerNotInitialized | any request but `initialize` before a successful `initialize` |

A plugin that receives another protocol version answers `initialize` with `RequestFailed`.
The host treats failures as follows, always turning them into
`incomplete` entries and never into a crash:

| Failure | Host behavior |
| --- | --- |
| `error` response to `lighthouse/index` | batch incomplete; plugin stays usable |
| crash, closed output, malformed or invalid message | batch incomplete; plugin is killed and every later call fails the same way |
| no answer within the request timeout (default 600 s, `timeout` of the plugin entry in seconds; the first index may build a cold cache) | as above; the whole process group is killed |
| fragment for a file that was not requested | ignored, with a notice |
| symbol id that violates the format below | message malformed |
| failure during `initialize`: crash, timeout, malformed or refused answer | the plugin is registered without languages and the run is incomplete (exit code 3) |
| other protocol version, other id than the entry names, binary that cannot start | configuration error, exit code 2 |
| duplicate fragment, or a fragment whose symbols or references belong to another file | dropped with a notice; the file is incomplete |

## Code model

### Paths, modules, symbols

- Paths are project-relative with `/`. A **module** is a package, directory or
  namespace; its `path` identifies it project-wide. Go: the package directory
  relative to the root (`.` for the root), plus `[test]` for an external test
  package, whose module has `testOf` set to the module it tests.
- A **symbol id** is the single stable identity of a declaration:

  ```text
  id   = module "::" { owner "::" } name "#" kind
  kind = function | method | type | field | variant | const | var | interface | test
  ```

  `owner` names each enclosing declaration from the outside in (a method or
  field has its type, an interface method its interface). `module` contains no
  `::`. Two declarations never share an id; build variants of one declaration
  produce the same id and the host keeps the first. The `owner` field of a
  symbol is the id of its direct container.
- `visibility`: `public` (importable by anyone), `internal` (importable only
  inside the project), `private`.
- A provider whose language runs statements when a module loads (JavaScript,
  Python) declares them as one bodyless `function` named `<module>` (CPython's
  name for the code of a module), so that the calls and references they make have
  an owner. Checks do not place it as a declaration.
- `span`: 1-based `line`, 1-based `col` counted in bytes, `end` exclusive. Positions are
  those of the file as an editor counts them: only `\n` ends a line, and a byte order mark
  stands before line 1 and is no part of it. The host reads the text by them, so a span
  outside the text leaves the file incomplete.
- `extent` (optional, capability `extent`): the declaration's own tokens, from its first
  attribute, annotation or decorator to its last token. The host widens it over the
  [comments](#comments) around it; a fix that moves or deletes a declaration takes the
  lines of the widened range. A declaration that is one spec of a parenthesized group (a
  Go `const ( ... )`) has the spec's own tokens, and a host never moves it out of its group. A symbol whose
  declaration it shares with another (Go `var a, b = 1, 2`; not `v, _ = f()`, which declares one name) has no extent. Moving or
  deleting a declaration takes exactly this range.

### References

`references` of a fragment is a list of `{ from, references }`: the references one declaration
holds, in source order, so a holder is stated once for a run of them. `from` is
`{ "module": path }` or `{ "symbol": id }`: the declaration that holds the place, or the module
of the file when the place is at its top level. A declaration may head several groups; the host
reads them in order. Each reference is `{ kind, to, resolution, span, when?, external?, arguments? }`: one
place where code names a declaration. A name used at several places is one reference per
place; the host keeps them all, in the order of the files. `to` is a string: a module path, a full symbol id, or a kind-less id
(`module::owner::name`) which the host resolves when it names exactly one symbol (for
`call`, exactly one function or method). `span` is the identifier that names the target,
so a host can rename it, and is required.

| kind | meaning |
| --- | --- |
| `call` | the name is called, constructed or used as a decorator |
| `read` | the name is used as a value: function value, field, constant, variable |
| `write` | the name is assigned, incremented or deleted |
| `type` | the name is in a type position, a conversion, a composite literal or a base |
| `import` | an import as written; its target is a module |

A `call` states its `arguments`, in order, as `{ constant?, function?, parameter? }`: `constant` says the
value is a compile-time constant or a literal (Go states named constants too, from `go/types`;
the other languages state literals only), `function` is the span of the argument when it is a
function literal (a closure, an arrow function, a lambda; a function passed by name is none).
The host derives from these spans which calls enclose a place. The arguments of a call that is
itself called (`f(a)(b)`, `it.each(rows)("name", fn)`) join those of the call that names the
function: `[a, b]`. Calls of a macro state none.

`parameter` is the name of the callee's parameter the argument is bound to, as its declaration
spells it: the relation Roslyn states as `IArgumentOperation.Parameter` and CodeQL for C# as
`Call.getArgumentForParameter`, and that LSP's `SignatureHelp.activeParameter` points at while a
call is written. A provider states it for every call whose callee it resolves; a variadic or rest
parameter's name repeats for each argument it takes, and an argument given by name binds by that
name. It is absent where the callee is not resolved (a guess, a method of a value of unknown
type, a function value), where the parameter has no name (unnamed or `_`, a destructuring
pattern), where one argument binds several parameters or none, and for the arguments joined from
a call that calls a call. Which declarations a provider resolves is in its section below.

A provider with the capability `calls` states every call written with a name, whoever
declares what it calls. A place states either the call of what is known, or its guesses by name
(one `call` per candidate, where the language guesses), or one `unresolved` call, never an
`unresolved` call beside the others; a count of calls counts distinct spans. `external: true` says what the reference names is
declared outside the project, in one meaning for every language: the standard library, the
builtins and the globals of the language and the dependencies are outside (`len`, `print`,
`console.log`, `std::mem::swap`). A name that nothing denotes (a method called on a value whose
type is not known, a macro, a global no declaration gives) is stated as written with
`resolution: "unresolved"`, and is not external. The `to` of such a call is
`<module>::<owner>::<name>` as far as the provider knows it (`testing::T::Run`,
`vitest::it::each`, `pytest::mark::parametrize`, `std::mem::swap`), the bare name
(`panic`, `unwrap`, `println!`, a macro with its `!`) when it knows no more. The host does
not look an `external` or `unresolved` target up among the symbols of the project, so
`x.unwrap()` never becomes a project function named `unwrap`; such a reference enters no
projection (`callers`, `callees`, `uses`, `references`). The other kinds are stated only for
targets inside the project; a use of the standard library or of a dependency that is no call
is left out. A call of a function value (a parameter, a local variable) names no declaration
and is left out. An `import` is kept for external packages, naming them by import path,
because the dependency itself is the fact, and says `external: true`: the host does not look
up an external target among the modules of the project, so an import of a package whose
path equals a project module by accident stays a package.

A type's relation to what it implements is not a reference: it is the `implements` of its
symbol (see [Method sets](#method-sets)).

`when` (optional, `call` by default) says when the use is evaluated: `load` when it runs as
the module executes (the initializer of a variable or a static or class field, a decorator, a
class base, a Python default argument, a Python class body, a top-level statement, the callback
of a test suite that runs at load), `call` when it runs only if the code that holds it is
called (a function body, a test body). The host closes `load` uses over the functions they
call. A provider of a language with `orderedDeclarations` reports it on every `call`,
`read`, `write` and `type` reference it can.

`resolution` is `semantic` when the target comes from type information,
`syntactic` when it comes from names alone, `heuristic` for a guess (the
reference says the source *may* use the target), and `unresolved` for a name stated as
written that nothing denotes. The host ignores heuristic `call`
references when it counts callers and callees (fan-in, fan-out, caller lists) but
keeps heuristic `read`, `write` and `type`, so a rule asking "might this be used" fails safe.
`import` references count for neither.

### Method sets

A language that satisfies interfaces by structure (Go) states the facts the host needs to
settle which type satisfies which interface across its units; other languages state none,
which is valid. A key is opaque to the host: it compares keys for equality and sorts them,
and two keys are equal exactly when the methods are interchangeable to an interface (the
name, the declaring package when the name is not exported, and the signature).

- A type symbol has `provides`: the sorted, unique keys of the methods a value of it can be
  called with when it is addressable, those it gets from embedded fields included.
- An interface symbol that is a method set has `requires`: the sorted, unique keys of its
  methods, embedded ones included, and `implementable` when the host states `implements` on a type for it.
  The host adds the interface to the `implements` of every type symbol that
  provides all the keys the interface requires, in the order of the declarations.
- A method summary has `pending` when the provider could not tell whether the method
  implements an interface, because the interface may be in a unit it did not read:
  `{ key, carriers }`, the key of the method and the ids of the types that have it (its
  receiver's type and the types of its unit that embed it). The host marks the method an
  `implementation` when some interface of the language requires the key and a carrier
  provides everything that interface requires.

### Function summaries and control flow

A function, method or test symbol has `body` when it has a body: the position where it
starts, delimiters included, as the parser states it (the `{` of a block; without one, the
first statement or the expression, such as the statements of a Python `def` or the expression
of an arrow function or a lambda). The body ends, exclusive, where `span` does; `bodyEnd`
states the end only where it does not.

`functions` holds one summary per function or method with a body; `maxNesting`, `params`,
`returns` and `flow` are left out when 0 or empty:
`maxNesting` (deepest nesting level, a flat body is 0), `statements` (all
statements in the body, case clauses counting as statements), `topLevel`
(statements directly in the body), `params`, `returns` and `forwardsTo` (set when the body is one call that passes the
receiver and every parameter on, in order, naming the callee).

`params` counts the declared parameters, receiver excluded; `returns` counts the
results: every result in Go, and in Rust the arity of the returned tuple (1 for a
single value, 0 for `()`), looking inside a `Result<T, E>` at `T`.

`implements` (optional) names, as a symbol id, the method of a project trait that a function implements: a method of `impl Trait for T` in Rust, so that two traits that share a method name stay apart. A field symbol has `embedded` (optional) when it embeds its type, a Go field written without a name: the struct gets the methods of the type as its own.

`implementation` (optional) marks a function that implements a method a trait or
interface declares elsewhere: a method of a trait impl in Rust, a method of a type
that satisfies an interface its package names or imports in Go; the host adds the
methods that satisfy an interface of another package (`pending`, see "Method sets"). `constructs` (optional) marks an
associated function without a receiver that returns `Self` or its owner type, bare
or in a `Result` or `Option`.

`signature` (optional) is `{ params, results }`, the types of the parameters
(receiver excluded) and results, one `TypeRef` per occurrence in order (a Rust
tuple result is one entry). A
`TypeRef` is `{ text, symbol?, exported? }`:

- `text` is the type as written, normalized. Go prints it with `types.TypeString`
  and the full import path as qualifier (`context.Context`, `*example.com/m/x.T`,
  `[]string`); Rust prints the type's tokens without the spaces between them
  (`Option<Ctx>`, `&mut Builder`).
- `symbol` is the project type it names, as a kind-less symbol id (`module::Type`),
  behind pointers, references and aliases, so rules can ask
  whether a function takes a value of some type and find the struct that exists only
  for one function. A slice or map of the type names nothing.
- `exported` is whether that named type is exported, when `symbol` is set: Go
  `types.Object.Exported` of the name as written (an alias that exports an
  unexported type counts as exported); Rust: declared `pub`.

A type symbol that is no struct, class, interface or enum body (a Go defined type or alias,
a Rust `type`, a TypeScript type alias, a Python `type` statement) carries `typeRef`, the
type it is written with. A field symbol carries the same `typeRef` for the type of the field, and may carry
`optional: true`: a caller may leave it out (Go pointer, slice, map, function,
channel or interface; Rust `Option`, `Vec`, a map, or a `#[serde(default)]` field;
TypeScript `?`, or a union with `undefined` or `null`; Python a nullable annotation, or
a dataclass field with a default).

`events` (optional) lists what a function body does that a rule may flag and that needs the
type of an operand, which a reference does not have (a panic or an unwrap is a call, and a
reference), in source order, each `{ kind, span, detail?, operands?, assertsError? }`. The kinds
are the same for every language and each is reported only where the language has it; only a
function with a body has events, and a plugin that reports none leaves the field out. Closures
count for the function that contains them; functions declared inside a body have summaries of
their own.

| kind | maps |
| --- | --- |
| `error-compare` | Go: `==` or `!=` between an operand of type `error` and one that is not `nil`, or a `switch` on an error with such a case. `detail` is the text of the compared or switched error. `operands` are the qualified names of the operands in source order (for a switch its tag, then its cases other than `nil`), `''` for one that names no package-level variable; left out when every one is `''` |
| `error-assert` | Go: a type assertion or a type switch on an `error` value. `detail` is the text of the asserted type, or of the switched operand. `assertsError` says whether the one asserted type implements `error`; left out where no one type is asserted |
| `error-format` | Go: a call of `fmt.Errorf` with a constant format, without argument indexes, that formats at least one argument implementing `error`; `detail` is the verbs of those arguments, in order, joined by a space (`%w`, `%v %w`) |

`flow` lists control-flow constructs in source order, each with the number of
enclosing nesting constructs (nested functions included) around it (`nesting`,
left out at 0). Providers map syntax onto these kinds:

| kind | maps |
| --- | --- |
| `if`, `else-if`, `else` | conditional, chained conditional, final branch; an `else if` is `else-if` at the nesting of its `if` |
| `switch` | `switch`, type switch, `match`, `select`: one event; `arms` counts arms other than the default; `returning` when every arm, default included, is a single return |
| `loop` | every loop form |
| `catch` | one per exception handler |
| `jump` | `goto`, labeled `break` and `continue` |
| `logic` | one event per run of like `&&`/`\|\|` operators; `operators` counts them |
| `recursion` | a call of the enclosing function, resolved semantically |
| `assert` | an assert statement (Python); it adds nothing to cyclomatic or cognitive complexity |

An `if` or `else-if` also states:

- `then`, when it has no `else` and its body is one statement that is a `return`,
  `break`, `continue`, `goto`, `throw` (what raises in the language: `throw`,
  `raise`, the `panic` of Go and Rust) or `call`. With a `call` or a `throw`,
  `to` is what is called, or thrown or constructed, spelled as the `to` of a
  reference; left out when it is no name (a Go or Rust panic, a call of a
  function value).
- `condition: "value"` when an operand of the `and` and `or` of its condition is a
  value tested as it stands, not a comparison or a negation (a pattern of `if let`
  or `let else` included). Without it the host reads the condition as a
  comparison, so a provider states `value` wherever it holds, also on a
  conditional expression.

A language without statements (CEL) states `condition` only.

Nested functions and closures emit nothing but raise the nesting of what they
contain. Cyclomatic complexity is `1 + if + else-if + loop + catch + switch
arms + logic operators`; cognitive complexity follows Campbell, SonarSource 2018.

### Comments

`comments` holds the span of every comment of the file as the lexer of the language gives
it, in source order: a line comment without its line end, a block comment with its markers,
none joined and none inside another. A doc comment is a comment; a docstring is a string.
A provider of a region leaves out the comments on lines the region hides. The field may be
omitted by a plugin that does not report comments; hosts then see none.

The host reads the text from the spans and settles the rest by one rule for every language,
with the `comments` of the manifest. Comments and declarations are connected by a gap of
blanks (Unicode white space) with at most one line end, and a comment stands alone when
only blanks and other such comments precede it on its line.

1. Lines that stand alone, connected and of one kind, are one comment. The kinds are inner
   (`//!`, `/*!`), block, outer (`///`, not `////`), suppression directive and line; a
   block and a directive never join. The text is the source from its start to its end,
   `\r\n` as `\n`.
2. A declaration is led by the connected comments above its own extent (without one, above
   its line) that stand alone and are not inner, and trailed by those after it on its last
   line with only blanks between. Its extent covers both.
3. Of the comments that stand alone and lead a declaration, or stand between its first
   token and the start of its `span`, the last is attached to it, and when that is a
   directive, the last that is not one too. The first declaration that asks keeps a comment, and `<module>`
   has none.

### Tests

A test is a symbol of kind `test`; nothing else states it. The cases of a test, their depth and
their style are derived by the host from the calls the test holds (`function.calls`, the
attributes `testing/cases` and `testing/case-depth`). A provider holds the calls of a test
body, closures included, by the test symbol.

## Discovery

A plugin directory holds `lighthouse-plugin.toml` (or `.yaml` or `.json`: any
format reads the same document) and the executable. The manifest is a `Plugin`
resource, described by `schema/plugin.schema.json`:

```toml
apiVersion = "lighthouse/v1alpha1"
kind = "Plugin"

[metadata]
name = "lang-go"            # must equal the id the process reports

[spec]
version = "0.2.0"

[spec.runtime]
command = "./lang-go"       # relative path: next to the manifest; bare name: PATH
args = []

[spec.provides]             # optional
languages = ["go"]                 # checked against what the process reports
```

`spec.ignores` (optional) is what the plugin's toolchain leaves out of a project: the same key,
syntax and meaning as the project's `ignores` (a list of `.gitignore` lines, rooted at the project),
merged the same way and before the project's own. It applies when the plugin is listed, to every
file. The same key in a language's declaration (`ignores` of the `LanguageManifest` that
`initialize` returns, next to its `globs`) applies to the files that language claims only: the host
does not send them to that provider, and other languages still see them. `spec.versionFiles`
(optional) names the files, relative to the project root, that a version manager of the plugin's
ecosystem reads to choose a toolchain (`.go-version` of goenv, `rust-toolchain.toml` of rustup). It
has the key and meaning of the project's `versionFiles`, which is merged with it: `rule test`
copies those that exist at the project root into each example's directory, so that a manager's shim
finds the toolchain there as it does in the project. `spec.env` (optional, a table of static values)
is given, while the plugin is listed, to every program Lighthouse runs and to every plugin process,
over what the process inherits from the user (`GOENV_DISABLE_GOCACHE` of goenv). A program's own
`env` overrides it; `LIGHTHOUSE_*` and inherited names (`PATH`, `HOME`, ...)
are refused, as is one name with two values. `[spec.generated]` (optional) has the shape of the
project's `[generated]`: `files` patterns and `markers` (regular expressions searched in the head
comments of any file), for the generated code of the plugin's ecosystem.

`provides` lists the `languages` and `models` the plugin offers, so tools can see them without
starting it; both are checked against what the process reports.

Only plugins listed in `lighthouse.toml` are started. Manifests that do not parse are ignored (with
a notice) unless the directory is named after a listed id. A bare id is looked up in
`./.lighthouse/plugins/*/`, `$XDG_DATA_HOME/lighthouse/plugins/*/` (default
`~/.local/share/lighthouse/plugins/*/`) and `<executable dir>/plugins/*/`; an entry `{ id =
"lang-go", path = "plugins/lang-go", timeout = "120s" }` names the directory itself (relative to the
config) and is how a development checkout is used. A plugin the project names by a `path`, and one
in `./.lighthouse/plugins`, is code the repository brings and starts with the project
([architecture](architecture.md#sandbox)); so is one in the user's plugin directory or next to the
executable. The same id in more than one place, an in-process plugin included, is an
error: there is no shadowing.

## What runs

Running `lighthouse check` executes the plugins that the project's `lighthouse.toml` names, with the
user's privileges, exactly as running a project's build scripts does: check only projects whose configuration you have read. Plugins found by search are started only
when listed; an unlisted manifest is never executed.

## Conformance

Every provider passes the golden suite in `crates/lighthouse-rpc/tests/conformance/<language>`: each
case is a project, option variants (`options[.variant].json`) and the exact
`lighthouse/index` result expected for them (`expected[.variant].json`), covering symbols,
references, visibility, ownership, spans, flow, tests, capabilities and a
deterministic order. `cargo test -p lighthouse-rpc` runs the suite against the
built plugin and holds every result a plugin sends, here and in the exchanges below, to the schema
with no field the schema does not name; a host ignores such a field.

The cases `calls`, `comments`, `errors`, `extents`, `flow`, `generated`, `signatures`, `tests`
and `visibility` exist under the same name in every language, and `events` in every provider that
reports body events (Go); each language adds its own beside them. A shared case a language cannot
run is listed with its reason in `NOT_APPLICABLE` of `crates/lighthouse-rpc/tests/it/conformance.rs`.

The exchanges of the protocol itself are recorded in `protocol/conformance/*.json`: each file
has `applies` (`language`, `model`) and an ordered list of `exchanges`, each a message to send
and the reply it must get (`expect`, `null` for a notification), where `"$any"` stands for any
value and `"$string"` for any string. The transcripts cover the lifecycle, a request before
`initialize` (`ServerNotInitialized`), an unknown method, another protocol version and invalid
params. Every plugin of the kind a transcript applies to replays it
(`crates/lighthouse-rpc/tests/it/transcript.rs`), and the Go sdk replays the same files
(`plugins/lang-go/sdk/conformance_test.go`), so the two servers cannot drift.

## `lang-go`

`parameter` of an argument is read from the signature `go/types` records for the call, the
standard library and dependencies included. A method expression's receiver (`T.M(value, x)`), a
builtin and `f(g())` with a `g` of several results state none.

Reports `extent`. A file is placed by its own offsets, whatever a `//line` directive says,
except one that cgo wrote, whose directives lead back to the file of the project. A reference stands
at the identifier of every use `go/types` resolves, selector identifiers included, and an
import at its import spec; an assigned identifier or selector is a `write`, a type name a
`type`, a called function a `call`, any other use a `read`. An import is `external`
when its package is outside the module.

Lists packages with `golang.org/x/tools/go/packages` (tests included) and
type-checks with `go/types`: those of the project from source, the others from export data, so
that a request compiles no package of the project.

- Units: a package directory (all its variants, tests included). The `api` of a unit is
its text without function and method bodies and the `api` of every project directory it imports,
directly or not, so a body edit leaves every other unit's results alone (early cutoff, as in rustc's
incremental compilation and Go's build action IDs, which hash the export data of dependencies rather
than their sources), and the unit lists every one of them as imported, so an edit of an `api` is
settled in one round. So is each directory of a module's package that is imported and holds none,
so that the unit is asked again when the package appears. Its `reads` are its directory, its Go files
that are not listed (`testdata`, `vendor`, ignored), the directories its `//go:embed` patterns look in,
the same of every imported directory that is no unit (a vendored one among them), reached through no other unit, and what lies outside the
project that a module builds with (`replace` targets, workspace members, `vendor/modules.txt`), and,
for an import of a required module that is not in the module cache, the place it arrives at. Only the directories asked for are loaded. A type that satisfies an interface
of a package its unit does not import is settled by the host from the method sets the unit states
(see "Method sets"). `go.mod`, `go.sum`, `go.work`, `go.work.sum` and the `go env` values that
decide a build are the settings of every unit.
- Context: `[languages.go]` accepts `tags` (build tags), `env` (for example
  `GOOS`, `GOARCH`, `GOTOOLCHAIN`), `go` and `small_interfaces`.
  - `go` is the go binary: an absolute path or a name looked up on `PATH`. The
    default is the `go` found on `PATH`, which is the project's own toolchain
    when a version manager shim such as goenv is installed. go/packages only
    finds `go` on the plugin's own `PATH`, so an explicit `go` is put first on
    it for the duration of a load.
  - `GOTOOLCHAIN` defaults to `local` so analysis never downloads a toolchain.
  - `small_interfaces` also states `implements` for one-method
    interfaces, which are skipped by default because nearly every type
    satisfies them by accident.
  - Files excluded by the build context are reported once as an intentional
    notice, not as incomplete: one analysis has one build context.
- Only targets inside the project become `read`, `write` and `type` references and
`implements`. A `call` is stated for every function or method with a name: one declared
outside the project is `external` and `semantic`, named `<package path>::<name>` or
`<package path>::<type>::<name>` for the type it is called on (`testing::T::Run`, the type of the
receiver, not the unexported type that declares the method; a method promoted into a type of the
project keeps the type that declares it), and a builtin by its name (`panic`, `len`). A conversion
and a call of a function value name no function and are left out.
- Packages are loaded per `go.mod`; Go files with no `go.mod` form one synthetic
  module. The go tool's own skips are `ignores`: `testdata` and `vendor` in the plugin manifest
  (for every language), names starting with `.` or `_` in the Go language declaration (for Go
  files only), so the host never sends those files.
- `package main` makes every symbol `private`; exported symbols under an
  `internal` directory are `internal`.
- Load, parse and type errors become `incomplete` entries per file, with
  `line:col: message`. An entry says that the source could not be analyzed: what only the
  compiler refuses is not one.

## `lang-yaml`, `lang-toml` and `lang-markdown`

Host-file providers: they advertise `source-ast` and `overlays` (globs
`**/*.yaml`, `**/*.yml` and `**/*.toml`, and `**/*.md` and `**/*.markdown` for Markdown, priority 20) and return no code model,
only a fragment for every requested file (so file rules such as
`core/max-lines` see it) with the comments the parser retains (TOML: `toml_edit`
keeps them; YAML: the parser drops them, so none) and, for each file whose
`sourceAst` is true, its `Source`. The core selects the regions other providers analyze (the CEL
expressions of a rule, for `lang-cel`) from the tree, so the provider only
parses and maps; the answers to `initialize` and `index` are the same for all
(`HostProvider::new(parser)` served by `lighthouse_protocol::language::serve`). Of a region (see "Regions of host files") the provider reads
the text as a document of its language: one that is not is a notice, and one it cannot
expose is an `incomplete` entry; its fragment says nothing else.

- The tree is JSON: a YAML stream is `{"kind": "Stream", "documents": [...]}` and
  a TOML document is its root table. Each mapping entry has the `range` of the
  node; a string also has a `textMap` from its decoded bytes to the host bytes
  (escapes, line folding and block scalars give several segments). A YAML alias to a
  string has only a `textPointer` to its anchor's node.
- YAML plain scalars resolve as the core schema of YAML 1.2; TOML datetimes and
  the floats JSON cannot hold are string nodes of their source text.
- A document that does not parse, or a string that cannot be mapped to exact
  host bytes, is an `incomplete` entry for the file, never a tree with a wrong
  map.
- A Markdown document is `{"kind": "document", "children": [...]}` of comrak's
  CommonMark and GFM nodes, each with a `kind`. A `code_block` carries the fence
  `info` as written, the `lang` (its first word), the `attributes` (the rest, split on
  spaces and commas as rustdoc and mdBook read them). Which language the `lang` names is the
  core's to say (`languageFrom`, the aliases of the manifests). Its `textPointer` names the body, whose `textMap` runs through the
  indentation of a list item or a block quote and the line endings of the file. The
  descendant segment `..` of the selector grammar reaches a block at any depth. Markdown
  has no subjects of its own yet: it is a language of files only.

### Regions, examples and what the file knows of them

The engine tells each host file which languages its regions are in and whether an
injection marks them as example code (the reserved `context.example: true`): the
files it returns carry the typed field `regions` (`[{language, example}]`), the modules a
region provider returns say their `language` and whether they are examples, and the
file's `analysis_language` is the one language of its code that is not example code. An
reference from example code to project code has no caller, so an
example never keeps a symbol alive, owns a test or breaks a layer. A rule's
`languages` and `scope.examples` decide which regions it sees.

## `lang-rust`

`parameter` of an argument is stated for calls of the project's functions and methods: a method
call passes no receiver, `Type::method(value, x)` binds `self`. It is absent for a parameter
written as a pattern that names no single binding, for functions declared inside a body, for
everything outside the project and for macros.

Reports `calls`, `extent` (from the first outer attribute or doc comment to the last token), `overlays`
and `source-ast`. Its references are syntactic or heuristic,
so a host does not rename through them; an import stands at its `use` item.

Reads sources with `syn` and `proc-macro2`; it resolves names itself and never
runs cargo, a build script or the compiler, so analysis needs no network, no lock
file and no toolchain. It does not advertise `semantic-references`: every reference has
`resolution: "syntactic"`, and rules that require `semantic-references` are skipped for
Rust with a notice.

- Context: `[languages.rust]` accepts `unpublished` (`"auto"`, the default,
  `"public"` or `"internal"`); unknown keys are an `incomplete` entry.
  `unpublished` decides what the `pub` items of a library with `publish = false`
  are: with `auto` they stay `public` when another package of the project
  depends on the library (a contract between packages) and are `internal`
  otherwise.
- Packages and targets come from `Cargo.toml` (read with a TOML parser): the
  nearest manifest with a `[package]` above a file governs it. Targets are the
  library (`src/lib.rs` or `[lib] path`), binaries (`src/main.rs`, `src/bin/*`,
  `[[bin]]`), integration tests (`tests/*.rs`, `tests/*/main.rs`), examples,
  benches and the build script. Files no manifest governs form one synthetic
  package named `workspace` with the standard layout under the project root.
  Dependencies on other packages of the project, including renamed ones
  (`package = "..."`) and workspace members, resolve through the extern prelude;
  `publish = false` (also inherited from `[workspace.package]`) marks a package
  without outside consumers.
- Units: a crate (the nearest `Cargo.toml`). Parsing, the module tree and name resolution run
  for the whole project on every request; the unit's fragments are those of its files. Its
  `api` is a digest of the files' items without the bodies of their functions, and it
  imports every unit: a body edit analyzes one crate, any other edit analyzes all of them
  again. `Cargo.toml`, `Cargo.lock` and the toolchain files are the settings of every unit.
- Modules follow `mod` declarations: `name.rs`, `name/mod.rs`, `#[path]`, nested
  inline modules, with the directory rules of mod-rs and non-mod-rs files. Every
  `cfg` branch is followed. A `mod` with no file, or a file that does not parse,
  is an `incomplete` entry (with `line:col` for syntax errors); the file still has
  a fragment. A file that no crate target reaches is a notice, or an
  `incomplete` entry when another file of the project failed to parse, because
  the tree may then be cut short. A file shared by several targets (`mod common;`
  in each file of `tests/`) is analyzed once, as part of the first target, and
  named by a notice; the other targets resolve the module to it.
- Module paths use `/`, as the id format forbids `::` in a module: the library is
  the package name (`lighthouse_model`), its modules `lighthouse_model/ucm`;
  other targets are `pkg[bin:name]`, `pkg[test:name]`, `pkg[example:name]`,
  `pkg[bench:name]` and `pkg[build:build-script]`. A `[test:...]` module has
  `testOf` set to the library. A `#[cfg(test)] mod` is a module of its own
  (a `tests` module inside its parent) with `testOf` set to the module around
  it, so its symbols count as test code for rules even though its file is not a
  test file; files under `tests/` and `tests.rs` are test files by convention.
  A function is a test when an attribute's whole path is one of `test`,
  `tokio::test`, `async_std::test`, `actix_rt::test`, `actix_web::test`,
  `sqlx::test`, `rstest`, `rstest::rstest`, `test_case`, `test_case::test_case`
  or the wasm-bindgen test attribute; `other::test` is not.
- Symbols: functions, `#[test]`/`#[tokio::test]`/`rstest`/`test_case` functions
  (`test`), structs, enums, unions and type aliases (`type`), traits
  (`interface`), named fields and enum variants (`field`), constants and
  `static`s (`const`, `var`). Everything declared in an `impl` or trait is a
  `method`, associated functions included, owned by the impl's type (or the
  trait). A trait impl method's id carries the trait with its arguments
  (`m::Meters::From<f64>::from`) so impls never collide; an impl for a type
  outside the project or a blanket impl has no `owner` and names the written
  type in the id. Functions declared inside a body are `function` symbols owned
  by the enclosing function. `macro_rules!` definitions are not symbols.
- Visibility: `pub` is `public` when every module up to the crate root is `pub`
  or the item is re-exported by a `pub use` of a reachable module, else
  `internal`; `pub(crate)`, `pub(super)`, `pub(in ..)` are `internal`; no
  keyword is `private`. Binary, test, example and bench crates are all `private`,
  like Go's `main`; the `pub` items of a library with `publish = false` are
  `internal` (like Go's `internal` packages) unless a sibling package depends on
  it, see `unpublished` above. Members are capped by their owner;
  enum variants and trait methods have their owner's visibility; a trait impl
  method has the visibility of the trait (and type).
- A trait impl method without docs shows the docs of the trait's method, as
  rustdoc does. Doc comments are `///` and `#[doc = ".."]` text.
- References: `call`, `read`, `write` and `type` from function bodies to project symbols
  resolved through `use` trees (globs, renames, `self`, `super`, `crate`, local
  `use`), the `mod` tree and impl blocks: `foo()`, `module::f()`, `Type::assoc()`,
  `Self::f()`, `Trait::m(x)`, and `x.m()` when the receiver type is written in the
  code: `self`, typed parameters and `let`s (behind references, `Box`/`Arc`/`Rc`,
  `dyn Trait`, `impl Trait` and generic bounds), struct literals, calls of
  functions with a declared return type, and fields of known types. A method call
  on any other receiver emits no `call`; it emits `heuristic` `read`
  references to the non-`pub` inherent methods of that name in the same crate, unless
  more than three share the name, so a rule that counts callers fails safe. Every other
  call is stated as written, a `call` held by the function: a method on a receiver whose type
  the project does not know is `unresolved` with the method name alone (`unwrap`), a macro is
  `unresolved` with its name and `!` (`panic!`, `std::panic!` when written so), and a path
  that no declaration of the project answers is `unresolved` as written when it starts at the project
  (`a::missing`, a function a macro generates), its first segment replaced by what a `use` binds it
  to; one that the resolver says leads into the standard library or a crate outside the project
  (`std::mem::swap`, `tokio::time::sleep`) is `syntactic` and `external`, and so is one that
  starts at a name no module of the project binds, the prelude types included (`Option::unwrap`,
  `String::new`, `Vec::new`); the name of a module, a type or a workspace crate of the project never is. An associated function of a project type that nothing indexed answers (a
  derived one) is `unresolved`, named by its owner; `<T as Trait>::f()` is `unresolved` with `f`.
  A last segment that starts with a capital is the constructor of a type or a variant and no call
  (RFC 430: types and variants are UpperCamelCase, functions snake_case). The span is the
  identifier, without the `!`. A type's `implements` lists the project traits it implements (not
  stated for an empty impl in a file other than the type's). An `import` runs
  between modules, and to the crate name, `external`, for dependencies outside the project.
- Flow follows the model's mapping: `if`/`else if`/`else`, `if let`, `let ... else`
  (an `if`), `match` as one `switch` whose `arms` exclude a wildcard or binding
  arm and which is `returning` when every arm is a single value or `return` and
  the match is in return position (or all arms `return`), `loop`/`while`/`for`,
  labeled `break`/`continue` as `jump`, runs of `&&`/`||` as `logic`, a call of the
  enclosing function as `recursion`; `?` emits nothing; closures and `async`
  blocks raise nesting. Every `match` arm counts as a statement, like a Go case.
- Tests: functions with a test attribute are `test` symbols.
- Macros are never expanded. The arguments of macro invocations are read as
  expressions when they parse as such (`assert_eq!`, `println!`, `vec!`,
  `matches!` and user macros taking expressions), so the calls inside are seen;
  anything else, `macro_rules!` bodies and code from `include!` are invisible.
  One notice per run counts the files that define `macro_rules!` and the
  invocations that were not read (item position, or arguments that are not
  expressions) with an example; `include!` has a notice of its own. Attribute macros and derives leave the item as
  written.
- [The syntax tree](#the-syntax-tree-of-a-code-host) is what `syn::visit` walks, `kind` being the
  name of the `syn` type (`ExprCall`, `ItemFn`, `LitStr`); an enum such as `Expr` or `Item` is no
  node. A `Macro` node holds its path and, when the tokens are expressions, their `arguments`; its
  strings, and those of an attribute's tokens, are `LitStr`, `LitByteStr` or `LitCStr` nodes even
  where nothing parses, and nothing else of those tokens is in the tree. A doc comment is an
  `Attribute` with a `LitStr`, as `syn` reads it; a raw one ends its lines with `\n`, as `rustc`
  reads it.

## `lang-typescript`

`parameter` of an argument is read from the signature the checker resolves for the call
(`getResolvedSignature`), external declarations included. A spread argument and the ones after it
state none unless a rest parameter takes them all.

Reports `semantic-references`, `extent` (from the first decorator or modifier to the last
token), `overlays` and `source-ast`. Language
`typescript`, aliases `typescript`, `ts`, `tsx`, `typescriptreact`, `javascript`, `js`
and `node` (Linguist's names). It is a Node (24 or newer) process that loads
TypeScript 6.0.3 from its own `node_modules`, never the one of the project it reads,
and executes nothing of the project. Its units are files; the
`api` of a unit is its declarations without the bodies of functions that state a return type,
and the `api` of the project files it imports, so that a body edit analyzes one file. A unit also
lists the files that would satisfy a relative import that resolves to none, and a test file the
subject it is named after or the files that would be it. `tsconfig.json`,
`jsconfig.json` and `package.json` are the settings of every unit.

- Context: no keys; any key is an `incomplete` entry.
- [The syntax tree](#the-syntax-tree-of-a-code-host) is what `ts.forEachChild` walks, `kind` being
  the first name of the node's `SyntaxKind` (`CallExpression`, `StringLiteral`,
  `NoSubstitutionTemplateLiteral`, `JsxText`); punctuation is no node. A tagged template is a call
  of its tag, the template its argument, with no `text` when it has no cooked value. JSX text and
  attribute strings have no escapes: their value is what is written, and one with a character
  reference (`&amp;`) has no `text`.
- Programs: one per owning `tsconfig.json` or `jsconfig.json` (the nearest above a
  file, or the one a project reference points to); `paths`, `baseUrl` and project
  references resolve as `tsc` does. A file in no project goes in a default program
  (JavaScript allowed and not checked, `ESNext`, bundler resolution, strict).
  `allowJs` is always on, so requested JavaScript files are analyzed whatever the
  project says. `.d.ts` files are sent by the host and answered with empty fragments;
  `node_modules` is in the `ignores` of the manifest.
- Modules: one per file, its path without extension (`src/util`). A test file
  (`.test.`, `.spec.`, `__tests__/`) has `testOf` set to the module it tests by
  name, else its directory.
- Symbols: functions (a `const` bound to a function or arrow is a `function`;
  an arrow in a class property is a `method`), classes and type aliases (`type`),
  interfaces and `enum`/namespace declarations (`interface`, `type`), methods,
  properties (`field`), enum members (`variant`), constants and variables (`const`,
  `var`), and tests. Overloads and merged declarations (interface + interface,
  class + namespace, function + namespace) are one symbol whose primary node is the
  implementation. CommonJS `module.exports`, `exports.x` and `X.prototype.m`
  assignments declare symbols, and JavaScript `this.x =` in a constructor declares fields.
- Visibility: an exported declaration is `public`, or `internal` when the nearest
  `package.json` has `"private": true`; a declaration that is not exported is
  `private`, as is everything in a test file; `protected` is `internal`, `private` and
  `#x` are `private`; the members of a namespace need `export`.
- References: `call`, `read`, `write`, `type` and `import` come from the checker
  and are `semantic`, including `new` to the constructor, tagged templates,
  decorators and JSX elements. `implements` of a symbol is its explicit `extends`/`implements`
  clauses only, and each name in a clause is also a `type` reference. An import runs from the module to the module (a project `.d.ts`
  target by path without extension) or to the package specifier of an external
  module. A call that no declaration of the project answers is stated with the name a rule
  matches: written through an import (`import`, `import = require`, `require`) it is the module as the
  import of it is named (a project module by its path, a package as written) and the names after it
  (`vitest::it::each`, `node:path::join`), the name the module exports (aliases undone; `default` only
  for a real `export default`, and none for a namespace import, a synthesized default or `export =`),
  `syntactic` and `external` for a package, `unresolved` for a relative import that resolves nowhere. A
  global is named as written: `external` and `semantic` when a declaration outside the project gives it
  (`console::log`, a test global of `@types`), `unresolved` when none does (`process::exit` without
  `@types/node`); a method of a value is `unresolved` with its own name; only a call of a value the code
  declares in a file of the project is left out. A `syntactic` reference to a bare name is emitted only for an unresolved
  relative import, a call on an `any` receiver, or a name a fence defines in the
  prose, and only when a file of the project declares that name.
- Flow follows the model's mapping: `if`/`else if`/`else`, `?:` (an `if`),
  `for`/`for-in`/`for-of`/`while`/`do`, `switch` (`arms` excluding `default`;
  `returning` when every arm returns), `try` (one `catch` per handler), labeled
  `break`/`continue` as `jump`, runs of `&&`/`||`/`??` as `logic`, a call of the
  enclosing function as `recursion`; closures raise nesting. No `events`.
- Tests: top-level `describe`/`it`/`test`/`suite`/`context`/`specify` calls
  (with `.each`, `.skip`, `.only`) in test files or in files that import a known
  runner; the symbol name is the title; the calls inside a test, nested `describe` and `it`
  among them, are held by it. `conventions.testNaming` is declared with no prefix.
- Syntax errors are an `incomplete` entry per file (`line:col: message (and N more)`)
  and the file still has a fragment; type errors are not gaps.
- Fences: a TypeScript or JavaScript region is a module of its own under
  `<dir>/.lighthouse-snippets/<file>.<n>/snippet.<ext>` (extension from the first
  word of `context.info`, default `.ts`) that uses the package around the file from
  outside: a bare import of the nearest `package.json` name resolves to the package
  entry. A fence that is not a module is analyzed with an added `export {};`
  tail. A fence with invalid syntax is a notice; fences that do not type-check are
  counted in one notice and keep the references that resolve. Neither is a gap.

## `lang-python`

`parameter` of an argument is stated for calls of the project's own functions, methods and
constructors: the receiver a call gives (`box.put(x)`) takes no argument, one passed as an
argument (`Box.put(box, x)`) binds `self`. It is absent for everything declared outside the
project (the standard library, `unittest`'s `self.assertEqual` included), for a name with several
definitions (overloads, conditional definitions), under a decorator that may change the
signature (any but `staticmethod`, `classmethod`, `abstractmethod`, `override`, `final`, `cache`
and `lru_cache`), for a `*` splat that no `*args` takes and the positionals after it, and for
`**` splats.

Reports `semantic-references`, `extent` (from the first decorator to the last token, or to
the docstring of an attribute), `overlays` and `source-ast`. Language `python`, aliases `python`, `py`, `py3`, `python3` and `rusthon`
(GitHub Linguist's names). It is a Python process (3.11 or newer, standard library only, always `python3 -I`) that reads
sources with the `ast` and `symtable` of the interpreter that runs it and never imports or executes the project. Its units are files; the `api` of a unit is its tree without the bodies of the functions of its
module (a class keeps its methods), and it imports every unit, so a body edit of a function analyzes one file. `pyproject.toml`
is the setting of every unit. `semantic-references` is partial: only names that scopes, imports and annotations
settle are `semantic`.

- [The syntax tree](#the-syntax-tree-of-a-code-host) is what `ast.iter_child_nodes` walks, `kind`
  being the name of the `ast` class (`Call`, `Constant`, `keyword`), in source order; operators and
  `Load` and `Store` are no nodes. A keyword argument is a `keyword` node with a `name` among the
  `arguments`. Strings written next to each other are one `Constant`; an f-string or t-string has
  no `text`, and neither have its constant parts.
- Context: no keys; any key is an `incomplete` entry. The interpreter is the `python3` on `PATH`; an older one refuses to
  start with a message on stderr.
- Import roots: the project root, `src` when the layout says so and the package directories `pyproject.toml` declares
  statically (`[tool.setuptools]`, `[tool.hatch]`), and the directory above the topmost package of the importing file.
  Regular packages and modules win over PEP 420 namespace packages. A relative import resolves against the package.
- Modules: one per file, its path without extension; a package's `__init__.py` is its directory. A test file
  (`test_*.py`, `*_test.py`, `conftest.py`, under `tests/` or `test/`) has `testOf` set to the module it names by
  stripping the marker. In a `tests/` or `test/` directory the name mirrors the layout beside it: `a/tests/test_b.py`
  names `a/b`, else the one module `b` anywhere below `a` (`tests/sub/test_b.py` names `sub/b`); a name that points at
  none or at several is the directory above `tests`.
- Symbols: functions (`def`, and a module-level name bound to a `lambda`), classes (`type`, or `interface` for a
  `Protocol`), methods, class attributes, dataclass and `NamedTuple` fields and the fields a method sets with `self.name = ...` (`field`; the first write declares it, every write is a `references` edge),
  `Enum` members (`variant`), module-level assignments (`const` for an upper-case name or `Final`, else `var`), and
  tests. Overloads, property accessors and conditional definitions are one symbol. Functions nested in functions are not
  symbols; their uses belong to the function that contains them. Statements that run when a module loads are one bodyless
  `<module>` function.
- Visibility: no leading `_` is `public` (dunder names too), a leading `_` is `private`; a module with a static
  `__all__` makes exactly the names it lists public; a name imported in a package `__init__.py` and listed in its
  `__all__` is public. A public member of a `private` class is `internal`, as is a public name of a module whose path
  has an underscore component; everything in a test file is `private`, and so is everything in a fence unless the
  fence has its own `__all__`.
- References: `call`, `read`, `write`, `type` and `import`, and the `implements` of a class. A name resolves through `symtable`'s scopes (locals, closures
  and `nonlocal`, `global`, comprehensions), imports (absolute, relative, aliased, `*` with `__all__`), modules,
  classes and their project bases, `self`/`cls`, annotated parameters and locals assigned once from a class call or an
  annotation; `Foo()` calls `__init__` when a project class has one, else references `Foo`; `super().m()` resolves to
  the base. `implements` runs from a class to a project `Protocol` or abstract class among its bases. A use on a receiver of
  unknown type, and `getattr(x, "name")`, is a `heuristic` reference to each project member that bears the name when at most
  eight do, a `read` also where the source calls it. Imports of anything outside the project, the standard library included, are `external`, named by their
  dotted path. A call that no declaration of the project answers is named like a TypeScript one: through an import
  `<package>::<name>` and the names after it, aliases undone and one spelling for one call:
  the package is the first segment of the dotted module, and the rest of the module, the imported
  name and the attributes follow (`pytest::mark::parametrize`; `import os`, `import os.path`,
  `from os import path` and `from os.path import join` all give `os::path::join`), since where
  a module ends is not asked of installed code; `syntactic` and `external`; a builtin is `syntactic` and
  `external` as written (`print`); another global is `unresolved` as written; a method of a value is
  `unresolved` with its own name (`go`), also on a project module that does not declare it
  (`pkg.missing()`); a call of a local value is left out. A guess by name stands for the call of its
  place: such a place has no `unresolved` call beside its guesses.
- Flow follows the model's mapping: `if`/`elif`/`else`, conditional expressions (an `if`), `for`/`while` (`loop`),
  `match` (`switch`, `arms` excluding the wildcard or capture arm), `except` (`catch`), runs of `and`/`or`, a call of the
  enclosing function (`recursion`); nested functions and lambdas raise nesting; comprehensions emit nothing. No `jump`
  and no `events`.
- Tests: pytest `test_*` functions of test files and `test_*` methods of `Test*` classes without `__init__`;
  `unittest.TestCase` methods starting with `test`. The symbol is kind `test`.
  `conventions.testNaming` is `test_` in snake case.
- Types: `signature` and `typeRef` come from annotations (`Any` where there is none); `returns` counts a returned or
  yielded value of an unannotated function. `implementation` marks a method that overrides one of a project base class,
  protocol or abstract class, or carries `@override`; `constructs` marks `__init__` and defs that return their own class.
- Syntax errors are an `incomplete` entry per file (`line:col: message`) and the file keeps an empty fragment.
  `.pyi` files are answered with empty fragments.
- Fences: a Python region is a module of its own under `<dir>/.lighthouse-snippets/<file>.<n>/snippet.py` that uses the
  project from outside. A fence with invalid syntax is a notice; names the prose defines are `heuristic` references to the
  project declarations that bear them, counted in one notice. Neither is a gap.

## `model-http`

Models behind the standard HTTP protocols, as a provider in `lighthouse.toml`
(`protocol = "openai"` or a list such as `["openai", "typesafe"]`, `url`, `headers`, `body`; see
[rule-pipeline.md](rule-pipeline.md#models)). Each operation uses the protocol that covers it:
classification uses `typesafe` when listed, else `openai`. There is no chat method: Chat Completions
are only the logprobs adapter behind classification.

For `typesafe`, the System One body is forwarded as it is to `POST {url}/v1/systemone` with the provider's `headers` (`Authorization: Bearer <key>` at the service of the protocol) (<https://docs.typesafe.ai/api>), and its answer is read as it comes.

For `openai`, each question is rendered as a prompt that asks for one word, `true` or `false`, and
sent to `{url}/chat/completions` with the provider's `headers`, `temperature` 0,
`logprobs`, `top_logprobs` 20 and `max_tokens` 1. P(fail) is read from the probabilities of the
two words at the answer token. A response without logprobs is an error ("the model returned no
logprobs; it cannot serve classification"), never read as a verbalized number. The API shapes are
those of OpenAI's Chat Completions as documented by OpenRouter
(<https://openrouter.ai/docs/quickstart>).
