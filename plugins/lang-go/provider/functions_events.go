package provider

import (
	"go/ast"
	"go/constant"
	"go/token"
	"go/types"
	"slices"
	"strings"

	"github.com/siyul-park/lighthouse/plugins/lang-go/sdk"
)

type eventWalker struct {
	*unit
	found []sdk.Event
}

// The kinds of body events, as the protocol names them.
const (
	eventErrorCompare = "error-compare"
	eventErrorAssert  = "error-assert"
	eventErrorFormat  = "error-format"
)

// errorType is the predeclared `error`.
var errorType = types.Universe.Lookup("error").Type()

func (w *eventWalker) visit(n ast.Node) bool {
	switch n := n.(type) {
	case *ast.CallExpr:
		if isFmtErrorf(n, w.info()) {
			w.errorf(n)
		}
	case *ast.BinaryExpr:
		w.binary(n)
	case *ast.SwitchStmt:
		w.switchOn(n)
	case *ast.TypeAssertExpr:
		w.assert(n)
	case *ast.TypeSwitchStmt:
		w.typeSwitch(n)
	}
	return true
}

// errorf states a fmt.Errorf that formats an error: the detail is the verbs of
// its error arguments. The format is read as the compiler folded it, so a
// constant or a concatenation counts and anything else is skipped.
func (w *eventWalker) errorf(n *ast.CallExpr) {
	if len(n.Args) < 2 {
		return
	}
	value := w.info().Types[n.Args[0]].Value
	if value == nil || value.Kind() != constant.String {
		return
	}
	verbs, ok := formatVerbs(constant.StringVal(value))
	if !ok {
		return
	}
	var formatted []string
	for i, arg := range n.Args[1:] {
		if i < len(verbs) && hasErrorMethod(w.info().TypeOf(arg)) {
			formatted = append(formatted, "%"+string(verbs[i]))
		}
	}
	if len(formatted) > 0 {
		w.add(sdk.Event{Kind: eventErrorFormat, Detail: strings.Join(formatted, " ")}, n.Pos(), n.End())
	}
}

// binary states == and != between an error and anything but nil.
func (w *eventWalker) binary(n *ast.BinaryExpr) {
	if n.Op != token.EQL && n.Op != token.NEQ {
		return
	}
	info := w.info()
	x, y := info.Types[n.X], info.Types[n.Y]
	if x.IsNil() || y.IsNil() || !(isError(x.Type) || isError(y.Type)) {
		return
	}
	operand := n.X
	if !isError(x.Type) {
		operand = n.Y
	}
	w.compare(n.Pos(), n.End(), operand, n.X, n.Y)
}

// switchOn states a switch on an error that has a case other than nil.
func (w *eventWalker) switchOn(n *ast.SwitchStmt) {
	if n.Tag == nil || !isError(w.info().TypeOf(n.Tag)) {
		return
	}
	operands := []ast.Expr{n.Tag}
	for _, stmt := range n.Body.List {
		clause, ok := stmt.(*ast.CaseClause)
		if !ok {
			continue
		}
		for _, expr := range clause.List {
			if !w.info().Types[expr].IsNil() {
				operands = append(operands, expr)
			}
		}
	}
	if len(operands) > 1 {
		w.compare(n.Tag.Pos(), n.Tag.End(), n.Tag, operands...)
	}
}

// compare states a comparison of operands, of which detail is the error.
func (w *eventWalker) compare(from, to token.Pos, detail ast.Expr, operands ...ast.Expr) {
	names := make([]string, len(operands))
	named := false
	for i, operand := range operands {
		names[i] = w.variable(operand)
		named = named || names[i] != ""
	}
	if !named {
		names = nil
	}
	w.add(sdk.Event{Kind: eventErrorCompare, Detail: w.text(detail), Operands: names}, from, to)
}

