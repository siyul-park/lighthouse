package provider

import (
	"bytes"
	"go/ast"
	"go/parser"
	"go/scanner"
	"go/token"
	"go/types"
	"path"
	"reflect"
	"slices"
	"strconv"
	"strings"

	"github.com/siyul-park/lighthouse/plugins/lang-go/sdk"
	"golang.org/x/tools/go/packages"
)

// unit is one requested file together with the package that type-checked it
// and the fragment being built from it.
type unit struct {
	// snippet is the region the file is compiled for, if any.
	snippet *snippet
	// small says that an interface of one method is stated too.
	small bool
	rel   string
	file  *ast.File
	pkg   *packages.Package
	fset  *token.FileSet
	src   []byte
	res   *resolver
	frag  *sdk.Fragment

	module   string
	testOf   string
	main     bool
	internal bool
	test     bool
	seen     map[referenceKey]bool
	blocks   []declBlock
	// lines are where the lines of src start, when the parser read another file
	// in its place, as cgo writes one; nil when it read src.
	lines []int
	// ends are where the declarations of such a file end in src, by where the
	// written file ends them: a name cgo replaced is as long in neither.
	ends map[token.Pos]sdk.Position
}

// referenceKey identifies an emitted reference: the same relation at another
// place is another reference.
type referenceKey struct {
	kind, to string
	from     sdk.Node
	span     sdk.Span
}

// reference is the target of a use and the identifier that names it; external
// says the target is declared outside the project.
type reference struct {
	to        string
	span      sdk.Span
	external  bool
	arguments []sdk.Argument
}

func newUnit(rel string, file *ast.File, pkg *packages.Package, src []byte, res *resolver) *unit {
	dir := path.Dir(rel)
	u := &unit{
		rel:      rel,
		file:     file,
		pkg:      pkg,
		fset:     pkg.Fset,
		src:      src,
		res:      res,
		frag:     emptyFragment(sdk.FileInfo{Path: rel}),
		module:   dir,
		main:     file.Name.Name == "main",
		internal: hasComponent(dir, "internal"),
		test:     strings.HasSuffix(rel, "_test.go"),
		seen:     map[referenceKey]bool{},
	}
	if _, rewritten := sourceFile(pkg, file); rewritten {
		u.lines = []int{0}
		for at, b := range src {
			if b == '\n' {
				u.lines = append(u.lines, at+1)
			}
		}
		u.ends = u.sourceEnds()
	}
	if u.test && strings.HasSuffix(file.Name.Name, "_test") {
		u.module = dir + moduleSuffixTest
		u.testOf = dir
	}
	u.frag.Modules = []sdk.Module{{Path: u.module, Name: file.Name.Name, TestOf: u.testOf}}
	return u
}

// place makes the unit that of a region: it declares in the region's module,
// and positions are those of the region's text.
func (u *unit) place(s *snippet) {
	u.snippet = s
	if s.module != "" {
		u.module = s.module
		u.frag.Modules[0].Path = s.module
	}
}

// sourceEnds pairs each declaration of the file cgo wrote with the one of src
// that starts where it does, and gives the end src has for it.
func (u *unit) sourceEnds() map[token.Pos]sdk.Position {
	type start struct {
		offset int
		kind   reflect.Type
	}
	declarations := func(file *ast.File, found func(ast.Node)) {
		ast.Inspect(file, func(n ast.Node) bool {
			switch n.(type) {
			case *ast.FuncDecl, *ast.GenDecl, *ast.TypeSpec, *ast.ValueSpec, *ast.Field:
				found(n)
			}
			return true
		})
	}
	// What src cannot be parsed into is not paired.
	fset, parsed, _ := asWritten(u.src)
	written := map[start]sdk.Position{}
	declarations(parsed, func(n ast.Node) {
		at := start{fset.PositionFor(n.Pos(), false).Offset, reflect.TypeOf(n)}
		written[at] = placed(fset.Position(n.End()), u.src)
	})
	ends := map[token.Pos]sdk.Position{}
	declarations(u.file, func(n ast.Node) {
		offset, held := u.offset(n.Pos())
		if end, ok := written[start{offset, reflect.TypeOf(n)}]; held && ok {
			ends[n.End()] = end
		}
	})
	return ends
}

// position is where pos lies. A file read as written is placed by its own
// offsets, whatever a line directive says; one that cgo wrote by its line
// directives, which lead back to src; a region by the line of its text, after
// the head of the plugin's own.
func (u *unit) position(pos token.Pos) sdk.Position {
	if s := u.snippet; s != nil {
		p := u.fset.PositionFor(pos, false)
		return sdk.Position{Line: p.Line - bytes.Count(s.text[:s.head], []byte("\n")), Col: p.Column}
	}
	if end, ok := u.ends[pos]; ok {
		return end
	}
	return placed(u.fset.PositionFor(pos, u.lines != nil), u.src)
}

