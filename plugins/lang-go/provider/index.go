package provider

import (
	"errors"
	"fmt"
	"go/ast"
	"go/token"
	"os"
	"path"
	"path/filepath"
	"runtime"
	"slices"
	"sort"
	"strconv"
	"strings"

	"github.com/siyul-park/lighthouse/plugins/lang-go/sdk"
	"golang.org/x/mod/modfile"
	"golang.org/x/tools/go/packages"
)

// run is the state of one index request.
type run struct {
	root string
	opts options

	// overlays hold the text that stands in for a file, by absolute path.
	overlays map[string][]byte
	// requested are the files the analysis loads: those of the units asked
	// for. emit are the files that have a fragment in the answer.
	requested    map[string]sdk.FileRef
	emit         map[string]bool
	astRequested map[string]bool
	fragments    map[string]*sdk.Fragment
	claimed      map[string]bool
	// problems holds one reason per file that could not be fully analyzed.
	problems      map[string]string
	excludedFiles map[string]bool
	// excludedClaimed are the excluded files no package took.
	excludedClaimed map[string]bool
	result          answer
	// unloaded is the gap of each asked file whose module the go command could
	// not load.
	unloaded map[string]sdk.Incomplete
	// loads counts the batches the run had the go command load, and packages
	// the packages, test variants included, that the batches gave.
	loads, packages int
	// chain is where the go command keeps its libraries, once read.
	chain *toolchain
	// snippetFiles are the units of the regions, by the file that stands for
	// each: they are analysed with the rest but are no files of the request.
	snippetFiles map[string]*snippet
	// times is where the request's time goes.
	times *timings
}

// batch is the set of files that one go.mod governs. Files with no go.mod form
// one synthetic batch rooted at the project root.
type batch struct {
	dir       string
	synthetic bool
	files     []string
}

// loader loads the batches in the background, at most one load per CPU in
// flight or waiting to be read, and hands the results out in batch order, so
// that what is read from them does not depend on which load finished first.
type loader struct {
	ready []chan loaded
	slots chan struct{}
	read  int
}

// loaded is what loading the packages of one batch gave.
type loaded struct {
	pkgs []*packages.Package
	err  error
}

// answer is what the analysis of a request found, before it is split into the
// answers of the units.
type answer struct {
	Fragments  []sdk.Fragment
	Sources    []sdk.Source
	Notices    []string
	Incomplete []sdk.Incomplete
}

const loadMode = packages.NeedName | packages.NeedFiles | packages.NeedCompiledGoFiles |
	packages.NeedImports | packages.NeedSyntax | packages.NeedTypes | packages.NeedTypesInfo

// syntheticModule names the module assumed for Go files with no go.mod.
const syntheticModule = "lighthouse.invalid/workspace"

func newRun(params sdk.IndexParams, opts options) *run {
	r := &run{
		root:            params.Project.Root,
		opts:            opts,
		overlays:        map[string][]byte{},
		requested:       map[string]sdk.FileRef{},
		emit:            map[string]bool{},
		astRequested:    map[string]bool{},
		fragments:       map[string]*sdk.Fragment{},
		claimed:         map[string]bool{},
		problems:        map[string]string{},
		excludedFiles:   map[string]bool{},
		unloaded:        map[string]sdk.Incomplete{},
		excludedClaimed: map[string]bool{},
		snippetFiles:    map[string]*snippet{},
		result:          answer{},
		times:           &timings{},
	}
	for _, u := range params.Units {
		for _, f := range u.Files {
			if f.Region != nil {
				continue
			}
			r.requested[f.Path] = f
			r.emit[f.Path] = true
			if f.SourceAST {
				r.astRequested[f.Path] = true
			}
		}
	}
	for _, o := range params.Context.Overlays {
		r.overlays[filepath.Join(r.root, filepath.FromSlash(o.Path))] = []byte(o.Text)
	}
	return r
}

