//! The one-time conversion of external suppressions into the code: a project
//! whose log holds suppressions recorded before directives could be written.

use std::fs;

use serde_json::Value;

use crate::review::{
    HELPER, fingerprint_of_in, lighthouse, listing, records, rust_project_with, stdout,
};

const AT_LIMIT: &str = "\"core/max-lines\" = { level = \"warn\", params = { max = 4 } }\n";

fn resolve(dir: &tempfile::TempDir, file: &str, by: &str) {
    resolve_rule(dir, "design/no-panic", file, by);
}

fn resolve_rule(dir: &tempfile::TempDir, rule: &str, file: &str, by: &str) {
    let fingerprint = fingerprint_of_in(dir, rule, file);
    lighthouse(dir.path())
        .args([
            "review",
            "resolve",
            &fingerprint,
            "--judgment",
            "fail",
            "--suppress",
            "a wire name",
            "--attributed-to",
            by,
        ])
        .assert()
        .success();
}

fn accept(dir: &tempfile::TempDir, file: &str, by: &str) {
    let fingerprint = fingerprint_of_in(dir, "design/no-panic", file);
    lighthouse(dir.path())
        .args(["review", "accept", &fingerprint, "--attributed-to", by])
        .assert()
        .success();
}

fn log(dir: &tempfile::TempDir) -> Vec<Value> {
    fs::read_to_string(dir.path().join(".lighthouse/judgments.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

/// A project with two suppressions recorded in the log, one by a person and
/// one an agent proposed.
fn recorded_in_the_log() -> tempfile::TempDir {
    let lib = format!("mod b;\n{HELPER}");
    let module = format!("{HELPER}\n");
    // Both files are at their line limit, so each suppression is recorded in
    // the log: the post-FA-R shape of a project that predates directives.
    let dir = rust_project_with(AT_LIMIT, &[("src/lib.rs", &lib), ("src/b.rs", &module)]);
    lighthouse(dir.path()).arg("check").assert().success();
    resolve(&dir, "src/lib.rs", "person:kim");
    resolve(&dir, "src/b.rs", "agent:claude-code");
    accept(&dir, "src/b.rs", "agent:opus-review");
    assert_eq!(listing(&dir, "suppressed").len(), 2);
    dir
}

/// Lifts the line limit: a directive no longer costs a finding.
fn lift_the_limit(dir: &tempfile::TempDir) {
    let config = fs::read_to_string(dir.path().join("lighthouse.toml")).unwrap();
    fs::write(
        dir.path().join("lighthouse.toml"),
        config.replace("\"max\" = 4", "\"max\" = 100"),
    )
    .unwrap();
}

fn convert(dir: &tempfile::TempDir) -> std::process::Output {
    lighthouse(dir.path())
        .args([
            "review",
            "convert",
            "--attributed-to",
            "person:kim",
            "--format",
            "json",
        ])
        .output()
        .unwrap()
}

#[test]
fn external_suppressions_move_into_the_code_and_leave_the_log() {
    let dir = recorded_in_the_log();
    // A later judgment of an agent does not stand over the person's.
    resolve(&dir, "src/lib.rs", "agent:claude-code");
    assert!(
        log(&dir)
            .iter()
            .filter(|r| r["kind"] == "Suppression")
            .count()
            >= 2
    );
    lift_the_limit(&dir);

    let ran = convert(&dir);
    let out = String::from_utf8_lossy(&ran.stdout).into_owned();
    assert!(
        ran.status.success(),
        "{}",
        String::from_utf8_lossy(&ran.stderr)
    );

    let done = records(&out).remove(0);
    assert_eq!(done["converted"].as_array().unwrap().len(), 2, "{done}");
    assert_eq!(done["kept"].as_array().unwrap().len(), 0, "{done}");
    assert_eq!(done["suppressed"], -2);
    assert_eq!(done["allowed"], 2);
    assert_eq!(
        done["reattributed"], 1,
        "the agent's decision is the acceptor's now"
    );
    for file in ["src/lib.rs", "src/b.rs"] {
        let source = fs::read_to_string(dir.path().join(file)).unwrap();
        assert!(
            source.contains("lighthouse:disable-next-line design/no-panic -- a wire name"),
            "{file}: {source}"
        );
    }
    let log = log(&dir);
    assert!(
        log.iter()
            .filter(|r| r["kind"] == "Suppression")
            .all(|r| r["spec"]["status"] != "accepted"),
        "no accepted suppression is left: {log:?}"
    );
    assert!(
        log.iter().any(
            |r| r["spec"]["reason"] == "converted to a directive in the code"
                && r["spec"]["wasAttributedTo"]["id"] == "kim"
        ),
        "{log:?}"
    );
    let fingerprint = fingerprint_of_in(&dir, "design/no-panic", "src/b.rs");
    let shown =
        stdout(lighthouse(dir.path()).args(["review", "show", &fingerprint, "--detail", "full"]));
    assert!(
        shown.contains("allowed:     inSource directive at src/b.rs:"),
        "shown as allowed before a check: {shown}"
    );
    let after =
        stdout(lighthouse(dir.path()).args(["check", "--format", "json", "--detail", "full"]));
    assert!(!after.contains("\"design/no-panic\""), "{after}");
}

#[test]
fn a_file_the_directive_would_break_stays_external_and_is_listed() {
    let tight = format!("{HELPER}\n");
    let dir = rust_project_with(AT_LIMIT, &[("src/lib.rs", &tight)]);
    lighthouse(dir.path()).arg("check").assert().success();
    resolve(&dir, "src/lib.rs", "person:kim");

    let out = stdout(lighthouse(dir.path()).args([
        "review",
        "convert",
        "--attributed-to",
        "person:kim",
        "--format",
        "json",
    ]));

    let done = records(&out).remove(0);
    assert_eq!(done["converted"].as_array().unwrap().len(), 0, "{done}");
    assert_eq!(done["kept"][0]["file"], "src/lib.rs");
    assert!(
        done["kept"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("core/max-lines"),
        "{done}"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("src/lib.rs")).unwrap(),
        tight
    );
    assert_eq!(listing(&dir, "suppressed").len(), 1, "still external");
}

#[test]
fn the_acceptor_is_required() {
    let dir = rust_project_with("", &[("src/lib.rs", HELPER)]);

    lighthouse(dir.path())
        .args(["review", "convert"])
        .assert()
        .failure();
}

#[test]
fn two_files_with_two_rules_convert_each_against_the_files_written_before() {
    let lib = format!("mod b;\n{HELPER}");
    let module = format!("{HELPER}\n");
    let dir = rust_project_with(AT_LIMIT, &[("src/lib.rs", &lib), ("src/b.rs", &module)]);
    lighthouse(dir.path()).arg("check").assert().success();
    resolve_rule(&dir, "design/no-panic", "src/b.rs", "person:kim");
    resolve_rule(&dir, "design/exported-doc", "src/lib.rs", "person:kim");
    assert_eq!(listing(&dir, "suppressed").len(), 2);
    let config = fs::read_to_string(dir.path().join("lighthouse.toml")).unwrap();
    fs::write(
        dir.path().join("lighthouse.toml"),
        config.replace("\"max\" = 4", "\"max\" = 100"),
    )
    .unwrap();

    let ran = lighthouse(dir.path())
        .args([
            "review",
            "convert",
            "--attributed-to",
            "person:kim",
            "--format",
            "json",
        ])
        .output()
        .unwrap();

    assert!(
        ran.status.success(),
        "{}",
        String::from_utf8_lossy(&ran.stderr)
    );
    let done = records(&String::from_utf8_lossy(&ran.stdout)).remove(0);
    assert_eq!(done["kept"].as_array().unwrap().len(), 0, "{done}");
    assert_eq!(done["converted"].as_array().unwrap().len(), 2, "{done}");
    assert_eq!(done["suppressed"], -2);
    assert_eq!(done["allowed"], 2);
    let lib_text = fs::read_to_string(dir.path().join("src/lib.rs")).unwrap();
    assert!(
        lib_text.contains("disable-next-line design/exported-doc"),
        "{lib_text}"
    );
    assert!(
        !lib_text.contains("disable-next-line design/no-panic"),
        "{lib_text}"
    );
}

#[test]
fn an_agent_must_name_itself_to_convert() {
    let dir = rust_project_with("", &[("src/lib.rs", HELPER)]);

    let ran = lighthouse(dir.path())
        .args(["review", "convert", "--attributed-to", "agent"])
        .output()
        .unwrap();

    assert!(!ran.status.success());
    let said = String::from_utf8_lossy(&ran.stderr).into_owned();
    assert!(said.contains("an agent must name itself"), "{said}");
}

#[test]
fn a_conversion_whose_cache_cannot_be_written_still_retires_the_log() {
    let dir = recorded_in_the_log();
    lift_the_limit(&dir);
    rusqlite::Connection::open(dir.path().join(".lighthouse/lighthouse.db"))
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER no_allowance BEFORE INSERT ON allowances \
             BEGIN SELECT RAISE(ABORT, 'the cache is full'); END;",
        )
        .unwrap();

    let ran = convert(&dir);

    assert!(!ran.status.success(), "the failure is told");
    let source = fs::read_to_string(dir.path().join("src/b.rs")).unwrap();
    assert!(source.contains("lighthouse:"), "{source}");
    let log = log(&dir);
    assert!(
        log.iter()
            .any(|r| r["spec"]["reason"] == "converted to a directive in the code"),
        "the log still holds what the code now says: {log:?}"
    );
}

#[test]
fn a_file_with_a_finding_only_its_file_directive_reaches_converts_with_the_rest() {
    let lib = format!("// TODO: later\n{HELPER}");
    let dir = rust_project_with(AT_LIMIT, &[("src/lib.rs", &lib)]);
    lighthouse(dir.path()).arg("check").assert().success();
    resolve(&dir, "src/lib.rs", "person:kim");
    resolve_rule(&dir, "design/no-todo", "src/lib.rs", "person:kim");
    assert_eq!(listing(&dir, "suppressed").len(), 2);
    lift_the_limit(&dir);

    let ran = convert(&dir);
    let out = String::from_utf8_lossy(&ran.stdout).into_owned();

    let done = records(&out).remove(0);
    assert_eq!(done["kept"].as_array().unwrap().len(), 0, "{done}");
    let source = fs::read_to_string(dir.path().join("src/lib.rs")).unwrap();
    assert!(
        source.contains("lighthouse:disable-next-line design/no-panic"),
        "{source}"
    );
    assert!(
        source.contains("lighthouse:disable design/no-todo"),
        "{source}"
    );
}
