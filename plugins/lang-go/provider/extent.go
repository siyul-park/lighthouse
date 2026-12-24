package provider

import (
	"bytes"
	"go/ast"
	"go/token"

	"github.com/siyul-park/lighthouse/plugins/lang-go/sdk"
)

// extent is the declaration from its first token to its last.
func (u *unit) extent(node ast.Node) *sdk.Span {
	extent := u.span(node.Pos(), node.End())
	return &extent
}

// specExtent is the extent of one spec of a general declaration: the whole
// declaration when it is not parenthesized, the spec's own tokens inside a
// group.
func (u *unit) specExtent(d *ast.GenDecl, spec ast.Node) *sdk.Span {
	if d.Lparen == token.NoPos {
		return u.extent(d)
	}
	return u.extent(spec)
}

// commentBytes is where c starts in src and how long it is there, false when
// src does not hold it. The end go/ast gives counts the text of c, from which
// the scanner dropped every `\r`.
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
