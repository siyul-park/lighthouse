//! `lighthouse check --fix` through the binary, over Go and Rust projects with
//! the real language plugins and over a text project with project-local rules
//! that fix by operation and by command.

use std::{fs, path::Path};

use assert_cmd::Command;
use predicates::prelude::*;
use tempfile::TempDir;

use crate::mcp::Client;

/// The binary in `dir`, with the user-level directories kept inside the
/// project's own scratch space: nothing leaks between tests.
pub(crate) fn lighthouse(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("lighthouse").unwrap();
    cmd.current_dir(dir)
        .env("XDG_CONFIG_HOME", dir.join(".home"))
        .env("XDG_DATA_HOME", dir.join(".home"))
        .env("XDG_CACHE_HOME", dir.join(".home"));
    cmd
}

pub(crate) fn write(dir: &Path, name: &str, text: &str) {
    let path = dir.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

pub(crate) fn read(dir: &TempDir, name: &str) -> String {
    fs::read_to_string(dir.path().join(name)).unwrap()
}

/// A Go project with the design and testing rules; `None` after a skip
/// message when there is no Go toolchain.
pub(crate) fn go_project(files: &[(&str, &str)], extra: &str) -> Option<TempDir> {
    let plugin = lighthouse_test_support::lang_go()?;
    let dir = tempfile::tempdir().unwrap();
    lighthouse_test_support::installed(&dir.path().join(".home"), &plugin);
    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::project(&format!(
            "plugins = [\"lang-go\"]\nextends = [\"core/recommended\", \"design/recommended\", \"testing/recommended\"]\n{extra}"
        )),
    );
    write(dir.path(), "go.mod", "module example.com/demo\n\ngo 1.26\n");
    for (name, text) in files {
        write(dir.path(), name, text);
    }
    Some(dir)
}

pub(crate) fn rust_project(source: &str, extra: &str) -> TempDir {
    rust_project_in(source, extra, "")
}

/// The same, with the pack `rust` and its recommended rules:
/// `core/formatted`.
fn rust_formatted_project(source: &str, extra: &str) -> TempDir {
    rust_project_in(source, extra, "rust")
}

fn rust_project_in(source: &str, extra: &str, pack: &str) -> TempDir {
    let extends_of = if pack.is_empty() {
        String::new()
    } else {
        format!(", \"{pack}/recommended\"")
    };
    let dir = tempfile::tempdir().unwrap();
    lighthouse_test_support::installed(
        &dir.path().join(".home"),
        &lighthouse_test_support::lang_rust(),
    );
    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::project(&format!(
            "plugins = [\"lang-rust\"]\nextends = [\"design/recommended\"{extends_of}]\n{extra}"
        )),
    );
    write(
        dir.path(),
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    write(dir.path(), "src/lib.rs", source);
    dir
}

const MISORDERED: &str = "package demo\n\nfunc helper() int {\n\treturn 1\n}\n\ntype Service struct{}\n\nfunc (s *Service) Run() int {\n\treturn helper()\n}\n";
const ORDERED: &str = "package demo\n\ntype Service struct{}\n\nfunc (s *Service) Run() int {\n\treturn helper()\n}\n\nfunc helper() int {\n\treturn 1\n}\n";

#[test]
fn dry_run_prints_the_diff_and_changes_nothing() {
    let Some(dir) = go_project(&[("a.go", MISORDERED)], "") else {
        return;
    };

    lighthouse(dir.path())
        .args(["check", "--fix", "--dry-run"])
        .assert()
        .success()
        .stdout(predicate::str::contains("--- a/a.go\n+++ b/a.go\n"))
        .stdout(predicate::str::contains("+func helper() int {"))
        .stderr(predicate::str::contains(
            "would fix design/declaration-groups [safe]",
        ))
        .stderr(predicate::str::contains("1 fix(es) proposed"));

    assert_eq!(read(&dir, "a.go"), MISORDERED);
}