// offset is where pos lies in src, and false when it lies outside it. The
// offsets of a file written in place of src are not those of src: there the
// line directives lead back to it.
func (u *unit) offset(pos token.Pos) (int, bool) {
	if u.lines == nil {
		at := u.fset.PositionFor(pos, false).Offset
		return at, at >= 0 && at <= len(u.src)
	}
	p := u.fset.Position(pos)
	if p.Filename != u.fset.Position(u.file.Package).Filename || p.Line < 1 || p.Line > len(u.lines) || p.Column < 1 {
		return 0, false
	}
	at := u.lines[p.Line-1] + p.Column - 1
	return at, at <= len(u.src)
}

// span covers from..to of the unit's file.
func (u *unit) span(from, to token.Pos) sdk.Span {
	return sdk.Span{Start: u.position(from), End: u.position(within(u.fset, from, to))}
}

// fragment collects the symbols, references, function summaries and test cases of
// the file, plus its comments.
func (u *unit) fragment() *sdk.Fragment {
	u.imports()
	for _, decl := range u.file.Decls {
		switch d := decl.(type) {
		case *ast.FuncDecl:
			u.function(d)
		case *ast.GenDecl:
			u.general(d)
			u.block(d)
		}
	}
	u.publishBlocks()
	if u.snippet != nil {
		u.unresolved()
	}
	u.comments()
	return u.frag
}

// imports emits a reference for every import spec, with the span of the spec as
// written: the optional name and the path.
func (u *unit) imports() {
	from := sdk.Node{Module: u.module}
	for _, spec := range u.file.Imports {
		path, err := strconv.Unquote(spec.Path.Value)
		if err != nil || path == "C" {
			continue
		}
		pkgPath := path
		if imported, ok := u.pkg.Imports[path]; ok {
			pkgPath = imported.PkgPath
		}
		at := u.span(spec.Pos(), spec.End())
		if s := u.snippet; s != nil {
			// A region in a package of the project has no imports of its own,
			// and one the plugin added for it stands at its start.
			if s.shared {
				continue
			}
			if u.fset.File(spec.Pos()).Offset(spec.Pos()) < s.head {
				at = sdk.Span{Start: sdk.Position{Line: 1, Col: 1}, End: sdk.Position{Line: 1, Col: 1}}
			}
		}
		u.referenceAt(referenceImport, from, reference{
			to:       u.res.importPath(pkgPath),
			span:     at,
			external: u.res.outside(pkgPath),
		})
	}
}

// comments reports every comment of the file, in source order.
func (u *unit) comments() {
	end := 0
	for _, group := range u.file.Comments {
		for _, c := range group.List {
			// A line directive of a file cgo wrote can lead back to a comment
			// that was reported already.
			if at, length, held := u.commentBytes(c); held && at >= end {
				end = at + length
				u.frag.Comments = append(u.frag.Comments, u.span(c.Slash, c.Slash+token.Pos(length)))
			}
		}
	}
}

func (u *unit) function(d *ast.FuncDecl) {
	name := d.Name.Name
	if name == "_" {
		return
	}
	doc := docText(d.Doc)
	if d.Recv == nil {
		kind := kindFunction
		if u.test && isTestEntry(name, testEntryPrefixes...) {
			kind = kindTest
		}
		idName := name
		if name == "init" {
			idName = "init:" + path.Base(u.rel) + ":" + strconv.Itoa(u.position(d.Pos()).Line)
		}
		id := symbolID(kind, u.module, idName)
		u.symbol(sdk.Symbol{ID: id, Kind: kind, Name: name, Owner: "", Doc: doc, Body: u.body(d)}, d.Pos(), d.End(), u.extent(d))
		u.summarize(d, id)
		return
	}
	owner := u.receiverType(d)
	if owner == "" {
		return
	}
	id := symbolID(kindMethod, u.module, owner, name)
	u.symbol(sdk.Symbol{ID: id, Kind: kindMethod, Name: name, Owner: symbolID(kindType, u.module, owner), Doc: doc, Body: u.body(d)}, d.Pos(), d.End(), u.extent(d))
	u.summarize(d, id)
}

