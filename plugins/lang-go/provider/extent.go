package provider

import (
	"bytes"
	"go/ast"
	"go/token"
	"sort"

	"github.com/siyul-park/lighthouse/plugins/lang-go/sdk"
)

// commentPlace is where the comments of a group stand in src: the offsets of
// their first byte and past their last, and the positions of both.
type commentPlace struct {
	from, to int
	pos, end token.Pos
}

// extent is the whole of a declaration: its doc comment and the comment
// groups that lead it without a blank line between, through its last token and
// a comment that trails it on its last line. The comment map says which groups
// belong to the node.
func (u *unit) extent(node ast.Node) *sdk.Span {
	from, to := node.Pos(), node.End()
	groups := slicesOf(u.cmap[node])
	line := func(pos token.Pos) int { return u.position(pos).Line }
	for i := len(groups) - 1; i >= 0; i-- {
		g, ok := u.commentRange(groups[i])
		if ok && g.end <= from && line(g.end)+1 >= line(from) {
			from = g.pos
		}
	}
	for _, group := range groups {
		if g, ok := u.commentRange(group); ok && g.pos >= to && line(g.pos) == line(to) {
			to = g.end
		}
	}
	extent := u.span(from, to)
	return &extent
}

// specExtent is the extent of one spec of a general declaration: the whole
// declaration when it is not parenthesized, the spec's own lines inside a
// group.
func (u *unit) specExtent(d *ast.GenDecl, spec ast.Node) *sdk.Span {
	if d.Lparen == token.NoPos {
		return u.extent(d)
	}
	return u.extent(spec)
}

// commentRange is the range of those comments of group that src holds, false
// when it holds none, as it does not hold the line directives cgo writes.
func (u *unit) commentRange(group *ast.CommentGroup) (found commentPlace, ok bool) {
	for _, c := range group.List {
		at, length, held := u.commentBytes(c)
		// A line directive can lead a later comment back before this one.
		if !held || (ok && at < found.to) {
			continue
		}
		if !ok {
			found.from, found.pos, ok = at, c.Slash, true
		}
		found.to, found.end = at+length, c.Slash+token.Pos(length)
	}
	return found, ok
}

// commentBytes is where c starts in src and how long it is there. The end
// go/ast gives counts the text of c, from which the scanner dropped every `\r`.
func (u *unit) commentBytes(c *ast.Comment) (at, length int, ok bool) {
	at, ok = u.offset(c.Slash)
	if !ok || !bytes.HasPrefix(u.src[at:], []byte(c.Text[:2])) {
		return 0, 0, false
	}
	rest := u.src[at:]
	length = len(rest)
	if c.Text[1] == '*' {
		if end := bytes.Index(rest[2:], []byte("*/")); end >= 0 {
			length = end + len("/**/")
		}
	} else {
		line, _, _ := bytes.Cut(rest, []byte("\n"))
		length = len(bytes.TrimRight(line, "\r"))
	}
	// A file written in place of src holds comments src does not.
	written := u.lines != nil && string(bytes.ReplaceAll(rest[:length], []byte("\r"), nil)) != c.Text
	return at, length, !written
}

func slicesOf(groups []*ast.CommentGroup) []*ast.CommentGroup {
	out := append([]*ast.CommentGroup(nil), groups...)
	sort.Slice(out, func(i, j int) bool { return out[i].Pos() < out[j].Pos() })
	return out
}
