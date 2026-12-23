use std::{fs, path::Path};

use assert_cmd::Command;
use predicates::prelude::*;
use tempfile::TempDir;

use crate::checks::home;

fn lighthouse(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("lighthouse").unwrap();
    cmd.current_dir(dir).envs(home(dir));
    cmd
}

fn project(max: usize) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("lighthouse.toml"),
        lighthouse_test_support::project(&format!("plugins = []\n[rules]\n\"core/max-lines\" = {{ level = \"warn\", params = {{ max = {max} }} }}\n")),
    )
    .unwrap();
    fs::write(dir.path().join("big.txt"), "a\nb\nc\nd\ne\nf\ng\nh\n").unwrap();
    fs::write(dir.path().join("small.txt"), "a\n").unwrap();
    dir
}

#[test]
fn check_reports_warning_and_passes_without_strict() {
    let dir = project(6);
    lighthouse(dir.path())
        .arg("check")
        .assert()
        .success()
        .stdout("big.txt:7:1: warn core/max-lines: file has 8 lines, limit is 6\nsummary: 0 error, 1 warn, 0 info, 0 incomplete\n");
}

#[test]
fn strict_fails_on_warnings() {
    let dir = project(6);
    lighthouse(dir.path())
        .args(["check", "--strict"])
        .assert()
        .code(1);
}

#[test]
fn clean_project_exits_zero_with_no_output() {
    let dir = project(10);
    lighthouse(dir.path())
        .args(["check", "--strict"])
        .assert()
        .success()
        .stdout("");
}

#[test]
fn check_twice_prints_identical_findings_and_exit_codes() {
    let dir = project(2);
    for i in 0..40 {
        let name = format!("d{}/f{i}.txt", i % 5);
        fs::create_dir_all(dir.path().join(&name).parent().unwrap()).unwrap();
        fs::write(dir.path().join(name), "a\n".repeat(3 + i % 4)).unwrap();
    }
    let run = || {
        lighthouse(dir.path())
            .args(["check", "--format", "json", "--no-store"])
            .output()
            .unwrap()
    };

    let first = run();
    let second = run();

    assert!(!first.stdout.is_empty());
    assert_eq!(first.stdout, second.stdout);
    assert_eq!(first.status.code(), second.status.code());
}

#[test]
fn timings_go_to_stderr_and_leave_the_report_alone() {
    let dir = project(6);
    let plain = lighthouse(dir.path())
        .args(["check", "--no-store"])
        .output()
        .unwrap();

    let timed = lighthouse(dir.path())
        .args(["check", "--no-store", "--timings"])
        .output()
        .unwrap();

    assert_eq!(timed.stdout, plain.stdout);
    assert_eq!(timed.status.code(), plain.status.code());
    let stderr = String::from_utf8(timed.stderr).unwrap();
    let phases: Vec<String> = stderr
        .lines()
        .filter_map(|l| l.strip_prefix("timings: "))
        .map(|l| {
            let words: Vec<&str> = l.split(' ').collect();
            let spent = words.iter().position(|w| w.ends_with("ms")).unwrap();
            words[..spent].join(" ")
        })
        .collect();
    for phase in [
        "setup",
        "read",
        "fetch",
        "merge",
        "rules",
        "fingerprints",
        "store",
        "report",
        "total",
    ] {
        assert!(phases.iter().any(|p| p == phase), "{phase} in {phases:?}");
    }
}

#[test]
fn json_and_sarif_formats() {
    let dir = project(6);
    let out = lighthouse(dir.path())
        .args(["check", "--format", "json"])
        .output()
        .unwrap();
    let line: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(line["status"], "findings");
    assert_eq!(line["groups"][0]["rule"], "core/max-lines");
    assert_eq!(line["groups"][0]["evidence"]["lines"], 8);

    let out = lighthouse(dir.path())
        .args(["check", "--format", "sarif"])
        .output()
        .unwrap();
    let sarif: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(sarif["version"], "2.1.0");
    assert!(sarif["runs"][0]["results"][0]["partialFingerprints"]["lighthouse/v1"].is_string());
}