// body is where the body of a function starts, at its `{`; it ends where the
// declaration does.
func (u *unit) body(d *ast.FuncDecl) *sdk.Position {
	if d.Body == nil {
		return nil
	}
	at := u.position(d.Body.Lbrace)
	return &at
}

// summarize records the function summary and the references of the body.
func (u *unit) summarize(d *ast.FuncDecl, id string) {
	if d.Body == nil {
		return
	}
	occurrences := u.usages(d)
	u.siteReferences(id, occurrences)
	f := newFlow(d, u.info(), u.res)
	ast.Walk(f, d.Body)
	params, returns := signature(d.Type)
	implementation, pending := u.implementation(d)
	u.frag.Functions = append(u.frag.Functions, sdk.FunctionSummary{
		Symbol:         id,
		MaxNesting:     f.deepest,
		Statements:     f.count,
		TopLevel:       statementCount(d.Body.List),
		Params:         params,
		Returns:        returns,
		Tokens:         u.tokens(d.Body),
		Flow:           f.events,
		ForwardsTo:     forwardTarget(d, u.info(), u.res),
		Signature:      u.signature(d),
		Events:         u.events(d),
		Implementation: implementation,
		Pending:        pending,
		Constructs:     u.constructs(d),
	})
}

// usages are the places a body uses something.
func (u *unit) usages(d *ast.FuncDecl) []occurrence {
	w := &uses{
		res:     u.res,
		info:    u.info(),
		handled: map[ast.Node]bool{},
		written: map[ast.Node]bool{},
	}
	ast.Walk(w, d.Body)
	return w.all
}

// siteReferences emits a reference for every place a function uses something, each
// with the span of the identifier that names the target.
func (u *unit) siteReferences(from string, occurrences []occurrence) {
	for _, use := range occurrences {
		span := u.span(use.at.Pos(), use.at.End())
		u.referenceAt(use.kind, sdk.Node{Symbol: from}, reference{to: use.to, span: span, external: use.external, arguments: u.arguments(use.args, use.params)})
	}
}

// arguments states the arguments of a call: whether each is a constant
// (named constants too, as go/types evaluates them), the span of a function
// literal and the parameter it is bound to.
func (u *unit) arguments(args []ast.Expr, params []string) []sdk.Argument {
	if len(args) == 0 {
		return nil
	}
	out := make([]sdk.Argument, len(args))
	for i, arg := range args {
		if tv, ok := u.info().Types[arg]; ok && tv.Value != nil {
			out[i].Constant = true
		}
		if lit, ok := ast.Unparen(arg).(*ast.FuncLit); ok {
			s := u.span(lit.Pos(), lit.End())
			out[i].Function = &s
		}
		if i < len(params) {
			out[i].Parameter = params[i]
		}
	}
	return out
}

// tokens counts the leaf tokens of a body, comments and the semicolons the
// scanner inserts excluded.
func (u *unit) tokens(body *ast.BlockStmt) int {
	start, opened := u.offset(body.Lbrace)
	end, closed := u.offset(body.Rbrace)
	if !opened || !closed || end >= len(u.src) || start > end {
		return 0
	}
	text := u.src[start : end+1]
	fset := token.NewFileSet()
	var s scanner.Scanner
	s.Init(fset.AddFile("", fset.Base(), len(text)), text, nil, 0)
	n := 0
	for {
		_, tok, lit := s.Scan()
		if tok == token.EOF {
			return n
		}
		if tok == token.SEMICOLON && lit == "\n" {
			continue
		}
		n++
	}
}

// receiverType names the type a method belongs to: the declared type behind
// aliases, pointers and type arguments.
func (u *unit) receiverType(d *ast.FuncDecl) string {
	if fn, ok := u.info().Defs[d.Name].(*types.Func); ok {
		if sig, ok := fn.Type().(*types.Signature); ok && sig.Recv() != nil {
			if owner, ok := namedType(sig.Recv().Type()); ok {
				return owner.Name()
			}
		}
	}
	return baseName(d.Recv.List[0].Type)
}

func (u *unit) general(d *ast.GenDecl) {
	for _, spec := range d.Specs {
		switch s := spec.(type) {
		case *ast.TypeSpec:
			u.typeSpec(s, d)
		case *ast.ValueSpec:
			kind := kindVar
			if d.Tok == token.CONST {
				kind = kindConst
			}
			if kind == kindVar && named(s.Names) == 0 {
				u.blank(s, d)
				continue
			}
			// A spec that declares one name beside blanks (`v, _ = f()`) has
			// that name's declaration to itself.
			var extent *sdk.Span
			if named(s.Names) == 1 {
				extent = u.specExtent(d, s)
			}
			for i, name := range s.Names {
				if name.Name == "_" {
					continue
				}
				id := symbolID(kind, u.module, name.Name)
				u.symbol(sdk.Symbol{ID: id, Kind: kind, Name: name.Name, Owner: "", Doc: docText(s.Doc, d.Doc)}, name.Pos(), s.End(), extent)
				if kind == kindVar {
					u.initializer(id, initializersOf(s, i))
				}
			}
		}
	}
}

