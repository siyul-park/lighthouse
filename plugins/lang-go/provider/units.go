package provider

import (
	"crypto/sha256"
	"encoding/hex"
	"fmt"
	"go/ast"
	"go/parser"
	"go/scanner"
	"go/token"
	"hash"
	"os"
	"path/filepath"
	"slices"
	"sort"
	"strconv"
	"strings"

	"github.com/siyul-park/lighthouse/plugins/lang-go/sdk"
	"golang.org/x/mod/modfile"
)

// shape is how a request is analyzed: which directories are asked for and the
// `api` of each.
type shape struct {
	pl *planner
	// asked are the directories of the units of files, by the host's id.
	asked map[string]*directory
}

// planner reads the directories asked for and tells what the host needs to
// know of each: its `api` and the directories it imports.
type planner struct {
	r       *run
	modules []moduleRoot
	// gomods are the go.mod files read for the request, by module directory.
	gomods map[string]*modfile.File
	dirs   map[string]*directory
	// reads are the files outside the project the answers depend on.
	reads []string
	// listed are the files the host listed: it sees the content of each.
	listed map[string]bool
	// vendors are the packages vendored by the `vendor` directory of each
	// directory whose one the go command reads.
	vendors map[string]map[string]bool
}

// directory is a package directory, the unit of the host. Its `api` covers its
// own files without the bodies of their functions and what it imports,
// directly or not; an edit inside a body leaves it as it was.
type directory struct {
	rel, abs string
	// requested are the project-relative files the host asked for, sorted.
	requested []string
	api       string
	imports   []string
	deps      []*directory
	// missing are the project-relative directories of the modules' packages
	// it imports that hold none.
	missing []string
	// reads are what its own answer depends on that the host did not list:
	// its names, its Go files and what they embed (see unitReads).
	reads []string
	// listed says that the host listed a file of it, so that it is a unit.
	listed, vendored bool
}

// moduleRoot is a module that holds project code: its import path and the
// directory it lives in.
type moduleRoot struct{ path, dir string }

// dirDigest collects what the files of one directory contribute to its unit.
type dirDigest struct {
	// holds is whether a Go file was found.
	holds        bool
	api, imports []string
}

// fileSummary are what the host needs to know about one Go source file, derived
// from its text alone.
type fileSummary struct {
	// Imports are the import paths of the file.
	Imports []string
	// API digests each declaration of the file without the bodies of its
	// functions and methods. An edit inside a body leaves it unchanged, and with
	// it the `api` of every package that depends on this one (early cutoff).
	API []string
	// Directives digests the directives outside the declarations; empty when
	// there are none. They belong to the file, not to a declaration.
	Directives string
	// Embeds are the patterns of its `//go:embed` lines.
	Embeds []string
}

// declSpan is where a top-level declaration lies in the source: from its doc
// comment to its end, and the braces of its body, -1 when it has none.
type declSpan struct{ start, end, bodyStart, bodyEnd int }

// goEnvVars are the settings of the go command that decide which files make a
// package and what they mean: the toolchain, the target, the flags and the
// workspace. The host puts their values in the key of every unit.
var goEnvVars = []string{
	"GOROOT", "GOOS", "GOARCH", "GOFLAGS", "GOEXPERIMENT", "CGO_ENABLED", "GOWORK",
	"GOTOOLCHAIN", "GOAMD64", "GOARM", "GOARM64", "GO386", "GOMIPS", "GOMIPS64", "GOPPC64", "GORISCV64", "GOFIPS140",
}

// moduleRoots are the modules of the project, one for each batch: what turns
// an import path into a directory.
func (pl *planner) moduleRoots(batches []*batch) bool {
	for _, b := range batches {
		local := pl.r.localModule(b)
		if local == nil {
			return false
		}
		pl.modules = append(pl.modules, moduleRoot{local.path, b.dir})
	}
	return true
}

