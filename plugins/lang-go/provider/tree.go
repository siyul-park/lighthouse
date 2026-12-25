package provider

import (
	"encoding/json"
	"fmt"
	"go/ast"
	"go/token"
	"reflect"
	"slices"
	"strconv"
	"strings"
	"unicode/utf8"

	"github.com/siyul-park/lighthouse/plugins/lang-go/sdk"
)

// treeBuilder places the strings and comments of one file in its host text.
type treeBuilder struct {
	host    string
	fset    *token.FileSet
	calls   map[sdk.Position]string
	mapping map[string]sdk.Mapping
	// err is the first node the host text does not hold where the parser says.
	err error
}

// visit is a node on the path to the one the walk is at.
type visit struct {
	node    ast.Node
	out     *treeNode
	pointer string
}

// treeNode is one node of the envelope every host gives its syntax tree in.
type treeNode struct {
	Kind      string      `json:"kind"`
	Name      string      `json:"name,omitempty"`
	Text      *string     `json:"text,omitempty"`
	To        string      `json:"to,omitempty"`
	Arguments []*treeNode `json:"arguments,omitempty"`
	Children  []*treeNode `json:"children,omitempty"`
}

// decoded is a string or comment as the program reads it, and for each of its
// bytes the bytes of the host that stand for it.
type decoded struct {
	value    []byte
	from, to []int
}

func (b *treeBuilder) fill(at visit) {
	switch node := at.node.(type) {
	case *ast.Ident:
		at.out.Name = node.Name
	case *ast.CallExpr:
		var name *ast.Ident
		switch fun := callee(node.Fun).(type) {
		case *ast.Ident:
			name = fun
		case *ast.SelectorExpr:
			name = fun.Sel
		}
		if name != nil {
			at.out.To = b.calls[placed(b.fset.PositionFor(name.Pos(), false), []byte(b.host))]
		}
	case *ast.BasicLit:
		if node.Kind == token.STRING {
			b.literal(at, node)
		}
	case *ast.Comment:
		b.comment(at, node)
	case *ast.BinaryExpr:
		// A concatenation fixes no value, but a message can name its line.
		if concatenates(node) {
			b.place(at.pointer, b.offset(node.Pos()), b.end(node))
		}
	}
}

func (b *treeBuilder) offset(pos token.Pos) int {
	return b.fset.PositionFor(pos, false).Offset
}

// end is where expr ends in the host. The parser ends a raw string by its value,
// which has no CR, so the end of one is read from the host.
func (b *treeBuilder) end(expr ast.Expr) int {
	switch expr := expr.(type) {
	case *ast.BinaryExpr:
		return b.end(expr.Y)
	case *ast.BasicLit:
		if start := b.offset(expr.Pos()); expr.Kind == token.STRING && start >= 0 && start < len(b.host) {
			_, _, end := unquote(b.host, start)
			return end
		}
	}
	return b.offset(expr.End())
}

// place maps the node at pointer to start..end of the host, and reports whether
// that is a range of it.
func (b *treeBuilder) place(pointer string, start, end int) bool {
	if start < 0 || end < start || end > len(b.host) {
		b.lose(pointer, start)
		return false
	}
	b.mapping[pointer] = sdk.Mapping{Range: &[2]uint32{uint32(start), uint32(end)}}
	return true
}

// lose records that the node at pointer is not at offset of the host, as when
// the tree is that of another text.
func (b *treeBuilder) lose(pointer string, offset int) {
	if b.err == nil {
		b.err = fmt.Errorf("the node %s, at byte %d, is not in the text", pointer, offset)
	}
}

// literal states the value of a string literal, when its source fixes one that
// is text.
func (b *treeBuilder) literal(at visit, lit *ast.BasicLit) {
	start := b.offset(lit.Pos())
	if !b.opens(start, `"`, "`") {
		b.lose(at.pointer, start)
		return
	}
	text, content, end := unquote(b.host, start)
	if !b.place(at.pointer, start, end) || content == nil || !utf8.Valid(text.value) {
		return
	}
	b.text(at, text, *content)
}

func (b *treeBuilder) comment(at visit, comment *ast.Comment) {
	start := b.offset(comment.Slash)
	if !b.opens(start, "//", "/*") {
		b.lose(at.pointer, start)
		return
	}
	from := start + 2
	to, end := len(b.host), len(b.host)
	if b.host[start+1] == '*' {
		if i := strings.Index(b.host[from:], "*/"); i >= 0 {
			to, end = from+i, from+i+2
		}
	} else {
		if i := strings.IndexByte(b.host[from:], '\n'); i >= 0 {
			to = from + i
		}
		to = from + len(strings.TrimRight(b.host[from:to], "\r"))
		end = to
	}
	if b.place(at.pointer, start, end) {
		b.text(at, unbroken(b.host, from, to), [2]int{from, to})
	}
}

// opens reports whether the host writes one of marks at offset.
func (b *treeBuilder) opens(offset int, marks ...string) bool {
	return offset >= 0 && offset < len(b.host) && slices.ContainsFunc(marks, func(mark string) bool {
		return strings.HasPrefix(b.host[offset:], mark)
	})
}

