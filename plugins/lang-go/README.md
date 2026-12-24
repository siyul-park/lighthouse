# lang-go

The Go language provider: lists packages with `go/packages`, type-checks them with `go/types`, and speaks the plugin protocol on stdin and stdout.

## Role

**Layer.** Out-of-process plugin (a Go module, outside the cargo workspace); imports no host crate. It implements `sdk.Provider` and is served by `sdk.Serve`. Built by `make plugins` into `target/plugins/lang-go`.

**Pack.** The plugin also provides the rule pack `go` (`rules/go/`, named by `spec.catalog` in the manifest). The host reads it without starting the process, so listing `lang-go` in `plugins` makes `go/recommended` available to `extends`; `make plugins` copies `rules/` next to the binary.

## Modules

- `cmd/lang-go`: the entry, `sdk.Serve(os.Stdin, os.Stdout, provider.New(...))`.
- `sdk/`: the part no language shapes: frames (`frame.go`), the serve loop and `Provider` (`server.go`), result encoding (`result.go`), protocol constants (`protocol.go`) and the wire types (`wire.go`, generated).
- `provider/provider.go`: the `Provider` (manifest, `Index`); `index.go`, `index_unit.go`: one request and one unit to a `Fragment`.
- `project_*.go`: the loader, the resolver and the options; `cache_*.go`: the fragment cache.
- Roles, named after the `Fragment` field they fill: `symbols*.go`, `references*.go`, `functions_*.go` (events, forwarding), `flow.go`, `tests*.go`, `comments.go`, `regions*.go`; and `extent.go`, `generated.go`.

## Attributes and capabilities

| Attribute | Source |
| --- | --- |
| `modules` | one per package, with `testOf` for external test packages |
| `symbols` | functions, methods, types, struct fields, interface methods, constants, variables, tests (`Test*`, `Benchmark*`, `Fuzz*` and `Example*` functions, of kind `test`; `t.Run` is a call reference); `extent`, `doc`, `optional`, `typeRef` of fields and of types that are no struct or interface; `body`; `provides` of a type, `requires` and `implementable` of an interface (method sets the host settles) |
| `references` | `call`, `read`, `write`, `type`, `import` from `go/types`, each at its identifier; `external` for an import outside the module and for a call of what the module does not declare (`testing::T::Run`, builtin `panic`); `syntactic` for names the prose of a fence defines |
| `functions` | flow, nesting, statements, tokens, signature, `events` (error comparisons and assertions, what `fmt.Errorf` does with an error), `forwardsTo`, `implementation`, `pending`, `constructs` |
| `comments` | the span of every comment (the host reads the `Code generated ... DO NOT EDIT.` header) |

Capabilities: `semantic-references`, `calls`, `extent`, `overlays`, `source-ast`.

## Project model

- A request compiles no package of the project. `go list` gives the packages and their imports, the project's are type-checked from source in the order of those imports, and the rest are read from the export data of the go command (`project_load.go`). The project's are those asked for, those of a module with no version (the main module, a workspace, a `replace` by a directory) and every package that imports one of them.
- `incomplete` means the source could not be analyzed. What only the compiler refuses is for the build, the tests, `go/compiler-assertions` and `go/cross-build`: a body-less function, `//go:embed` without `embed`, `//go:linkname` without `unsafe`, a misplaced `//go:noescape`, a bad assembly instruction.
- `source-ast` is the tree of the file as it is written. For a file that imports C, `go/types` reads another the go command writes, so the tree is parsed from the file itself; a node outside the text makes the file incomplete.
- Edges come from `go/types`, not from names; the fragment cache in `provider/cache_*.go` is keyed by file text and package context.
- `sdk` is the Go twin of `lighthouse-protocol`. The wire types and `ProtocolVersion` in `sdk/wire.go` are generated from `protocol/schema` by `sdk/gen` (`go generate ./sdk`); `make lint` fails when the file is stale.
- The tests of `sdk` and `provider` validate results against the protocol JSON Schema; the transcripts in `protocol/conformance` are replayed against the serve loop.

### Fences of host files

A Go fence of a Markdown file is a unit of its own, as an importer sees the module around the file: an overlay `<md dir>/.lighthouse-snippets/<md name>.<n>/snippet.go`, one package. Every unit of a module goes through the one load of that module, so N fences cost one load (`RunStats.Loads`).

- A fence with a `package` clause is a file as it is; declarations get `package main`; statements go in `func main`. What the plugin adds to read the fence declares nothing on the page: the wrapper function is left out, and what it called is the unit's module's. An added import stands at the start of the fence.
- Imports the fence uses and does not write are settled by name: a name the standard library or the module holds once, or the root package of a requirement in the module cache, at once; goimports (`golang.org/x/tools/imports`) is asked once for the module, for the names with several candidates or that only a requirement's sub-package may have. A name no one knows is left unresolved: prose defines names.
- `context.package = "<dir>"` overlays the fence into that package, under its name, so unexported names resolve; its symbols belong to the package's own module (the fence is code in the package).
- A fence that is not valid Go is a notice; one that does not type-check (names the prose defines) is counted in one notice and what resolves is reported. Neither is a gap. The names the type checker does not know are `syntactic` references to the bare name (`calls Parse`, `references text`), which the model resolves when the project has one symbol so named.

## Conformance

Goldens: `crates/lighthouse-rpc/tests/conformance/go`. Shared cases (the same name in every language plugin): `calls`, `comments`, `errors`, `extents`, `flow`, `generated`, `signatures`, `tests`, `visibility`, and `events`. Own cases: `aliases`, `embedded`, `generics`, `layout`, `modules`, `nomod`, `roles`, `tags`, `tested`, `unimported`, `wider`, `xtest`.

## Build

`make plugins` builds `target/plugins/lang-go`. `go generate ./sdk` rewrites `sdk/wire.go`.

## Tests

`cd plugins/lang-go && go test ./...` (part of `make test`). Protocol in [docs/plugin-protocol.md](../../docs/plugin-protocol.md).