#[test]
fn fix_applies_safe_fixes_and_reports_what_is_left() {
    let Some(dir) = go_project(&[("a.go", MISORDERED)], "") else {
        return;
    };

    lighthouse(dir.path())
        .args(["check", "--fix"])
        .assert()
        .success()
        .stdout(predicate::str::contains("declaration-groups").not())
        .stderr(predicate::str::contains(
            "fixed design/declaration-groups [safe] a.go",
        ));

    assert_eq!(read(&dir, "a.go"), ORDERED);
    lighthouse(dir.path())
        .arg("check")
        .assert()
        .success()
        .stdout(predicate::str::contains("declaration-groups").not());
}

#[test]
fn unsafe_fixes_are_previewed_until_asked_for() {
    let banner = "package demo\n\nfunc main() {\n\t_ = helper()\n}\n\n// ---- Helpers ----\nfunc helper() int {\n\treturn 1\n}\n";
    let Some(dir) = go_project(&[("a.go", banner)], "") else {
        return;
    };

    lighthouse(dir.path())
        .args(["check", "--fix"])
        .assert()
        .success()
        .stderr(predicate::str::contains(
            "preview design/no-noise-comment [unsafe] a.go",
        ))
        .stderr(predicate::str::contains("-// ---- Helpers ----"))
        .stderr(predicate::str::contains(
            "apply: lighthouse check --fix --unsafe-fixes --fingerprint ",
        ))
        .stderr(predicate::str::contains("not fixed").not());
    assert_eq!(read(&dir, "a.go"), banner);

    lighthouse(dir.path())
        .args(["check", "--fix", "--unsafe-fixes"])
        .assert()
        .success()
        .stderr(predicate::str::contains(
            "fixed design/no-noise-comment [unsafe]",
        ));
    assert_eq!(
        read(&dir, "a.go"),
        "package demo\n\nfunc main() {\n\t_ = helper()\n}\n\nfunc helper() int {\n\treturn 1\n}\n"
    );
}

#[test]
fn paths_and_rules_select_what_is_fixed() {
    let Some(dir) = go_project(
        &[
            ("a.go", MISORDERED),
            ("sub/b.go", &MISORDERED.replace("demo", "sub")),
        ],
        "",
    ) else {
        return;
    };

    lighthouse(dir.path())
        .args([
            "check",
            "sub",
            "--fix",
            "--rule",
            "design/declaration-groups",
        ])
        .assert()
        .success();

    assert_eq!(read(&dir, "a.go"), MISORDERED, "outside the paths");
    assert_eq!(read(&dir, "sub/b.go"), ORDERED.replace("demo", "sub"));
}

#[test]
fn an_unformatted_go_file_is_a_finding_and_its_fix_makes_gofmt_clean() {
    let squashed = "package demo\n\nfunc  helper() int {return 1}\n";
    let Some(dir) = go_project(&[("a.go", squashed)], "") else {
        return;
    };

    let found = lighthouse(dir.path())
        .args([
            "check",
            "--format",
            "json",
            "--detail",
            "full",
            "--rule",
            "core/formatted",
        ])
        .output()
        .unwrap();
    let report: serde_json::Value = serde_json::from_slice(&found.stdout).unwrap();
    assert_eq!(report["findings"][0]["rule"], "core/formatted", "{report}");
    assert_eq!(report["findings"][0]["severity"], "error", "{report}");

    lighthouse(dir.path())
        .args(["check", "--fix", "--rule", "core/formatted"])
        .assert()
        .success();

    let fixed = std::process::Command::new("gofmt")
        .args(["-l", "a.go"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&fixed.stdout),
        "",
        "gofmt -l is clean"
    );
    assert_eq!(
        read(&dir, "a.go"),
        "package demo\n\nfunc helper() int { return 1 }\n"
    );
}