// unit returns the directory at an absolute path, reading it once. A directory
// without Go files is no unit.
func (pl *planner) unit(abs string) *directory {
	if u, known := pl.dirs[abs]; known {
		return u
	}
	u := pl.read(abs)
	pl.dirs[abs] = u
	if u != nil {
		pl.link(u)
	}
	return u
}

func (pl *planner) read(abs string) *directory {
	entries, err := os.ReadDir(abs)
	if err != nil {
		return nil
	}
	rel, inside := pl.r.rel(abs)
	if !inside {
		rel = abs
	}
	u := &directory{rel: rel, abs: abs, reads: []string{abs}}
	var d dirDigest
	for _, e := range entries {
		if !pl.entry(u, &d, e) {
			return nil
		}
	}
	if !d.holds {
		return nil
	}
	d.seal(u)
	return u
}

// entry adds one directory entry to the digest of u; false when it cannot be read.
func (pl *planner) entry(u *directory, d *dirDigest, e os.DirEntry) bool {
	name := e.Name()
	switch {
	case e.IsDir():
		return true
	case strings.HasSuffix(name, ".go"):
		return pl.goFile(u, d, name)
	default:
		return true
	}
}

func (pl *planner) goFile(u *directory, d *dirDigest, name string) bool {
	rel := joinRel(u.rel, name)
	summary, ok := pl.summaryOfFile(u.abs, rel)
	if !ok {
		return false
	}
	if _, requested := pl.r.requested[rel]; requested {
		u.requested = append(u.requested, rel)
	}
	d.holds = true
	if pl.listed[rel] {
		u.listed = true
	} else {
		u.reads = append(u.reads, filepath.Join(u.abs, name))
	}
	for _, pattern := range summary.Embeds {
		embedDirs(u.abs, pattern, func(dir string) { u.reads = append(u.reads, dir) })
	}
	if !strings.HasSuffix(name, "_test.go") {
		d.api = append(d.api, summary.API...)
		if summary.Directives != "" {
			d.api = append(d.api, digest(name, summary.Directives))
		}
	}
	d.imports = append(d.imports, summary.Imports...)
	return true
}

// summaryOfFile returns the summary of a file, read from its overlay when it
// has one.
func (pl *planner) summaryOfFile(abs, rel string) (fileSummary, bool) {
	path := filepath.Join(abs, filepath.Base(rel))
	src, edited := pl.r.overlays[path]
	if !edited {
		var err error
		if src, err = os.ReadFile(path); err != nil {
			return fileSummary{}, false
		}
	}
	summary := summaryOf(src)
	summary.Embeds = embedPatterns(src)
	return summary, true
}

// link resolves the imports of u into units.
func (pl *planner) link(u *directory) {
	for _, path := range u.imports {
		dir, ok := pl.importDir(path)
		if !ok {
			if !pl.linkVendored(u, path) {
				pl.awaited(u, path)
			}
			continue
		}
		switch dep := pl.unit(dir); {
		case dep == nil:
			// A module vendored from below this path.
			pl.linkVendored(u, path)
			if rel, inside := pl.r.rel(dir); inside {
				u.missing = append(u.missing, rel)
				u.reads = append(u.reads, dir)
			}
		case dep != u:
			u.deps = append(u.deps, dep)
		}
	}
}

// importDir is the directory of an import path inside a project module.
func (pl *planner) importDir(path string) (string, bool) {
	best := -1
	for i, m := range pl.modules {
		rest, ok := strings.CutPrefix(path, m.path)
		if ok && (rest == "" || rest[0] == '/') && (best < 0 || len(m.path) > len(pl.modules[best].path)) {
			best = i
		}
	}
	if best < 0 {
		return "", false
	}
	m := pl.modules[best]
	return filepath.Join(m.dir, filepath.FromSlash(strings.TrimPrefix(path, m.path))), true
}

