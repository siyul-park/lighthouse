// The Go tools the bundled decisions run (go/compiler-assertions,
// core/formatted), installed into target/tools by `make tools`.
module github.com/siyul-park/lighthouse/scripts/tools

go 1.27.5

tool (
	github.com/jordanlewis/gcassert/cmd/gcassert
	golang.org/x/tools/cmd/goimports
)

require (
	github.com/jordanlewis/gcassert v0.0.0-20260313214104-ad3fae17affe // indirect
	golang.org/x/mod v0.43.0 // indirect
	golang.org/x/sync v0.25.0 // indirect
	golang.org/x/sys v0.50.0 // indirect
	golang.org/x/telemetry v0.0.0-20261116191925-e77a43154acb // indirect
	golang.org/x/tools v0.53.0 // indirect
)