// blank records a package variable spec that names nothing (`var _ I = T{}`).
// It is a declaration like `init`, and a package has several of them, so its
// id carries the file and line of the spec.
func (u *unit) blank(s *ast.ValueSpec, d *ast.GenDecl) {
	var extent *sdk.Span
	if len(s.Names) == 1 {
		extent = u.specExtent(d, s)
	}
	line := u.position(s.Pos()).Line
	id := symbolID(kindVar, u.module, "_:"+path.Base(u.rel)+":"+strconv.Itoa(line))
	u.symbol(sdk.Symbol{ID: id, Kind: kindVar, Name: "_", Owner: "", Doc: docText(s.Doc, d.Doc)}, s.Names[0].Pos(), s.End(), extent)
	u.initializer(id, s.Values)
}

// initializer records what the initializer of a package variable uses, as
// references of the variable: a function named in a table of handlers is used there.
func (u *unit) initializer(from string, values []ast.Expr) {
	w := &uses{
		res:     u.res,
		info:    u.info(),
		handled: map[ast.Node]bool{},
		written: map[ast.Node]bool{},
	}
	for _, value := range values {
		ast.Walk(w, value)
	}
	u.siteReferences(from, w.all)
}

func (u *unit) typeSpec(s *ast.TypeSpec, d *ast.GenDecl) {
	name := s.Name.Name
	if name == "_" {
		return
	}
	kind := kindType
	if _, ok := s.Type.(*ast.InterfaceType); ok {
		kind = kindInterface
	}
	id := symbolID(kind, u.module, name)
	sym := sdk.Symbol{ID: id, Kind: kind, Name: name, Owner: "", Doc: docText(s.Doc, d.Doc)}
	u.methodSet(&sym, s.Name)
	switch s.Type.(type) {
	case *ast.StructType, *ast.InterfaceType:
	default:
		// A defined type or an alias: the type it is written with.
		sym.TypeRef = u.fieldType(s.Type)
	}
	u.symbol(sym, s.Pos(), s.End(), u.specExtent(d, s))
	switch t := s.Type.(type) {
	case *ast.StructType:
		u.fields(t, name, id)
	case *ast.InterfaceType:
		u.interfaceMethods(t, name, id)
	}
}

// methodSet states what the host needs to settle which types satisfy which
// interfaces of the project: the keys of the methods a type provides, the keys
// an interface requires, and whether the host states a type that satisfies it as implementing it.
func (u *unit) methodSet(sym *sdk.Symbol, name *ast.Ident) {
	obj, ok := u.info().Defs[name].(*types.TypeName)
	if !ok || obj.IsAlias() {
		return
	}
	named, ok := obj.Type().(*types.Named)
	if !ok {
		return
	}
	if _, isInterface := named.Underlying().(*types.Interface); !isInterface {
		sym.Provides = providedKeys(named)
		return
	}
	iface, ok := candidate(named)
	if !ok {
		return
	}
	sym.Requires = requiredKeys(iface)
	sym.Implementable = iface.NumMethods() > 1 || (iface.NumMethods() == 1 && u.small)
}

func (u *unit) fields(t *ast.StructType, owner, ownerID string) {
	for _, field := range t.Fields.List {
		doc := docText(field.Doc)
		optional, ref := u.optional(field), u.fieldType(field.Type)
		if len(field.Names) == 0 {
			name := baseName(field.Type)
			if name != "" && name != "_" {
				id := symbolID(kindField, u.module, owner, name)
				u.symbol(sdk.Symbol{ID: id, Kind: kindField, Name: name, Owner: ownerID, Doc: doc, Optional: optional, TypeRef: ref, Embedded: true}, field.Pos(), field.End(), u.extent(field))
			}
			continue
		}
		for _, name := range field.Names {
			if name.Name == "_" {
				continue
			}
			id := symbolID(kindField, u.module, owner, name.Name)
			var extent *sdk.Span
			if len(field.Names) == 1 {
				extent = u.extent(field)
			}
			u.symbol(sdk.Symbol{ID: id, Kind: kindField, Name: name.Name, Owner: ownerID, Doc: doc, Optional: optional, TypeRef: ref}, name.Pos(), field.End(), extent)
		}
	}
}

