//! A rule whose program's answer may not be kept is asked again on every run;
//! when every such rule says what it said, the report of the last run stands
//! and nothing else is judged again. When one says another thing, the report
//! is made anew.

use crate::support::{lighthouse, write};
use std::{fs, path::Path};

use tempfile::TempDir;

/// A local rule that runs `script` over the project, as `check` reads it.
fn rule(name: &str, check: &str) -> String {
    format!(
        "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/{name}\nspec:\n  title: Probe\n  context: A probe.\n  scope: {{ subject: project }}\n  requirement: The tool MUST pass.\n  severity: error\n  check:\n    type: command\n    files: [a.txt]\n    command: [sh, tools/{name}.sh]\n{check}  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{{ path: bad.txt, body: hello }}]\n      expect: [{{ line: 1 }}]\n    - name: good\n      language: text\n      kind: valid\n      files: [{{ path: good.txt, body: bye }}]\n"
    )
}

/// A project with a finding of the catalog and two programs whose answers are
/// never kept: `loud` finds what the file outside says, `broken` cannot finish
/// until the file beside it is there.
struct Project {
    dir: TempDir,
    outside: TempDir,
}

impl Project {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let at = |name: &str| outside.path().join(name).display().to_string();
        write(
            dir.path(),
            "lighthouse.toml",
            lighthouse_test_support::project(
                "plugins = []\n[sandbox]\nenabled = false\n[rules]\n\"core/max-len\" = \"warn\"\n\"local/loud\" = \"error\"\n\"local/broken\" = \"error\"\n",
            ),
        );
        write(dir.path(), "a.txt", format!("{}\n", "long ".repeat(60)));
        write(
            dir.path(),
            ".lighthouse/rules/loud.yaml",
            rule("loud", "    output: status\n    success: [0]\n"),
        );
        write(
            dir.path(),
            ".lighthouse/rules/broken.yaml",
            rule("broken", ""),
        );
        write(
            dir.path(),
            "tools/loud.sh",
            format!(
                "echo run >> \"{}\"\ncat \"{}\"\nexit 1\n",
                at("loud.log"),
                at("said")
            ),
        );
        write(
            dir.path(),
            "tools/broken.sh",
            format!(
                "echo run >> \"{}\"\ntest -e \"{}\" || exit 2\n",
                at("broken.log"),
                at("ready")
            ),
        );
        write(outside.path(), "said", "one\n");
        Self { dir, outside }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    /// The runs of the two programs so far.
    fn runs(&self) -> (usize, usize) {
        let count = |name: &str| {
            fs::read_to_string(self.outside.path().join(name))
                .unwrap_or_default()
                .lines()
                .count()
        };
        (count("loud.log"), count("broken.log"))
    }
}

/// The exit code, the report and the line that counts the findings nodes.
fn check(dir: &Path, args: &[&str]) -> ((Option<i32>, String), String) {
    let out = lighthouse(dir)
        .args(["check", "--no-store", "--format", "json", "--timings"])
        .args(args)
        .output()
        .unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    let nodes = stderr
        .lines()
        .find(|line| line.starts_with("findings: "))
        .unwrap_or_default()
        .to_owned();
    (
        (out.status.code(), String::from_utf8(out.stdout).unwrap()),
        nodes,
    )
}

#[test]
fn the_report_stands_while_the_programs_asked_again_say_the_same() {
    let project = Project::new();
    let dir = project.path();
    let (first, _) = check(dir, &[]);
    assert_eq!(first.0, Some(3), "{}", first.1);

    let (second, nodes) = check(dir, &[]);

    assert_eq!(second, first);
    // Of the two programs, a node that did not finish is not counted.
    assert_eq!(nodes, "findings: 1 run, 0 green");
    assert_eq!(project.runs(), (2, 2));
}

#[test]
fn the_report_is_made_anew_when_a_program_asked_again_says_another_thing() {
    let project = Project::new();
    let dir = project.path();
    let (first, _) = check(dir, &[]);
    check(dir, &[]);

    write(project.outside.path(), "said", "two\n");
    let (said, _) = check(dir, &[]);

    assert_ne!(said, first);
    // Each program ran once more: the run that found the difference is the
    // one that reports it.
    assert_eq!(project.runs(), (3, 3));
    assert_eq!(said, check(dir, &["--no-cache"]).0);

    write(project.outside.path(), "ready", "");
    let (finished, _) = check(dir, &[]);

    assert_eq!(finished.0, Some(1), "{}", finished.1);
    assert_eq!(finished, check(dir, &["--no-cache"]).0);
    // The answers of the run that made the report are what is compared next.
    let runs = project.runs();
    assert_eq!(check(dir, &[]).0, finished);
    // The program that now passes is kept.
    assert_eq!(project.runs(), (runs.0 + 1, runs.1));
}
