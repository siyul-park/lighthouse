# lang-go

Go for Lighthouse: it lists packages with `go/packages`, type-checks them with `go/types`, and answers the [plugin protocol](../../docs/plugin-protocol.md). It is a Go module of its own and brings the
rules of the pack `go`. What users see of it is in [Languages](../../docs/languages.md#go).

- `sdk/` is the server loop and knows no language; `sdk/wire.go` is generated from the schema (`go generate ./sdk`). `provider/` is Go.
- No package of the project is compiled. Those of the project are type-checked from source, all others are read from the export data of the go command (`project_load.go`).
- `incomplete` means that the source could not be analyzed. What only the compiler refuses, such as `//go:embed` without `embed`, is not.
- `api` of a unit is its text without the bodies of functions, with the `api` of every project package it imports, directly or not. An edit of a body reaches no other unit.
- Which type satisfies which interface of another unit is not decided here: the plugin states method sets and the host compares.
- A file that imports C is type-checked in the form cgo writes, and its syntax tree is read from the file itself.

## Code in documents

A fence is a package that uses the module around it, laid over the file system. All fences of a module share one load.

- A fence with declarations only gets `package main`, one with statements a `func main`; neither is reported.
- Missing imports are found by name in the standard library and the module, and by goimports where a name has several candidates.
- `context.package = "<dir>"` puts the fence into that package, so that unexported names resolve.

## Tests

`go test ./...` here. `crates/lighthouse-rpc/tests/conformance/go` holds the expected answers (`cargo test -p lighthouse-rpc`).