#[test]
fn gitignored_files_are_skipped_and_rules_filter_applies() {
    let dir = project(6);
    fs::write(dir.path().join(".gitignore"), "big.txt\n").unwrap();
    lighthouse(dir.path())
        .arg("check")
        .assert()
        .success()
        .stdout("");

    let dir = project(6);
    lighthouse(dir.path())
        .args(["check", "--rule", "core/nope"])
        .assert()
        .code(2)
        .stderr("lighthouse: unknown rule `core/nope`\n");
}

#[test]
fn rule_takes_globs_over_the_enabled_rules() {
    let dir = project(6);
    let expected = "big.txt:7:1: warn core/max-lines: file has 8 lines, limit is 6\nsummary: 0 error, 1 warn, 0 info, 0 incomplete\n";
    for selector in ["core/*", "core/max-lines", "core/max-lines,core/max-*"] {
        lighthouse(dir.path())
            .args(["check", "--rule", selector])
            .assert()
            .success()
            .stdout(expected);
    }
    lighthouse(dir.path())
        .args(["check", "--rule", "design/*"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("no rule matches `design/*`"));
}

#[test]
fn override_can_turn_a_rule_off_for_a_file() {
    let dir = project(6);
    let config = dir.path().join("lighthouse.toml");
    fs::write(
        &config,
        lighthouse_test_support::project(
            "plugins = []\n[rules]\n\"core/max-lines\" = { level = \"warn\", params = { max = 6 } }\n[[overrides]]\nfiles = [\"big.txt\"]\nrules = { \"core/max-lines\" = \"off\" }\n",
        ),
    )
    .unwrap();
    lighthouse(dir.path())
        .arg("check")
        .assert()
        .success()
        .stdout("");
}

#[test]
fn missing_config_is_a_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    lighthouse(dir.path())
        .arg("check")
        .assert()
        .code(2)
        .stderr("lighthouse: no lighthouse.toml found (run `lighthouse init`)\n");
}

#[test]
fn init_writes_config_that_checks_clean_and_refuses_overwrite() {
    let dir = tempfile::tempdir().unwrap();
    lighthouse(dir.path()).arg("init").assert().success();
    lighthouse(dir.path())
        .arg("check")
        .assert()
        .success()
        .stdout("");
    lighthouse(dir.path()).arg("init").assert().code(2);
}

#[test]
fn init_keeps_the_store_out_of_version_control() {
    let fresh = tempfile::tempdir().unwrap();
    lighthouse(fresh.path()).arg("init").assert().success();
    let ignore = |dir: &TempDir| fs::read_to_string(dir.path().join(".gitignore")).unwrap();
    assert_eq!(
        ignore(&fresh),
        ".lighthouse/*.db*\n.lighthouse/local.toml\n"
    );

    let existing = tempfile::tempdir().unwrap();
    fs::write(existing.path().join(".gitignore"), "target").unwrap();
    lighthouse(existing.path()).arg("init").assert().success();
    assert_eq!(
        ignore(&existing),
        "target\n.lighthouse/*.db*\n.lighthouse/local.toml\n"
    );

    let attributes = fs::read_to_string(fresh.path().join(".gitattributes")).unwrap();
    assert_eq!(attributes, ".lighthouse/judgments.jsonl merge=union\n");

    let ignoring = tempfile::tempdir().unwrap();
    fs::write(ignoring.path().join(".gitignore"), ".lighthouse/*.db*\n").unwrap();
    lighthouse(ignoring.path()).arg("init").assert().success();
    assert_eq!(
        ignore(&ignoring),
        ".lighthouse/*.db*\n.lighthouse/local.toml\n"
    );
}

