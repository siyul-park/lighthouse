package provider_test

import (
	"encoding/json"
	"os"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"testing"

	"github.com/siyul-park/lighthouse/plugins/lang-go/provider"
	"github.com/siyul-park/lighthouse/plugins/lang-go/sdk"
	"github.com/stretchr/testify/require"
)

// written is a file that calls C: the go command compiles another in its place,
// with the C names replaced, so no offset of that one is an offset of this.
const written = "package m\n\n" +
	"// static int twice(int x) { return 2 * x; }\n" +
	"import \"C\"\n\n" +
	"// Twice doubles v.\n" +
	"func Twice(v int) int { return int(C.twice(C.int(v))) + 1 }\n\n" +
	"var after = \"after\"\n"

func TestSourceSerializesNestedGoSyntaxAndRanges(t *testing.T) {
	host := "package p\nfunc greet() { _ = \"snow: \\u96ea\" }\n"
	parsed, _ := indexSource(t, host)
	var tree map[string]any
	require.NoError(t, json.Unmarshal(parsed.AST, &tree))
	decls := tree["Decls"].([]any)
	fn := decls[0].(map[string]any)
	require.Equal(t, "FuncDecl", fn["kind"])
	require.Equal(t, "greet", fn["Name"].(map[string]any)["Name"])
	entry, ok := parsed.Mapping["/Decls/0"]
	require.True(t, ok, "function node has no source range: %#v", entry)
	require.Len(t, entry.Range, 2)
	start, end := int(entry.Range[0]), int(entry.Range[1])
	require.Equal(t, "func greet() { _ = \"snow: \\u96ea\" }", host[start:end])
	_, ok = parsed.Mapping["/Decls/0/Body/List/0"]
	require.True(t, ok, "nested statement did not receive an independent mapping entry")
}

func TestIndexReturnsSourceAndNativeFragment(t *testing.T) {
	_, result := indexSource(t, "package example\nfunc greet() { _ = \"snow: \\u96ea\" }\n")
	require.Len(t, result.Fragments, 1, "incomplete=%+v", result.Incomplete)
	_, ok := result.Sources[0].Mapping["/Decls/0/Name"]
	require.True(t, ok, "AST serialization did not retain nested field mappings")
}

func TestSourceMappingPointersEscapeJSONPointerTokens(t *testing.T) {
	parsed, _ := indexSource(t, "package p\ntype T struct { Value string }\n")
	_, ok := parsed.Mapping["/Decls/0/Specs/0/Type/Fields/List/0/Names/0"]
	require.True(t, ok, "field declaration is missing a pointer-keyed mapping entry")
}

func indexSource(t *testing.T, host string) (sdk.Source, answer) {
	t.Helper()
	root := t.TempDir()
	require.NoError(t, os.WriteFile(filepath.Join(root, "example.go"), []byte(host), 0600))
	result, err := indexOf(provider.New("lang-go", "test"), sdk.IndexParams{
		Project:  sdk.ProjectRef{Root: root},
		Language: "go",
		Units:    oneUnit([]sdk.FileRef{{Path: "example.go", Digest: "test", SourceAST: true}}),
		Files:    []string{"example.go"},
		Context:  sdk.Context{Options: map[string]json.RawMessage{}},
	})
	require.NoError(t, err)
	require.Len(t, result.Sources, 1, "incomplete=%+v", result.Incomplete)
	return result.Sources[0], result
}

func TestSourceRangesAreThoseOfTheFileAsItIsRead(t *testing.T) {
	cases := map[string]string{
		"a file that calls C": written,
		"a file a line directive says is elsewhere": "package m\n\n//line other.y:100\n" +
			"func Twice(v int) int { return 2*v + 1 }\n\nvar after = \"after\"\n",
	}
	for name, host := range cases {
		t.Run(name, func(t *testing.T) {
			root := t.TempDir()
			writeTree(t, root, map[string]string{"go.mod": testModule, "c.go": host})

			result, err := indexOf(provider.New("lang-go", "test"), sdk.IndexParams{
				Project:  sdk.ProjectRef{Root: root},
				Language: "go",
				Units:    oneUnit([]sdk.FileRef{{Path: "c.go", Digest: "test", SourceAST: true}}),
				Files:    []string{"c.go"},
				Context:  sdk.Context{Options: cgoEnabled(t)},
			})

			require.NoError(t, err)
			require.Empty(t, result.Incomplete, "cgo needs a working C compiler (`go env CC`)")
			require.Len(t, result.Sources, 1)
			source := result.Sources[0]
			var tree any
			require.NoError(t, json.Unmarshal(source.AST, &tree))
			var texts []string
			var check func(node any, pointer string)
			check = func(node any, pointer string) {
				switch node := node.(type) {
				case map[string]any:
					if entry, ok := source.Mapping[pointer]; ok && entry.Range != nil {
						text := host[entry.Range[0]:entry.Range[1]]
						switch node["kind"] {
						case "Ident":
							require.Equal(t, node["Name"], text, pointer)
						case "BasicLit":
							require.Equal(t, node["Value"], text, pointer)
						case "FuncDecl", "GenDecl":
							texts = append(texts, text)
						}
					}
					for key, child := range node {
						check(child, pointer+"/"+key)
					}
				case []any:
					for i, child := range node {
						check(child, pointer+"/"+strconv.Itoa(i))
					}
				}
			}
			check(tree, "")
			require.Contains(t, texts, "var after = \"after\"")
			require.True(t, slices.ContainsFunc(texts, func(text string) bool {
				return strings.HasPrefix(text, "func Twice") && strings.HasSuffix(text, "+ 1 }")
			}), "%q", texts)
		})
	}
}

// cgoEnabled are the options of a run that compiles C.
func cgoEnabled(t *testing.T) map[string]json.RawMessage {
	t.Helper()
	data, err := json.Marshal(map[string]any{"env": map[string]string{"CGO_ENABLED": "1"}})
	require.NoError(t, err)
	return map[string]json.RawMessage{"go": data}
}
