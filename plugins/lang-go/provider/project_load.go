package provider

import (
	"errors"
	"go/ast"
	"go/parser"
	"go/scanner"
	"go/token"
	"go/types"
	"runtime"
	"sync"

	"golang.org/x/tools/go/packages"
)

// importer resolves the imports of one package of the project.
type importer struct {
	loading *loading
	pkg     *packages.Package
}

// loading type-checks from source the packages that the go command listed.
type loading struct {
	fset    *token.FileSet
	overlay map[string][]byte
	roots   map[*packages.Package]bool
	// external are the packages read from export data, by import path.
	external map[string]*packages.Package
	// parsed holds one parse per file: a package and its test variant share it.
	parsed sync.Map
}

// metadataMode lists packages without compiling them: asking for types would
// make the go command build the export data of each, the project's included.
// The go command looks into embed patterns only when their files are asked for.
const metadataMode = packages.NeedName | packages.NeedFiles | packages.NeedCompiledGoFiles |
	packages.NeedImports | packages.NeedModule | packages.NeedTypesSizes | packages.NeedEmbedFiles |
	packages.NeedForTest

// checking holds one slot per CPU for parsing and type-checking.
var checking = make(chan struct{}, runtime.GOMAXPROCS(0))

// Import is the package imported as path. The go command's graph has no edge
// for a missing package or for the one that closes an import cycle.
func (i importer) Import(path string) (*types.Package, error) {
	if path == "unsafe" {
		return types.Unsafe, nil
	}
	dep := i.pkg.Imports[path]
	if dep == nil {
		return nil, errors.New("no metadata for " + path)
	}
	// Export data that cannot be read leaves the reason on the package.
	if e := i.loading.external[dep.PkgPath]; !dep.Types.Complete() && e != nil && len(e.Errors) > 0 {
		return nil, errors.New(e.Errors[len(e.Errors)-1].Msg)
	}
	return dep.Types, nil
}

// export gives the packages in rest their types, read from the export data of
// the go command for the packages at paths and what they import. A package the
// go command cannot compile is checked from source.
func (l *loading) export(cfg *packages.Config, paths []string, rest []*packages.Package) error {
	// No pattern means the directory itself, which compiles the project.
	if len(paths) > 0 {
		// No overlay: it stands in for files of the project alone, and with
		// one go/packages reads no export data.
		pkgs, err := packages.Load(&packages.Config{
			Mode:       packages.NeedName | packages.NeedImports | packages.NeedTypes,
			Dir:        cfg.Dir,
			Env:        cfg.Env,
			BuildFlags: cfg.BuildFlags,
			Fset:       l.fset,
		}, paths...)
		if err != nil {
			return err
		}
		packages.Visit(pkgs, nil, func(p *packages.Package) { l.external[p.PkgPath] = p })
	}
	for _, p := range rest {
		switch e := l.external[p.PkgPath]; {
		case p.PkgPath == "unsafe":
			p.Types = types.Unsafe
		case e != nil:
			p.Types = e.Types
		default:
			p.Types = types.NewPackage(p.PkgPath, p.Name)
		}
	}
	return nil
}