#[test]
fn rule_list_and_explain() {
    let dir = tempfile::tempdir().unwrap();
    let list = lighthouse(dir.path())
        .args(["rule", "list"])
        .output()
        .unwrap();
    let list = String::from_utf8(list.stdout).unwrap();
    for line in [
        "core/max-lines\tinfo\tFiles stay small and cohesive",
        "design/complexity\tinfo\tFunctions stay within their complexity limits",
        "design/declaration-groups\terror\t",
        "design/no-mutable-globals\twarn\t",
        "design/error-identity\twarn\t",
        "testing/no-missing-owner\twarn\t",
        "testing/no-duplicate-owner\terror\t",
        "testing/public-boundary\terror\t",
    ] {
        assert!(
            list.lines().any(|l| l.starts_with(line)),
            "{line} not in {list}"
        );
    }
    let out = lighthouse(dir.path())
        .args(["rule", "show", "design/complexity"])
        .output()
        .unwrap();
    assert!(
        String::from_utf8(out.stdout)
            .unwrap()
            .contains("Analyzers: metrics/function")
    );
    lighthouse(dir.path())
        .args(["rule", "show", "core/nope"])
        .assert()
        .code(2);
    let out = lighthouse(dir.path())
        .args(["rule", "show", "design/declaration-groups"])
        .output()
        .unwrap();
    assert!(
        String::from_utf8(out.stdout)
            .unwrap()
            .contains("May not apply: reads `file.blocks`, not available in rust")
    );
}

#[test]
fn rule_list_all_shows_status_of_every_rule() {
    let dir = tempfile::tempdir().unwrap();
    let out = lighthouse(dir.path())
        .args(["rule", "list", "--all"])
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    for line in [
        "core/max-lines\timplemented\tinfo\tformal\tFiles stay small and cohesive",
        "design/declaration-groups\timplemented\terror\torder\tDeclarations follow ownership groups",
        "design/no-duplication\tjudged\tinfo\tundecided\tBehavior has one implementation",
    ] {
        assert!(
            text.lines().any(|l| l == line || l.starts_with(line)),
            "{line}\n{text}"
        );
    }
    let footer = text.lines().last().unwrap();
    assert!(footer.starts_with("decidability: formal "), "{footer}");
}

#[test]
fn rule_list_json_gives_the_decidability_and_its_reason() {
    let dir = tempfile::tempdir().unwrap();
    let out = lighthouse(dir.path())
        .args(["rule", "list", "--all", "--format", "json"])
        .output()
        .unwrap();
    let list: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let item = |id: &str| {
        list["rules"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["id"] == id)
            .unwrap_or_else(|| panic!("{id}"))
            .clone()
    };

    assert_eq!(item("core/max-lines")["decidability"], "formal");
    assert_eq!(item("core/max-lines")["decidabilityReason"], "translated");
    assert_eq!(item("design/declaration-groups")["decidability"], "order");
    assert_eq!(
        item("design/owner-file")["decidabilityReason"],
        "outside-fragment:computed-list"
    );
}

#[test]
fn explain_describes_judged_rules() {
    let dir = tempfile::tempdir().unwrap();
    let out = lighthouse(dir.path())
        .args(["rule", "show", "design/no-duplication"])
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("Duplicated behavior diverges as fixes accumulate"));
    assert!(text.contains("Status: judged"));
}

#[test]
fn docs_check_fails_until_generated_and_after_edits() {
    let dir = tempfile::tempdir().unwrap();
    lighthouse(dir.path())
        .args(["docs", "check", "--reference"])
        .assert()
        .code(1);
    lighthouse(dir.path())
        .args(["docs", "generate", "--reference"])
        .assert()
        .success();
    lighthouse(dir.path())
        .args(["docs", "check", "--reference"])
        .assert()
        .success();

    let page = dir.path().join("docs/rules/core/max-lines.md");
    fs::write(&page, "edited\n").unwrap();
    lighthouse(dir.path())
        .args(["docs", "check", "--reference"])
        .assert()
        .code(1);
}

#[test]
fn docs_without_a_configured_document_or_the_reference_says_there_is_nothing_to_do() {
    let dir = tempfile::tempdir().unwrap();
    for command in ["generate", "check"] {
        lighthouse(dir.path())
            .args(["docs", command])
            .assert()
            .success()
            .stdout(predicate::str::contains("nothing to generate"));
    }
    assert!(!dir.path().join("docs").exists());
}

