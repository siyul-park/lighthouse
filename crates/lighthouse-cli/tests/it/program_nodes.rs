//! A program that does not say what it reads keeps its findings for as long as
//! the project is as it was: after a run that could not finish, only the
//! program that failed starts again. Stand-ins log each run, outside the
//! project.

use std::{fs, path::Path};

use tempfile::TempDir;

use super::checks::{lighthouse, write};

/// A local rule that runs `script` under `scope`.
fn rule(name: &str, scope: &str, script: &str) -> String {
    format!(
        "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/{name}\nspec:\n  title: Probe\n  context: A probe.\n  scope: {{ subject: {scope} }}\n  requirement: The tool MUST pass.\n  severity: error\n  check:\n    type: command\n    files: [a.txt]\n    command: [sh, {script}]\n  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{{ path: bad.txt, body: hello }}]\n      expect: [{{ line: 1 }}]\n    - name: good\n      language: text\n      kind: valid\n      files: [{{ path: good.txt, body: bye }}]\n"
    )
}

/// The project, and beside it the stand-ins' logs and the file whose presence
/// lets the flaky one pass.
struct Probes {
    dir: TempDir,
    outside: TempDir,
}

fn probes() -> Probes {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let at = |name: &str| outside.path().join(name).to_str().unwrap().to_owned();
    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::project(
            "plugins = []\n[sandbox]\nenabled = false\n[rules]\n\"local/steady\" = \"error\"\n\"local/flaky\" = \"error\"\n",
        ),
    );
    write(
        dir.path(),
        ".lighthouse/rules/steady.yaml",
        &rule("steady", "project", "tools/steady.sh"),
    );
    write(
        dir.path(),
        ".lighthouse/rules/flaky.yaml",
        &rule("flaky", "file", "tools/flaky.sh"),
    );
    write(
        dir.path(),
        "tools/steady.sh",
        &format!("echo run >> \"{}\"\n", at("steady.log")),
    );
    write(
        dir.path(),
        "tools/flaky.sh",
        &format!(
            "echo run >> \"{}\"\ntest -e \"{}\" || exit 2\n",
            at("flaky.log"),
            at("ready")
        ),
    );
    write(dir.path(), "a.txt", "a\n");
    Probes { dir, outside }
}

/// The exit code and the report of a check.
fn check(dir: &Path, args: &[&str]) -> (Option<i32>, String) {
    let out = lighthouse(dir)
        .args(["check", "--no-store", "--format", "json"])
        .args(args)
        .output()
        .unwrap();
    (out.status.code(), String::from_utf8(out.stdout).unwrap())
}

/// The runs of the steady and of the flaky program so far.
fn runs(probes: &Probes) -> (usize, usize) {
    let count = |name: &str| {
        fs::read_to_string(probes.outside.path().join(name))
            .unwrap_or_default()
            .lines()
            .count()
    };
    (count("steady.log"), count("flaky.log"))
}

#[test]
fn only_the_program_that_failed_starts_again_while_the_project_is_as_it_was() {
    let probes = probes();
    let dir = probes.dir.path();

    let failed = check(dir, &[]);
    assert_eq!((failed.0, runs(&probes)), (Some(3), (1, 1)), "{}", failed.1);

    let again = check(dir, &[]);
    assert_eq!((&again, runs(&probes)), (&failed, (1, 2)));

    write(probes.outside.path(), "ready", "");
    let passed = check(dir, &[]);
    assert_eq!((passed.0, runs(&probes)), (Some(0), (1, 3)), "{}", passed.1);
    assert_eq!((&check(dir, &[]), runs(&probes)), (&passed, (1, 3)));
    assert_eq!(check(dir, &["--no-cache"]), passed);
}

#[test]
fn an_edit_of_any_file_starts_the_programs_again() {
    let probes = probes();
    let dir = probes.dir.path();
    write(probes.outside.path(), "ready", "");
    let first = check(dir, &[]);

    write(dir, "unread.txt", "a file no rule names\n");

    assert_eq!(check(dir, &[]), first);
    assert_eq!(runs(&probes), (2, 2));
}
