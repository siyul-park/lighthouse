package provider

import (
	"go/ast"
	"go/parser"
	"go/token"
	"os"
	"path"
	"path/filepath"
	"strings"

	"github.com/siyul-park/lighthouse/plugins/lang-go/sdk"
)

// excludedTests reads the test files among the candidates that the build
// context excludes, once every other file has its fragment.
func (r *run) excludedTests(candidates []string) {
	for _, rel := range candidates {
		if _, failed := r.problems[rel]; !failed && !r.claimed[rel] && r.excludedFiles[rel] && strings.HasSuffix(rel, "_test.go") {
			r.syntacticTests(rel)
		}
	}
}

// syntacticTests gives an excluded test file the fragment its source says
// without a type check: a test symbol for every entry point and a test case
// for every `TestXxx`, whose targets are the symbols of the tested package the
// Go naming convention gives (`TestFoo` is `Foo`, `TestType_Method` is
// `Type.Method`); the host credits the owner by the same names. A file that
// cannot be parsed keeps its empty fragment.
func (r *run) syntacticTests(rel string) {
	abs := filepath.Join(r.root, filepath.FromSlash(rel))
	src, ok := r.overlays[abs]
	if !ok {
		src, _ = os.ReadFile(abs)
	}
	fset := token.NewFileSet()
	file, err := parser.ParseFile(fset, abs, src, parser.ParseComments|parser.SkipObjectResolution)
	if err != nil {
		return
	}
	dir := path.Dir(rel)
	module := sdk.Module{Path: dir, Name: file.Name.Name}
	if strings.HasSuffix(file.Name.Name, "_test") {
		module.Path, module.TestOf = dir+moduleSuffixTest, dir
	}
	frag := emptyFragment(sdk.FileInfo{
		Path:      rel,
		Stem:      r.stemOf(rel),
		Syntactic: true,
	})
	frag.Modules = []sdk.Module{module}
	for _, decl := range file.Decls {
		d, ok := decl.(*ast.FuncDecl)
		if ok && d.Recv == nil && isTestEntry(d.Name.Name, testEntryPrefixes...) {
			id, name := symbolID(kindTest, module.Path, d.Name.Name), d.Name.Name
			frag.Symbols = append(frag.Symbols, sdk.Symbol{ID: id, Kind: kindTest, Name: name, Doc: docText(d.Doc), File: rel, Span: span(fset, src, d.Pos(), d.End()), Visibility: visibilityOf(name, file.Name.Name == "main", hasComponent(dir, "internal"))})
		}
	}
	r.fragments[rel] = frag
}
