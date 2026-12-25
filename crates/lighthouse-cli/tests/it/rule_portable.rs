//! `lighthouse rule test` answers the same in any project: its examples
//! run in projects of their own, so the project that runs them and the plugins
//! it lists decide only what can run, never what fails.

use crate::support::{lighthouse, read, write};
use lighthouse_test_support::{executable, full, one_per_check};
use std::{fs, path::PathBuf, sync::OnceLock};

use assert_cmd::assert::Assert;
use tempfile::TempDir;

/// A project outside this repository's layout: the plugins installed as a
/// user installs them and listed, `extends` and whatever else `extra` sets.
fn project(plugins: &[(&str, PathBuf)], extends: &[&str], extra: &str) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (_, plugin) in plugins {
        lighthouse_test_support::installed(&dir.path().join(".home"), plugin);
    }
    let listed: Vec<String> = plugins.iter().map(|(id, _)| format!("{id:?}")).collect();
    let extends: Vec<String> = extends.iter().map(|id| format!("{id:?}")).collect();
    write(
        dir.path(),
        "lighthouse.toml",
        lighthouse_test_support::project(&format!(
            "plugins = [{}]\nextends = [{}]\n{extra}",
            listed.join(", "),
            extends.join(", ")
        )),
    );
    dir
}

fn stdout(assert: &Assert) -> String {
    String::from_utf8_lossy(&assert.get_output().stdout).into_owned()
}

fn rule_test(dir: &TempDir, args: &[&str]) -> Assert {
    lighthouse(dir.path())
        .args(["rule", "test"])
        .args(args)
        .assert()
}

#[test]
fn compiler_assertions_are_checked_where_a_project_turns_them_on() {
    let go = lighthouse_test_support::lang_go();
    // A project with no `go.mod` gives the rule nothing to run gcassert on.
    let selected = |extra: &str| {
        let dir = project(&[("lang-go", go.clone())], &["go/recommended"], extra);
        let args = ["check", ".", "--rule", "go/compiler-assertions"];
        lighthouse(dir.path()).args(args).assert()
    };

    selected("").code(2);
    selected("[rules]\n\"go/compiler-assertions\" = \"error\"\n").success();
}

/// What `rule test` says in a project that lists only `lang-go`, and whether
/// it succeeds. It runs every example of the catalog, so the tests of that
/// run share one.
fn go_only() -> &'static (String, bool) {
    static SAID: OnceLock<(String, bool)> = OnceLock::new();
    SAID.get_or_init(|| {
        let go = lighthouse_test_support::lang_go();
        let dir = project(
            &[("lang-go", go)],
            &["design/recommended", "go/recommended"],
            "",
        );
        let out = lighthouse(dir.path())
            .args(["rule", "test"])
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        (said, out.status.success())
    })
}

#[test]
fn a_project_with_only_the_go_plugin_has_no_failing_example() {
    let (out, succeeded) = go_only();
    assert!(out.contains(" 0 failure(s)"), "{out}");
    assert!(*succeeded, "{out}");
}

#[test]
fn a_project_runs_the_examples_of_command_checks() {
    let plugins = [
        ("lang-go", lighthouse_test_support::lang_go()),
        ("lang-markdown", lighthouse_test_support::lang_markdown()),
    ];
    let dir = project(&plugins, &["markdown/recommended"], "");
    let bin = dir.path().join("bin");
    // A stand-in for markdownlint-cli2 that knows MD018 (no space after `#`),
    // the rule of the rule's examples: it fails such a file and fixes it.
    executable(
        &bin.join("markdownlint-cli2"),
        "#!/bin/sh\n\
         if [ \"$1\" = --fix ]; then sed -i.orig 's/^#\\([^# ]\\)/# \\1/' \"$2\" && rm -f \"$2.orig\"; exit 0; fi\n\
         ! grep -n '^#[^# ]' \"$1\" >&2\n",
    );
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let ran = lighthouse(dir.path())
        .env("PATH", path)
        .args(["rule", "test", "markdown/*"])
        .assert();
    let out = stdout(&ran);
    assert!(out.contains(" 0 failure(s)"), "{out}");
    assert!(!out.contains("not trusted"), "{out}");
    ran.success();
}

/// The line `rule test` ends with, its counts.
fn summary(out: &str) -> &str {
    out.lines()
        .find(|line| line.starts_with("rule test:"))
        .unwrap_or_default()
}

#[test]
fn a_project_with_only_the_go_plugin_says_what_it_skipped_and_why() {
    let (out, _) = go_only();
    assert!(
        out.contains("SKIP plugin `lang-yaml` is not available: "),
        "the CEL of rules needs the plugins of core/authoring: {out}"
    );
    assert!(
        out.contains("SKIP plugin `lang-python` is not available: "),
        "{out}"
    );
    assert_eq!(
        out.matches("plugin `lang-yaml`").count(),
        1,
        "a missing plugin is told once, not once per example: {out}"
    );
}

