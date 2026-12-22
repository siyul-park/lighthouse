package provider

import (
	"go/ast"
	"go/token"
	"go/types"

	"github.com/siyul-park/lighthouse/plugins/lang-go/sdk"
)

// flow walks one function body and normalizes its control flow.
type flow struct {
	info    *types.Info
	res     *resolver
	self    *types.Func
	nesting int
	deepest int
	count   int
	events  []sdk.Flow
}

const (
	flowIf        = "if"
	flowElseIf    = "else-if"
	flowElse      = "else"
	flowSwitch    = "switch"
	flowLoop      = "loop"
	flowJump      = "jump"
	flowLogic     = "logic"
	flowRecursion = "recursion"
)

// What the one statement of a branch is, and how a condition tests when not
// every operand compares, as the protocol names them. A jump is named by its
// keyword.
const (
	thenReturn = "return"
	thenThrow  = "throw"
	thenCall   = "call"

	conditionValue = "value"
)

func newFlow(d *ast.FuncDecl, info *types.Info, res *resolver) *flow {
	f := &flow{info: info, res: res, events: []sdk.Flow{}}
	if fn, ok := info.Defs[d.Name].(*types.Func); ok {
		f.self = fn.Origin()
	}
	return f
}

func (f *flow) Visit(n ast.Node) ast.Visitor {
	switch n := n.(type) {
	case *ast.BlockStmt:
		f.count += statementCount(n.List)
	case *ast.IfStmt:
		f.ifStmt(n, false)
		return nil
	case *ast.ForStmt:
		f.loop(n.Body, n.Init, n.Cond, n.Post)
		return nil
	case *ast.RangeStmt:
		f.loop(n.Body, n.Key, n.Value, n.X)
		return nil
	case *ast.SwitchStmt:
		f.switchStmt(n.Body, false, n.Init, n.Tag)
		return nil
	case *ast.TypeSwitchStmt:
		f.switchStmt(n.Body, false, n.Init, n.Assign)
		return nil
	case *ast.SelectStmt:
		f.switchStmt(n.Body, true)
		return nil
	case *ast.FuncLit:
		f.nested(func() { f.walk(n.Body) })
		return nil
	case *ast.BinaryExpr:
		if isLogical(n) {
			f.logic(n)
			return nil
		}
	case *ast.BranchStmt:
		if isJump(n) {
			f.event(flowJump)
		}
	case *ast.CallExpr:
		if f.recursive(n) {
			f.event(flowRecursion)
		}
	}
	return f
}

func (f *flow) ifStmt(n *ast.IfStmt, chained bool) {
	event := sdk.Flow{Kind: flowIf, Nesting: f.nesting}
	if chained {
		event.Kind = flowElseIf
	}
	if !comparing(n.Cond) {
		event.Condition = conditionValue
	}
	if n.Else == nil {
		event.Then, event.To = f.then(n.Body)
	}
	f.events = append(f.events, event)
	f.walk(n.Init, n.Cond)
	f.nested(func() { f.walk(n.Body) })
	switch next := n.Else.(type) {
	case *ast.IfStmt:
		f.ifStmt(next, true)
	case *ast.BlockStmt:
		f.event(flowElse)
		f.nested(func() { f.walk(next) })
	}
}

func (f *flow) loop(body *ast.BlockStmt, header ...ast.Node) {
	f.event(flowLoop)
	f.walk(header...)
	f.nested(func() { f.walk(body) })
}

func (f *flow) switchStmt(body *ast.BlockStmt, comm bool, header ...ast.Node) {
	arms, returning := switchArms(body, comm)
	f.events = append(f.events, sdk.Flow{
		Kind:      flowSwitch,
		Nesting:   f.nesting,
		Arms:      arms,
		Returning: returning,
	})
	f.walk(header...)
	f.nested(func() {
		for _, clause := range body.List {
			f.count++
			switch c := clause.(type) {
			case *ast.CaseClause:
				for _, e := range c.List {
					f.walk(e)
				}
				f.clauseBody(c.Body)
			case *ast.CommClause:
				f.walk(c.Comm)
				f.clauseBody(c.Body)
			}
		}
	})
}

func (f *flow) clauseBody(list []ast.Stmt) {
	f.count += statementCount(list)
	for _, s := range list {
		f.walk(s)
	}
}

// logic emits one event per run of like operators in a chain of && and ||,
// looking through parentheses, then walks the operands.
func (f *flow) logic(n *ast.BinaryExpr) {
	ops, leaves := chain(n)
	for i := 0; i < len(ops); {
		j := i
		for j < len(ops) && ops[j] == ops[i] {
			j++
		}
		f.events = append(f.events, sdk.Flow{Kind: flowLogic, Nesting: f.nesting, Operators: j - i})
		i = j
	}
	for _, leaf := range leaves {
		f.walk(leaf)
	}
}

// recursive reports a call of the function being analyzed.
func (f *flow) recursive(n *ast.CallExpr) bool {
	if f.self == nil {
		return false
	}
	fn, _ := calledFunc(f.info, n)
	return fn != nil && fn.Origin() == f.self
}

func (f *flow) nested(fn func()) {
	f.nesting++
	f.deepest = max(f.deepest, f.nesting)
	fn()
	f.nesting--
}

