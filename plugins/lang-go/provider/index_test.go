package provider_test

import (
	"encoding/json"
	"strings"
	"testing"

	"github.com/siyul-park/lighthouse/plugins/lang-go/provider"
	"github.com/stretchr/testify/require"
)

const determinismRuns = 20

// frameShaped has what plugins/lang-go/sdk has: two packages that declare the
// same name, an external test package, and a test credited to several symbols.
var frameShaped = map[string]string{
	"go.mod":               testModule,
	"sdk/frame.go":         "package sdk\n\ntype Message struct{ N int }\n\nfunc ReadMessage(n int) Message { return Message{n} }\n\nfunc WriteMessage(m Message) int { return m.N }\n",
	"sdk/frame_test.go":    "package sdk_test\n\nimport (\n\t\"testing\"\n\n\t\"example.com/m/sdk\"\n)\n\nfunc TestWriteMessage(t *testing.T) {\n\tsdk.WriteMessage(sdk.Message{})\n}\n\nfunc TestReadMessage(t *testing.T) {\n\tfor _, tc := range []struct{ n int }{{1}, {2}} {\n\t\tt.Run(\"reads\", func(t *testing.T) { sdk.WriteMessage(sdk.ReadMessage(tc.n)) })\n\t}\n}\n",
	"sdk/internal_test.go": "package sdk\n\nimport \"testing\"\n\nfunc TestMessage(t *testing.T) { _ = ReadMessage(1) }\n",
	"other/read.go":        "package other\n\nfunc ReadMessage() int { return 1 }\n",
	"other/read_test.go":   "package other\n\nimport \"testing\"\n\nfunc TestReadMessage(t *testing.T) { _ = ReadMessage() }\n",
}

// cgoModule has a file that calls C, a plain file beside it and a package that
// imports them.
var cgoModule = map[string]string{
	"go.mod":       testModule,
	"c.go":         "package m\n\n// static int twice(int x) { return 2 * x; }\nimport \"C\"\n\nfunc Twice(v int) int { return int(C.twice(C.int(v))) }\n",
	"plain.go":     "package m\n\nfunc Use() int { return Twice(3) }\n",
	"user/user.go": "package user\n\nimport \"example.com/m\"\n\nfunc Use() int { return m.Twice(4) }\n",
}

func TestProviderDeterminism(t *testing.T) {
	t.Run("answers byte-identically on every run over a frame-shaped package", func(t *testing.T) {
		root := t.TempDir()
		writeTree(t, root, frameShaped)

		first, _ := indexWith(t, provider.New("lang-go", "test"), root, nil)
		for run := 1; run < determinismRuns; run++ {
			again, _ := indexWith(t, provider.New("lang-go", "test"), root, nil)
			require.Equal(t, first, again, "run %d", run)
		}
	})
}

func TestProviderGenericImplementations(t *testing.T) {
	// Slice satisfies cloner by value, Table by pointer, both through a type
	// assertion; Pair satisfies the exported d.I of another package, which it
	// names.
	files := map[string]string{
		"go.mod": testModule,
		"d/d.go": "package d\n\ntype I interface {\n\tM() int\n\tN() int\n}\n",
		"p/p.go": "package p\n\nimport \"example.com/m/d\"\n\n" +
			"type cloner interface{ cloneValue() any }\n\n" +
			"type Slice[T any] []T\n\nfunc (s Slice[T]) cloneValue() any { return s }\n\n" +
			"type Table[K comparable] map[K]int\n\nfunc (t *Table[K]) cloneValue() any { return t }\n\n" +
			"type Pair[A any] struct{ a A }\n\nfunc (Pair[A]) M() int { return 1 }\n\nfunc (*Pair[A]) N() int { return 2 }\n\n" +
			"func unused[A any](Pair[A]) {}\n\n" +
			"func Clone(v any) any {\n\tif c, ok := v.(cloner); ok {\n\t\treturn c.cloneValue()\n\t}\n\treturn v\n}\n\n" +
			"var _ d.I = &Pair[int]{}\n",
	}

	t.Run("marks the methods of generic types that satisfy an interface as implementations", func(t *testing.T) {
		root := t.TempDir()
		writeTree(t, root, files)

		got, _ := indexWith(t, provider.New("lang-go", "test"), root, nil)

		require.Equal(t, 4, strings.Count(got, `"implementation":true`))
	})

	t.Run("states what the generic types provide and the interfaces require", func(t *testing.T) {
		root := t.TempDir()
		writeTree(t, root, files)

		got, _ := indexWith(t, provider.New("lang-go", "test"), root, nil)

		require.Contains(t, got, `"id":"p::Pair#type","kind":"type","name":"Pair","provides":["M:func()(int)","N:func()(int)"]`)
		require.Contains(t, got, `"id":"d::I#interface","implementable":true,"kind":"interface","name":"I","requires":["M:func()(int)","N:func()(int)"]`)
		require.NotContains(t, got, `"kind":"implements"`)
	})
}

func TestProviderCgo(t *testing.T) {
	for name, goflags := range map[string]string{
		"a second directory that shares the build cache":     "",
		"a second directory when the project sets -trimpath": "-trimpath",
	} {
		t.Run("indexes a cgo package the same in "+name, func(t *testing.T) {
			env := map[string]string{"CGO_ENABLED": "1", "GOCACHE": t.TempDir(), "GOFLAGS": goflags}
			data, err := json.Marshal(map[string]any{"env": env})
			require.NoError(t, err)
			options := map[string]json.RawMessage{"go": data}

			first, second := indexCopy(t, cgoModule, options), indexCopy(t, cgoModule, options)

			require.Contains(t, first, `"incomplete":[]`, "cgo needs a working C compiler (`go env CC`)")
			require.Contains(t, first, `"name":"Twice"`, "the file that imports C was left out")
			require.Equal(t, first, second)
		})
	}
}

func TestProviderReadsAFileFromItsTestVariant(t *testing.T) {
	t.Run("sees the interfaces that the tests of the package declare", func(t *testing.T) {
		got := indexCopy(t, map[string]string{
			"go.mod":      testModule,
			"p/p.go":      "package p\n\ntype T struct{}\n\nfunc (T) Extra() {}\n",
			"p/p_test.go": "package p\n\ntype tester interface{ Extra() }\n\nvar _ tester = T{}\n",
		}, nil)

		require.Contains(t, got, `"implementation":true`)
	})
}

// indexCopy writes files to a new directory and indexes all of it.
func indexCopy(t *testing.T, files map[string]string, options map[string]json.RawMessage) string {
	t.Helper()
	root := t.TempDir()
	writeTree(t, root, files)
	got, _ := indexWith(t, provider.New("lang-go", "test"), root, options)
	return got
}
