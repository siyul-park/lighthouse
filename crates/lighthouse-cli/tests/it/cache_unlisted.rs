//! What a provider reads of a project besides the listed files — ignored and
//! vendored sources and what a package embeds — moves its kept answer: after
//! each edit a run on the cache prints what a run without it prints, and exits
//! the same.

use crate::support::{git, lighthouse, write};
use lighthouse_test_support::entry;
use std::{fs, path::Path};

use tempfile::TempDir;

const FILES: &[(&str, &str)] = &[
    (".gitignore", "gen/ignored*.go\nlocal/\nsecret.cfg\n"),
    (
        "go.mod",
        "module example.com/app\n\ngo 1.26\n\nrequire example.com/dep v1.0.0\n",
    ),
    (
        "a.go",
        "// Package app is one.\npackage app\n\nimport (\n\t\"embed\"\n\n\t\"example.com/app/gen\"\n\t\"example.com/app/local\"\n\t\"example.com/dep\"\n)\n\n// Text is a text.\n//\n//go:embed static/*.txt\nvar Text embed.FS\n\n// Tree is a tree.\n//\n//go:embed all:tree\nvar Tree embed.FS\n\n// Secret is a secret.\n//\n//go:embed secret.cfg\nvar Secret embed.FS\n\n// Sum sums them.\nfunc Sum() int { return gen.One() + local.One() + dep.One() }\n",
    ),
    (
        "a_test.go",
        "package app\n\nimport (\n\t_ \"embed\"\n\t\"testing\"\n)\n\n//go:embed testdata/a.txt\nvar text string\n\nfunc TestSum(t *testing.T) {\n\tif Sum() == 0 || text == \"\" {\n\t\tt.Fatal(text)\n\t}\n}\n",
    ),
    ("static/a.txt", "a\n"),
    ("tree/sub/a.txt", "a\n"),
    ("testdata/a.txt", "a\n"),
    ("secret.cfg", "s\n"),
    ("gen/gen.go", "// Package gen is generated.\npackage gen\n"),
    (
        "gen/ignored.go",
        "package gen\n\n// One is one.\nfunc One() int { return 1 }\n",
    ),
    (
        "local/local.go",
        "// Package local is not committed.\npackage local\n\n// One is one.\nfunc One() int { return 1 }\n",
    ),
    (
        "vendor/modules.txt",
        "# example.com/dep v1.0.0\n## explicit; go 1.22\nexample.com/dep\nexample.com/dep/inner\n",
    ),
    (
        "vendor/example.com/dep/dep.go",
        "package dep\n\nimport \"example.com/dep/inner\"\n\nfunc One() inner.N { return inner.One() }\n",
    ),
    (
        "vendor/example.com/dep/inner/inner.go",
        "package inner\n\ntype N = int\n\nfunc One() N { return 1 }\n",
    ),
    // Imports the root package, so that what only it reads reaches another unit.
    (
        "use/use.go",
        "// Package use uses it.\npackage use\n\nimport \"example.com/app\"\n\n// Twice doubles it.\nfunc Twice() int { return 2 * app.Sum() }\n",
    ),
    // A second module that vendors the same path.
    (
        "other/go.mod",
        "module example.com/other\n\ngo 1.26\n\nrequire example.com/dep v1.0.0\n",
    ),
    (
        "other/other.go",
        "// Package other is another.\npackage other\n\nimport \"example.com/dep\"\n\n// Sum sums it.\nfunc Sum() int { return dep.One() }\n",
    ),
    (
        "other/vendor/modules.txt",
        "# example.com/dep v1.0.0\n## explicit; go 1.22\nexample.com/dep\n",
    ),
    (
        "other/vendor/example.com/dep/dep.go",
        "package dep\n\nfunc One() int { return 1 }\n",
    ),
];

/// What one run printed, the exit code first.
fn check(dir: &Path, args: &[&str]) -> (Option<i32>, String, String) {
    let out = lighthouse(dir)
        .args(["check", "--no-store", "--format", "json"])
        .args(args)
        .output()
        .unwrap();
    let text = |bytes| String::from_utf8(bytes).unwrap();
    (out.status.code(), text(out.stdout), text(out.stderr))
}

fn project() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    write(
        &dir,
        "lighthouse.toml",
        lighthouse_test_support::project(&format!(
            "plugins = [{}]\nextends = [\"core/recommended\"]\n",
            entry(&lighthouse_test_support::lang_go())
        )),
    );
    for (name, text) in FILES {
        write(&dir, name, text);
    }
    git(&dir, &["init", "-q"]);
    dir
}

fn rename(dir: &Path, from: &str, to: &str) {
    fs::rename(dir.join(from), dir.join(to)).unwrap();
}