/// A project that configures `docs/coding.md` from `docs/coding.md.j2`, and
/// keeps a file of its own where Lighthouse's rule pages would go.
fn documented(template: &str) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let config = lighthouse_test_support::project(
        "[[docs]]\npath = \"docs/coding.md\"\ntemplate = \"docs/coding.md.j2\"\npacks = [\"core\"]\n",
    );
    fs::create_dir_all(dir.path().join("docs/rules")).unwrap();
    fs::write(dir.path().join("lighthouse.toml"), config).unwrap();
    fs::write(dir.path().join("docs/coding.md.j2"), template).unwrap();
    fs::write(dir.path().join("docs/rules/mine.md"), "mine\n").unwrap();
    dir
}

#[test]
fn docs_generate_writes_the_configured_documents_and_nothing_else() {
    let dir = documented("{% for pack in packs %}# {{ pack.title }}\n{% endfor %}");
    lighthouse(dir.path())
        .args(["docs", "check"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("docs/coding.md is missing"));

    lighthouse(dir.path())
        .args(["docs", "generate"])
        .assert()
        .success();

    assert_eq!(
        fs::read_to_string(dir.path().join("docs/coding.md")).unwrap(),
        "# Core Rules\n"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("docs/rules/mine.md")).unwrap(),
        "mine\n",
        "nothing outside the configured list is touched"
    );
    assert!(!dir.path().join("docs/cli.md").exists());
    assert!(!dir.path().join("skills").exists());
    lighthouse(dir.path())
        .args(["docs", "check"])
        .assert()
        .success();

    // A document edited by hand, and a changed template, are stale.
    fs::write(dir.path().join("docs/coding.md"), "edited\n").unwrap();
    lighthouse(dir.path())
        .args(["docs", "check"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("docs/coding.md is stale"));
    lighthouse(dir.path())
        .args(["docs", "generate"])
        .assert()
        .success();
    fs::write(dir.path().join("docs/coding.md.j2"), "changed\n").unwrap();
    lighthouse(dir.path())
        .args(["docs", "check"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("docs/coding.md is stale"));
}

#[test]
fn a_template_that_fails_writes_nothing() {
    let dir = documented("line\n{{ packs[0].titel }}\n");

    lighthouse(dir.path())
        .args(["docs", "generate"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains(
            "docs/coding.md.j2:2:4: undefined value",
        ));

    assert!(!dir.path().join("docs/coding.md").exists());
}

#[test]
fn docs_generate_removes_orphans_and_check_flags_them() {
    let dir = tempfile::tempdir().unwrap();
    lighthouse(dir.path())
        .args(["docs", "generate", "--reference"])
        .assert()
        .success();
    let orphan = dir.path().join("docs/rules/old.md");
    fs::write(
        &orphan,
        "<!-- Generated by `lighthouse docs generate --reference`. Do not edit. -->\n\nx\n",
    )
    .unwrap();
    let out = lighthouse(dir.path())
        .args(["docs", "check", "--reference"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8(out.stderr)
            .unwrap()
            .contains("old.md is not generated")
    );
    lighthouse(dir.path())
        .args(["docs", "generate", "--reference"])
        .assert()
        .success();
    assert!(!orphan.exists());
    lighthouse(dir.path())
        .args(["docs", "check", "--reference"])
        .assert()
        .success();
}

#[test]
fn docs_check_reports_unreadable_output_as_an_error() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("docs/rules/core/max-lines.md")).unwrap();
    lighthouse(dir.path())
        .args(["docs", "check", "--reference"])
        .assert()
        .code(2);
}

/// A Go project and a config listing the Go plugin built from source; `None`
/// after a skip message when no Go toolchain is available.
fn go_project(source: &str) -> Option<(TempDir, std::path::PathBuf)> {
    let plugin = lighthouse_test_support::lang_go()?;
    let project = tempfile::tempdir().unwrap();
    fs::write(project.path().join("go.mod"), "module example.com/app\n").unwrap();
    fs::write(project.path().join("api.go"), source).unwrap();
    let config = project.path().join("lighthouse.toml");
    fs::write(
        &config,
        lighthouse_test_support::project(&format!(
            "plugins = [{{ id = \"lang-go\", path = {:?} }}]\nextends = [\"design/recommended\"]\n",
            plugin.to_str().unwrap()
        )),
    )
    .unwrap();
    Some((project, config))
}

#[test]
fn go_files_are_analyzed_by_the_go_plugin_over_rpc() {
    let Some((project, _)) = go_project("package app\n\nfunc Open() {}\n") else {
        return;
    };
    lighthouse(project.path())
        .arg("check")
        .assert()
        .success()
        .stdout("api.go:3:1: warn design/exported-doc: exported function Open must have a doc comment\nsummary: 0 error, 1 warn, 0 info, 0 incomplete\n");
}

#[test]
fn incomplete_analysis_exits_3_and_says_so_in_every_format() {
    let Some((project, _)) = go_project("package app\n\nfunc Open( {\n") else {
        return;
    };
    let out = lighthouse(project.path()).arg("check").output().unwrap();
    assert_eq!(out.status.code(), Some(3));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains("api.go: incomplete: "), "{stdout}");

    let out = lighthouse(project.path())
        .args(["check", "--format", "sarif"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3));
    let sarif: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        sarif["runs"][0]["invocations"][0]["executionSuccessful"],
        false
    );

    let out = lighthouse(project.path())
        .args(["check", "--allow-incomplete"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert!(
        String::from_utf8(out.stdout)
            .unwrap()
            .contains("incomplete")
    );
}

#[test]
fn reporting_paths_do_not_narrow_the_analysis_of_incomplete_files() {
    let Some((project, _)) = go_project("package app\n\nfunc Open( {\n") else {
        return;
    };
    fs::create_dir(project.path().join("sub")).unwrap();
    fs::write(project.path().join("sub/ok.go"), "package sub\n").unwrap();
    lighthouse(project.path())
        .args(["check", "sub"])
        .assert()
        .code(3);
}

#[test]
fn a_plugin_listed_but_missing_is_a_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("lighthouse.toml"),
        lighthouse_test_support::project("plugins = [\"nowhere\"]\n"),
    )
    .unwrap();
    lighthouse(dir.path()).arg("check").assert().code(2);
}

