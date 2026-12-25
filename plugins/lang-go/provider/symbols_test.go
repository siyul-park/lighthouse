package provider_test

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strconv"
	"testing"

	"github.com/siyul-park/lighthouse/plugins/lang-go/provider"
	"github.com/siyul-park/lighthouse/plugins/lang-go/sdk"
	"github.com/stretchr/testify/require"
)

type treeNode struct {
	Kind      string      `json:"kind"`
	Name      string      `json:"name"`
	Text      *string     `json:"text"`
	To        string      `json:"to"`
	Arguments []*treeNode `json:"arguments"`
	Children  []*treeNode `json:"children"`
}

// written is a file that calls C: the go command compiles another in its place,
// with the C names replaced, so no offset of that one is an offset of this.
const written = "package m\n\n" +
	"// static int twice(int x) { return 2 * x; }\n" +
	"import \"C\"\n\n" +
	"// Twice doubles v.\n" +
	"func Twice(v int) int { return int(C.twice(C.int(v))) + 1 }\n\n" +
	"var after = \"after\"\n"

func TestSourceTreeIsTheEnvelope(t *testing.T) {
	source, result := indexSource(t, "package p\n\n// F says.\nfunc F() { println(\"a\") }\n")

	require.JSONEq(t, `{"kind":"File","children":[
		{"kind":"Ident","name":"p"},
		{"kind":"FuncDecl","children":[
			{"kind":"CommentGroup","children":[{"kind":"Comment","text":" F says."}]},
			{"kind":"Ident","name":"F"},
			{"kind":"FuncType","children":[{"kind":"FieldList"}]},
			{"kind":"BlockStmt","children":[{"kind":"ExprStmt","children":[
				{"kind":"CallExpr","to":"println",
					"children":[{"kind":"Ident","name":"println"}],
					"arguments":[{"kind":"BasicLit","text":"a"}]}]}]}]}]}`, string(source.AST))
	require.Empty(t, result.Incomplete)
}

func TestSourceTextIsTheValueOfAStringAndItsMapLeadsToTheHost(t *testing.T) {
	cases := []struct {
		name, literal, text string
		mapped              bool
	}{
		{name: "plain", literal: `"abc"`, text: "abc"},
		{name: "empty", literal: `""`, text: ""},
		{name: "escaped quote", literal: `"a\"b"`, text: `a"b`, mapped: true},
		{name: "unicode escape", literal: `"\u96ea!"`, text: "雪!", mapped: true},
		{name: "bytes that make a character", literal: `"\xc3\xa9"`, text: "é", mapped: true},
		{name: "raw", literal: "`a\\n\nb`", text: "a\\n\nb"},
		{name: "raw with CRLF", literal: "`a\r\nbb\r\n`", text: "a\nbb\n", mapped: true},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			host := "package p\n\nvar v = " + c.literal + "\n\nvar after = 1\n"
			source, _ := indexSource(t, host)

			pointer, node := theString(t, source)
			require.NotNil(t, node.Text)
			require.Equal(t, c.text, *node.Text)
			whole := source.Mapping[pointer]
			require.Equal(t, c.literal, host[whole.Range[0]:whole.Range[1]])
			require.Equal(t, pointer+"/text", whole.TextPointer)
			entry := source.Mapping[whole.TextPointer]
			require.Equal(t, c.mapped, entry.TextMap != nil, "%+v", entry)
			requireMapped(t, host, c.text, entry)
		})
	}
}

func TestSourceTextIsAbsentWhereTheSourceFixesNone(t *testing.T) {
	cases := map[string]string{
		"a concatenation":        `"a" + name + "b"`,
		"bytes that are no text": `"\xff"`,
	}
	for name, expression := range cases {
		t.Run(name, func(t *testing.T) {
			host := "package p\n\nvar name = \"n\"\n\nvar v = " + expression + "\n"
			source, _ := indexSource(t, host)

			var tree treeNode
			require.NoError(t, json.Unmarshal(source.AST, &tree))
			value := tree.Children[2].Children[0].Children[1]
			require.Nil(t, value.Text)
			entry := source.Mapping["/children/2/children/0/children/1"]
			require.Equal(t, expression, host[entry.Range[0]:entry.Range[1]])
			require.Empty(t, entry.TextPointer)
		})
	}
}