/// One edit: what it does, and whether the project no longer builds.
type Step = (&'static str, fn(&Path), bool);

/// Every edit and the one that takes it back.
const STEPS: &[Step] = &[
    ("nothing", |_| {}, false),
    ("README", |d| write(d, "README.md", "# Read me\n"), false),
    (
        "embedded file, content",
        |d| write(d, "static/a.txt", "b\n"),
        false,
    ),
    (
        "embedded file added",
        |d| write(d, "static/b.txt", "b\n"),
        false,
    ),
    (
        "embedded files gone",
        |d| rename(d, "static", "static2"),
        true,
    ),
    ("back", |d| rename(d, "static2", "static"), false),
    (
        "embedded directory emptied",
        |d| rename(d, "tree/sub/a.txt", "a.saved"),
        true,
    ),
    ("back", |d| rename(d, "a.saved", "tree/sub/a.txt"), false),
    (
        "content of an embedded testdata file",
        |d| write(d, "testdata/a.txt", "b\n"),
        false,
    ),
    (
        "testdata file gone",
        |d| rename(d, "testdata/a.txt", "testdata/b.txt"),
        true,
    ),
    (
        "back",
        |d| rename(d, "testdata/b.txt", "testdata/a.txt"),
        false,
    ),
    (
        "ignored embedded file gone",
        |d| rename(d, "secret.cfg", "secret.saved"),
        true,
    ),
    ("back", |d| rename(d, "secret.saved", "secret.cfg"), false),
    (
        "ignored Go file broken",
        |d| {
            write(
                d,
                "gen/ignored.go",
                "package gen\n\nfunc One() string { return \"\" }\n",
            )
        },
        true,
    ),
    (
        "back",
        |d| {
            write(
                d,
                "gen/ignored.go",
                "package gen\n\n// One is one.\nfunc One() int { return 1 }\n",
            )
        },
        false,
    ),
    (
        "ignored Go file appears",
        |d| {
            write(
                d,
                "gen/ignored_again.go",
                "package gen\n\nfunc One() int { return 2 }\n",
            )
        },
        true,
    ),
    (
        "back",
        |d| fs::remove_file(d.join("gen/ignored_again.go")).unwrap(),
        false,
    ),
    (
        "ignored package broken",
        |d| {
            write(
                d,
                "local/local.go",
                "package local\n\nfunc One() string { return \"\" }\n",
            )
        },
        true,
    ),
    (
        "back",
        |d| {
            write(
                d,
                "local/local.go",
                "package local\n\n// One is one.\nfunc One() int { return 1 }\n",
            )
        },
        false,
    ),
    (
        "ignored package gone",
        |d| rename(d, "local", "local2"),
        true,
    ),
    ("back", |d| rename(d, "local2", "local"), false),
    (
        "vendored file changed",
        |d| {
            write(
                d,
                "vendor/example.com/dep/inner/inner.go",
                "package inner\n\ntype N = string\n\nfunc One() N { return \"\" }\n",
            )
        },
        true,
    ),
    (
        "back",
        |d| {
            write(
                d,
                "vendor/example.com/dep/inner/inner.go",
                "package inner\n\ntype N = int\n\nfunc One() N { return 1 }\n",
            )
        },
        false,
    ),
    (
        "vendored package gone",
        |d| rename(d, "vendor/example.com/dep", "dep.saved"),
        true,
    ),
    (
        "back",
        |d| rename(d, "dep.saved", "vendor/example.com/dep"),
        false,
    ),
    ("vendor gone", |d| rename(d, "vendor", "vendor.saved"), true),
    ("back", |d| rename(d, "vendor.saved", "vendor"), false),
    (
        "vendored file of the second module changed",
        |d| {
            write(
                d,
                "other/vendor/example.com/dep/dep.go",
                "package dep\n\nfunc One() string { return \"\" }\n",
            )
        },
        true,
    ),
    (
        "back",
        |d| {
            write(
                d,
                "other/vendor/example.com/dep/dep.go",
                "package dep\n\nfunc One() int { return 1 }\n",
            )
        },
        false,
    ),
    (
        "a file no build compiles",
        |d| {
            write(
                d,
                "b_windows.go",
                "package app\n\nfunc broken() int { return \"x\" }\n",
            )
        },
        false,
    ),
];

#[test]
fn a_cached_run_answers_for_the_unlisted_files_it_was_made_from() {
    let dir = project();
    let dir = dir.path();
    let (clean, report, _) = check(dir, &[]);
    assert_ne!(clean, Some(3), "{report}");

    for (name, edit, broken) in STEPS {
        edit(dir);
        let cached = check(dir, &[]);
        let fresh = check(dir, &["--no-cache"]);

        assert_eq!((cached.0, &cached.1), (fresh.0, &fresh.1), "{name}");
        let expected = if *broken { Some(3) } else { clean };
        assert_eq!(fresh.0, expected, "{name}: {}", fresh.1);
    }
}

#[test]
fn a_second_run_of_an_unchanged_project_asks_no_provider() {
    let dir = project();
    let dir = dir.path();
    check(dir, &[]);

    let (_, _, stderr) = check(dir, &["--timings"]);

    assert!(!stderr.contains("index go:"), "{stderr}");
}