#[test]
fn a_reorder_whose_output_is_unformatted_is_applied_with_the_formatting_follow_up() {
    let squashed = "package demo\n\nfunc helper() int { return 1 }\n\ntype Service struct{}\n\nfunc (s *Service) Run() int {\n        return helper()\n}\n";
    let Some(dir) = go_project(&[("a.go", squashed)], "") else {
        return;
    };

    lighthouse(dir.path())
        .args(["check", "--fix"])
        .assert()
        .success()
        .stderr(predicate::str::contains("rolled back").not());

    let fixed = read(&dir, "a.go");
    assert!(
        fixed.contains("\treturn helper()\n"),
        "gofmt indented it:\n{fixed}"
    );
    assert!(fixed.find("type Service").unwrap() < fixed.find("func helper").unwrap());
}

#[test]
fn flags_that_only_make_sense_with_fix_are_refused_without_it() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::project("plugins = []\n"),
    );

    for flag in ["--dry-run", "--unsafe-fixes"] {
        lighthouse(dir.path())
            .args(["check", flag])
            .assert()
            .code(2);
    }
}

#[test]
fn a_rename_is_declined_because_no_provider_has_complete_references_yet() {
    let source = "package demo\n\nfunc doOld() int { return 1 }\n\nfunc Use() int { return doOld() + doOld() }\n";
    let Some(dir) = go_project(
        &[
            ("a.go", source),
            (".lighthouse/rules/old.yaml", RENAME_RULE),
        ],
        "[rules]\n\"local/old-suffix\" = \"error\"\n",
    ) else {
        return;
    };

    lighthouse(dir.path())
        .args(["check", "--fix", "--rule", "local/old-suffix"])
        .assert()
        .stderr(predicate::str::contains("complete-references"));

    assert_eq!(read(&dir, "a.go"), source);
}

#[test]
fn a_rename_is_declined_in_rust_too() {
    let source = "pub fn do_old() -> u8 {\n    1\n}\n\npub fn run() -> u8 {\n    do_old()\n}\n";
    let dir = rust_project(source, "[rules]\n\"local/old-suffix\" = \"error\"\n");
    write(
        dir.path(),
        ".lighthouse/rules/old.yaml",
        &RENAME_RULE.replace("endsWith(\\\"Old\\\")", "endsWith(\\\"_old\\\")"),
    );

    lighthouse(dir.path())
        .args(["check", "--fix"])
        .assert()
        .stderr(predicate::str::contains("complete-references"));

    assert_eq!(read(&dir, "src/lib.rs"), source);
}

const RENAME_RULE: &str = r#"apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: local/old-suffix
spec:
  title: Functions do not end in Old
  context: Names do not carry their history.
  scope:
    subject: symbol
  requirement: A function MUST NOT have a name that ends in Old.
  severity: error
  check:
    type: cel
    select: function
    where: "object.kind == \"function\" && object.name.endsWith(\"Old\")"
    message: "function {{ object.name }} ends in Old"
    evidence:
      name: object.name
  fix:
    safety: safe
    requires: [complete-references]
    type: cel
    edits: "[rename(request.finding.symbol, object.name + 'New')]"
  examples:
    - name: old
      language: go
      kind: invalid
      files:
        - path: go.mod
          body: |-
            module example.com/demo

            go 1.26
        - path: a.go
          body: |-
            package demo

            func DoOld() int { return 1 }

            func Use() int { return DoOld() }
      expect:
        - line: 3
          path: a.go
      fixed:
        - path: a.go
          body: |-
            package demo

            func DoOldNew() int { return 1 }

            func Use() int { return DoOldNew() }
    - name: new
      language: go
      kind: valid
      files:
        - path: go.mod
          body: |-
            module example.com/demo

            go 1.26
        - path: a.go
          body: |-
            package demo

            func DoNew() int { return 1 }
"#;

