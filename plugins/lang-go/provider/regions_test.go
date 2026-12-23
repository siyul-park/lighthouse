package provider_test

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/siyul-park/lighthouse/plugins/lang-go/provider"
	"github.com/siyul-park/lighthouse/plugins/lang-go/sdk"
	"github.com/stretchr/testify/require"
)

type fence struct {
	body    string
	context string
}

const (
	regionModule = "module example.com/m\n\ngo 1.22\n"
	regionLib    = "package m\n\nfunc Hello() string { return \"x\" }\n\nfunc helper() {}\n"
)

func hasNotice(result answer, part string) bool {
	for _, notice := range result.Notices {
		if strings.Contains(notice, part) {
			return true
		}
	}
	return false
}

func TestProviderIndexRegions(t *testing.T) {
	t.Run("a fence that calls the module's exported API resolves it, at its place in the host", func(t *testing.T) {
		root := regionProject(t)

		result, g := indexFences(t, root, []fence{{body: "fmt.Println(m.Hello())\n"}})

		require.Empty(t, result.Incomplete)
		require.Equal(t, 1, g.Stats().Loads)
		require.False(t, hasNotice(result, "left out"), "every reference of a fence the host shows is placed: %v", result.Notices)
		call := referenceTo(t, result, "Hello")
		require.Equal(t, "call", call.Kind)
		require.Equal(t, sdk.Position{Line: 2, Col: 15}, call.Span.Start)
	})

	t.Run("a function argument of a call in a fence is placed in the host", func(t *testing.T) {
		root := regionProject(t)

		result, _ := indexFences(t, root, []fence{{body: "func run(f func()) {}\n\nfunc use() {\n\trun(func() {\n\t})\n}\n", context: `{"package":"."}`}})

		call := referenceTo(t, result, "run")
		require.Len(t, call.Arguments, 1)
		require.NotNil(t, call.Arguments[0].Function)
		require.Equal(t, call.Span.Start.Line, call.Arguments[0].Function.Start.Line)
		require.Equal(t, call.Span.Start.Line+1, call.Arguments[0].Function.End.Line)
	})

	t.Run("fences that use different packages get the imports each lacks", func(t *testing.T) {
		root := regionProject(t)

		result, _ := indexFences(t, root, []fence{
			{body: "fmt.Println(m.Hello(), rand.IntN(3))\n"},
			{body: "fmt.Println(strings.ToUpper(m.Hello()))\n"},
		})

		require.Empty(t, result.Incomplete)
		require.False(t, hasNotice(result, "do not type-check"), "%v", result.Notices)
		require.Len(t, placed(onlyFragment(t, result)), 2*6, "per fence: three imports (fmt, the module, the package it lacked) and three calls")
	})

	t.Run("a name the prose defines is a syntactic reference to the bare name, and a notice", func(t *testing.T) {
		root := regionProject(t)

		result, _ := indexFences(t, root, []fence{{body: "fmt.Println(ql.Parse(text), Hello)\n"}})

		require.Empty(t, result.Incomplete)
		require.True(t, hasNotice(result, "do not type-check"), "%v", result.Notices)
		var found []string
		for _, reference := range placed(onlyFragment(t, result)) {
			if reference.Resolution == "syntactic" {
				found = append(found, reference.Kind+" "+reference.To)
				require.Equal(t, 2, reference.Span.Start.Line)
			}
		}
		require.ElementsMatch(t, []string{"call Parse", "read text", "read Hello"}, found)
	})

	t.Run("a fence gets no import for a name one of its own imports binds", func(t *testing.T) {
		root := regionProject(t)

		result, _ := indexFences(t, root, []fence{{body: "import (\n\t\"fmt\"\n\tupper \"strings\"\n)\n\nfunc f() { fmt.Println(upper.ToUpper(m.Hello())) }\n"}})

		require.Empty(t, result.Incomplete)
		require.False(t, hasNotice(result, "do not type-check"), "%v", result.Notices)
	})

	t.Run("the comments of a fence are the host's, at their place", func(t *testing.T) {
		root := regionProject(t)

		result, _ := indexFences(t, root, []fence{{body: "// shows the greeting\nfmt.Println(m.Hello())\n"}})

		comments := onlyFragment(t, result).Comments
		require.Len(t, comments, 1)
		require.Equal(t, "// shows the greeting", comments[0].Text)
		require.Equal(t, 2, comments[0].Span.Start.Line)
		require.Equal(t, 1, comments[0].Span.Start.Col)
	})

	t.Run("the wrapper of statements is no symbol and no place", func(t *testing.T) {
		root := regionProject(t)

		result, _ := indexFences(t, root, []fence{{body: "fmt.Println(m.Hello())\n"}})

		fragment := onlyFragment(t, result)
		for _, symbol := range fragment.Symbols {
			require.NotEqual(t, "main", symbol.Name)
		}
		for _, reference := range placed(fragment) {
			require.GreaterOrEqual(t, reference.Span.Start.Line, 2)
		}
	})

	t.Run("declarations are symbols at their place", func(t *testing.T) {
		root := regionProject(t)

		result, _ := indexFences(t, root, []fence{{body: "type Sample struct{}\n"}})

		fragment := onlyFragment(t, result)
		require.Len(t, fragment.Symbols, 1)
		require.Equal(t, "Sample", fragment.Symbols[0].Name)
		require.Equal(t, 2, fragment.Symbols[0].Span.Start.Line)
		require.Equal(t, "README.md", fragment.Symbols[0].File)
	})

	t.Run("identical fences are distinct units", func(t *testing.T) {
		root := regionProject(t)

		result, _ := indexFences(t, root, []fence{{body: "type Same struct{}\n"}, {body: "type Same struct{}\n"}})

		fragment := onlyFragment(t, result)
		var ids []string
		for _, symbol := range fragment.Symbols {
			ids = append(ids, symbol.ID)
		}
		require.Len(t, ids, 2)
		require.NotEqual(t, ids[0], ids[1])
	})

	t.Run("a fragment that names what the prose defines is a notice and no gap", func(t *testing.T) {
		root := regionProject(t)

		result, _ := indexFences(t, root, []fence{{body: "value := compute(input)\n_ = value\n"}})

		require.Empty(t, result.Incomplete)
		require.True(t, hasNotice(result, "do not type-check"), "%v", result.Notices)
	})

	t.Run("a fence that is not Go is a notice", func(t *testing.T) {
		root := regionProject(t)

		result, _ := indexFences(t, root, []fence{{body: "this is { not go\n"}})

		require.Empty(t, result.Incomplete)
		require.True(t, hasNotice(result, "README.md:2: the Go fence is not valid Go"), "%v", result.Notices)
	})

	t.Run("statements that close the function around them are not Go", func(t *testing.T) {
		result, _ := indexFences(t, regionProject(t), []fence{{body: "a := 1\n_ = a\n}\n\nfunc b() {\n"}})

		require.True(t, hasNotice(result, "README.md:2: the Go fence is not valid Go"), "%v", result.Notices)
		require.Empty(t, onlyFragment(t, result).Symbols)
	})

	t.Run("the package context puts the fence in the package: its names resolve, its symbols are the package's", func(t *testing.T) {
		root := regionProject(t)

		result, _ := indexFences(t, root, []fence{{body: "func extra() { helper() }\n", context: `{"package":"."}`}})

		require.Empty(t, result.Incomplete)
		call := referenceTo(t, result, "helper")
		require.Equal(t, sdk.Position{Line: 2, Col: 16}, call.Span.Start)
		fragment := onlyFragment(t, result)
		require.Len(t, fragment.Modules, 1)
		require.Equal(t, ".", fragment.Modules[0].Path, "the module of the package, not one of the fence")
		var extra *sdk.Symbol
		for i := range fragment.Symbols {
			if fragment.Symbols[i].Name == "extra" {
				extra = &fragment.Symbols[i]
			}
		}
		require.NotNil(t, extra)
		require.Equal(t, "README.md", extra.File)
		require.Contains(t, extra.ID, ".::extra", "owned by the package")
		require.Equal(t, call.From.Symbol, extra.ID)
	})

	t.Run("the fences ride the load of the files of the request", func(t *testing.T) {
		root := regionProject(t)

		result, g := indexMixed(t, root, []fence{{body: "fmt.Println(m.Hello())\n"}, {body: "fmt.Println(m.Hello())\n"}})

		require.Empty(t, result.Incomplete)
		require.Equal(t, 1, g.Stats().Loads)
		var paths []string
		for _, f := range result.Fragments {
			paths = append(paths, f.File.Path)
		}
		require.ElementsMatch(t, []string{"README.md", "m.go"}, paths, "the fences have no fragment of their own")
	})

	t.Run("a directory without a Go package is a gap", func(t *testing.T) {
		root := regionProject(t)

		result, _ := indexFences(t, root, []fence{{body: "helper()\n", context: `{"package":"nowhere"}`}})

		require.Len(t, result.Incomplete, 1)
		require.Contains(t, result.Incomplete[0].Reason, "nowhere")
	})

	t.Run("places are bytes of the host whatever the line endings and letters", func(t *testing.T) {
		root := regionProject(t)

		result, _ := indexFences(t, root, []fence{{body: "// 안녕\r\nfmt.Println(m.Hello())\r\n"}})

		call := referenceTo(t, result, "Hello")
		require.Equal(t, sdk.Position{Line: 3, Col: 15}, call.Span.Start)
	})

	t.Run("N fences cost one load", func(t *testing.T) {
		root := regionProject(t)
		many := make([]fence, 24)
		for i := range many {
			many[i] = fence{body: fmt.Sprintf("fmt.Println(m.Hello(), %d)\n", i)}
		}

		started := time.Now()
		_, one := indexFences(t, root, many[:1])
		single := time.Since(started)
		started = time.Now()
		result, all := indexFences(t, root, many)
		batch := time.Since(started)

		require.Equal(t, 1, one.Stats().Loads)
		require.Equal(t, 1, all.Stats().Loads)
		require.Len(t, placed(onlyFragment(t, result)), 24*4, "two imports and two calls per fence")
		t.Logf("1 fence %v, %d fences %v", single, len(many), batch)
		require.Less(t, batch, 12*single)
	})
}

