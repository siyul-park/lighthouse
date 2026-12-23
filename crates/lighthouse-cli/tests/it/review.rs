//! The remembering loop through the binary: `check` records findings, `review`
//! judges them, and later checks honor the judgments.

use std::{fs, path::Path};

use assert_cmd::Command;
use serde_json::Value;
use tempfile::TempDir;

use crate::checks::home;

pub(crate) const HELPER: &str = "pub fn run(x: Option<u8>) -> u8 {\n    x.unwrap()\n}\n";
/// A type with more public methods than a type may have.
const CROWDED: &str = "pub struct Big {\n    n: u8,\n}\nimpl Big {\n    pub fn a(&self) -> u8 {\n        self.n\n    }\n    pub fn b(&self) -> u8 {\n        self.n\n    }\n    pub fn c(&self) -> u8 {\n        self.n\n    }\n    pub fn d(&self) -> u8 {\n        self.n\n    }\n    pub fn e(&self) -> u8 {\n        self.n\n    }\n    pub fn f(&self) -> u8 {\n        self.n\n    }\n    pub fn g(&self) -> u8 {\n        self.n\n    }\n    pub fn h(&self) -> u8 {\n        self.n\n    }\n    pub fn i(&self) -> u8 {\n        self.n\n    }\n    pub fn j(&self) -> u8 {\n        self.n\n    }\n    pub fn k(&self) -> u8 {\n        self.n\n    }\n}\n";
const LONG_NAME: &str = "/// Runs.\npub fn run_the_whole_thing_now() {}\n";
const DOCUMENTED: &str = "/// Runs.\npub fn run(x: u8) -> u8 {\n    x + 1\n}\n";

pub(crate) fn lighthouse(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("lighthouse").unwrap();
    cmd.current_dir(dir).envs(home(dir));
    cmd
}

/// A one-crate Rust project whose config enables the design rules, review
/// advice included.
pub(crate) fn rust_project(files: &[(&str, &str)]) -> TempDir {
    rust_project_with("", files)
}

/// `rust_project`, with `rules` more lines of rule configuration.
pub(crate) fn rust_project_with(rules: &str, files: &[(&str, &str)]) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let plugin = lighthouse_test_support::lang_rust();
    fs::write(
        dir.path().join("lighthouse.toml"),
        lighthouse_test_support::project(&format!(
            "plugins = [{{ id = \"lang-rust\", path = {:?} }}]\nextends = [\"design/recommended\", \"design/strict\"]\n[rules]\n\"design/no-panic\" = \"info\"\n{rules}",
            plugin.to_str().unwrap()
        )),
    )
    .unwrap();
    fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    fs::create_dir(dir.path().join("src")).unwrap();
    for (path, text) in files {
        fs::write(dir.path().join(path), text).unwrap();
    }
    dir
}

fn write(dir: &TempDir, path: &str, text: &str) {
    fs::write(dir.path().join(path), text).unwrap();
}

pub(crate) fn stdout(command: &mut Command) -> String {
    String::from_utf8(command.output().unwrap().stdout).unwrap()
}