func (r *run) index() {
	candidates := r.candidates()
	batches := r.batches(candidates)
	r.loads = len(batches)
	loads := r.loadAll(batches)
	for _, b := range batches {
		waited := r.times.measure(phaseLoad)
		got := loads.next()
		waited()
		r.analyze(b, got)
	}
	for _, rel := range candidates {
		if !r.claimed[rel] {
			r.unclaimed(rel)
		}
	}
	r.excludedTests(candidates)
}

// candidates are the requested files, sorted: the host lists the files of the
// project, so every one is analyzed.
func (r *run) candidates() []string {
	candidates := make([]string, 0, len(r.requested))
	for rel := range r.requested {
		candidates = append(candidates, rel)
	}
	sort.Strings(candidates)
	return candidates
}

// finish is the answer's fragments, trees and gaps, of the files that have
// them in it, in order of path.
func (r *run) finish() answer {
	defer r.times.measure(phaseSerialise)()
	paths := make([]string, 0, len(r.fragments))
	for path := range r.fragments {
		if r.emit[path] && r.snippetFiles[path] == nil {
			paths = append(paths, path)
		}
	}
	sort.Strings(paths)
	for _, path := range paths {
		r.result.Fragments = append(r.result.Fragments, *r.fragments[path])
	}
	sort.Slice(r.result.Sources, func(i, j int) bool {
		return r.result.Sources[i].Path < r.result.Sources[j].Path
	})
	for path, reason := range r.problems {
		if r.snippetFiles[path] != nil || !r.emit[path] {
			continue
		}
		r.result.Incomplete = append(r.result.Incomplete, sdk.Incomplete{Path: path, Reason: reason})
	}
	sort.Slice(r.result.Incomplete, func(i, j int) bool {
		a, b := r.result.Incomplete[i], r.result.Incomplete[j]
		return a.Path < b.Path || (a.Path == b.Path && a.Reason < b.Reason)
	})
	return r.result
}

// batches assigns files to the nearest go.mod at or above their directory.
func (r *run) batches(files []string) []*batch {
	byDir := map[string]*batch{}
	cache := map[string]string{}
	for _, rel := range files {
		dir := filepath.Dir(filepath.Join(r.root, filepath.FromSlash(rel)))
		mod, ok := nearestModule(dir, cache)
		synthetic := !ok
		if synthetic {
			mod = r.root
		}
		b := byDir[mod]
		if b == nil {
			b = &batch{dir: mod, synthetic: synthetic}
			byDir[mod] = b
		}
		b.files = append(b.files, rel)
	}
	out := make([]*batch, 0, len(byDir))
	for _, b := range byDir {
		out = append(out, b)
	}
	sort.Slice(out, func(i, j int) bool { return out[i].dir < out[j].dir })
	return out
}

// analyze reads the code model out of the packages that loading b gave.
func (r *run) analyze(b *batch, l loaded) {
	pkgs, ok := r.unpack(b, l)
	if !ok {
		return
	}
	r.packages += len(pkgs)
	defer r.times.measure(phaseAnalyse)()
	r.collectSources(pkgs)
	res := newResolver(r.root, pkgs, r.localModule(b))
	r.collectIgnored(pkgs)
	r.claim(pkgs, res)
	r.packageErrors(pkgs)
}

// loadAll starts loading the packages of every batch. Batches share nothing
// but the go command's caches, so their loads are independent. The load of a
// run that sets the go binary edits this process's PATH (options.load), which
// concurrent loads would race on; those loads therefore all finish here, one
// after the other, before any analysis starts, and nothing else runs while
// PATH is edited.
func (r *run) loadAll(batches []*batch) *loader {
	l := &loader{ready: make([]chan loaded, len(batches)), slots: make(chan struct{}, runtime.GOMAXPROCS(0))}
	for i := range l.ready {
		l.ready[i] = make(chan loaded, 1)
	}
	if r.opts.Go != "" {
		defer r.times.measure(phaseLoad)()
		for i, b := range batches {
			pkgs, err := r.loadPackages(b)
			l.ready[i] <- loaded{pkgs: pkgs, err: err}
		}
		return l
	}
	go func() {
		for i, b := range batches {
			l.slots <- struct{}{}
			go func() {
				pkgs, err := r.loadPackages(b)
				l.ready[i] <- loaded{pkgs: pkgs, err: err}
			}()
		}
	}()
	return l
}