func regionProject(t *testing.T) string {
	t.Helper()
	root := t.TempDir()
	require.NoError(t, os.WriteFile(filepath.Join(root, "go.mod"), []byte(regionModule), 0o644))
	require.NoError(t, os.WriteFile(filepath.Join(root, "m.go"), []byte(regionLib), 0o644))
	return root
}

// indexFences indexes the fences of README.md, written one after the other.
func indexFences(t *testing.T, root string, fences []fence) (answer, *provider.Provider) {
	t.Helper()
	return index(t, root, fences, nil)
}

// indexMixed indexes m.go and the fences of README.md in one request.
func indexMixed(t *testing.T, root string, fences []fence) (answer, *provider.Provider) {
	t.Helper()
	return index(t, root, fences, []sdk.UnitRef{{ID: ".", Files: []sdk.FileRef{{Path: "m.go"}}}})
}

func index(t *testing.T, root string, fences []fence, files []sdk.UnitRef) (answer, *provider.Provider) {
	t.Helper()
	var host strings.Builder
	var sources []sdk.EmbeddedRegion
	for i, f := range fences {
		host.WriteString("```go\n")
		from := host.Len()
		host.WriteString(f.body)
		to := host.Len()
		source := sdk.EmbeddedRegion{
			ID:            fmt.Sprintf("fence-%d", i),
			InjectionID:   "markdown-go",
			NodePointer:   fmt.Sprintf("/children/%d", i),
			SourcePointer: fmt.Sprintf("/children/%d/text", i),
			Provider:      "go",
			Text:          f.body,
			SourceRange:   [2]uint32{uint32(from), uint32(to)},
			TextMap: []sdk.TextMapSegment{{
				TextRange:   [2]uint32{0, uint32(len(f.body))},
				SourceRange: [2]uint32{uint32(from), uint32(to)},
			}},
		}
		if f.context != "" {
			source.Context = json.RawMessage(f.context)
		}
		sources = append(sources, source)
		host.WriteString("```\n\n")
	}
	g := provider.New("lang-go", "test")
	units := append(files, sdk.UnitRef{ID: "#regions", Regions: []sdk.EmbeddedFile{{
		Path: "README.md", Text: host.String(), Regions: sources,
	}}})
	var paths []string
	for _, unit := range files {
		paths = append(paths, filesOf(unit.Files)...)
	}
	result, err := indexOf(g, sdk.IndexParams{
		Project:  sdk.ProjectRef{Root: root},
		Language: "go",
		Units:    units,
		Files:    paths,
	})
	require.NoError(t, err)
	return result, g
}

func referenceTo(t *testing.T, result answer, name string) held {
	t.Helper()
	fragment := onlyFragment(t, result)
	for _, reference := range placed(fragment) {
		if strings.Contains(reference.To, "::"+name) {
			return reference
		}
	}
	require.FailNow(t, "no reference to "+name, "%+v", fragment.References)
	return held{}
}

func onlyFragment(t *testing.T, result answer) sdk.Fragment {
	t.Helper()
	require.Len(t, result.Fragments, 1, "%v %v", result.Notices, result.Incomplete)
	return result.Fragments[0]
}
