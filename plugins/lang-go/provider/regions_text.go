package provider

import (
	"slices"
	"sort"

	"github.com/siyul-park/lighthouse/plugins/lang-go/sdk"
)

// remap puts the spans of the fragment of a fence's file where the host file
// shows them.
type remap struct {
	text  regionText
	lines []int
	host  []int
	// module is the module the fence declares its symbols in, and shared
	// says that it is one of the project's: the imports of the fence are then
	// no imports of the module.
	module string
	shared bool
}

// regionText is the text a fence is compiled as, one entry per byte telling the
// host bytes it came from.
type regionText struct {
	text []byte
	host [][2]int
}

// unmapped marks the bytes of a fence's file that the host does not show: the
// lines that wrap the fence.
const unmapped = -1

// fragment is the fragment as the host file shows it, with the file path as
// its own. A symbol the host does not show (the wrapper function) is dropped
// with what is about it: what it declared or called is the module's, and a
// call, a use or a declaration keeps its place only where the host shows it.
func (m remap) fragment(f *sdk.Fragment, path string) (*sdk.Fragment, int) {
	symbols, dropped := m.symbols(f.Symbols, path)
	references, lost := m.references(f.References, dropped)
	return &sdk.Fragment{
		File:       sdk.FileInfo{Path: path},
		Modules:    f.Modules,
		Symbols:    symbols,
		References: references,
		Functions:  m.functions(f.Functions, dropped),
		Comments:   m.comments(f.Comments, dropped),
	}, lost
}

// comments are the comment groups the host shows, at their place. The text is
// the fence's: what the host shows without the indentation of a list item.
func (m remap) comments(all []sdk.Comment, dropped map[string]bool) []sdk.Comment {
	shown := make([]sdk.Comment, 0, len(all))
	for _, comment := range all {
		span, ok := m.span(comment.Span)
		if !ok {
			continue
		}
		comment.Span = span
		if dropped[comment.AttachedTo] {
			comment.AttachedTo = ""
		}
		shown = append(shown, comment)
	}
	return shown
}

// symbols are the symbols the host shows, at their place, and the ids of the
// ones it does not.
func (m remap) symbols(all []sdk.Symbol, path string) ([]sdk.Symbol, map[string]bool) {
	dropped := map[string]bool{}
	shown := make([]sdk.Symbol, 0, len(all))
	for _, symbol := range all {
		span, ok := m.span(symbol.Span)
		if !ok {
			dropped[symbol.ID] = true
			continue
		}
		if symbol.Body != nil {
			// A body ends where its declaration does, which the host shows.
			body, ok := m.span(sdk.Span{Start: *symbol.Body, End: symbol.Span.End})
			symbol.Body = nil
			if ok {
				symbol.Body = &body.Start
			}
		}
		symbol.Span, symbol.File = span, path
		if symbol.Extent != nil {
			extent, ok := m.span(*symbol.Extent)
			symbol.Extent = nil
			if ok {
				symbol.Extent = &extent
			}
		}
		shown = append(shown, symbol)
	}
	for i := range shown {
		if dropped[shown[i].Owner] {
			shown[i].Owner = ""
		}
	}
	return shown, dropped
}

func (m remap) functions(all []sdk.FunctionSummary, dropped map[string]bool) []sdk.FunctionSummary {
	shown := make([]sdk.FunctionSummary, 0, len(all))
	for _, function := range all {
		if dropped[function.Symbol] {
			continue
		}
		events := function.Events[:0:0]
		for _, event := range function.Events {
			if span, ok := m.span(event.Span); ok {
				event.Span = span
				events = append(events, event)
			}
		}
		function.Events = events
		shown = append(shown, function)
	}
	return shown
}

// references are those of the fence's file as the host shows them, and how
// many were left out because they stand where the host shows nothing: the
// caller says so in a notice.
func (m remap) references(all []sdk.Holder, dropped map[string]bool) ([]sdk.Holder, int) {
	lost := 0
	shown := make([]sdk.Holder, 0, len(all))
	for _, holder := range all {
		from := holder.From
		if dropped[from.Symbol] {
			from = sdk.Node{Module: m.module}
		}
		kept := make([]sdk.Reference, 0, len(holder.References))
		for _, reference := range holder.References {
			if dropped[reference.To] || (m.shared && reference.Kind == referenceImport && holder.From.Symbol == "") {
				continue
			}
			span, ok := m.span(reference.Span)
			switch {
			case ok:
			case reference.Kind == referenceImport:
				// An import the fence lacks is made up around it: it stands at
				// the start of the fence.
				span = m.start()
			default:
				lost++
				continue
			}
			arguments, ok := m.arguments(reference.Arguments)
			if !ok {
				lost++
				continue
			}
			reference.Span, reference.Arguments = span, arguments
			kept = append(kept, reference)
		}
		if len(kept) > 0 {
			shown = append(shown, sdk.Holder{From: from, References: kept})
		}
	}
	return shown, lost
}