func (f *flow) walk(nodes ...ast.Node) {
	for _, n := range nodes {
		if n != nil {
			ast.Walk(f, n)
		}
	}
}

func (f *flow) event(kind string) {
	f.events = append(f.events, sdk.Flow{Kind: kind, Nesting: f.nesting})
}

// then is the one statement of a branch, and for a call or a throw what it
// names; empty for a block of any other shape.
func (f *flow) then(b *ast.BlockStmt) (then, to string) {
	if len(b.List) != 1 {
		return "", ""
	}
	switch s := b.List[0].(type) {
	case *ast.ReturnStmt:
		return thenReturn, ""
	case *ast.BranchStmt:
		return s.Tok.String(), ""
	case *ast.ExprStmt:
		call, ok := s.X.(*ast.CallExpr)
		if !ok {
			return "", ""
		}
		if id, ok := call.Fun.(*ast.Ident); ok {
			if builtin, ok := f.info.Uses[id].(*types.Builtin); ok {
				if builtin.Name() == "panic" {
					return thenThrow, ""
				}
				return thenCall, builtin.Name()
			}
		}
		return thenCall, f.called(call)
	}
	return "", ""
}

// called is the target of a call as a reference states it: empty for a
// function value and for a name that does not resolve.
func (f *flow) called(n *ast.CallExpr) string {
	fn, on := calledFunc(f.info, n)
	if fn == nil {
		return ""
	}
	if to, ok := f.res.function(fn); ok {
		return to
	}
	return f.res.qualified(fn.Origin(), on)
}

// comparing reports a comparison, a negation, or `&&` and `||` of those only.
func comparing(e ast.Expr) bool {
	switch x := unparen(e).(type) {
	case *ast.BinaryExpr:
		switch x.Op {
		case token.EQL, token.NEQ, token.LSS, token.GTR, token.LEQ, token.GEQ:
			return true
		case token.LAND, token.LOR:
			return comparing(x.X) && comparing(x.Y)
		}
	case *ast.UnaryExpr:
		return x.Op == token.NOT
	}
	return false
}

// switchArms counts the non-default arms of a switch or select; a switch
// whose every arm is a lone return is returning.
func switchArms(body *ast.BlockStmt, comm bool) (arms int, returning bool) {
	returning = len(body.List) > 0 && !comm
	for _, clause := range body.List {
		switch c := clause.(type) {
		case *ast.CaseClause:
			if c.List != nil {
				arms++
			}
			returning = returning && len(c.Body) == 1 && isReturn(c.Body[0])
		case *ast.CommClause:
			if c.Comm != nil {
				arms++
			}
		}
	}
	return arms, returning
}

// chain flattens a tree of && and || into its operators and operands in
// source order, looking through parentheses.
func chain(e ast.Expr) ([]token.Token, []ast.Expr) {
	e = unparen(e)
	b, ok := e.(*ast.BinaryExpr)
	if !ok || !isLogical(b) {
		return nil, []ast.Expr{e}
	}
	leftOps, leftLeaves := chain(b.X)
	rightOps, rightLeaves := chain(b.Y)
	return append(append(leftOps, b.Op), rightOps...), append(leftLeaves, rightLeaves...)
}

// isJump reports a goto or a labeled break or continue.
func isJump(n *ast.BranchStmt) bool {
	return n.Tok == token.GOTO || (n.Label != nil && (n.Tok == token.BREAK || n.Tok == token.CONTINUE))
}

func isReturn(s ast.Stmt) bool {
	_, ok := s.(*ast.ReturnStmt)
	return ok
}

func isLogical(n *ast.BinaryExpr) bool {
	return n.Op == token.LAND || n.Op == token.LOR
}

func unparen(e ast.Expr) ast.Expr {
	for {
		p, ok := e.(*ast.ParenExpr)
		if !ok {
			return e
		}
		e = p.X
	}
}

// statementCount counts the statements of a list, empty ones excluded.
func statementCount(list []ast.Stmt) int {
	n := 0
	for _, s := range list {
		if _, empty := s.(*ast.EmptyStmt); !empty {
			n++
		}
	}
	return n
}

// signature counts parameters and results, each name once, unnamed ones as
// one; a method's receiver is not a parameter.
func signature(t *ast.FuncType) (params, returns int) {
	count := func(list *ast.FieldList) int {
		n := 0
		if list != nil {
			for _, f := range list.List {
				n += max(len(f.Names), 1)
			}
		}
		return n
	}
	return count(t.Params), count(t.Results)
}

// calledFunc is the function or method a call names, and the type it is
// called on when that is not its own; nil for a function value or a name
// that does not resolve.
func calledFunc(info *types.Info, n *ast.CallExpr) (*types.Func, types.Type) {
	switch c := callee(n.Fun).(type) {
	case *ast.Ident:
		fn, _ := info.Uses[c].(*types.Func)
		return fn, nil
	case *ast.SelectorExpr:
		if s := info.Selections[c]; s != nil {
			fn, _ := s.Obj().(*types.Func)
			return fn, s.Recv()
		}
		fn, _ := info.Uses[c.Sel].(*types.Func)
		return fn, nil
	}
	return nil, nil
}