// seal sets the digests of u from what its files contributed.
func (d *dirDigest) seal(u *directory) {
	sort.Strings(u.requested)
	slices.Sort(d.imports)
	u.imports = slices.Compact(d.imports)
	slices.Sort(d.api)
	u.api = digest(d.api...)
}

// plan reads the directories asked for, and those they import, to tell the
// host what each imports and what an importer sees of it.
func (r *run) plan(params sdk.IndexParams) *shape {
	pl := &planner{r: r, gomods: map[string]*modfile.File{}, dirs: map[string]*directory{}, listed: map[string]bool{}, vendors: map[string]map[string]bool{}}
	for _, path := range params.Files {
		pl.listed[path] = true
	}
	s := &shape{pl: pl, asked: map[string]*directory{}}
	batches := r.batches(params.Files)
	if !pl.moduleRoots(batches) {
		return s
	}
	pl.outside(batches)
	for _, u := range params.Units {
		if !regional(u) {
			s.asked[u.ID] = pl.unit(filepath.Join(r.root, filepath.FromSlash(u.ID)))
		}
	}
	return s
}

// unitResults splits what the run found into the answers of the units asked
// for: the files of a directory and the regions of the host files.
func (r *run) unitResults(s *shape, params sdk.IndexParams, regions []*regionUnit, found answer) []sdk.UnitResult {
	var out []sdk.UnitResult
	for _, u := range params.Units {
		if !regional(u) {
			out = append(out, r.directoryResult(s, u, found))
		}
	}
	for _, u := range params.Units {
		if regional(u) {
			out = append(out, r.regionsResult(u, regions))
		}
	}
	return out
}

// directoryResult is the answer for one directory: its fragments, trees and
// gaps, and the build-constraint notice of its files.
func (r *run) directoryResult(s *shape, u sdk.UnitRef, found answer) sdk.UnitResult {
	own := map[string]bool{}
	hashes := make([]string, 0, len(u.Files))
	for _, f := range u.Files {
		own[f.Path] = true
		hashes = append(hashes, f.Path, f.Digest)
	}
	res := sdk.UnitResult{ID: u.ID, Fragments: []sdk.Fragment{}, Notices: []string{}, Incomplete: []sdk.Incomplete{}, Imports: []string{}}
	for _, f := range found.Fragments {
		if own[f.File.Path] {
			res.Fragments = append(res.Fragments, f)
		}
	}
	for _, src := range found.Sources {
		if own[src.Path] {
			res.Sources = append(res.Sources, src)
		}
	}
	for _, gap := range found.Incomplete {
		if own[gap.Path] {
			res.Incomplete = append(res.Incomplete, gap)
		}
	}
	for _, f := range u.Files {
		res.Incomplete = r.addGap(res.Incomplete, f.Path)
	}
	excluded, example := 0, ""
	for _, f := range u.Files {
		if r.excludedClaimed[f.Path] {
			excluded++
			if example == "" {
				example = f.Path
			}
		}
	}
	if excluded > 0 {
		res.Notices = append(res.Notices, fmt.Sprintf(
			"%d file(s) excluded by build constraints, e.g. %s; select another context with [spec.languages.go] tags or env",
			excluded, example))
	}
	res.Api = digest(hashes...)
	if d := s.asked[u.ID]; d != nil {
		res.Api = apiOf(d)
		res.Imports = importedUnits(d)
		res.Reads = s.pl.unitReads(d)
	}
	return res
}

// regionsResult is the answer for the fences of the host files.
func (r *run) regionsResult(u sdk.UnitRef, regions []*regionUnit) sdk.UnitResult {
	found := r.regionResult(regions)
	hashes := make([]string, 0, len(u.Files))
	for _, f := range u.Files {
		hashes = append(hashes, f.Path, f.Digest)
	}
	res := sdk.UnitResult{
		ID:         u.ID,
		Fragments:  found.Fragments,
		Notices:    found.Notices,
		Incomplete: found.Incomplete,
		Api:        digest(hashes...),
		Imports:    []string{},
	}
	for _, s := range regions {
		res.Incomplete = r.addGap(res.Incomplete, s.rel)
	}
	if res.Fragments == nil {
		res.Fragments = []sdk.Fragment{}
	}
	if res.Notices == nil {
		res.Notices = []string{}
	}
	if res.Incomplete == nil {
		res.Incomplete = []sdk.Incomplete{}
	}
	return res
}