pub(crate) fn records(text: &str) -> Vec<Value> {
    text.lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

pub(crate) fn listing(dir: &TempDir, status: &str) -> Vec<Value> {
    let out = stdout(lighthouse(dir.path()).args([
        "review", "list", "--status", status, "--format", "json", "--detail", "full",
    ]));
    let list = records(&out);
    list[0]["tasks"].as_array().cloned().unwrap_or_default()
}

/// The whole record `review show` prints for a finding.
pub(crate) fn shown(dir: &TempDir, fingerprint: &str) -> Value {
    let out =
        stdout(lighthouse(dir.path()).args(["review", "show", fingerprint, "--format", "json"]));
    records(&out).remove(0)
}

/// The fingerprint of the finding of `rule` in `file`, among every finding.
pub(crate) fn fingerprint_of_in(dir: &TempDir, rule: &str, file: &str) -> String {
    let all = listing(dir, "all");
    let found = all
        .iter()
        .find(|f| f["rule"] == rule && f["path"] == file)
        .unwrap_or_else(|| panic!("no {rule} finding in {file}: {all:?}"));
    found["fingerprint"].as_str().unwrap().to_owned()
}

pub(crate) fn fingerprint_of(dir: &TempDir, rule: &str) -> String {
    let all = listing(dir, "all");
    let found = all.iter().find(|f| f["rule"] == rule).unwrap();
    found["fingerprint"].as_str().unwrap().to_owned()
}

fn rules(records: &[Value]) -> Vec<&str> {
    let mut rules: Vec<_> = records
        .iter()
        .map(|f| f["rule"].as_str().unwrap())
        .collect();
    rules.sort_unstable();
    rules
}

#[test]
fn check_remembers_findings_and_marks_fixed_ones_resolved() {
    let dir = rust_project(&[("src/lib.rs", HELPER)]);
    lighthouse(dir.path()).arg("check").assert().success();
    let open = listing(&dir, "open");
    assert_eq!(rules(&open), ["design/exported-doc", "design/no-panic"]);
    let helper = open
        .iter()
        .find(|f| f["rule"] == "design/no-panic")
        .unwrap();
    assert_eq!(helper["symbol"], "demo::run#function");
    assert_eq!(helper["locator"]["span"]["start"]["line"], 2);
    let record = shown(&dir, helper["fingerprint"].as_str().unwrap());
    assert_eq!(record["attributes"]["language"], "rust");
    assert_eq!(record["locator"]["span"]["start"]["line"], 2);

    write(&dir, "src/lib.rs", DOCUMENTED);
    lighthouse(dir.path())
        .arg("check")
        .assert()
        .success()
        .stdout("");
    assert!(listing(&dir, "open").is_empty());
    let all = listing(&dir, "all");
    assert_eq!(all.len(), 2);
    assert!(all.iter().all(|f| f["state"] == "resolved"));
    let fingerprint = all[0]["fingerprint"].as_str().unwrap();
    assert!(shown(&dir, fingerprint)["resolvedAt"].is_string());

    write(&dir, "src/lib.rs", HELPER);
    lighthouse(dir.path()).arg("check").assert().success();
    let back = listing(&dir, "open");
    assert_eq!(back.len(), 2);
    assert_eq!(shown(&dir, fingerprint)["reopened"], 1);
}

#[test]
fn a_suppressed_judgment_keeps_the_finding_out_of_later_reports() {
    // The file is at its line limit, so a directive would make it report
    // `core/max-lines`: the suppression is recorded in the log.
    let dir = rust_project_with(
        "\"core/max-lines\" = { level = \"warn\", params = { max = 3 } }\n",
        &[("src/lib.rs", HELPER)],
    );
    lighthouse(dir.path()).arg("check").assert().success();
    let fingerprint = fingerprint_of(&dir, "design/no-panic");

    lighthouse(dir.path())
        .args(["review", "resolve", &fingerprint[..12]])
        .args(["--judgment", "fail", "--suppress", "intentional-exception"])
        .args(["--reason", "named policy", "--attributed-to", "person:kim"])
        .assert()
        .success();

    let out = lighthouse(dir.path()).arg("check").output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(!text.contains("design/no-panic"), "{text}");
    assert!(text.contains("design/exported-doc"), "{text}");
    let notice = String::from_utf8(out.stderr).unwrap();
    assert!(
        notice.contains("1 finding(s) kept out of the report by judgments"),
        "{notice}"
    );
    let report = &records(&stdout(
        lighthouse(dir.path()).args(["check", "--format", "json"]),
    ))[0];
    assert_eq!(report["counts"]["suppressed"], 1, "{report}");

    assert_eq!(rules(&listing(&dir, "suppressed")), ["design/no-panic"]);
    let tasks = listing(&dir, "open");
    let mut open = rules(&tasks);
    open.retain(|rule| *rule != "core/max-lines");
    assert_eq!(open, ["design/exported-doc"]);

    let history = records(&stdout(lighthouse(dir.path()).args([
        "review",
        "history",
        &fingerprint,
        "--format",
        "json",
    ])));
    assert_eq!(history[0]["records"].as_array().unwrap().len(), 1);
    let event = &history[0]["records"][0];
    assert_eq!(event["judgment"], "fail");
    assert_eq!(event["reason"], "named policy");
    assert_eq!(event["suppressions"][0]["kind"], "external");
    assert_eq!(event["suppressions"][0]["status"], "accepted");
    assert_eq!(
        event["suppressions"][0]["justification"],
        "intentional-exception"
    );
    assert_eq!(event["wasAttributedTo"]["type"], "Person");
    assert_eq!(event["wasAttributedTo"]["id"], "kim");
    assert!(event["generatedAtTime"].is_string());
    assert_eq!(event["language"], "rust");
    assert_eq!(event["scope"], "symbol");
    assert_eq!(event["label"], "separate");
    assert_eq!(event["snapshot"]["evidence"]["kind"], "unwrap");
    assert_eq!(event["snapshot"]["v"], 2);
    assert_eq!(event["snapshot"]["dirty"], false);
    assert_eq!(event["meaningVersion"].as_str().unwrap().len(), 16);
    assert_eq!(event["catalogVersion"].as_str().unwrap().len(), 16);

    lighthouse(dir.path())
        .args(["review", "resolve", &fingerprint, "--judgment", "fail"])
        .assert()
        .success();
    let again = stdout(lighthouse(dir.path()).arg("check"));
    assert!(again.contains("design/no-panic"), "{again}");
}

#[test]
fn a_suppressed_error_no_longer_fails_the_run() {
    let dir = rust_project(&[("src/lib.rs", DOCUMENTED)]);
    let strict = |dir: &TempDir| lighthouse(dir.path()).args(["check", "--strict"]).assert();
    write(&dir, "src/lib.rs", "pub fn run() {}\n");
    strict(&dir).code(1);
    let fingerprint = fingerprint_of(&dir, "design/exported-doc");
    lighthouse(dir.path())
        .args(["review", "resolve", &fingerprint])
        .args(["--judgment", "fail", "--suppress", "project-allowed"])
        .assert()
        .success();
    strict(&dir).success();
}

#[test]
fn a_list_of_nothing_recorded_says_so_in_one_wording() {
    let dir = rust_project(&[("src/lib.rs", HELPER)]);

    let out = lighthouse(dir.path())
        .args(["review", "list", "--format", "json"])
        .output()
        .unwrap();

    let said = "no findings recorded yet (run `lighthouse check`)";
    let list = records(&String::from_utf8(out.stdout).unwrap()).remove(0);
    assert_eq!(list["note"], said);
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        format!("lighthouse: {said}\n")
    );
}