pub(crate) const UPPERCASE: &str = r#"apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: local/shout
spec:
  title: Notes are upper case
  context: Notes are read from far away.
  scope:
    subject: file
  requirement: A note MUST be written in upper case.
  severity: error
  check:
    type: cel
    select: file
    where: "object.path.endsWith(\".txt\") && object.lines > 0"
    message: "{{ object.path }} is not shouting"
    evidence:
      path: object.path
  fix:
    safety: safe
    type: command
    command: [sh, "-c", "tr a-z A-Z < \"$1\"", sh, "{{ request.file.path }}"]
    output: stdout
  examples:
    - name: quiet
      language: text
      kind: invalid
      files:
        - path: a.txt
          body: hello
      expect:
        - line: 1
      fixed:
        - path: a.txt
          body: HELLO
    - name: loud
      language: text
      kind: valid
      files:
        - path: a.txt
          body: HELLO
"#;

pub(crate) fn text_project(rule: &str) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::project("plugins = []\n[rules]\n\"local/shout\" = \"error\"\n"),
    );
    write(dir.path(), ".lighthouse/rules/shout.yaml", rule);
    write(dir.path(), "a.txt", "hello\n");
    dir
}

#[test]
fn a_fixer_can_be_named_for_a_rule_that_has_none() {
    let dir = text_project(UPPERCASE);
    // A rule with no fix of its own flags the same file; the fixer of
    // `local/shout` is named for it and its fix is `unsafe`.
    write(dir.path(), ".lighthouse/rules/plain.yaml", PLAIN);
    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::project("plugins = []\n[rules]\n\"local/plain\" = \"error\"\n"),
    );
    let named = [
        "check",
        "--fix",
        "--fixer",
        "local/shout",
        "--rule",
        "local/plain",
    ];

    lighthouse(dir.path())
        .args(named)
        .assert()
        .stderr(predicate::str::contains("preview local/plain [unsafe]"))
        .stderr(predicate::str::contains(
            "apply: lighthouse check --fix --unsafe-fixes",
        ));
    assert_eq!(read(&dir, "a.txt"), "hello\n");

    lighthouse(dir.path())
        .args(named)
        .arg("--unsafe-fixes")
        .assert()
        .stderr(predicate::str::contains("fixed local/plain [unsafe]"));
    assert_eq!(read(&dir, "a.txt"), "HELLO\n");
}

const PLAIN: &str = r#"apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: local/plain
spec:
  title: Notes are not lowercase
  context: Notes are read from far away.
  scope:
    subject: file
  requirement: A note MUST NOT be written in lower case.
  severity: error
  check:
    type: cel
    select: file
    where: "object.path == \"a.txt\" && object.lines > 0"
    message: "{{ object.path }} is lower case"
    evidence:
      path: object.path
  examples:
    - name: quiet
      language: text
      kind: invalid
      files:
        - path: a.txt
          body: hello
      expect:
        - line: 1
    - name: loud
      language: text
      kind: valid
      files:
        - path: a.txt
          body: HELLO
"#;

#[test]
fn an_unknown_fixer_is_a_usage_error() {
    let dir = text_project(UPPERCASE);

    lighthouse(dir.path())
        .args(["check", "--fix", "--fixer", "nope/nothing"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("unknown fixer `nope/nothing`"));
}

#[test]
fn a_command_that_fails_is_declined_and_leaves_the_file() {
    let failing = UPPERCASE
        .replace(
            "command: [sh, \"-c\", \"tr a-z A-Z < \\\"$1\\\"\", sh, \"{{ request.file.path }}\"]",
            "command: [sh, \"-c\", \"exit 3\"]",
        )
        .replace("    output: stdout\n", "")
        .replace(
            "fixed:\n      - path: a.txt\n        body: HELLO\n",
            "fixed:\n      - path: a.txt\n        body: hello\n",
        );
    let dir = text_project(&failing);

    let out = lighthouse(dir.path())
        .args(["check", "--fix"])
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("not fixed a.txt"), "{stderr}");
    assert!(stderr.contains("exited 3"), "{stderr}");
    assert_eq!(read(&dir, "a.txt"), "hello\n");
}