// unpack returns the packages of b, recording why when the go command failed.
func (r *run) unpack(b *batch, l loaded) ([]*packages.Package, bool) {
	if l.err == nil {
		return l.pkgs, true
	}
	dir, inside := r.rel(b.dir)
	if !inside {
		dir = b.dir
	}
	// The gap says nothing of which files were asked: every unit of the module
	// keeps the same one with its answer, and the host holds it once. It names
	// the module's go.mod, or the project where the project holds none.
	named := "."
	if inside && !b.synthetic {
		named = path.Join(dir, "go.mod")
	}
	gap := sdk.Incomplete{Path: named, Reason: fmt.Sprintf("go list failed in %s: %v", dir, l.err)}
	for _, rel := range b.files {
		r.unloaded[rel] = gap
		r.fileOnly(rel)
		r.problems[rel] = "go list failed"
	}
	return nil, false
}

// loadPackages type-checks the packages of b. It reads the run and changes
// nothing in it.
func (r *run) loadPackages(b *batch) ([]*packages.Package, error) {
	cfg := &packages.Config{
		Mode:       loadMode,
		Dir:        b.dir,
		Env:        r.opts.environ(),
		BuildFlags: r.opts.buildFlags(true),
		Tests:      true,
		Fset:       token.NewFileSet(),
	}
	cfg.Overlay = map[string][]byte{}
	for path, text := range r.overlays {
		cfg.Overlay[path] = text
	}
	if b.synthetic {
		cfg.Overlay[filepath.Join(b.dir, "go.mod")] = []byte("module " + syntheticModule + "\n\ngo 1.21\n")
	}
	var pkgs []*packages.Package
	var err error
	r.opts.load(func() {
		pkgs, err = packages.Load(cfg, b.patterns(r.root)...)
		if err == nil && slices.ContainsFunc(pkgs, usesCgo) {
			// What cgo writes names the directory it was written in, which
			// -trimpath leaves out of the cache key: another checkout would be
			// given the files of this one.
			cfg.BuildFlags, cfg.Fset = r.opts.buildFlags(false), token.NewFileSet()
			pkgs, err = packages.Load(cfg, b.patterns(r.root)...)
		}
	})
	if err == nil && len(pkgs) == 0 && len(b.files) > 0 {
		// An environment the go command rejects, such as an unsupported
		// GOOS/GOARCH pair, lists nothing and says nothing to go/packages.
		err = errors.New("the go command listed no package; check GOOS, GOARCH, GOFLAGS and the tags and env of [languages.go]")
	}
	return pkgs, err
}

// localModule reads the module path of the batch's go.mod.
func (r *run) localModule(b *batch) *goModule {
	dir, ok := r.rel(b.dir)
	if !ok {
		return nil
	}
	if dir == "" {
		dir = "."
	}
	if b.synthetic {
		return &goModule{path: syntheticModule, dir: dir}
	}
	data, err := os.ReadFile(filepath.Join(b.dir, "go.mod"))
	if err != nil {
		return nil
	}
	file, err := modfile.ParseLax("go.mod", data, nil)
	if err != nil || file.Module == nil {
		return nil
	}
	return &goModule{path: file.Module.Mod.Path, dir: dir}
}

// claim builds the fragment of every requested file from the first package
// variant that type-checked it.
func (r *run) claim(pkgs []*packages.Package, res *resolver) {
	for _, pkg := range claimOrder(pkgs) {
		if pkg.TypesInfo == nil || pkg.Types == nil {
			continue
		}
		for _, file := range pkg.Syntax {
			name, _ := sourceFile(pkg, file)
			rel, ok := r.rel(name)
			if !ok || r.claimed[rel] || !r.isRequested(rel) {
				continue
			}
			src, ok := r.overlays[filepath.Join(r.root, filepath.FromSlash(rel))]
			if !ok {
				var err error
				src, err = os.ReadFile(filepath.Join(r.root, filepath.FromSlash(rel)))
				if err != nil {
					continue
				}
			}
			r.claimed[rel] = true
			u := newUnit(rel, file, pkg, src, res)
			u.frag.File.Stem = r.stemOf(rel)
			u.small = r.opts.SmallInterfaces
			if s := r.snippetFiles[rel]; s != nil {
				u.place(s)
			}
			r.fragments[rel] = u.fragment()
		}
	}
}