#[test]
fn resolve_rejects_inconsistent_judgments_and_unknown_findings() {
    let dir = rust_project(&[("src/lib.rs", HELPER)]);
    lighthouse(dir.path())
        .args(["review", "resolve", "abc", "--judgment", "fail"])
        .assert()
        .code(2)
        .stderr("lighthouse: `abc` is too short for a fingerprint: give at least 7 characters\n");
    lighthouse(dir.path())
        .args(["review", "resolve", "abcdef0", "--judgment", "fail"])
        .assert()
        .code(2)
        .stderr("lighthouse: no findings recorded yet (run `lighthouse check`)\n");
    lighthouse(dir.path()).arg("check").assert().success();
    let fingerprint = fingerprint_of(&dir, "design/exported-doc");

    let fails = |args: &[&str], message: &str| {
        let out = lighthouse(dir.path())
            .args(["review", "resolve", &fingerprint])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert!(stderr.contains(message), "{stderr}");
    };
    fails(
        &["--judgment", "pass", "--suppress", "why"],
        "a suppression goes with a `fail`, not with `pass`",
    );
    fails(&["--judgment", "maybe"], "invalid value 'maybe'");
    fails(
        &["--judgment", "fail", "--attributed-to", "robot:r2"],
        "is not person or agent",
    );
    lighthouse(dir.path())
        .args(["review", "resolve", "ffffffff", "--judgment", "fail"])
        .assert()
        .code(2);
    let history = records(&stdout(lighthouse(dir.path()).args([
        "review",
        "history",
        &fingerprint,
        "--format",
        "json",
    ])));
    assert!(history[0]["records"].as_array().unwrap().is_empty());
}