// text gives the node of at its text, which the host writes in content.
func (b *treeBuilder) text(at visit, text decoded, content [2]int) {
	value := string(text.value)
	at.out.Text = &value
	pointer := at.pointer + "/text"
	node := b.mapping[at.pointer]
	node.TextPointer = pointer
	b.mapping[at.pointer] = node
	if value == "" {
		content[1] = content[0]
	}
	entry := sdk.Mapping{Range: &[2]uint32{uint32(content[0]), uint32(content[1])}}
	if value != b.host[content[0]:content[1]] {
		entry.TextMap = text.segments()
	}
	b.mapping[pointer] = entry
}

// adopt hangs out, the node of child, on v: among its arguments when child is
// the next argument of a call, else among its children. It returns the pointer
// of out.
func (v visit) adopt(child ast.Node, out *treeNode) string {
	list, key := &v.out.Children, "/children/"
	if call, ok := v.node.(*ast.CallExpr); ok {
		if next := len(v.out.Arguments); next < len(call.Args) && ast.Node(call.Args[next]) == child {
			list, key = &v.out.Arguments, "/arguments/"
		}
	}
	*list = append(*list, out)
	return v.pointer + key + strconv.Itoa(len(*list)-1)
}

func (d *decoded) add(c byte, from, to int) {
	d.value = append(d.value, c)
	d.from = append(d.from, from)
	d.to = append(d.to, to)
}

// segments is the map of the value: one segment for each character the host
// writes otherwise, and one for each run it writes as it is.
func (d decoded) segments() []sdk.TextMapSegment {
	var segments []sdk.TextMapSegment
	linear := false
	for at := 0; at < len(d.value); {
		_, size := utf8.DecodeRune(d.value[at:])
		text := [2]uint32{uint32(at), uint32(at + size)}
		source := [2]uint32{uint32(d.from[at]), uint32(d.to[at+size-1])}
		same := source[1]-source[0] == uint32(size)
		if last := len(segments) - 1; same && linear && segments[last].SourceRange[1] == source[0] {
			segments[last].TextRange[1], segments[last].SourceRange[1] = text[1], source[1]
		} else {
			segments = append(segments, sdk.TextMapSegment{TextRange: text, SourceRange: source})
		}
		linear = same
		at += size
	}
	return segments
}

// sourceTree is the syntax tree of one file in the envelope. calls names what
// each call of the file calls, by where the name of the callee starts. Comments
// no declaration holds are not in it, as ast.Inspect does not visit them.
func sourceTree(rel string, file *ast.File, fset *token.FileSet, host string, calls map[sdk.Position]string) (sdk.Source, error) {
	if !utf8.ValidString(host) {
		return sdk.Source{}, fmt.Errorf("host text is not valid UTF-8")
	}
	b := &treeBuilder{host: host, fset: fset, calls: calls, mapping: map[string]sdk.Mapping{}}
	var root *treeNode
	var path []visit
	ast.Inspect(file, func(node ast.Node) bool {
		if node == nil {
			path = path[:len(path)-1]
			return true
		}
		next := visit{node: node, out: &treeNode{Kind: reflect.TypeOf(node).Elem().Name()}}
		if len(path) == 0 {
			root = next.out
		} else {
			next.pointer = path[len(path)-1].adopt(node, next.out)
		}
		b.fill(next)
		path = append(path, next)
		return true
	})
	if b.err != nil {
		return sdk.Source{}, b.err
	}
	encoded, err := json.Marshal(root)
	if err != nil {
		return sdk.Source{}, fmt.Errorf("encode Go syntax tree: %w", err)
	}
	return sdk.Source{Path: rel, AST: encoded, Mapping: b.mapping}, nil
}

func concatenates(expr ast.Expr) bool {
	switch expr := expr.(type) {
	case *ast.BasicLit:
		return expr.Kind == token.STRING
	case *ast.ParenExpr:
		return concatenates(expr.X)
	case *ast.BinaryExpr:
		return expr.Op == token.ADD && (concatenates(expr.X) || concatenates(expr.Y))
	}
	return false
}

// unquote reads the string literal that starts at start: its value, the bytes of
// the host between its quotes, nil for a literal that is not closed or not well
// formed, and where it ends.
func unquote(host string, start int) (decoded, *[2]int, int) {
	from := start + 1
	if host[start] == '`' {
		i := strings.IndexByte(host[from:], '`')
		if i < 0 {
			return decoded{}, nil, len(host)
		}
		return unbroken(host, from, from+i), &[2]int{from, from + i}, from + i + 1
	}
	var text decoded
	for i := from; i < len(host) && host[i] != '\n'; {
		switch host[i] {
		case '"':
			return text, &[2]int{from, i}, i + 1
		case '\\':
			r, multibyte, tail, err := strconv.UnquoteChar(host[i:], '"')
			if err != nil {
				return decoded{}, nil, i
			}
			next := len(host) - len(tail)
			if multibyte || r < utf8.RuneSelf {
				for _, c := range utf8.AppendRune(nil, r) {
					text.add(c, i, next)
				}
			} else {
				text.add(byte(r), i, next)
			}
			i = next
		default:
			text.add(host[i], i, i+1)
			i++
		}
	}
	return decoded{}, nil, start + 1
}

// unbroken reads host[from..to] with its line ends as the parser does: without
// CR, so a CRLF stands for one LF.
func unbroken(host string, from, to int) decoded {
	var text decoded
	for i := from; i < to; i++ {
		switch {
		case host[i] != '\r':
			text.add(host[i], i, i+1)
		case i+1 < to && host[i+1] == '\n':
			text.add('\n', i, i+2)
			i++
		}
	}
	return text
}
