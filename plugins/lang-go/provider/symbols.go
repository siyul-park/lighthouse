package provider

import (
	"bytes"
	"fmt"
	"go/ast"
	"go/token"
	"os"
	"path/filepath"
	"strings"
	"unicode"
	"unicode/utf8"

	"github.com/siyul-park/lighthouse/plugins/lang-go/sdk"
	"golang.org/x/tools/go/packages"
)

const (
	kindFunction  = "function"
	kindMethod    = "method"
	kindType      = "type"
	kindField     = "field"
	kindConst     = "const"
	kindVar       = "var"
	kindInterface = "interface"
	kindTest      = "test"

	referenceCall   = "call"
	referenceRead   = "read"
	referenceWrite  = "write"
	referenceType   = "type"
	referenceImport = "import"

	resolutionSemantic = "semantic"

	visibilityPublic   = "public"
	visibilityPrivate  = "private"
	visibilityInternal = "internal"
)

var testEntryPrefixes = []string{"Test", "Benchmark", "Fuzz", "Example"}

// collectSources serializes the syntax tree of each file asked for: the parsed
// one native analysis reads, or for a file cgo wrote another in place of, the
// tree of the file itself.
func (r *run) collectSources(pkgs []*packages.Package) {
	seen := map[string]bool{}
	for _, pkg := range pkgs {
		if pkg.Fset == nil {
			continue
		}
		for _, file := range pkg.Syntax {
			name, rewritten := sourceFile(pkg, file)
			rel, ok := r.rel(name)
			if !ok || !r.astRequested[rel] || seen[rel] {
				continue
			}
			seen[rel] = true
			host, ok := r.overlays[filepath.Join(r.root, filepath.FromSlash(rel))]
			if !ok {
				var err error
				host, err = os.ReadFile(filepath.Join(r.root, filepath.FromSlash(rel)))
				if err != nil {
					r.result.Incomplete = append(r.result.Incomplete, sdk.Incomplete{
						Path: rel, Reason: fmt.Sprintf("cannot read the host text of the syntax tree: %v", err),
					})
					continue
				}
			}
			fset, tree := pkg.Fset, file
			var err error
			if rewritten {
				fset, tree, err = asWritten(host)
			}
			var source sdk.Source
			if err == nil {
				source, err = sourceTree(rel, tree, fset, string(host), r.calls(rel))
			}
			if err != nil {
				r.result.Incomplete = append(r.result.Incomplete, sdk.Incomplete{
					Path: rel, Reason: fmt.Sprintf("cannot expose Go syntax tree: %v", err),
				})
				continue
			}
			r.result.Sources = append(r.result.Sources, source)
		}
	}
}

// calls names what each call of the file rel calls, by where the name of the
// callee starts.
func (r *run) calls(rel string) map[sdk.Position]string {
	calls := map[sdk.Position]string{}
	if fragment := r.fragments[rel]; fragment != nil {
		for _, holder := range fragment.References {
			for _, reference := range holder.References {
				if reference.Kind == referenceCall {
					calls[reference.Span.Start] = reference.To
				}
			}
		}
	}
	return calls
}

// symbolID is the project-stable id: module::owner::name#kind.
func symbolID(kind, module string, parts ...string) string {
	return target(module, parts...) + "#" + kind
}

// target is a kind-less symbol id: module::owner::name.
func target(module string, parts ...string) string {
	return module + "::" + strings.Join(parts, "::")
}

// span covers from..to inside from's file, whose text is src, by the offsets
// of the file as it is read.
func span(fset *token.FileSet, src []byte, from, to token.Pos) sdk.Span {
	at := func(pos token.Pos) sdk.Position { return placed(fset.PositionFor(pos, false), src) }
	return sdk.Span{Start: at(from), End: at(within(fset, from, to))}
}

// within is to, no earlier than from and inside its file. After a syntax error
// the parser can leave an end past the end of the file, which the file set
// would resolve to whichever file follows.
func within(fset *token.FileSet, from, to token.Pos) token.Pos {
	if f := fset.File(from); f != nil {
		to = min(to, token.Pos(f.Base()+f.Size()))
	}
	return max(to, from)
}

// placed is p in the text src as editors count it: a byte order mark stands
// before the first line and is no part of it.
func placed(p token.Position, src []byte) sdk.Position {
	if p.Line == 1 && bytes.HasPrefix(src, []byte("\ufeff")) {
		p.Column -= len("\ufeff")
	}
	return sdk.Position{Line: p.Line, Col: p.Column}
}

func docText(groups ...*ast.CommentGroup) string {
	for _, g := range groups {
		if g != nil {
			if text := strings.TrimSpace(g.Text()); text != "" {
				return text
			}
		}
	}
	return ""
}

// isTestEntry reports a name of go test's entry-point form: one of the
// prefixes not followed by a lowercase letter.
func isTestEntry(name string, prefixes ...string) bool {
	for _, prefix := range prefixes {
		if rest, ok := strings.CutPrefix(name, prefix); ok {
			if r, _ := utf8.DecodeRuneInString(rest); !unicode.IsLower(r) {
				return true
			}
		}
	}
	return false
}
