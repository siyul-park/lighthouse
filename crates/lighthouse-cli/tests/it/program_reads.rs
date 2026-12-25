//! A program that says what it `reads` runs again only when one of those files,
//! or one a language provider says it read, changed. Each program logs its runs
//! outside the project.

use crate::support::{lighthouse, write};
use std::fs;
use tempfile::TempDir;

/// The project, and the home of its programs, where they log their runs.
struct Probe {
    dir: TempDir,
    home: TempDir,
}

/// A probe whose rule `local/p` of `scope` runs `sh p.sh` under `more`, the
/// rest of its check, over `files`; `script` is what runs after the log.
fn probe(scope: &str, more: &str, script: &str, files: &[(&str, &str)]) -> Probe {
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    write(
        &dir,
        "lighthouse.toml",
        lighthouse_test_support::project("plugins = []\n[rules]\n\"local/p\" = \"error\"\n"),
    );
    write(
        &dir,
        ".lighthouse/rules/p.yaml",
        format!(
            "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/p\nspec:\n  title: Probe\n  context: A probe.\n  scope: {{ subject: {scope} }}\n  requirement: The tool MUST pass.\n  severity: error\n  check:\n    type: command\n    files: [a.txt]\n    command: [sh, p.sh]\n    sandbox: {{ write: [\"~/log\"] }}\n{more}  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{{ path: bad.txt, body: hello }}]\n      expect: [{{ line: 1 }}]\n    - name: good\n      language: text\n      kind: valid\n      files: [{{ path: good.txt, body: bye }}]\n"
        ),
    );
    write(
        &dir,
        "p.sh",
        format!("echo run >> \"$HOME/log/runs\"\n{script}"),
    );
    write(&dir, "a.txt", "good\n");
    write(&dir, "README.md", "# Probe\n");
    for (name, text) in files {
        write(&dir, name, text);
    }
    fs::create_dir(home.path().join("log")).unwrap();
    Probe { dir, home }
}

/// Fails when a line of the file starts with BAD, reading it with the shell
/// itself, so that no child stands between the program and the file.
fn fails_on(file: &str) -> String {
    format!("while read -r line; do case $line in BAD*) echo 'bad'; exit 1;; esac; done < {file}\n")
}

const READS: &str = "    reads: [p.sh, a.txt]\n";

/// The findings of a check, and what a fresh one finds, which must be the
/// same.
fn check(probe: &Probe) -> usize {
    let found = |args: &[&str]| {
        let out = lighthouse(probe.dir.path())
            .env("HOME", probe.home.path())
            .args(["check", "--no-store", "--format", "json"])
            .args(args)
            .output()
            .unwrap();
        let report = crate::support::records(&String::from_utf8(out.stdout).unwrap()).remove(0);
        assert_ne!(report["status"], "incomplete", "{report}");
        report["counts"]["error"].as_u64().unwrap() as usize
    };
    let cached = found(&[]);
    let runs = runs(probe);
    assert_eq!(cached, found(&["--no-cache"]), "cached is not fresh");
    // A fresh run is not one of the runs a test counts.
    let log = probe.home.path().join("log/runs");
    fs::write(log, "run\n".repeat(runs)).unwrap();
    cached
}

/// The runs of the program so far.
fn runs(probe: &Probe) -> usize {
    fs::read_to_string(probe.home.path().join("log/runs"))
        .unwrap_or_default()
        .lines()
        .count()
}

#[test]
fn an_edit_of_what_a_program_does_not_read_starts_it_no_more() {
    for scope in ["file", "project"] {
        let probe = probe(scope, READS, &fails_on("a.txt"), &[]);
        assert_eq!(check(&probe), 0);
        assert_eq!(runs(&probe), 1);

        write(&probe.dir, "README.md", "# Probe\n\nMore.\n");
        assert_eq!(check(&probe), 0);
        assert_eq!(runs(&probe), 1, "{scope}: README is not read");

        write(&probe.dir, "a.txt", "fine\n");
        assert_eq!(check(&probe), 0);
        assert_eq!(runs(&probe), 2, "{scope}: a.txt is read");

        write(&probe.dir, "a.txt", "BAD\n");
        assert_eq!(check(&probe), 1, "{scope}");
    }
}

#[test]
fn a_file_that_matches_and_appears_runs_the_program_again() {
    let script = format!("if [ -e b.txt ]; then {}fi\n", fails_on("b.txt"));
    let probe = probe("file", "    reads: [p.sh, a.txt, b.txt]\n", &script, &[]);
    assert_eq!(check(&probe), 0);

    write(&probe.dir, "b.txt", "BAD\n");

    assert_eq!(check(&probe), 1);
}

/// What a Go file embeds is no file the globs name: the provider says it reads it.
#[test]
fn a_file_a_provider_says_it_read_runs_the_program_again() {
    let probe = probe(
        "project",
        "    reads: [p.sh, go.mod, \"**/*.go\"]\n",
        &fails_on("pkg/static/a.txt"),
        &[
            ("go.mod", "module example\n\ngo 1.24\n"),
            (
                "pkg/a.go",
                "// Package example is one.\npackage example\n\nimport _ \"embed\"\n\n//go:embed static/*.txt\nvar text string\n",
            ),
            ("pkg/static/a.txt", "good\n"),
        ],
    );
    write(
        &probe.dir,
        "lighthouse.toml",
        lighthouse_test_support::project(&format!(
            "plugins = [{{ id = \"lang-go\", path = {:?} }}]\n[rules]\n\"local/p\" = \"error\"\n",
            lighthouse_test_support::lang_go()
        )),
    );
    assert_eq!(check(&probe), 0);

    write(&probe.dir, "README.md", "# Probe\n\nMore.\n");
    assert_eq!(check(&probe), 0);
    assert_eq!(runs(&probe), 1, "README is not read");

    write(&probe.dir, "pkg/static/a.txt", "BAD\n");

    assert_eq!(check(&probe), 1);
}