// packageErrors records, per requested file, the first load, parse or type
// error that touched it. Files excluded by build constraints are no error, and
// the compiler output the go command attaches to a package that fails to build
// repeats its type errors, so it only counts when nothing else explains the
// failure.
func (r *run) packageErrors(pkgs []*packages.Package) {
	reasons := map[string][]string{}
	for _, pkg := range pkgs {
		for _, e := range explained(pkg.Errors) {
			if strings.Contains(e.Msg, "build constraints exclude all Go files") {
				continue
			}
			reason := describe(e)
			for _, rel := range r.errorFiles(pkg, e) {
				if !slices.Contains(reasons[rel], reason) {
					reasons[rel] = append(reasons[rel], reason)
				}
			}
		}
	}
	for rel, list := range reasons {
		r.problems[rel] = list[0]
		if len(list) > 1 {
			r.problems[rel] = fmt.Sprintf("%s (+%d more error(s))", list[0], len(list)-1)
		}
	}
}

// errorFiles are the requested files an error is about: the file of its
// position, else every requested file of the package.
func (r *run) errorFiles(pkg *packages.Package, e packages.Error) []string {
	if rel, ok := r.rel(positionFile(e.Pos)); ok && r.isRequested(rel) {
		return []string{rel}
	}
	var out []string
	for _, f := range slices.Concat(pkg.GoFiles, pkg.IgnoredFiles) {
		if rel, ok := r.rel(f); ok && r.isRequested(rel) {
			out = append(out, rel)
		}
	}
	return out
}

func (r *run) collectIgnored(pkgs []*packages.Package) {
	for _, pkg := range pkgs {
		for _, f := range pkg.IgnoredFiles {
			if rel, ok := r.rel(f); ok {
				r.excludedFiles[rel] = true
			}
		}
	}
}

// unclaimed explains a file no package type-checked.
func (r *run) unclaimed(rel string) {
	r.fileOnly(rel)
	if _, known := r.problems[rel]; known {
		return
	}
	if r.excludedFiles[rel] {
		r.excludedClaimed[rel] = true
		return
	}
	r.problems[rel] = "not part of any package the go command loaded"
}

func (r *run) fileOnly(rel string) {
	r.fragments[rel] = emptyFragment(sdk.FileInfo{Path: rel, Stem: r.stemOf(rel)})
}

// rel is the project-relative, slash-separated form of an absolute path.
func (r *run) rel(abs string) (string, bool) {
	p, err := filepath.Rel(r.root, abs)
	if err != nil || p == ".." || strings.HasPrefix(p, ".."+string(filepath.Separator)) {
		return "", false
	}
	return filepath.ToSlash(p), true
}

func (r *run) isRequested(rel string) bool {
	_, ok := r.requested[rel]
	return ok
}

// patterns are the package directories of b's files, relative to its go.mod.
func (b *batch) patterns(root string) []string {
	dirs := map[string]bool{}
	for _, rel := range b.files {
		abs := filepath.Dir(filepath.Join(root, filepath.FromSlash(rel)))
		if p, err := filepath.Rel(b.dir, abs); err == nil {
			dirs[p] = true
		}
	}
	out := make([]string, 0, len(dirs))
	for d := range dirs {
		if d == "." {
			out = append(out, ".")
		} else {
			out = append(out, "./"+filepath.ToSlash(d))
		}
	}
	sort.Strings(out)
	return out
}