#[test]
fn config_flag_checks_the_current_directory_with_another_config_file() {
    let Some((project, _)) = go_project("package app\n\nfunc Open() {}\n") else {
        return;
    };
    let plugin = lighthouse_test_support::lang_go().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let config = elsewhere.path().join("lh.toml");
    fs::write(
        &config,
        lighthouse_test_support::project(&format!(
            "plugins = [{{ id = \"lang-go\", path = {:?} }}]\nextends = [\"design/recommended\"]\n",
            plugin.to_str().unwrap()
        )),
    )
    .unwrap();
    fs::remove_file(project.path().join("lighthouse.toml")).unwrap();
    lighthouse(project.path())
        .args(["check", "--config"])
        .arg(&config)
        .assert()
        .success()
        .stdout("api.go:3:1: warn design/exported-doc: exported function Open must have a doc comment\nsummary: 0 error, 1 warn, 0 info, 0 incomplete\n");
    lighthouse(project.path())
        .args(["check", "--config", "missing.toml"])
        .assert()
        .code(2);
}

fn git(dir: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

fn repository() -> TempDir {
    let dir = project(6);
    fs::write(dir.path().join(".gitignore"), "target\n").unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"]);
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-q", "-m", "base"]);
    dir
}

#[test]
fn changed_reports_only_modified_and_untracked_files_but_analyzes_everything() {
    let dir = repository();
    lighthouse(dir.path())
        .args(["check", "--changed"])
        .assert()
        .success()
        .stdout("");
    fs::write(dir.path().join("new.txt"), "a\nb\nc\nd\ne\nf\ng\nh\n").unwrap();
    lighthouse(dir.path())
        .args(["check", "--changed"])
        .assert()
        .success()
        .stdout(predicates_contains("new.txt:7:1: warn core/max-lines"))
        .stdout(predicates_lacks("big.txt"));
    fs::write(dir.path().join("big.txt"), "a\nb\nc\nd\ne\nf\ng\nh\ni\n").unwrap();
    let out = lighthouse(dir.path())
        .args(["check", "--changed"])
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains("big.txt:7:1") && text.contains("new.txt:7:1"),
        "{text}"
    );
}