#[test]
fn an_incomplete_run_never_resolves_findings() {
    let dir = rust_project(&[("src/lib.rs", HELPER)]);
    lighthouse(dir.path()).arg("check").assert().success();
    write(&dir, "src/lib.rs", &format!("{DOCUMENTED}pub mod bad;\n"));
    write(&dir, "src/bad.rs", "pub fn broken( {\n");
    lighthouse(dir.path())
        .args(["check", "--allow-incomplete"])
        .assert()
        .success();
    let open = listing(&dir, "open");
    assert_eq!(open.len(), 2, "{open:?}");

    fs::remove_file(dir.path().join("src/bad.rs")).unwrap();
    write(&dir, "src/lib.rs", DOCUMENTED);
    lighthouse(dir.path()).arg("check").assert().success();
    assert!(listing(&dir, "open").is_empty());
}

#[test]
fn a_run_resolves_only_findings_inside_its_report_scope() {
    let dir = rust_project(&[
        ("src/lib.rs", "/// Both.\npub mod a;\npub mod b;\n"),
        ("src/a.rs", "pub fn a() {}\n"),
        ("src/b.rs", "pub fn b() {}\n"),
    ]);
    lighthouse(dir.path()).arg("check").assert().success();
    assert_eq!(listing(&dir, "open").len(), 2);

    write(&dir, "src/a.rs", "/// A.\npub fn a() {}\n");
    write(&dir, "src/b.rs", "/// B.\npub fn b() {}\n");
    lighthouse(dir.path())
        .args(["check", "src/a.rs"])
        .assert()
        .success();
    let open = listing(&dir, "open");
    assert_eq!(open.len(), 1);
    assert_eq!(open[0]["path"], "src/b.rs");

    lighthouse(dir.path())
        .args(["check", "--rule", "design/no-panic", "src/b.rs"])
        .assert()
        .success();
    assert_eq!(listing(&dir, "open").len(), 1);

    lighthouse(dir.path()).arg("check").assert().success();
    assert!(listing(&dir, "open").is_empty());
}

#[test]
fn no_store_neither_records_nor_applies_judgments() {
    let dir = rust_project(&[("src/lib.rs", HELPER)]);
    lighthouse(dir.path())
        .args(["check", "--no-store", "--no-cache"])
        .assert()
        .success();
    assert!(!dir.path().join(".lighthouse").exists());

    lighthouse(dir.path()).arg("check").assert().success();
    let fingerprint = fingerprint_of(&dir, "design/no-panic");
    lighthouse(dir.path())
        .args(["review", "resolve", &fingerprint, "--judgment", "pass"])
        .assert()
        .success();
    let out = stdout(lighthouse(dir.path()).args(["check", "--no-store"]));
    assert!(out.contains("design/no-panic"), "{out}");
}

#[test]
fn go_findings_are_remembered_and_resolved_like_any_other() {
    let Some(plugin) = lighthouse_test_support::lang_go() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("go.mod"), "module example.com/app\n").unwrap();
    fs::write(dir.path().join("api.go"), "package app\n\nfunc Open() {}\n").unwrap();
    fs::write(
        dir.path().join("lighthouse.toml"),
        lighthouse_test_support::project(&format!(
            "plugins = [{{ id = \"lang-go\", path = {:?} }}]\nextends = [\"design/recommended\"]\n",
            plugin.to_str().unwrap()
        )),
    )
    .unwrap();
    lighthouse(dir.path()).arg("check").assert().success();
    let open = listing(&dir, "open");
    assert_eq!(open.len(), 1);
    let record = shown(&dir, open[0]["fingerprint"].as_str().unwrap());
    assert_eq!(record["attributes"]["language"], "go");
    assert_eq!(open[0]["symbol"], ".::Open#function");

    fs::write(
        dir.path().join("api.go"),
        "package app\n\n// Open opens.\nfunc Open() {}\n",
    )
    .unwrap();
    lighthouse(dir.path())
        .arg("check")
        .assert()
        .success()
        .stdout("");
    let all = listing(&dir, "all");
    assert_eq!(all[0]["state"], "resolved");
}