#[test]
fn what_a_project_extends_or_sets_does_not_change_what_its_examples_do() {
    // The rules the project below sets, and one of each kind of check.
    let ids: Vec<&str> = ["core/max-lines", "core/max-len", "design/complexity"]
        .into_iter()
        .chain(one_per_check(full(), "go").iter().map(|rule| rule.id()))
        .collect();
    let go = lighthouse_test_support::lang_go();
    let plain = project(
        &[("lang-go", go.clone())],
        &["design/recommended", "go/recommended"],
        "",
    );
    let busy = project(
        &[("lang-go", go)],
        &["core/recommended", "design/strict", "go/recommended"],
        "generated = { files = [\"nothing/\"] }\n[rules]\n\"core/max-lines\" = \"off\"\n\"design/complexity\" = \"off\"\n[[overrides]]\nfiles = [\"**/*.yaml\"]\nrules = { \"core/max-len\" = \"off\" }\n",
    );

    let plain = stdout(&rule_test(&plain, &ids));
    let set = stdout(&rule_test(&busy, &ids));

    assert!(plain.contains(" 0 failure(s)"), "{plain}");
    assert_eq!(summary(&plain), summary(&set), "{set}");
}

/// A rule of the project's own layer (`.lighthouse/rules`) with a variable its `where` never reads.
const UNUSED_VARIABLE: &str = "apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: local/short
spec:
  title: Notes stay short
  context: Notes are read in one glance.
  scope:
    subject: file
  requirement: A note MUST NOT exceed three lines.
  severity: warn
  check:
    type: cel
    select: file
    variables:
      - name: limit
        expression: '3'
    where: object.lines > 3
    message: too long
  examples:
  - name: long
    language: text
    kind: invalid
    files:
    - path: note.txt
      body: |-
        a
        b
        c
        d
    expect: [{ line: 1 }]
  - name: short
    language: text
    kind: valid
    canonical: true
    files:
    - path: note.txt
      body: a
";

/// The same rule, its check given by the `text` language alone.
const UNUSED_VARIABLE_OF_A_LANGUAGE: &str = "apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: local/short
spec:
  title: Notes stay short
  context: Notes are read in one glance.
  scope:
    subject: file
  requirement: A note MUST NOT exceed three lines.
  severity: warn
  languages:
    text:
      check:
        type: cel
        select: file
        variables:
          - name: limit
            expression: '3'
        where: object.lines > 3
        message: too long
  examples:
  - name: long
    language: text
    kind: invalid
    files:
    - path: note.txt
      body: |-
        a
        b
        c
        d
    expect: [{ line: 1 }]
  - name: short
    language: text
    kind: valid
    canonical: true
    files:
    - path: note.txt
      body: a
";

/// What `lighthouse check` reports over a project holding `rule`, with and
/// without `core/authoring` extended.
fn authored(rule: &str) -> (String, String) {
    let (yaml, toml) = (
        lighthouse_test_support::lang_yaml(),
        lighthouse_test_support::lang_toml(),
    );
    let with = project(&[], &["core/authoring", "design/recommended"], "");
    let without = project(&[], &["design/recommended"], "");
    for dir in [&with, &without] {
        lighthouse_test_support::installed(&dir.path().join(".home"), &yaml);
        lighthouse_test_support::installed(&dir.path().join(".home"), &toml);
        write(dir.path(), ".lighthouse/rules/short.yaml", rule);
    }
    let found = lighthouse(with.path()).arg("check").assert();
    let missed = lighthouse(without.path()).arg("check").assert();
    (stdout(&found), stdout(&missed))
}

#[test]
fn a_project_that_extends_core_authoring_has_the_cel_of_its_rules_checked() {
    let (found, missed) = authored(UNUSED_VARIABLE);

    assert!(
        found.contains("design/no-unused-symbol: limit is never used"),
        "{found}"
    );
    assert!(
        !missed.contains("limit is never used"),
        "no CEL is checked unless the project asks for it: {missed}"
    );
}

#[test]
fn the_cel_of_the_check_a_language_gives_is_checked_too() {
    let (found, missed) = authored(UNUSED_VARIABLE_OF_A_LANGUAGE);

    assert!(
        found.contains("design/no-unused-symbol: limit is never used"),
        "{found}"
    );
    assert!(!missed.contains("limit is never used"), "{missed}");
}

#[test]
fn extending_core_authoring_without_its_plugins_names_the_project_that_needs_them() {
    let dir = project(&[], &["core/authoring"], "");

    let failed = lighthouse(dir.path()).arg("check").assert().code(2);

    let said = String::from_utf8_lossy(&failed.get_output().stderr).into_owned();
    assert!(
        said.contains("unknown plugin `lang-yaml` (extended from core/authoring)"),
        "{said}"
    );
}

#[test]
fn init_makes_a_project_with_rules_extend_core_authoring() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join(".lighthouse/rules")).unwrap();
    let bare = tempfile::tempdir().unwrap();

    lighthouse(dir.path()).arg("init").assert().success();
    lighthouse(bare.path()).arg("init").assert().success();

    let written = read(&dir, "lighthouse.toml");
    assert!(written.contains("\"core/authoring\""), "{written}");
    let plain = read(&bare, "lighthouse.toml");
    assert!(!plain.contains("core/authoring"), "{plain}");
}