// variable is the qualified name of the package-level variable e names, or "".
func (w *eventWalker) variable(e ast.Expr) string {
	var id *ast.Ident
	switch x := unparen(e).(type) {
	case *ast.Ident:
		id = x
	case *ast.SelectorExpr:
		id = x.Sel
	default:
		return ""
	}
	v, ok := w.info().Uses[id].(*types.Var)
	if !ok || v.Pkg() == nil || v.Parent() != v.Pkg().Scope() {
		return ""
	}
	if name, ok := w.res.object(v); ok {
		return name
	}
	return target(v.Pkg().Path(), v.Name())
}

// assert states x.(T) on an error x.
func (w *eventWalker) assert(n *ast.TypeAssertExpr) {
	if n.Type == nil || !isError(w.info().TypeOf(n.X)) {
		return
	}
	asserts := hasErrorMethod(w.info().TypeOf(n.Type))
	w.add(sdk.Event{Kind: eventErrorAssert, Detail: w.text(n.Type), AssertsError: &asserts}, n.Pos(), n.End())
}

// typeSwitch states a type switch on an error.
func (w *eventWalker) typeSwitch(n *ast.TypeSwitchStmt) {
	var guard ast.Expr
	switch s := n.Assign.(type) {
	case *ast.ExprStmt:
		guard = s.X
	case *ast.AssignStmt:
		if len(s.Rhs) == 1 {
			guard = s.Rhs[0]
		}
	}
	assert, ok := guard.(*ast.TypeAssertExpr)
	if !ok || !isError(w.info().TypeOf(assert.X)) {
		return
	}
	w.add(sdk.Event{Kind: eventErrorAssert, Detail: w.text(assert.X)}, assert.Pos(), assert.End())
}

func (w *eventWalker) add(event sdk.Event, from, to token.Pos) {
	event.Span = span(w.fset, from, to)
	w.found = append(w.found, event)
}

// text is the source of a node.
func (w *eventWalker) text(n ast.Node) string {
	start := w.fset.PositionFor(n.Pos(), false).Offset
	end := w.fset.PositionFor(n.End(), false).Offset
	if start < 0 || end > len(w.src) || start > end {
		return ""
	}
	return string(w.src[start:end])
}

// events are the places a body compares or asserts on an error, or formats
// one into another.
func (u *unit) events(d *ast.FuncDecl) []sdk.Event {
	if d.Body == nil {
		return nil
	}
	w := &eventWalker{unit: u}
	ast.Inspect(d.Body, w.visit)
	slices.SortStableFunc(w.found, func(a, b sdk.Event) int {
		if a.Span.Start.Line != b.Span.Start.Line {
			return a.Span.Start.Line - b.Span.Start.Line
		}
		return a.Span.Start.Col - b.Span.Start.Col
	})
	return w.found
}

// hasErrorMethod reports whether the type has the method `Error() string`.
func hasErrorMethod(t types.Type) bool {
	return t != nil && types.Implements(t, errorType.Underlying().(*types.Interface))
}

// isFmtErrorf reports a call of fmt.Errorf.
func isFmtErrorf(n *ast.CallExpr, info *types.Info) bool {
	sel, ok := n.Fun.(*ast.SelectorExpr)
	if !ok {
		return false
	}
	fn, ok := info.Uses[sel.Sel].(*types.Func)
	return ok && fn.Pkg() != nil && fn.Pkg().Path() == "fmt" && fn.Name() == "Errorf"
}

// formatVerbs are the verbs of a printf format in argument order, `*` widths
// counted as arguments; false when the format indexes its arguments.
func formatVerbs(format string) ([]rune, bool) {
	var verbs []rune
	runes := []rune(format)
	for i := 0; i < len(runes); i++ {
		if runes[i] != '%' {
			continue
		}
		i++
		for i < len(runes) && strings.ContainsRune("+-# 0123456789.*[", runes[i]) {
			switch runes[i] {
			case '[':
				return nil, false
			case '*':
				verbs = append(verbs, '*')
			}
			i++
		}
		if i >= len(runes) {
			break
		}
		if runes[i] != '%' {
			verbs = append(verbs, runes[i])
		}
	}
	return verbs, true
}