// check parses and type-checks p, whose imports are checked. Only a root has
// its function bodies checked and its uses recorded.
func (l *loading) check(p *packages.Package) {
	p.Syntax = []*ast.File{}
	for _, name := range p.CompiledGoFiles {
		file, err := l.parse(name)
		if file != nil {
			p.Syntax = append(p.Syntax, file)
		}
		p.Errors = append(p.Errors, parseErrors(err)...)
	}
	config := types.Config{
		Importer:         importer{l, p},
		IgnoreFuncBodies: !l.roots[p],
		Sizes:            p.TypesSizes,
		Error: func(err error) {
			var e types.Error
			if errors.As(err, &e) {
				p.Errors = append(p.Errors, packages.Error{Pos: e.Fset.Position(e.Pos).String(), Msg: e.Msg, Kind: packages.TypeError})
			}
		},
	}
	if p.Module != nil && p.Module.GoVersion != "" {
		config.GoVersion = "go" + p.Module.GoVersion
	}
	if l.roots[p] {
		p.TypesInfo = &types.Info{
			Types:      map[ast.Expr]types.TypeAndValue{},
			Defs:       map[*ast.Ident]types.Object{},
			Uses:       map[*ast.Ident]types.Object{},
			Selections: map[*ast.SelectorExpr]*types.Selection{},
		}
	}
	if err := types.NewChecker(&config, l.fset, p.Types, p.TypesInfo).Files(p.Syntax); err != nil && len(p.Errors) == 0 {
		p.Errors = append(p.Errors, packages.Error{Pos: "-", Msg: err.Error()})
	}
}

// parse parses a file once, from its overlay when it has one.
func (l *loading) parse(name string) (*ast.File, error) {
	once, _ := l.parsed.LoadOrStore(name, sync.OnceValues(func() (*ast.File, error) {
		var src any
		if text, ok := l.overlay[name]; ok {
			src = text
		}
		return parser.ParseFile(l.fset, name, src, parser.AllErrors|parser.ParseComments)
	}))
	return once.(func() (*ast.File, error))()
}

// typecheck gives the listed packages their syntax and types. Those of the
// project are checked from source in the order of their imports, the others
// are read from the export data of the go command: the roots, the packages of
// modules that have no version (the main module, a workspace, a `replace` by a
// directory) and every package that imports one of these are the project's.
func typecheck(cfg *packages.Config, roots []*packages.Package) error {
	l := &loading{fset: cfg.Fset, overlay: cfg.Overlay, roots: map[*packages.Package]bool{}, external: map[string]*packages.Package{}}
	for _, p := range roots {
		l.roots[p] = true
	}
	source := map[*packages.Package]chan struct{}{}
	var order, rest []*packages.Package
	imported := map[string]bool{}
	var patterns []string
	packages.Visit(roots, nil, func(p *packages.Package) {
		local := l.roots[p] || unversioned(p.Module)
		for _, dep := range p.Imports {
			local = local || source[dep] != nil
		}
		if !local {
			rest = append(rest, p)
			return
		}
		source[p] = make(chan struct{})
		order = append(order, p)
		for _, dep := range p.Imports {
			if source[dep] == nil && dep.PkgPath != "unsafe" && !imported[dep.PkgPath] {
				imported[dep.PkgPath] = true
				patterns = append(patterns, dep.PkgPath)
			}
		}
	})
	if err := l.export(cfg, patterns, rest); err != nil {
		return err
	}
	for _, p := range order {
		p.Types, p.Fset = types.NewPackage(p.PkgPath, p.Name), l.fset
	}
	var wait sync.WaitGroup
	for _, p := range order {
		wait.Go(func() {
			defer close(source[p])
			for _, dep := range p.Imports {
				if done := source[dep]; done != nil {
					<-done
				}
			}
			checking <- struct{}{}
			defer func() { <-checking }()
			l.check(p)
		})
	}
	wait.Wait()
	return nil
}

// unversioned reports a module whose files are the project's to edit.
func unversioned(m *packages.Module) bool {
	if m != nil && m.Replace != nil {
		m = m.Replace
	}
	return m != nil && m.Version == ""
}

// parseErrors are the errors of a parse as go/packages states them.
func parseErrors(err error) []packages.Error {
	if err == nil {
		return nil
	}
	var list scanner.ErrorList
	if !errors.As(err, &list) {
		return []packages.Error{{Pos: "-", Msg: err.Error(), Kind: packages.ParseError}}
	}
	out := make([]packages.Error, len(list))
	for i, e := range list {
		out[i] = packages.Error{Pos: e.Pos.String(), Msg: e.Msg, Kind: packages.ParseError}
	}
	return out
}