const DOCUMENT_RULE: &str = r#"apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: local/documented
spec:
  title: Public functions have a doc line
  context: A reader should not have to guess what an exported function is for.
  scope:
    subject: symbol
  requirement: A public function MUST have a doc comment.
  severity: error
  check:
    type: cel
    select: function
    where: "object.kind == \"function\" && object.visibility == \"public\" && !object.documented"
    message: "function {{ object.name }} has no doc comment"
    evidence:
      name: object.name
  fix:
    safety: safe
    type: cel
    edits: "[add(before(object), '// ' + object.name + ' is documented.\\n')]"
  examples:
    - name: bare
      language: go
      kind: invalid
      files:
        - path: go.mod
          body: |-
            module example.com/demo

            go 1.26
        - path: a.go
          body: |-
            package demo

            func Run() int { return 1 }
      expect:
        - line: 3
          path: a.go
      fixed:
        - path: a.go
          body: |-
            package demo

            // Run is documented.
            func Run() int { return 1 }
    - name: documented
      language: go
      kind: valid
      files:
        - path: go.mod
          body: |-
            module example.com/demo

            go 1.26
        - path: a.go
          body: |-
            package demo

            // Run runs.
            func Run() int { return 1 }
"#;

#[test]
fn a_replace_inserts_a_doc_line_in_go() {
    let Some(dir) = go_project(
        &[
            ("a.go", "package demo\n\nfunc Run() int { return 1 }\n"),
            (".lighthouse/rules/doc.yaml", DOCUMENT_RULE),
        ],
        "[rules]\n\"local/documented\" = \"error\"\n",
    ) else {
        return;
    };

    lighthouse(dir.path())
        .args(["check", "--fix"])
        .assert()
        .success();

    assert_eq!(
        read(&dir, "a.go"),
        "package demo\n\n// Run is documented.\nfunc Run() int {\n\treturn 1\n}\n"
    );
}

#[test]
fn a_replace_inserts_a_doc_line_in_rust() {
    let dir = rust_project(
        "pub fn run() -> u8 {\n    1\n}\n",
        "[rules]\n\"local/documented\" = \"error\"\n",
    );
    write(
        dir.path(),
        ".lighthouse/rules/doc.yaml",
        &DOCUMENT_RULE.replace("'// '", "'/// '"),
    );

    lighthouse(dir.path())
        .args(["check", "--fix"])
        .assert()
        .success();

    assert_eq!(
        read(&dir, "src/lib.rs"),
        "/// run is documented.\npub fn run() -> u8 {\n    1\n}\n"
    );
}

#[test]
fn a_run_without_the_store_still_honors_the_committed_rules() {
    let banner = "package demo\n\nfunc main() {\n\t_ = helper()\n}\n\n// ---- Helpers ----\nfunc helper() int {\n\treturn 1\n}\n";
    let Some(dir) = go_project(&[("a.go", banner)], "") else {
        return;
    };
    let found = lighthouse(dir.path())
        .args([
            "check",
            "--format",
            "json",
            "--detail",
            "full",
            "--rule",
            "design/no-noise-comment",
        ])
        .output()
        .unwrap();
    let report: serde_json::Value = serde_json::from_slice(&found.stdout).unwrap();
    let fingerprint = report["findings"][0]["fingerprint"].as_str().unwrap();
    lighthouse(dir.path())
        .args([
            "review",
            "resolve",
            fingerprint,
            "--judgment",
            "pass",
            "--reason",
            "the banner is a map for readers",
        ])
        .assert()
        .success();
    // A clone has the committed log and nothing recorded: the judgment still
    // applies to the findings this run sees.
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(
            dir.path()
                .join(format!(".lighthouse/lighthouse.db{suffix}")),
        );
    }

    lighthouse(dir.path())
        .args(["check", "--fix", "--unsafe-fixes", "--no-store"])
        .assert()
        .success();

    assert_eq!(read(&dir, "a.go"), banner, "the team's rule stands");
}