// addGap adds to gaps that of the module of the file at rel, if it could not be
// loaded and gaps does not hold it.
func (r *run) addGap(gaps []sdk.Incomplete, rel string) []sdk.Incomplete {
	if gap, ok := r.unloaded[rel]; ok && !slices.Contains(gaps, gap) {
		return append(gaps, gap)
	}
	return gaps
}

// regional says that u is the unit of regions.
func regional(u sdk.UnitRef) bool {
	return len(u.Files) > 0 && u.Files[0].Region != nil
}

// importedUnits are the directories d imports, directly or not, sorted: the ones
// whose `api` the `api` of d covers, so that a unit is asked again in the round
// after one of them moved and not one round per level of imports, and those
// looked for that hold no package yet.
func importedUnits(d *directory) []string {
	out := append([]string{}, d.missing...)
	for _, dep := range closure(d) {
		if !filepath.IsAbs(dep.rel) && !dep.vendored {
			out = append(out, dep.rel)
		}
		out = append(out, dep.missing...)
	}
	slices.Sort(out)
	return slices.Compact(out)
}

func joinRel(dir, name string) string {
	if dir == "" || dir == "." {
		return name
	}
	return dir + "/" + name
}

// digest hashes parts without letting their boundaries blur.
func digest(parts ...string) string {
	h := sha256.New()
	for _, p := range parts {
		h.Write([]byte(strconv.Itoa(len(p))))
		h.Write([]byte{':'})
		h.Write([]byte(p))
	}
	return hex.EncodeToString(h.Sum(nil))
}

// summaryOf reads the summary out of source text. A file that does not parse is
// treated as all API: any change to it changes every dependent.
func summaryOf(src []byte) fileSummary {
	fset := token.NewFileSet()
	file, err := parser.ParseFile(fset, "", src, parser.SkipObjectResolution)
	if file == nil {
		whole := contentHash(src)
		return fileSummary{API: []string{whole}}
	}
	summary := fileSummary{Imports: importsOf(file)}
	tf := fset.File(file.Pos())
	if err != nil || tf == nil {
		whole := contentHash(src)
		summary.API = []string{whole}
		return summary
	}
	offset := func(p token.Pos) int { return tf.Offset(p) }
	summary.API, summary.Directives = apiDigest(src, file, offset)
	return summary
}

// contentHash is the SHA-256 the host sends for a file, in lowercase hex.
func contentHash(src []byte) string {
	sum := sha256.Sum256(src)
	return hex.EncodeToString(sum[:])
}

func importsOf(file *ast.File) []string {
	seen := map[string]bool{}
	var out []string
	for _, spec := range file.Imports {
		path, err := strconv.Unquote(spec.Path.Value)
		if err != nil || seen[path] {
			continue
		}
		seen[path] = true
		out = append(out, path)
	}
	sort.Strings(out)
	return out
}