// arguments are those of a call with each function literal at its place in the
// host file; it is false where the host shows nothing of one.
func (m remap) arguments(all []sdk.Argument) ([]sdk.Argument, bool) {
	shown := slices.Clone(all)
	for i, argument := range shown {
		if argument.Function == nil {
			continue
		}
		span, ok := m.span(*argument.Function)
		if !ok {
			return nil, false
		}
		shown[i].Function = &span
	}
	return shown, true
}

// start is the empty span at the first byte of the fence in the host file.
func (m remap) start() sdk.Span {
	at := 0
	for _, host := range m.text.host {
		if host[0] != unmapped {
			at = host[0]
			break
		}
	}
	p := positionAt(m.host, at)
	return sdk.Span{Start: p, End: p}
}

// span is the host span of a span of the fence's file; it is false where the
// host shows nothing of it.
func (m remap) span(s sdk.Span) (sdk.Span, bool) {
	from, ok := m.offset(s.Start)
	if !ok {
		return sdk.Span{}, false
	}
	to, ok := m.offset(s.End)
	if !ok {
		return sdk.Span{}, false
	}
	at, ok := m.text.hostRange(from, to)
	if !ok {
		return sdk.Span{}, false
	}
	return sdk.Span{Start: positionAt(m.host, at[0]), End: positionAt(m.host, at[1])}, true
}

func (m remap) offset(p sdk.Position) (int, bool) {
	if p.Line < 1 || p.Line > len(m.lines) || p.Col < 1 {
		return 0, false
	}
	return m.lines[p.Line-1] + p.Col - 1, true
}

// newRegionText is the fence as it is written, each byte at its place in the
// host: its own bytes where the text is copied as is, the whole segment where
// it was changed on the way (a tab, a line ending), the whole fence without a
// map.
func newRegionText(source *sdk.EmbeddedRegion) regionText {
	from, to := int(source.SourceRange[0]), int(source.SourceRange[1])
	host := make([][2]int, len(source.Text))
	for i := range host {
		host[i] = [2]int{from, to}
	}
	if source.TextMap == nil && to-from == len(source.Text) {
		for i := range host {
			host[i] = [2]int{from + i, from + i + 1}
		}
	}
	for _, segment := range source.TextMap {
		textFrom, textTo := int(segment.TextRange[0]), int(segment.TextRange[1])
		hostFrom, hostTo := int(segment.SourceRange[0]), int(segment.SourceRange[1])
		linear := textTo-textFrom == hostTo-hostFrom
		for i := textFrom; i < textTo && i < len(host); i++ {
			if linear {
				host[i] = [2]int{hostFrom + i - textFrom, hostFrom + i - textFrom + 1}
			} else {
				host[i] = [2]int{hostFrom, hostTo}
			}
		}
	}
	return regionText{text: []byte(source.Text), host: host}
}

// around is the text between head and tail, which the host does not show.
func (t regionText) around(head, tail string) regionText {
	text := append([]byte(head), t.text...)
	text = append(text, tail...)
	host := make([][2]int, 0, len(text))
	for range head {
		host = append(host, [2]int{unmapped, unmapped})
	}
	host = append(host, t.host...)
	for range tail {
		host = append(host, [2]int{unmapped, unmapped})
	}
	return regionText{text: text, host: host}
}

// hostRange is the host bytes of the bytes start..end of the text: from where
// the first starts to where the last the host shows ends. It is false when the
// host shows none of them.
func (t regionText) hostRange(start, end int) ([2]int, bool) {
	if start < 0 || start >= len(t.host) || t.host[start][0] == unmapped {
		return [2]int{}, false
	}
	from := t.host[start]
	for at := min(max(end, start+1), len(t.host)) - 1; at >= start; at-- {
		if t.host[at][0] != unmapped {
			return [2]int{from[0], max(t.host[at][1], from[0])}, true
		}
	}
	return [2]int{}, false
}

// lineStarts are the offsets at which the lines of text begin.
func lineStarts(text []byte) []int {
	starts := []int{0}
	for i, b := range text {
		if b == '\n' {
			starts = append(starts, i+1)
		}
	}
	return starts
}

// positionAt is the position of a byte offset, given the starts of the lines.
func positionAt(starts []int, offset int) sdk.Position {
	line := sort.Search(len(starts), func(i int) bool { return starts[i] > offset })
	return sdk.Position{Line: line, Col: offset - starts[line-1] + 1}
}