fn git_in(dir: &TempDir, args: &[&str]) {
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
        .current_dir(dir.path())
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

fn error_level(dir: &TempDir) {
    let plugin = lighthouse_test_support::lang_rust();
    fs::write(
        dir.path().join("lighthouse.toml"),
        lighthouse_test_support::project(&format!(
            "plugins = [{{ id = \"lang-rust\", path = {:?} }}]\nextends = [\"design/recommended\", \"design/strict\"]\n[rules]\n\"design/exported-doc\" = \"error\"\n",
            plugin.to_str().unwrap()
        )),
    )
    .unwrap();
}

/// The findings of any tier, mechanical included, in a status.
fn every(dir: &TempDir, status: &str) -> Vec<Value> {
    let out = stdout(lighthouse(dir.path()).args([
        "review", "list", "--all", "--status", status, "--format", "json", "--detail", "full",
    ]));
    records(&out)[0]["tasks"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

#[test]
fn an_error_stays_reported_whatever_the_judgment() {
    let source = "// lighthouse:disable-next-line design/exported-doc\npub fn run() {}\n";
    let dir = rust_project(&[("src/lib.rs", source)]);
    let plugin = lighthouse_test_support::lang_rust();
    fs::write(
        dir.path().join("lighthouse.toml"),
        lighthouse_test_support::project(&format!(
            "plugins = [{{ id = \"lang-rust\", path = {:?} }}]\nextends = [\"design/recommended\", \"core/recommended\"]\n",
            plugin.to_str().unwrap()
        )),
    )
    .unwrap();
    lighthouse(dir.path()).arg("check").assert().code(1);
    let fingerprint = every(&dir, "all")
        .iter()
        .find(|f| f["rule"] == "core/allow-reason")
        .map(|f| f["fingerprint"].as_str().unwrap().to_owned())
        .unwrap();
    let out = lighthouse(dir.path())
        .args([
            "review",
            "resolve",
            &fingerprint,
            "--judgment",
            "fail",
            "--suppress",
            "intentional-exception",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(
        String::from_utf8(out.stdout)
            .unwrap()
            .contains("this is an error")
    );
    let check = lighthouse(dir.path())
        .args(["check", "--format", "json", "--detail", "full"])
        .output()
        .unwrap();
    assert_eq!(check.status.code(), Some(1));
    let text = String::from_utf8(check.stdout).unwrap();
    assert!(
        text.contains("judged fail \u{2014} errors are definitive and no judgment hides them; fix the code or suppress it in the code"),
        "{text}"
    );
    let notice = String::from_utf8(check.stderr).unwrap();
    assert!(
        notice.contains("errors are definitive and no judgment hides them"),
        "{notice}"
    );
    assert!(every(&dir, "suppressed").is_empty());
    assert!(
        every(&dir, "open")
            .iter()
            .any(|f| f["fingerprint"] == fingerprint.as_str())
    );
}

#[test]
fn a_warn_rule_configured_as_error_is_hidden_by_a_judgment() {
    let dir = rust_project(&[("src/lib.rs", "pub fn run() {}\n")]);
    error_level(&dir);
    lighthouse(dir.path()).arg("check").assert().code(1);
    let fingerprint = fingerprint_of(&dir, "design/exported-doc");
    lighthouse(dir.path())
        .args(["review", "resolve", &fingerprint])
        .args(["--judgment", "pass"])
        .assert()
        .success();
    lighthouse(dir.path()).arg("check").assert().success();
    assert_eq!(listing(&dir, "suppressed").len(), 1);
}

#[test]
fn a_judgment_expires_when_the_evidence_it_judged_changes() {
    let dir = rust_project(&[("src/lib.rs", LONG_NAME)]);
    lighthouse(dir.path()).arg("check").assert().success();
    let fingerprint = fingerprint_of(&dir, "design/max-name-words");
    lighthouse(dir.path())
        .args(["review", "resolve", &fingerprint, "--judgment", "pass"])
        .assert()
        .success();
    let quiet = stdout(lighthouse(dir.path()).arg("check"));
    assert!(!quiet.contains("words, limit is"), "{quiet}");

    // A looser limit changes the evidence of the same finding.
    let plugin = lighthouse_test_support::lang_rust();
    fs::write(
        dir.path().join("lighthouse.toml"),
        lighthouse_test_support::project(&format!(
            "plugins = [{{ id = \"lang-rust\", path = {:?} }}]\nextends = [\"design/recommended\", \"design/strict\"]\n[rules]\n\"design/max-name-words\" = {{ level = \"warn\", params = {{ enabled = true, max_words = 4 }} }}\n",
            plugin.to_str().unwrap()
        )),
    )
    .unwrap();
    let out = lighthouse(dir.path())
        .args(["check", "--format", "json", "--detail", "full"])
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("words, limit is 4"), "{text}");
    assert!(
        text.contains("\"note\":\"judgment expired: evidence changed\""),
        "{text}"
    );
    let notice = String::from_utf8(out.stderr).unwrap();
    assert!(
        notice.contains("judgment expired: evidence changed"),
        "{notice}"
    );
}

#[test]
fn the_reviewer_comes_from_flags_then_the_environment_then_a_human() {
    let dir = rust_project(&[("src/lib.rs", HELPER)]);
    lighthouse(dir.path()).arg("check").assert().success();
    let fingerprint = fingerprint_of(&dir, "design/no-panic");
    let resolve = |envs: &[(&str, &str)], flags: &[&str]| {
        let mut cmd = lighthouse(dir.path());
        cmd.env_remove("LIGHTHOUSE_ATTRIBUTED_TO")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("USER", "dana");
        for (key, value) in envs {
            cmd.env(key, value);
        }
        cmd.args(["review", "resolve", &fingerprint, "--judgment", "fail"])
            .args(flags)
            .assert()
            .success();
    };
    resolve(&[], &[]);
    resolve(&[("LIGHTHOUSE_ATTRIBUTED_TO", "agent:hook")], &[]);
    resolve(
        &[("LIGHTHOUSE_ATTRIBUTED_TO", "agent:hook")],
        &["--attributed-to", "person:ana"],
    );
    let history = records(&stdout(lighthouse(dir.path()).args([
        "review",
        "history",
        &fingerprint,
        "--format",
        "json",
    ])));
    let who: Vec<_> = history[0]["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["wasAttributedTo"]["type"].as_str().unwrap(),
                e["wasAttributedTo"]["id"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(who.len(), 3);
    assert!(who.contains(&("Person", "dana")), "{who:?}");
    assert!(who.contains(&("SoftwareAgent", "hook")), "{who:?}");
    assert!(who.contains(&("Person", "ana")), "{who:?}");

    lighthouse(dir.path())
        .env("LIGHTHOUSE_ATTRIBUTED_TO", "robot:r2")
        .args(["review", "resolve", &fingerprint, "--judgment", "fail"])
        .assert()
        .code(2);
}

#[test]
fn the_rule_log_carries_a_judgment_to_a_clone_without_the_cache() {
    let author = rust_project(&[("src/lib.rs", HELPER)]);
    lighthouse(author.path()).arg("check").assert().success();
    let fingerprint = fingerprint_of(&author, "design/no-panic");
    lighthouse(author.path())
        .args([
            "review",
            "resolve",
            &fingerprint,
            "--judgment",
            "pass",
            "--reason",
            "project-allowed",
        ])
        .assert()
        .success();
    let log = fs::read_to_string(author.path().join(".lighthouse/judgments.jsonl")).unwrap();
    assert_eq!(log.lines().count(), 1, "one judgment");

    let clone = rust_project(&[("src/lib.rs", HELPER)]);
    fs::create_dir_all(clone.path().join(".lighthouse")).unwrap();
    fs::write(clone.path().join(".lighthouse/judgments.jsonl"), &log).unwrap();
    let out = lighthouse(clone.path()).arg("check").output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(!text.contains("design/no-panic"), "{text}");
    assert!(
        String::from_utf8(out.stderr)
            .unwrap()
            .contains("1 finding(s) kept out of the report")
    );
    let history = records(&stdout(lighthouse(clone.path()).args([
        "review",
        "history",
        &fingerprint,
        "--format",
        "json",
    ])));
    assert_eq!(history[0]["records"][0]["reason"], "project-allowed");
}

#[test]
fn resolve_refuses_a_finding_that_was_seen_again_and_warns_about_a_resolved_one() {
    let dir = rust_project(&[("src/lib.rs", HELPER)]);
    lighthouse(dir.path()).arg("check").assert().success();
    let fingerprint = fingerprint_of(&dir, "design/no-panic");
    lighthouse(dir.path())
        .args([
            "review",
            "resolve",
            &fingerprint,
            "--judgment",
            "fail",
            "--seen",
            "2000-01-01T00:00:00.000Z",
        ])
        .assert()
        .code(2)
        .stderr(predicates::str::contains("read it again before judging"));

    write(&dir, "src/lib.rs", DOCUMENTED);
    lighthouse(dir.path()).arg("check").assert().success();
    let out = lighthouse(dir.path())
        .args(["review", "resolve", &fingerprint, "--judgment", "fail"])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(
        String::from_utf8(out.stderr)
            .unwrap()
            .contains("warning: the finding was already resolved")
    );
}

#[test]
fn history_says_when_nothing_was_reviewed_and_resolve_survives_a_broken_catalog() {
    let dir = rust_project(&[("src/lib.rs", HELPER)]);
    lighthouse(dir.path()).arg("check").assert().success();
    let fingerprint = fingerprint_of(&dir, "design/no-panic");
    lighthouse(dir.path())
        .args(["review", "history", &fingerprint])
        .assert()
        .success()
        .stdout("")
        .stderr(predicates::str::contains("no judgments recorded"));

    fs::create_dir_all(dir.path().join(".lighthouse/rules")).unwrap();
    fs::write(
        dir.path().join(".lighthouse/rules/broken.yaml"),
        "id: [not, a, rule\n",
    )
    .unwrap();
    let out = lighthouse(dir.path())
        .args(["review", "resolve", &fingerprint, "--judgment", "fail"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8(out.stderr)
            .unwrap()
            .contains("versions are not recorded")
    );
    let history = records(&stdout(lighthouse(dir.path()).args([
        "review",
        "history",
        &fingerprint,
        "--format",
        "json",
    ])));
    assert!(history[0].get("meaningVersion").is_none());
}

#[test]
fn findings_of_a_rule_taken_out_of_the_config_are_inactive_and_can_be_pruned() {
    let dir = rust_project(&[("src/lib.rs", HELPER)]);
    lighthouse(dir.path()).arg("check").assert().success();
    assert_eq!(listing(&dir, "open").len(), 2);
    let plugin = lighthouse_test_support::lang_rust();
    fs::write(
        dir.path().join("lighthouse.toml"),
        lighthouse_test_support::project(&format!(
            "plugins = [{{ id = \"lang-rust\", path = {:?} }}]\nextends = [\"design/recommended\"]\n[rules]\n\"design/no-panic\" = \"off\"\n",
            plugin.to_str().unwrap()
        )),
    )
    .unwrap();
    lighthouse(dir.path()).arg("check").assert().success();
    let inactive = listing(&dir, "inactive");
    assert_eq!(rules(&inactive), ["design/no-panic"]);
    assert_eq!(rules(&listing(&dir, "open")), ["design/exported-doc"]);
    let out = stdout(lighthouse(dir.path()).args(["review", "list", "--status", "inactive"]));
    assert!(out.contains("\tinactive\t"), "{out}");

    let pruned = stdout(lighthouse(dir.path()).args(["review", "prune", "--older-than", "30"]));
    assert!(pruned.contains("removed 0"), "{pruned}");
    let pruned = stdout(lighthouse(dir.path()).args(["review", "prune"]));
    assert!(pruned.contains("removed 1"), "{pruned}");
    assert!(listing(&dir, "inactive").is_empty());
}

#[test]
fn changed_resolves_the_findings_of_a_deleted_file() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("lighthouse.toml"),
        lighthouse_test_support::project("plugins = []\n[rules]\n\"core/max-lines\" = { level = \"warn\", params = { max = 5 } }\n"),
    )
    .unwrap();
    fs::write(dir.path().join("big.txt"), "a\nb\nc\nd\ne\nf\n").unwrap();
    fs::write(dir.path().join(".gitignore"), ".lighthouse/*.db*\n").unwrap();
    git_in(&dir, &["init", "-q", "-b", "main"]);
    git_in(&dir, &["add", "."]);
    git_in(&dir, &["commit", "-q", "-m", "base"]);
    lighthouse(dir.path()).arg("check").assert().success();
    assert_eq!(listing(&dir, "open").len(), 1);

    fs::remove_file(dir.path().join("big.txt")).unwrap();
    lighthouse(dir.path())
        .args(["check", "--changed"])
        .assert()
        .success();
    assert!(listing(&dir, "open").is_empty());
    assert_eq!(listing(&dir, "resolved").len(), 1);
}

#[test]
fn source_annotations_allow_findings_and_are_counted() {
    let allowed = "// lighthouse:disable-next-line design/exported-doc -- documented at its origin\npub fn run() {}\n";
    let dir = rust_project(&[("src/lib.rs", allowed)]);
    let out = lighthouse(dir.path())
        .args(["check", "--strict"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "");
    assert!(
        String::from_utf8(out.stderr)
            .unwrap()
            .contains("1 finding(s) allowed by source directives")
    );
    let report = &records(&stdout(
        lighthouse(dir.path()).args(["check", "--format", "json"]),
    ))[0];
    assert_eq!(report["counts"]["allowed"], 1, "{report}");
    assert!(report["counts"].get("suppressed").is_none(), "{report}");

    let plugin = lighthouse_test_support::lang_rust();
    fs::write(
        dir.path().join("lighthouse.toml"),
        lighthouse_test_support::project(&format!(
            "plugins = [{{ id = \"lang-rust\", path = {:?} }}]\nextends = [\"core/recommended\", \"design/recommended\", \"design/strict\"]\n",
            plugin.to_str().unwrap()
        )),
    )
    .unwrap();
    let stale = "// lighthouse:disable-next-line design/exported-doc -- stale\n/// Runs.\npub fn run() {}\n";
    write(&dir, "src/lib.rs", stale);
    let text = stdout(lighthouse(dir.path()).arg("check"));
    assert!(text.contains("warn core/no-unused-allow"), "{text}");
}

#[test]
fn show_in_full_tells_how_the_severity_was_reached_and_compact_does_not() {
    let dir = rust_project(&[("src/lib.rs", HELPER)]);
    lighthouse(dir.path()).arg("check").assert().success();
    let fingerprint = fingerprint_of(&dir, "design/no-panic");

    let compact = shown(&dir, &fingerprint);
    assert!(compact.get("precedence").is_none() && compact.get("precedents").is_none());

    let args = ["review", "show", &fingerprint, "--detail", "full"];
    let record = records(&stdout(
        lighthouse(dir.path()).args(args).args(["--format", "json"]),
    ))
    .remove(0);
    let steps = record["precedence"].as_array().unwrap();
    assert_eq!(steps[0]["stage"], "authored");
    let last = steps.last().unwrap();
    assert_eq!(
        (last["stage"].as_str(), last["level"].as_str()),
        (Some("project"), Some("info"))
    );
    assert_eq!(record["severity"], "info");
    assert_eq!(record["suppressions"], serde_json::json!([]));
    assert_eq!(record["precedents"]["fail"], 0);

    let text = stdout(lighthouse(dir.path()).args(args));
    assert!(
        text.contains("precedence:") && text.contains("-> project info ("),
        "{text}"
    );
    assert!(text.contains("precedents:"), "{text}");
}

#[test]
fn a_rule_judged_over_the_project_is_resolved_at_no_path() {
    let dir = rust_project(&[("src/lib.rs", CROWDED)]);
    let plugin = lighthouse_test_support::lang_rust();
    fs::write(
        dir.path().join("lighthouse.toml"),
        lighthouse_test_support::project(&format!(
            "plugins = [{{ id = \"lang-rust\", path = {:?} }}]\nextends = [\"design/recommended\", \"design/strict\"]\n[[overrides]]\nfiles = [\"src/**\"]\nrules = {{ \"design/single-responsibility\" = \"error\" }}\n",
            plugin.to_str().unwrap()
        )),
    )
    .unwrap();
    lighthouse(dir.path()).arg("check").assert().success();
    let fingerprint = fingerprint_of(&dir, "design/single-responsibility");

    let args = ["review", "show", &fingerprint, "--detail", "full"];
    let record = records(&stdout(
        lighthouse(dir.path()).args(args).args(["--format", "json"]),
    ))
    .remove(0);
    let stages: Vec<_> = record["precedence"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| step["stage"].as_str().unwrap())
        .collect();
    assert!(!stages.contains(&"override"), "{stages:?}");
}