// optional reports whether a caller may leave the field out: its zero value is
// nil (a pointer, slice, map, function, channel or interface). A field typed
// by a type parameter is not: its constraint says nothing about the value.
func (u *unit) optional(field *ast.Field) bool {
	t := u.info().TypeOf(field.Type)
	if t == nil {
		return false
	}
	if _, generic := types.Unalias(t).(*types.TypeParam); generic {
		return false
	}
	switch t.Underlying().(type) {
	case *types.Pointer, *types.Slice, *types.Map, *types.Signature, *types.Chan, *types.Interface:
		return true
	}
	return false
}

func (u *unit) interfaceMethods(t *ast.InterfaceType, owner, ownerID string) {
	for _, method := range t.Methods.List {
		for _, name := range method.Names {
			id := symbolID(kindMethod, u.module, owner, name.Name)
			var extent *sdk.Span
			if len(method.Names) == 1 {
				extent = u.extent(method)
			}
			u.symbol(sdk.Symbol{ID: id, Kind: kindMethod, Name: name.Name, Owner: ownerID, Doc: docText(method.Doc)}, name.Pos(), method.End(), extent)
		}
	}
}

// symbol records a declaration: sym carries what the caller knows (identity,
// kind, name, owner, doc, optional); the rest is the unit's.
func (u *unit) symbol(sym sdk.Symbol, from, to token.Pos, extent *sdk.Span) {
	sym.Visibility = u.visibility(sym.Name)
	sym.File = u.rel
	sym.Span = u.span(from, to)
	sym.Extent = extent
	u.frag.Symbols = append(u.frag.Symbols, sym)
}

// referenceAt emits a reference once per distinct relation and place.
func (u *unit) referenceAt(kind string, from sdk.Node, to reference) {
	u.referenceAs(kind, from, to, resolutionSemantic)
}

// referenceAs emits a reference whose target is as reliable as resolution says.
func (u *unit) referenceAs(kind string, from sdk.Node, to reference, resolution string) {
	key := referenceKey{kind: kind, from: from, to: to.to, span: to.span}
	if u.seen[key] {
		return
	}
	u.seen[key] = true
	u.frag.Hold(from, sdk.Reference{
		Kind: kind, To: to.to, Resolution: resolution, Span: to.span, External: to.external, Arguments: to.arguments,
	})
}

// visibility follows Go's capitalization, tightened by where the symbol
// lives: nothing of a main package is importable and symbols under an
// internal directory are exported only inside the project.
func (u *unit) visibility(name string) string {
	return visibilityOf(name, u.main, u.internal)
}

func (u *unit) info() *types.Info {
	return u.pkg.TypesInfo
}

// visibilityOf is the visibility of a declaration of a main package or of a
// path with an internal component.
func visibilityOf(name string, main, internal bool) string {
	switch {
	case main || !ast.IsExported(name):
		return visibilityPrivate
	case internal:
		return visibilityInternal
	default:
		return visibilityPublic
	}
}

// baseName is the identifier a type expression names, behind pointers,
// parentheses, type arguments and package qualifiers.
func baseName(e ast.Expr) string {
	for {
		switch t := e.(type) {
		case *ast.Ident:
			return t.Name
		case *ast.StarExpr:
			e = t.X
		case *ast.ParenExpr:
			e = t.X
		case *ast.IndexExpr:
			e = t.X
		case *ast.IndexListExpr:
			e = t.X
		case *ast.SelectorExpr:
			return t.Sel.Name
		default:
			return ""
		}
	}
}

// initializersOf are the expressions that give the i-th name of a spec its
// value: its own, or all of them when one call initializes several names.
func initializersOf(s *ast.ValueSpec, i int) []ast.Expr {
	if len(s.Values) == len(s.Names) {
		return s.Values[i : i+1]
	}
	if i == 0 {
		return s.Values
	}
	return nil
}

func hasComponent(dir, name string) bool {
	return slices.Contains(strings.Split(dir, "/"), name)
}

// named counts the identifiers that are not blank.
func named(names []*ast.Ident) int {
	count := 0
	for _, name := range names {
		if name.Name != "_" {
			count++
		}
	}
	return count
}

// asWritten parses src itself, for a file the go command compiles another in
// place of: the positions of this tree are offsets of src.
func asWritten(src []byte) (*token.FileSet, *ast.File, error) {
	fset := token.NewFileSet()
	file, err := parser.ParseFile(fset, "", src, parser.ParseComments|parser.SkipObjectResolution)
	return fset, file, err
}
