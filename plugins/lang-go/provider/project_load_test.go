package provider_test

import (
	"encoding/json"
	"fmt"
	"maps"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"slices"
	"strings"
	"testing"

	"github.com/siyul-park/lighthouse/plugins/lang-go/provider"
	"github.com/siyul-park/lighthouse/plugins/lang-go/sdk"
	"github.com/stretchr/testify/require"
)

// loadFixtures are projects whose packages each hold a `MARK`, so that no
// build cache holds them yet.
var loadFixtures = map[string]map[string]string{
	"a chain of packages and a module replaced by a directory": {
		"go.mod":            testModule + "\nrequire example.com/in v0.0.0\n\nreplace example.com/in => ./in\n",
		"in/go.mod":         "module example.com/in\n\ngo 1.22\n",
		"in/in.go":          "package in\n\nconst mark = \"MARK\"\n\nfunc In() {}\n",
		"low/low.go":        "package low\n\nimport \"fmt\"\n\nconst mark = \"MARK\"\n\nfunc L() { fmt.Println(mark) }\n",
		"mid/mid.go":        "package mid\n\nimport (\n\t\"example.com/in\"\n\t\"example.com/m/low\"\n)\n\nconst mark = \"MARK\"\n\nfunc M() { low.L(); in.In() }\n",
		"high/high.go":      "package high\n\nimport \"example.com/m/mid\"\n\nconst mark = \"MARK\"\n\nfunc H() { mid.M() }\n",
		"high/high_test.go": "package high_test\n\nimport (\n\t\"testing\"\n\n\t\"example.com/m/high\"\n)\n\nfunc TestH(t *testing.T) { high.H() }\n",
	},
	"a vendored module that imports the project": {
		"go.mod":                    testModule + "\nrequire example.com/v v1.0.0\n",
		"vendor/modules.txt":        "# example.com/v v1.0.0\n## explicit; go 1.22\nexample.com/v\n",
		"vendor/example.com/v/v.go": "package v\n\nimport \"example.com/m/low\"\n\nconst mark = \"MARK\"\n\nfunc V() { low.L() }\n",
		"low/low.go":                "package low\n\nconst mark = \"MARK\"\n\nfunc L() {}\n",
		"high/high.go":              "package high\n\nimport \"example.com/v\"\n\nconst mark = \"MARK\"\n\nfunc H() { v.V() }\n",
	},
}

func TestProviderCompilesNothingOfTheProject(t *testing.T) {
	if runtime.GOOS == "windows" {
		t.Skip("the -toolexec program is a shell script")
	}
	for name, fixture := range loadFixtures {
		t.Run("after an edit of "+name, func(t *testing.T) {
			root := t.TempDir()
			for _, mark := range []string{root, root + " edited"} {
				for file, text := range fixture {
					writeFile(t, root, file, strings.ReplaceAll(text, "MARK", mark))
				}

				for _, pkg := range compiled(t, root) {
					require.NotContains(t, pkg, "example.com/", "compiled a package of the project")
				}
			}
		})
	}
}

// compiled indexes the project and gives the packages that the go command
// compiled for it, as its `-toolexec` program sees them.
func compiled(t *testing.T, root string) []string {
	t.Helper()
	dir := t.TempDir()
	log, spy := filepath.Join(dir, "log"), filepath.Join(dir, "spy")
	require.NoError(t, os.WriteFile(spy, fmt.Appendf(nil, "#!/bin/sh\ncase \"$1 $2\" in\n*/compile\\ -V=full) ;;\n*/compile\\ *) echo \"$TOOLEXEC_IMPORTPATH\" >>'%s' ;;\nesac\nexec \"$@\"\n", log), 0o755))
	options, err := json.Marshal(map[string]any{"env": map[string]string{"GOFLAGS": "-toolexec=" + spy}})
	require.NoError(t, err)

	got, _ := indexWith(t, provider.New("lang-go", "test"), root, map[string]json.RawMessage{"go": options})

	require.Contains(t, got, `"incomplete":[]`)
	text, err := os.ReadFile(log)
	if !os.IsNotExist(err) {
		require.NoError(t, err)
	}
	return strings.Fields(string(text))
}

