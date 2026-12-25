package provider

import (
	"errors"
	"io/fs"
	"os"
	"os/exec"
	"path"
	"path/filepath"
	"slices"
	"sort"
	"strconv"
	"strings"

	"golang.org/x/mod/modfile"
	"golang.org/x/mod/module"
)

// outside adds the modules the project builds with that live outside it (the
// targets of local `replace` directives and the members of a go.work), so
// their packages are linked as the imports of the units that use them, and
// lists the files outside the project the answers depend on: the host records
// them with each answer and asks again when one changed.
func (pl *planner) outside(batches []*batch) {
	seen := map[string]bool{}
	add := func(path string) {
		if !seen[path] {
			seen[path] = true
			pl.reads = append(pl.reads, path)
		}
	}
	module := func(dir, path string) {
		if mod, ok := moduleAt(dir); ok {
			pl.modules = append(pl.modules, moduleRoot{path: pathOr(path, mod), dir: dir})
		}
		walkSources(dir, add)
	}
	replaces := func(base string, list []*modfile.Replace) {
		for _, rep := range list {
			if rep.New.Version != "" {
				continue
			}
			if dir, ok := pl.elsewhere(base, rep.New.Path); ok {
				module(dir, rep.Old.Path)
			}
		}
	}
	for _, b := range batches {
		if b.synthetic {
			continue
		}
		if data, err := os.ReadFile(filepath.Join(b.dir, "go.mod")); err == nil {
			if file, err := modfile.Parse("go.mod", data, nil); err == nil {
				replaces(b.dir, file.Replace)
			}
		}
		pl.vendor(b.dir, add)
	}
	if len(batches) > 0 {
		pl.workspace(batches[0].dir, add, module, replaces)
	}
	sort.Strings(pl.reads)
}

// workspace reads the go.work the go command uses in dir, if there is one.
func (pl *planner) workspace(dir string, add func(string), module func(dir, path string), replaces func(string, []*modfile.Replace)) {
	cmd := exec.Command(pl.r.opts.bin, "env", "GOWORK")
	cmd.Dir = dir
	cmd.Env = pl.r.opts.environ()
	out, err := cmd.Output()
	work := strings.TrimSpace(string(out))
	if err != nil || work == "" || work == "off" {
		return
	}
	data, err := os.ReadFile(work)
	if err != nil {
		return
	}
	file, err := modfile.ParseWork(work, data, nil)
	if err != nil {
		return
	}
	base := filepath.Dir(work)
	// A workspace builds with its own vendor directory, not those of its
	// modules.
	clear(pl.vendors)
	pl.vendor(base, add)
	if _, inside := pl.r.rel(work); !inside {
		add(work)
		add(work + ".sum")
	}
	for _, use := range file.Use {
		if target, ok := pl.elsewhere(base, use.Path); ok {
			module(target, "")
		}
	}
	replaces(base, file.Replace)
}

// elsewhere is the directory a path of a go.mod or go.work in base names,
// when it is outside the project.
func (pl *planner) elsewhere(base, path string) (string, bool) {
	target := filepath.FromSlash(path)
	if !filepath.IsAbs(target) {
		target = filepath.Join(base, target)
	}
	if resolved, err := filepath.EvalSymlinks(target); err == nil {
		target = resolved
	}
	if _, inside := pl.r.rel(target); inside {
		return "", false
	}
	info, err := os.Stat(target)
	return target, err == nil && info.IsDir()
}

// vendor notes what the go command reads in the vendor directory of dir. Its
// list of packages is a read even when there is none: it may appear.
func (pl *planner) vendor(dir string, add func(string)) {
	modules := filepath.Join(dir, "vendor", "modules.txt")
	add(modules)
	data, err := os.ReadFile(modules)
	if err != nil {
		return
	}
	packages := map[string]bool{}
	for line := range strings.Lines(string(data)) {
		if line = strings.TrimSpace(line); line != "" && !strings.HasPrefix(line, "#") {
			packages[line] = true
		}
	}
	pl.vendors[dir] = packages
}

// linkVendored links u to the vendored package of an import path, from the
// nearest vendor directory above it that lists the package; one that is listed
// and not there is a read, since it may appear.
func (pl *planner) linkVendored(u *directory, path string) bool {
	for root := u.abs; ; root = filepath.Dir(root) {
		if pl.vendors[root][path] {
			dir := filepath.Join(root, "vendor", filepath.FromSlash(path))
			switch dep := pl.unit(dir); {
			case dep == nil:
				u.reads = append(u.reads, dir)
			case dep != u:
				dep.vendored = true
				u.deps = append(u.deps, dep)
			}
			return true
		}
		if root == filepath.Dir(root) {
			return false
		}
	}
}