#[test]
fn a_rust_file_that_declares_a_module_file_is_fixed_without_touching_the_module() {
    let source =
        "pub fn run() -> u8 {\n    1\n}\n\npub struct Store;\n\n#[cfg(test)]\nmod tests;\n";
    let dir = rust_formatted_project(source, "");
    write(dir.path(), "src/tests.rs", "use super::*;\n");

    lighthouse(dir.path())
        .args(["check", "--fix", "--rule", "design/declaration-groups"])
        .assert()
        .success()
        .stderr(predicate::str::contains("rolled back").not())
        .stderr(predicate::str::contains("fixed design/declaration-groups"));

    assert_eq!(
        read(&dir, "src/lib.rs"),
        "pub struct Store;\n\npub fn run() -> u8 {\n    1\n}\n\n#[cfg(test)]\nmod tests;\n",
        "reordered, with its module file untouched"
    );
}

/// A rule whose attribute fails in every file, so a check that selects it is
/// incomplete.
const BROKEN_RULE: &str = "apiVersion: lighthouse/v1alpha1\nkind: Attribute\nmetadata:\n  name: local/broken\nspec:\n  subject: file\n  field: broken\n  description: A value no file has.\n  value:\n    type: cel\n    expression: 'request.file.path.size() / 0'\n---\napiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/broken-name\nspec:\n  title: Broken\n  context: A file is named.\n  scope: { subject: file }\n  requirement: A file MUST NOT be named x.\n  severity: error\n  check:\n    type: cel\n    select: file\n    where: 'request.file.broken == \"x\"'\n    message: m\n  examples:\n    - name: bad\n      language: go\n      kind: invalid\n      files: [{ path: a.go, body: \"package a\\n\" }]\n      expect: [{ line: 1 }]\n    - name: good\n      language: go\n      kind: valid\n      files: [{ path: a.go, body: \"package a\\n\" }]\n";

#[test]
fn a_fix_says_what_its_own_check_could_not_analyze() {
    let files = [
        ("a.go", MISORDERED),
        (".lighthouse/rules/broken.yaml", BROKEN_RULE),
    ];
    let enabled = "[rules]\n\"local/broken-name\" = \"error\"\n";
    let Some(dir) = go_project(&files, enabled) else {
        return;
    };
    let fix = [
        "check",
        "--fix",
        "--rule",
        "design/declaration-groups",
        "--rule",
        "local/broken-name",
    ];

    // A dry run in text returns before any check that would follow.
    lighthouse(dir.path())
        .args(fix)
        .arg("--dry-run")
        .assert()
        .code(3)
        .stderr(predicate::str::contains("incomplete: "))
        .stderr(predicate::str::contains(
            "0 fix(es) proposed, 1 left alone, ",
        ));
    lighthouse(dir.path())
        .args(fix)
        .args(["--dry-run", "--allow-incomplete"])
        .assert()
        .success();

    let out = lighthouse(dir.path())
        .args(fix)
        .args(["--format", "json"])
        .assert()
        .code(3)
        .get_output()
        .stdout
        .clone();
    let report: serde_json::Value = serde_json::from_slice(&out).unwrap();
    let said = report["notices"].to_string();
    assert!(said.contains("incomplete: "), "{said}");

    let fixed = Client::start(dir.path())
        .tool(
            "fix",
            serde_json::json!({ "rule": ["design/declaration-groups", "local/broken-name"] }),
        )
        .unwrap();
    let part = &fixed["incomplete"][0];
    assert_eq!(part["type"], "incomplete", "{fixed}");
    assert!(
        part["reason"].as_str().unwrap().contains("local/broken"),
        "{fixed}"
    );

    // Without the broken rule the same project checks to the end.
    let Some(dir) = go_project(&[("a.go", MISORDERED)], "") else {
        return;
    };
    let complete = Client::start(dir.path())
        .tool(
            "fix",
            serde_json::json!({ "rule": ["design/declaration-groups"] }),
        )
        .unwrap();
    assert!(complete.get("incomplete").is_none(), "{complete}");
}