func TestSourceCommentsOfAFileWithCRLFAreTheirContents(t *testing.T) {
	host := "// one\r\n/* two\r\nthree */\r\npackage p\r\n"
	source, _ := indexSource(t, host)

	var tree treeNode
	require.NoError(t, json.Unmarshal(source.AST, &tree))
	comments := tree.Children[0].Children
	require.Equal(t, " one", *comments[0].Text)
	require.Equal(t, " two\nthree ", *comments[1].Text)
	for i, comment := range comments {
		pointer := "/children/0/children/" + strconv.Itoa(i) + "/text"
		requireMapped(t, host, *comment.Text, source.Mapping[pointer])
	}
}

// theString is the one string of the tree of source, and where it is.
func theString(t *testing.T, source sdk.Source) (string, *treeNode) {
	t.Helper()
	var tree treeNode
	require.NoError(t, json.Unmarshal(source.AST, &tree))
	var found []string
	var node *treeNode
	var walk func(n *treeNode, pointer string)
	walk = func(n *treeNode, pointer string) {
		if n.Kind == "BasicLit" && source.Mapping[pointer].TextPointer != "" {
			found, node = append(found, pointer), n
		}
		for i, child := range n.Children {
			walk(child, pointer+"/children/"+strconv.Itoa(i))
		}
	}
	walk(&tree, "")
	require.Len(t, found, 1)
	return found[0], node
}

func indexSource(t *testing.T, host string) (sdk.Source, answer) {
	t.Helper()
	root := t.TempDir()
	require.NoError(t, os.WriteFile(filepath.Join(root, "example.go"), []byte(host), 0600))
	result, err := indexOf(provider.New("lang-go", "test"), sdk.IndexParams{
		Project: sdk.ProjectRef{Root: root},
		Units:   oneUnit([]sdk.FileRef{{Path: "example.go", Digest: "test", SourceAST: true}}),
		Files:   []string{"example.go"},
		Context: sdk.Context{Options: map[string]json.RawMessage{}},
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
				Project: sdk.ProjectRef{Root: root},
				Units:   oneUnit([]sdk.FileRef{{Path: "c.go", Digest: "test", SourceAST: true}}),
				Files:   []string{"c.go"},
				Context: sdk.Context{Options: cgoEnabled(t)},
			})

			require.NoError(t, err)
			require.Empty(t, result.Incomplete, "cgo needs a working C compiler (`go env CC`)")
			require.Len(t, result.Sources, 1)
			source := result.Sources[0]
			var tree treeNode
			require.NoError(t, json.Unmarshal(source.AST, &tree))
			var texts []string
			var check func(n *treeNode, pointer string)
			check = func(n *treeNode, pointer string) {
				if n.Text != nil {
					requireMapped(t, host, *n.Text, source.Mapping[pointer+"/text"])
					texts = append(texts, *n.Text)
				}
				for i, child := range n.Children {
					check(child, pointer+"/children/"+strconv.Itoa(i))
				}
				for i, child := range n.Arguments {
					check(child, pointer+"/arguments/"+strconv.Itoa(i))
				}
			}
			check(&tree, "")
			require.Contains(t, texts, "after")
		})
	}
}

// requireMapped checks that entry places text in host: its range holds those
// bytes, or each segment of its map holds what its part of the text stands for.
func requireMapped(t *testing.T, host, text string, entry sdk.Mapping) {
	t.Helper()
	require.NotNil(t, entry.Range)
	if entry.TextMap == nil {
		require.Equal(t, text, host[entry.Range[0]:entry.Range[1]])
		return
	}
	var read, written uint32 = 0, entry.Range[0]
	for _, segment := range entry.TextMap {
		require.Equal(t, read, segment.TextRange[0])
		require.GreaterOrEqual(t, segment.SourceRange[0], written)
		source := host[segment.SourceRange[0]:segment.SourceRange[1]]
		if part := text[segment.TextRange[0]:segment.TextRange[1]]; len(part) == len(source) {
			require.Equal(t, part, source)
		}
		read, written = segment.TextRange[1], segment.SourceRange[1]
	}
	require.Equal(t, uint32(len(text)), read)
	require.LessOrEqual(t, written, entry.Range[1])
}

// cgoEnabled are the options of a run that compiles C.
func cgoEnabled(t *testing.T) map[string]json.RawMessage {
	t.Helper()
	data, err := json.Marshal(map[string]any{"env": map[string]string{"CGO_ENABLED": "1"}})
	require.NoError(t, err)
	return map[string]json.RawMessage{"go": data}
}