// next waits for the load of the next batch in order and frees its slot.
func (l *loader) next() loaded {
	got := <-l.ready[l.read]
	l.read++
	select {
	case <-l.slots:
	default: // loaded up front, no slot was taken
	}
	return got
}

// usesCgo reports whether the go command compiles a file of p that is not one
// of p's own.
func usesCgo(p *packages.Package) bool {
	return slices.ContainsFunc(p.CompiledGoFiles, func(f string) bool { return writtenFor(p, f) })
}

// writtenFor reports whether the go command wrote the file name in place of one
// of p's own, as cgo does.
func writtenFor(p *packages.Package, name string) bool {
	return !slices.Contains(p.GoFiles, name)
}

// sourceFile is the name of the file of p that file was parsed from, and
// whether the parser read one that cgo wrote in its place: only its line
// directives name it then. A file read as written keeps its own name, whatever
// a line directive above its package clause says.
func sourceFile(p *packages.Package, file *ast.File) (name string, rewritten bool) {
	// A file whose package clause cannot be parsed has no position, and no name.
	parsed := p.Fset.File(file.Pos())
	if parsed == nil {
		return "", false
	}
	if read := parsed.Name(); !writtenFor(p, read) {
		return read, false
	}
	return p.Fset.Position(file.Package).Filename, true
}

// positionFile strips the trailing :line:col of a position.
func positionFile(pos string) string {
	for i := 0; i < 2; i++ {
		at := strings.LastIndex(pos, ":")
		if at < 0 {
			return pos
		}
		if _, err := strconv.Atoi(pos[at+1:]); err != nil {
			return pos
		}
		pos = pos[:at]
	}
	return pos
}

func emptyResult() sdk.IndexResult {
	return sdk.IndexResult{
		Units:      []sdk.UnitResult{},
		Notices:    []string{},
		Incomplete: []sdk.Incomplete{},
	}
}

func emptyFragment(file sdk.FileInfo) *sdk.Fragment {
	return &sdk.Fragment{
		File:       file,
		Modules:    []sdk.Module{},
		Symbols:    []sdk.Symbol{},
		References: []sdk.Holder{},
		Functions:  []sdk.FunctionSummary{},
		Comments:   []sdk.Span{},
	}
}

func nearestModule(dir string, cache map[string]string) (string, bool) {
	var visited []string
	found, ok := "", false
	for at := dir; ; at = filepath.Dir(at) {
		if hit, cached := cache[at]; cached {
			found, ok = hit, hit != ""
			break
		}
		visited = append(visited, at)
		if _, err := os.Stat(filepath.Join(at, "go.mod")); err == nil {
			found, ok = at, true
			break
		}
		if filepath.Dir(at) == at {
			break
		}
	}
	for _, v := range visited {
		cache[v] = found
	}
	return found, ok
}

// claimOrder puts external test packages first, then test variants, then
// plain packages, so each file is read from the variant that sees the most
// of it. The synthetic package of a test binary has no requested files.
func claimOrder(pkgs []*packages.Package) []*packages.Package {
	rank := func(p *packages.Package) int {
		switch {
		case isExternalTest(p):
			return 0
		case p.ForTest != "":
			return 1
		default:
			return 2
		}
	}
	out := slices.Clone(pkgs)
	sort.SliceStable(out, func(i, j int) bool { return rank(out[i]) < rank(out[j]) })
	return out
}

// explained drops compile output when a parse, type or other list error says
// why the package failed.
func explained(errs []packages.Error) []packages.Error {
	var source []packages.Error
	for _, e := range errs {
		if e.Kind != packages.ListError || !strings.HasPrefix(e.Msg, "# ") {
			source = append(source, e)
		}
	}
	if len(source) == 0 {
		return errs
	}
	return source
}

// describe is `line:col: message` for positioned errors, else the message,
// reduced to its first line.
func describe(e packages.Error) string {
	msg, _, _ := strings.Cut(e.Msg, "\n")
	file := positionFile(e.Pos)
	if file == "" || file == e.Pos {
		return msg
	}
	return strings.TrimPrefix(e.Pos, file+":") + ": " + msg
}
