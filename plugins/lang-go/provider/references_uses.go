package provider

import (
	"go/ast"
	"go/token"
	"go/types"
)

// uses collects what one function body calls and references, resolved
// through go/types, in order of first use.
type uses struct {
	res     *resolver
	info    *types.Info
	handled map[ast.Node]bool
	// written are the identifiers an assignment, an increment or a range sets.
	written map[ast.Node]bool
	all     []occurrence
	// current is the call whose callee is being recorded, params the
	// parameters its own arguments are bound to.
	current *ast.CallExpr
	params  []string
	// joined are the arguments of the calls that call a call: f(a)(b) names f, and b is among its arguments.
	joined map[*ast.CallExpr][]ast.Expr
}

// occurrence is a use at one place: the identifier that names the target.
// external says the target is declared outside the project; such a call is a
// reference of its place and none of the distinct uses of the body.
type occurrence struct {
	usage
	at       ast.Node
	external bool
	// args are the arguments of a call reference, params the parameters the
	// first of them are bound to.
	args   []ast.Expr
	params []string
}

type usage struct {
	kind string
	to   string
}

func (w *uses) Visit(n ast.Node) ast.Visitor {
	switch n := n.(type) {
	case *ast.CallExpr:
		w.call(n)
	case *ast.SelectorExpr:
		if w.handled[n] {
			return w
		}
		w.selector(n, referenceRead)
		ast.Walk(w, n.X)
		return nil
	case *ast.Ident:
		if !w.handled[n] {
			w.ident(n, referenceRead)
		}
	case *ast.AssignStmt:
		for _, left := range n.Lhs {
			w.assigned(left)
		}
	case *ast.IncDecStmt:
		w.assigned(n.X)
	case *ast.RangeStmt:
		if n.Tok == token.ASSIGN {
			w.assigned(n.Key)
			w.assigned(n.Value)
		}
	case *ast.CompositeLit:
		w.literal(n)
	case *ast.FuncLit:
		ast.Walk(w, n.Body)
		return nil
	}
	return w
}

// call records the callee of a call, or of a conversion, and marks it so the
// walk does not count it a second time as a plain reference.
func (w *uses) call(n *ast.CallExpr) {
	w.current, w.params = n, w.bound(n)
	defer func() { w.current, w.params = nil, nil }()
	if inner, ok := ast.Unparen(callee(n.Fun)).(*ast.CallExpr); ok {
		if w.joined == nil {
			w.joined = map[*ast.CallExpr][]ast.Expr{}
		}
		w.joined[inner] = append(append([]ast.Expr{}, n.Args...), w.joined[n]...)
	}
	switch f := callee(n.Fun).(type) {
	case *ast.Ident:
		w.handled[f] = true
		w.ident(f, referenceCall)
	case *ast.SelectorExpr:
		w.handled[f] = true
		w.handled[f.Sel] = true
		w.selector(f, referenceCall)
	}
}

func (w *uses) ident(id *ast.Ident, kind string) {
	if obj := w.info.Uses[id]; obj != nil {
		w.object(obj, kind, id)
	}
}

func (w *uses) selector(n *ast.SelectorExpr, kind string) {
	s := w.info.Selections[n]
	if s == nil {
		if obj := w.info.Uses[n.Sel]; obj != nil {
			w.object(obj, kind, n.Sel)
		}
		return
	}
	switch s.Kind() {
	case types.FieldVal:
		if owner, ok := holder(s); ok {
			w.field(owner, s.Obj(), n.Sel)
		}
	default:
		fn, ok := s.Obj().(*types.Func)
		if !ok {
			return
		}
		to, ok := w.res.function(fn)
		if !ok {
			w.outside(kind, fn, s.Recv(), n.Sel)
			return
		}
		w.add(kind, to, n.Sel)
	}
}

// literal records the fields a keyed struct literal sets.
func (w *uses) literal(n *ast.CompositeLit) {
	tv, ok := w.info.Types[n]
	if !ok {
		return
	}
	owner, ok := namedType(tv.Type)
	if !ok {
		return
	}
	for _, element := range n.Elts {
		kv, ok := element.(*ast.KeyValueExpr)
		if !ok {
			continue
		}
		key, ok := kv.Key.(*ast.Ident)
		if !ok {
			continue
		}
		if field, ok := w.info.Uses[key].(*types.Var); ok && field.IsField() {
			w.handled[key] = true
			w.field(owner, field, key)
		}
	}
}