#[test]
fn diff_reports_files_changed_since_the_merge_base() {
    let dir = repository();
    git(dir.path(), &["checkout", "-q", "-b", "work"]);
    fs::write(dir.path().join("small.txt"), "a\nb\nc\nd\ne\nf\ng\nh\n").unwrap();
    git(dir.path(), &["commit", "-q", "-am", "grow"]);
    let out = lighthouse(dir.path())
        .args(["check", "--diff", "main"])
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains("small.txt:7:1") && !text.contains("big.txt"),
        "{text}"
    );
    lighthouse(dir.path())
        .args(["check", "--diff", "no-such-branch"])
        .assert()
        .code(2);
}

#[test]
fn changed_and_diff_exclude_each_other() {
    let dir = repository();
    lighthouse(dir.path())
        .args(["check", "--changed", "--diff", "main"])
        .assert()
        .code(2);
}

fn predicates_contains(text: &'static str) -> impl predicates::Predicate<[u8]> {
    predicates::str::contains(text).from_utf8()
}

fn predicates_lacks(text: &'static str) -> impl predicates::Predicate<[u8]> {
    predicates::str::contains(text).not().from_utf8()
}

const LOCAL_RULE: &str = "apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: local/long-file
spec:
  title: Files stay short
  context: Long files are hard to read.
  scope: { subject: file }
  requirement: A file MUST have at most three lines.
  severity: error
  check:
    type: cel
    select: file
    where: 'object.lines > 3 && !object.generated'
    message: 'file {{ object.path }} has {{ object.lines }} lines'
    evidence:
      path: object.path
  examples:
    - name: long
      language: text
      kind: invalid
      files: [{ path: a.txt, body: \"1\\n2\\n3\\n4\" }]
      expect: [{ line: 1 }]
    - name: short
      language: text
      kind: valid
      files: [{ path: a.txt, body: \"1\\n2\" }]
";

fn local_project(rule: &str) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("lighthouse.toml"),
        lighthouse_test_support::project(
            "plugins = []\n[rules]\n\"local/long-file\" = \"error\"\n",
        ),
    )
    .unwrap();
    fs::create_dir_all(dir.path().join(".lighthouse/rules")).unwrap();
    fs::write(dir.path().join(".lighthouse/rules/long-file.yaml"), rule).unwrap();
    fs::write(dir.path().join("big.txt"), "1\n2\n3\n4\n5\n").unwrap();
    fs::write(dir.path().join("small.txt"), "1\n").unwrap();
    dir
}

#[test]
fn local_declarative_rules_run_in_check_and_are_tested_by_rule_test() {
    let dir = local_project(LOCAL_RULE);
    lighthouse(dir.path())
        .arg("check")
        .assert()
        .code(1)
        .stdout(predicates_contains(
            "big.txt:1:1: error local/long-file: file big.txt has 5 lines",
        ));
    lighthouse(dir.path())
        .args(["rule", "test", "local/long-file"])
        .assert()
        .success()
        .stdout(predicates_contains("0 failure(s)"));
}

#[test]
fn rule_test_fails_when_an_example_does_not_hold() {
    let broken = LOCAL_RULE.replace("where: 'object.lines > 3", "where: 'object.lines > 30");
    let dir = local_project(&broken);
    lighthouse(dir.path())
        .args(["rule", "test", "local/long-file"])
        .assert()
        .code(1)
        .stdout(predicates_contains("FAIL [cel] local/long-file long"));
}

#[test]
fn rule_test_rejects_unknown_ids() {
    let dir = local_project(LOCAL_RULE);
    lighthouse(dir.path())
        .args(["rule", "test", "local/nope"])
        .assert()
        .code(2);
}
