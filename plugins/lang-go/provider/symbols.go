package provider

import (
	"bytes"
	"encoding/json"
	"fmt"
	"go/ast"
	"go/token"
	"os"
	"path/filepath"
	"reflect"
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

var (
	astNodeType  = reflect.TypeOf((*ast.Node)(nil)).Elem()
	tokenType    = reflect.TypeOf(token.Token(0))
	tokenPosType = reflect.TypeOf(token.Pos(0))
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
						Path: rel, Reason: fmt.Sprintf("cannot read source-AST host text: %v", err),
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
				source, err = sourceAST(rel, tree, fset, string(host))
			}
			if err != nil {
				r.result.Incomplete = append(r.result.Incomplete, sdk.Incomplete{
					Path: rel, Reason: fmt.Sprintf("cannot expose Go source AST: %v", err),
				})
				continue
			}
			r.result.Sources = append(r.result.Sources, source)
		}
	}
}

// sourceAST is the serialized syntax tree of one file, with the byte range of
// each node in the host text.
func sourceAST(rel string, file *ast.File, fset *token.FileSet, host string) (sdk.Source, error) {
	if !utf8.ValidString(host) {
		return sdk.Source{}, fmt.Errorf("host text is not valid UTF-8")
	}
	sourceMap := map[string]sdk.Mapping{}
	value, err := astValue(reflect.ValueOf(file), "", fset, host, sourceMap)
	if err != nil {
		return sdk.Source{}, err
	}
	encoded, err := json.Marshal(value)
	if err != nil {
		return sdk.Source{}, fmt.Errorf("encode Go AST: %w", err)
	}
	return sdk.Source{Path: rel, AST: encoded, Mapping: sourceMap}, nil
}

// astValue serializes a parser node by its real AST fields and maps each node's
// logical JSON Pointer to its original byte range. Parser back-references and
// position fields are deliberately kept out of the AST payload.
func astValue(value reflect.Value, pointer string, fset *token.FileSet, host string, sourceMap map[string]sdk.Mapping) (any, error) {
	if !value.IsValid() {
		return nil, nil
	}
	if value.Kind() == reflect.Interface {
		if value.IsNil() {
			return nil, nil
		}
		return astValue(value.Elem(), pointer, fset, host, sourceMap)
	}
	if value.Kind() == reflect.Pointer {
		if value.IsNil() {
			return nil, nil
		}
		if value.Type().Implements(astNodeType) {
			node := value.Interface().(ast.Node)
			serialized, err := astNodeValue(value.Elem(), pointer, fset, host, sourceMap)
			if err != nil {
				return nil, err
			}
			at, err := astRange(node, fset, host)
			if err != nil {
				return nil, err
			}
			if at != nil {
				rangeValue := *at
				start, end := rangeValue[0], rangeValue[1]
				textPointer := pointer + "/source"
				sourceMap[pointer] = sdk.Mapping{
					Range: &rangeValue, TextPointer: textPointer,
				}
				text := host[start:end]
				sourceMap[textPointer] = sdk.Mapping{
					Range: &rangeValue,
					TextMap: []sdk.TextMapSegment{{
						TextRange:   [2]uint32{0, uint32(len(text))},
						SourceRange: rangeValue,
					}},
				}
				serialized["source"] = text
			}
			return serialized, nil
		}
		return nil, nil
	}
	if value.Type() == tokenPosType {
		return nil, nil
	}
	if value.Type() == tokenType {
		return token.Token(value.Int()).String(), nil
	}
	switch value.Kind() {
	case reflect.Bool:
		return value.Bool(), nil
	case reflect.String:
		return value.String(), nil
	case reflect.Int, reflect.Int8, reflect.Int16, reflect.Int32, reflect.Int64:
		return value.Int(), nil
	case reflect.Uint, reflect.Uint8, reflect.Uint16, reflect.Uint32, reflect.Uint64:
		return value.Uint(), nil
	case reflect.Slice, reflect.Array:
		if value.Kind() == reflect.Slice && value.IsNil() {
			return []any{}, nil
		}
		items := make([]any, value.Len())
		for i := range value.Len() {
			child := pointer + "/" + fmt.Sprint(i)
			item, err := astValue(value.Index(i), child, fset, host, sourceMap)
			if err != nil {
				return nil, err
			}
			items[i] = item
		}
		return items, nil
	case reflect.Struct:
		fields, err := astStructValue(value, pointer, fset, host, sourceMap)
		if err != nil {
			return nil, err
		}
		return fields, nil
	default:
		return nil, nil
	}
}

func astNodeValue(value reflect.Value, pointer string, fset *token.FileSet, host string, sourceMap map[string]sdk.Mapping) (map[string]any, error) {
	kind := value.Type().Name()
	object := map[string]any{"kind": kind}
	fields, err := astStructValue(value, pointer, fset, host, sourceMap)
	if err != nil {
		return nil, err
	}
	for key, field := range fields {
		object[key] = field
	}
	return object, nil
}

func astStructValue(value reflect.Value, pointer string, fset *token.FileSet, host string, sourceMap map[string]sdk.Mapping) (map[string]any, error) {
	object := make(map[string]any, value.NumField())
	typeOf := value.Type()
	for i := 0; i < value.NumField(); i++ {
		fieldType := typeOf.Field(i)
		if fieldType.PkgPath != "" || omitASTField(fieldType.Name, fieldType.Type) {
			continue
		}
		fieldPointer := pointer + "/" + escapePointer(fieldType.Name)
		field, err := astValue(value.Field(i), fieldPointer, fset, host, sourceMap)
		if err != nil {
			return nil, fmt.Errorf("%s.%s: %w", typeOf.Name(), fieldType.Name, err)
		}
		object[fieldType.Name] = field
	}
	return object, nil
}

func omitASTField(name string, fieldType reflect.Type) bool {
	if fieldType == tokenPosType || strings.HasSuffix(name, "Pos") || strings.HasSuffix(name, "End") {
		return true
	}
	switch name {
	case "Obj", "Scope", "Unresolved", "Imports", "File":
		return true
	}
	return false
}

// astRange is where node lies in host, nil for a node with no position. A node
// placed outside host is an error: the tree is not that of host.
func astRange(node ast.Node, fset *token.FileSet, host string) (*[2]uint32, error) {
	if _, ok := node.(*ast.File); ok {
		return &[2]uint32{0, uint32(len(host))}, nil
	}
	if !node.Pos().IsValid() || !node.End().IsValid() {
		return nil, nil
	}
	start := fset.PositionFor(node.Pos(), false).Offset
	end := fset.PositionFor(node.End(), false).Offset
	if start < 0 || end < start || end > len(host) ||
		!hostIsBoundary(host, start) || !hostIsBoundary(host, end) {
		return nil, fmt.Errorf("%T lies at %d..%d, outside the text", node, start, end)
	}
	return &[2]uint32{uint32(start), uint32(end)}, nil
}

func hostIsBoundary(host string, offset int) bool {
	return offset >= 0 && offset <= len(host) && (offset == len(host) || utf8.RuneStart(host[offset]))
}

func escapePointer(value string) string {
	return strings.ReplaceAll(strings.ReplaceAll(value, "~", "~0"), "/", "~1")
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