// object records a use of a package-level object or method: a call stays a
// call only for functions and methods.
func (w *uses) object(obj types.Object, kind string, at ast.Node) {
	to, ok := w.res.object(obj)
	if !ok {
		switch obj := obj.(type) {
		case *types.Func:
			w.outside(kind, obj, nil, at)
		case *types.Builtin:
			w.outsideName(kind, obj.Name(), at)
		}
		return
	}
	if _, fn := obj.(*types.Func); !fn {
		kind = w.plain(obj, at)
	}
	w.add(kind, to, at)
}

// outside records a call of a function or method that is declared outside the
// project, by the name a rule matches: `<package path>::<name>` and
// `<package path>::<type>::<name>`, the type the method is called on.
func (w *uses) outside(kind string, fn *types.Func, on types.Type, at ast.Node) {
	if kind != referenceCall || (fn.Pkg() != nil && w.res.inProject(fn.Pkg())) {
		return
	}
	w.outsideName(kind, w.res.qualified(fn.Origin(), on), at)
}

// outsideName records a call whose target is named and declared outside the
// project.
func (w *uses) outsideName(kind, to string, at ast.Node) {
	if kind == referenceCall {
		w.all = append(w.all, occurrence{usage: usage{kind, to}, at: at, external: true, args: w.arguments(), params: w.params})
	}
}

func (w *uses) field(owner *types.TypeName, field types.Object, at ast.Node) {
	if to, ok := w.res.field(owner, field); ok {
		w.add(w.plain(field, at), to, at)
	}
}

// plain is the kind of a use of a variable, constant, type or field that is
// not a call: a type is used as a type, what an assignment sets is written,
// anything else is read.
func (w *uses) plain(obj types.Object, at ast.Node) string {
	if w.written[at] {
		return referenceWrite
	}
	if _, ok := obj.(*types.TypeName); ok {
		return referenceType
	}
	return referenceRead
}

// assigned marks the identifier that an assignment sets: the name itself or
// the selected field, not what a longer expression reads on the way.
func (w *uses) assigned(e ast.Expr) {
	switch e := ast.Unparen(e).(type) {
	case *ast.Ident:
		w.written[e] = true
	case *ast.SelectorExpr:
		w.written[e.Sel] = true
	}
}

// add records an occurrence of a use, with the arguments of the call it is.
func (w *uses) add(kind, to string, at ast.Node) {
	u := usage{kind, to}
	use := occurrence{usage: u, at: at}
	if kind == referenceCall {
		use.args, use.params = w.arguments(), w.params
	}
	w.all = append(w.all, use)
}

// bound names the parameter of n's callee that each argument of n is bound
// to, as go/types records the signature of the call: "" for the receiver of a
// method expression, for a parameter with no name, and for a call whose one
// argument is a tuple that binds several.
func (w *uses) bound(n *ast.CallExpr) []string {
	callee := w.info.TypeOf(n.Fun)
	if callee == nil {
		return nil
	}
	sig, ok := callee.Underlying().(*types.Signature)
	if !ok || sig.Params().Len() == 0 {
		return nil
	}
	if len(n.Args) == 1 {
		if _, tuple := w.info.TypeOf(n.Args[0]).(*types.Tuple); tuple {
			return nil
		}
	}
	receiver := w.methodExpression(n.Fun)
	names := make([]string, len(n.Args))
	for i := range names {
		at := i
		if sig.Variadic() {
			at = min(at, sig.Params().Len()-1)
		}
		if at >= sig.Params().Len() || (receiver && i == 0) {
			continue
		}
		if name := sig.Params().At(at).Name(); name != "_" {
			names[i] = name
		}
	}
	return names
}

// methodExpression reports whether fun is `T.M`, whose first argument is the
// receiver.
func (w *uses) methodExpression(fun ast.Expr) bool {
	selector, ok := callee(fun).(*ast.SelectorExpr)
	if !ok {
		return false
	}
	selection := w.info.Selections[selector]
	return selection != nil && selection.Kind() == types.MethodExpr
}

// arguments are those of the call being recorded, with the ones of the calls that call it.
func (w *uses) arguments() []ast.Expr {
	if w.current == nil {
		return nil
	}
	return append(append([]ast.Expr{}, w.current.Args...), w.joined[w.current]...)
}

// callee strips parentheses and explicit type arguments from a call's function.
func callee(e ast.Expr) ast.Expr {
	for {
		switch t := e.(type) {
		case *ast.ParenExpr:
			e = t.X
		case *ast.IndexExpr:
			e = t.X
		case *ast.IndexListExpr:
			e = t.X
		default:
			return e
		}
	}
}