// awaited states the module in the module cache that path, an import of u,
// belongs to when it is not there: the answer of u changes when it arrives.
func (pl *planner) awaited(u *directory, path string) {
	mod := requirement(u.abs, path)
	cached := pl.r.cached(mod)
	if cached == "" {
		return
	}
	if _, err := os.Stat(cached); errors.Is(err, fs.ErrNotExist) {
		u.reads = append(u.reads, cached)
	}
}

// unitReads are the files the answer of d depends on that are not in the key of
// a unit: those outside the project, and in it what the host did not list. A
// directory stands for the names it holds. A dependency the host lists no file
// of is no unit, so d states what it reads of it; what lies behind a unit, that
// unit states, and its `api` tells d.
func (pl *planner) unitReads(d *directory) []string {
	out := slices.Concat(pl.reads, d.reads)
	seen := map[*directory]bool{d: true}
	for stack := slices.Clone(d.deps); len(stack) > 0; {
		dep := stack[len(stack)-1]
		stack = stack[:len(stack)-1]
		if seen[dep] || dep.listed {
			continue
		}
		seen[dep] = true
		out = append(out, dep.reads...)
		stack = append(stack, dep.deps...)
	}
	slices.Sort(out)
	return slices.Compact(out)
}

// requirement is the module version that the go.mod above dir takes the
// package of an import path from; zero where it requires none that holds it.
func requirement(dir, path string) module.Version {
	data, err := os.ReadFile(filepath.Join(dir, "go.mod"))
	for errors.Is(err, fs.ErrNotExist) && dir != filepath.Dir(dir) {
		dir = filepath.Dir(dir)
		data, err = os.ReadFile(filepath.Join(dir, "go.mod"))
	}
	if err != nil {
		return module.Version{}
	}
	file, err := modfile.Parse("go.mod", data, nil)
	if err != nil {
		return module.Version{}
	}
	var mod module.Version
	for _, req := range file.Require {
		if strings.HasPrefix(path+"/", req.Mod.Path+"/") && len(req.Mod.Path) > len(mod.Path) {
			mod = req.Mod
		}
	}
	for _, rep := range file.Replace {
		if rep.Old.Path == mod.Path && (rep.Old.Version == "" || rep.Old.Version == mod.Version) {
			mod = rep.New
		}
	}
	return mod
}

// moduleAt is the module path the go.mod in dir declares.
func moduleAt(dir string) (string, bool) {
	data, err := os.ReadFile(filepath.Join(dir, "go.mod"))
	if err != nil {
		return "", false
	}
	file, err := modfile.ParseLax("go.mod", data, nil)
	if err != nil || file.Module == nil {
		return "", false
	}
	return file.Module.Mod.Path, true
}

// pathOr is the import path a `replace` gives the module, else the one the
// module declares.
func pathOr(replaced, declared string) string {
	if replaced != "" {
		return replaced
	}
	return declared
}

// walkSources calls add with the Go sources and module files under dir.
func walkSources(dir string, add func(string)) {
	_ = filepath.WalkDir(dir, func(path string, entry fs.DirEntry, err error) error {
		if err != nil || entry.IsDir() {
			return nil
		}
		if name := entry.Name(); strings.HasSuffix(name, ".go") || name == "go.mod" || name == "go.sum" {
			add(path)
		}
		return nil
	})
}

// embedPatterns are the patterns of the `//go:embed` lines of src.
func embedPatterns(src []byte) []string {
	var out []string
	for line := range strings.Lines(string(src)) {
		args, ok := strings.CutPrefix(strings.TrimSpace(line), "//go:embed")
		if !ok || args == strings.TrimLeft(args, " \t") {
			continue
		}
		for args = strings.TrimSpace(args); args != ""; args = strings.TrimSpace(args) {
			var pattern string
			if quoted, err := strconv.QuotedPrefix(args); err == nil {
				pattern, _ = strconv.Unquote(quoted)
				args = args[len(quoted):]
			} else if end := strings.IndexAny(args, " \t"); end >= 0 {
				pattern, args = args[:end], args[end:]
			} else {
				pattern, args = args, ""
			}
			out = append(out, strings.TrimPrefix(pattern, "all:"))
		}
	}
	return out
}

// embedDirs calls add with the directories the go command looks in for the
// embed pattern of a file in dir: those each element of the pattern is matched
// in, and all below a directory it matches.
func embedDirs(dir, pattern string, add func(string)) {
	at := []string{dir}
	for element := range strings.SplitSeq(pattern, "/") {
		var next []string
		for _, d := range at {
			add(d)
			entries, _ := os.ReadDir(d)
			for _, e := range entries {
				if ok, _ := path.Match(element, e.Name()); ok && e.IsDir() {
					next = append(next, filepath.Join(d, e.Name()))
				}
			}
		}
		at = next
	}
	for _, d := range at {
		_ = filepath.WalkDir(d, func(p string, entry fs.DirEntry, err error) error {
			if err == nil && entry.IsDir() {
				add(p)
			}
			return nil
		})
	}
}