// apiDigest is what an importer can see of a file, one digest per top-level
// declaration, and the directives that stand outside them, with no file name in
// either: where a declaration is written is not part of what it declares. A
// declaration is its tokens without the bodies of its functions and methods.
// Comments and layout are not in it, except the directives (`//go:build`,
// `//go:embed`, `// +build`), which change what the file declares; a doc comment
// is a fact of the fragment. The directives outside the declarations are one
// text, which belongs to the file.
func apiDigest(src []byte, file *ast.File, offset func(token.Pos) int) (decls []string, directives string) {
	spans, ok := declSpans(src, file, offset)
	if !ok {
		return []string{contentHash(src)}, ""
	}
	fset := token.NewFileSet()
	tf := fset.AddFile("", fset.Base(), len(src))
	var scan scanner.Scanner
	scan.Init(tf, src, nil, scanner.ScanComments)
	hashes := make([]hash.Hash, len(spans))
	for i := range hashes {
		hashes[i] = sha256.New()
	}
	header, outside := sha256.New(), new(strings.Builder)
	packageEnd := offset(file.Name.End())
	next := 0
	for {
		pos, tok, lit := scan.Scan()
		if tok == token.EOF {
			break
		}
		at := tf.Offset(pos)
		for next < len(spans) && at >= spans[next].end {
			next++
		}
		isDirective := tok == token.COMMENT && directive(lit)
		if tok == token.COMMENT && !isDirective {
			continue
		}
		if lit == "" {
			lit = tok.String()
		}
		switch {
		case next < len(spans) && at >= spans[next].start:
			if !inBody(spans[next], at) {
				fmt.Fprintf(hashes[next], "%d:%s\x00", tok, lit)
			}
		case isDirective:
			fmt.Fprintf(outside, "%d:%s\x00", tok, lit)
		case at < packageEnd:
			fmt.Fprintf(header, "%d:%s\x00", tok, lit)
		}
	}
	decls = append(decls, hex.EncodeToString(header.Sum(nil)))
	for _, h := range hashes {
		decls = append(decls, hex.EncodeToString(h.Sum(nil)))
	}
	if outside.Len() > 0 {
		directives = contentHash([]byte(outside.String()))
	}
	return decls, directives
}

// inBody reports whether the offset lies in the body of the function of sp.
func inBody(sp declSpan, at int) bool {
	return sp.bodyStart >= 0 && at >= sp.bodyStart && at < sp.bodyEnd
}

// declSpans are the spans of the declarations of file; false when a position
// lies outside src.
func declSpans(src []byte, file *ast.File, offset func(token.Pos) int) ([]declSpan, bool) {
	spans := make([]declSpan, 0, len(file.Decls))
	for _, decl := range file.Decls {
		sp := declSpan{start: offset(decl.Pos()), end: offset(decl.End()), bodyStart: -1, bodyEnd: -1}
		switch d := decl.(type) {
		case *ast.GenDecl:
			if d.Doc != nil {
				sp.start = offset(d.Doc.Pos())
			}
		case *ast.FuncDecl:
			if d.Doc != nil {
				sp.start = offset(d.Doc.Pos())
			}
			if d.Body != nil {
				sp.bodyStart, sp.bodyEnd = offset(d.Body.Lbrace), offset(d.Body.Rbrace)+1
			}
		}
		if sp.start < 0 || sp.end > len(src) || sp.start > sp.end || sp.bodyStart > sp.bodyEnd || sp.bodyEnd > sp.end {
			return nil, false
		}
		spans = append(spans, sp)
	}
	return spans, true
}

// directive reports whether a comment is a build or compiler directive.
func directive(comment string) bool {
	for _, prefix := range []string{"//go:", "//+build", "// +build", "//line "} {
		if strings.HasPrefix(comment, prefix) {
			return true
		}
	}
	return false
}

// apiOf is what importers see of d: its own API and the API of everything it
// imports, so that it composes.
func apiOf(d *directory) string {
	parts := []string{d.rel, d.api}
	for _, dep := range closure(d) {
		parts = append(parts, dep.rel, dep.api)
	}
	return digest(parts...)
}

// closure is every unit u imports, directly or not.
func closure(u *directory) []*directory {
	seen := map[*directory]bool{u: true}
	var out []*directory
	for stack := slices.Clone(u.deps); len(stack) > 0; {
		d := stack[len(stack)-1]
		stack = stack[:len(stack)-1]
		if seen[d] {
			continue
		}
		seen[d] = true
		out = append(out, d)
		stack = append(stack, d.deps...)
	}
	sort.Slice(out, func(i, j int) bool { return out[i].abs < out[j].abs })
	return out
}