func TestProviderGapsOfTheSource(t *testing.T) {
	for name, tc := range map[string]struct {
		files map[string]string
		gap   string
	}{
		"a type error": {
			map[string]string{"a.go": "package m\n\nfunc F() int { return \"x\" }\n"},
			"cannot use",
		},
		"a missing package": {
			map[string]string{"a.go": "package m\n\nimport \"example.com/m/nowhere\"\n\nvar _ = nowhere.X\n"},
			"nowhere",
		},
		"an import cycle": {
			map[string]string{
				"a/a.go": "package a\n\nimport \"example.com/m/b\"\n\nvar A = b.B\n",
				"b/b.go": "package b\n\nimport \"example.com/m/a\"\n\nvar B = a.A\n",
			},
			"import cycle",
		},
		"an embed pattern that matches nothing": {
			map[string]string{"a.go": "package m\n\nimport _ \"embed\"\n\n//go:embed nothing\nvar s string\n"},
			"no matching files",
		},
		"nothing for what only the compiler refuses": {
			map[string]string{"a.go": "package m\n\nfunc F()\n"},
			"",
		},
	} {
		t.Run("reports "+name, func(t *testing.T) {
			files := map[string]string{"go.mod": testModule}
			maps.Copy(files, tc.files)

			got := indexCopy(t, files, nil)

			if tc.gap == "" {
				require.Contains(t, got, `"incomplete":[]`)
				return
			}
			require.Contains(t, got, tc.gap)
		})
	}

	t.Run("reports the export data of a dependency that cannot be read", func(t *testing.T) {
		if runtime.GOOS == "windows" {
			t.Skip("the go wrapper is a shell script")
		}
		real, err := exec.LookPath("go")
		require.NoError(t, err)
		wrapper := filepath.Join(t.TempDir(), "go")
		require.NoError(t, os.WriteFile(wrapper, fmt.Appendf(nil, "#!/bin/sh\ncase \" $* \" in\n*' -export=true '*) '%[1]s' \"$@\" | sed -E 's#\"Export\": \"[^\"]*\"#\"Export\": \"/dev/null\"#' ;;\n*) exec '%[1]s' \"$@\" ;;\nesac\n", real), 0o755))
		options, err := json.Marshal(map[string]string{"go": wrapper})
		require.NoError(t, err)

		got := indexCopy(t, map[string]string{
			"go.mod": testModule,
			"a.go":   "package m\n\nimport \"strings\"\n\nfunc F() string { return strings.Repeat(\"a\", 2) }\n",
		}, map[string]json.RawMessage{"go": options})

		require.Contains(t, got, "could not import strings (reading /dev/null")
	})
}

func TestProviderReadsTheProjectFromSource(t *testing.T) {
	t.Run("a unit asked alone sees the interfaces of what it imports, directly or not", func(t *testing.T) {
		root := t.TempDir()
		writeTree(t, root, map[string]string{
			"go.mod":       testModule,
			"low/low.go":   "package low\n\ntype shower interface{ Show() }\n\ntype Shower interface{ Show() }\n\ntype T struct{}\n",
			"mid/mid.go":   "package mid\n\nimport \"example.com/m/low\"\n\nfunc New() low.T { return low.T{} }\n",
			"high/high.go": "package high\n\nimport \"example.com/m/mid\"\n\ntype E struct{}\n\nfunc (E) Show() { mid.New() }\n",
		})

		units := unitRefs(t, root)
		units = slices.DeleteFunc(units, func(u sdk.UnitRef) bool { return u.ID != "high" })
		result, err := indexOf(provider.New("lang-go", "test"), sdk.IndexParams{
			Project:  sdk.ProjectRef{Root: root},
			Language: "go",
			Units:    units,
			Files:    projectFiles(t, root),
		})

		require.NoError(t, err)
		require.Len(t, result.Fragments, 1)
		require.True(t, result.Fragments[0].Functions[0].Implementation)
	})
}
