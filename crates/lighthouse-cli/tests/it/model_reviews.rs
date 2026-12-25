//! Subjects no model decided are open tasks: recorded by the run that reports
//! them, resolved by the command it prints.

use crate::mcp::Client;
use crate::models::{bound, project, provider};
use crate::review::listing;
use crate::support::{json as json_of, lighthouse, output, read, stdout, write};

use serde_json::{Value, json};
use tempfile::TempDir;

/// The report of a check with `args`, one record per finding.
fn check(dir: &TempDir, args: &[&str]) -> Value {
    let mut all = vec![
        "check",
        "--format",
        "json",
        "--detail",
        "full",
        "--no-cache",
    ];
    all.extend(args);
    json_of(&output(dir.path(), &all))
}

/// The open subjects of a report: the findings that no model decided, each
/// with the fingerprint its `resolve:` command names.
fn open(report: &Value) -> Vec<String> {
    report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["modelVersion"].is_null() && f["message"] != "bad_one is banned")
        .filter_map(|f| {
            let command = f["resolve"]["command"].as_str()?;
            command.split_whitespace().nth(3).map(str::to_owned)
        })
        .collect()
}

fn listed(dir: &TempDir, fingerprint: &str) -> bool {
    listing(dir, "open")
        .iter()
        .any(|f| f["fingerprint"].as_str().unwrap().starts_with(fingerprint))
}

fn judge(dir: &TempDir, fingerprint: &str, args: &[&str]) {
    let mut all = vec!["review", "resolve", fingerprint, "--judgment"];
    all.extend(args);
    lighthouse(dir.path()).args(all).assert().success();
}

#[test]
fn a_subject_no_model_decided_is_a_task_its_resolve_command_judges() {
    let dir = project(&bound());
    let report = check(&dir, &[]);
    let subjects = open(&report);
    assert_eq!(subjects.len(), 2, "{report}");
    assert_eq!(report["counts"]["review"], 4, "{report}");
    for fingerprint in &subjects {
        assert!(listed(&dir, fingerprint), "{fingerprint}");
    }
    let tasks = listing(&dir, "open");
    let task = tasks
        .iter()
        .find(|f| f["fingerprint"].as_str().unwrap().starts_with(&subjects[0]))
        .unwrap();
    assert_eq!(task["attributes"]["language"], "rust", "{task}");

    judge(&dir, &subjects[0], &["pass"]);
    judge(
        &dir,
        &subjects[1],
        &["fail", "--suppress", "kept", "--attributed-to", "person"],
    );
    let after = check(&dir, &[]);

    assert_eq!(after["counts"]["review"], 2, "{after}");
    assert!(open(&after).is_empty(), "{after}");
    for fingerprint in &subjects {
        assert!(!listed(&dir, fingerprint), "{fingerprint}");
    }
}

#[test]
fn every_run_that_reports_open_subjects_records_them() {
    let cases = [
        (String::new(), &["--all-models"][..]),
        (bound(), &["--no-models", "--all-models"][..]),
        (provider("fail"), &[][..]),
        (provider("missing"), &[][..]),
    ];
    for (models, args) in cases {
        let dir = project(&models);
        let report = check(&dir, args);
        let subjects = open(&report);
        assert_eq!(subjects.len(), 3, "{args:?}: {report}");
        for fingerprint in &subjects {
            judge(&dir, fingerprint, &["pass"]);
        }
    }
}

#[test]
fn a_suppression_of_a_subject_only_all_models_lists_is_written_in_the_code() {
    let dir = project("");
    let subject = open(&check(&dir, &["--all-models"])).remove(0);

    judge(
        &dir,
        &subject,
        &["fail", "--suppress", "kept", "--attributed-to", "person"],
    );

    assert!(read(&dir, "src/lib.rs").contains("lighthouse:disable-next-line local/naming-ban"));
    for args in [&["--all-models"][..], &["--no-models"][..]] {
        check(&dir, args);
        assert!(!listed(&dir, &subject), "{args:?}");
    }
}

/// A project whose directives are judged, with one over `fn_name`.
fn directed(models: &str, fn_name: &str) -> TempDir {
    let dir = project(&format!(
        "\"core/no-unused-directive\" = \"warn\"\n{models}"
    ));
    let source = read(&dir, "src/lib.rs").replace(
        &format!("pub fn {fn_name}()"),
        &format!("// lighthouse:disable-next-line local/naming-ban -- kept\npub fn {fn_name}()"),
    );
    write(dir.path(), "src/lib.rs", source);
    dir
}

/// The messages of the report's directive findings.
fn unused(report: &Value) -> Vec<&str> {
    report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["rule"] == "core/no-unused-directive")
        .map(|f| f["message"].as_str().unwrap())
        .collect()
}

#[test]
fn a_directive_covers_a_subject_no_model_decided() {
    for (models, args) in [
        (bound(), &[][..]),
        (String::new(), &["--all-models"][..]),
        (bound(), &["--no-models", "--all-models"][..]),
    ] {
        let dir = directed(&models, "maybe_unsure");
        let mut all = vec!["check", "--format", "json", "--detail", "full"];
        all.extend(args);
        // The second run takes the report the first one kept.
        for run in 0..2 {
            let report = json_of(&output(dir.path(), &all));
            let text = report.to_string();
            assert!(!text.contains("maybe_unsure"), "{args:?} {run}: {report}");
            assert_eq!(report["counts"]["allowed"], 1, "{args:?}: {report}");
            assert!(unused(&report).is_empty(), "{args:?}: {report}");
        }
    }
}

#[test]
fn a_directive_of_a_rule_whose_model_check_did_not_run_is_not_called_unused() {
    for (models, args) in [(bound(), &["--no-models"][..]), (String::new(), &[][..])] {
        let dir = directed(&models, "maybe_unsure");
        let report = check(&dir, args);
        assert!(unused(&report).is_empty(), "{args:?}: {report}");
    }
}

#[test]
fn a_directive_over_nothing_is_unused_once_every_subject_is_looked_for() {
    let dir = directed("", "fine");
    let report = check(&dir, &["--all-models"]);
    assert_eq!(unused(&report).len(), 1, "{report}");
}

#[test]
fn the_check_tool_records_the_open_subjects_review_list_shows() {
    let dir = project(&bound());
    let mut client = Client::start(dir.path());
    let report = client.tool("check", json!({"detail": "full"})).unwrap();
    let subjects = open(&report);
    assert_eq!(subjects.len(), 2, "{report}");

    let tasks = client.tool("review_list", json!({})).unwrap().to_string();

    for fingerprint in &subjects {
        assert!(tasks.contains(fingerprint.as_str()), "{tasks}");
    }
}

#[test]
fn a_run_that_records_nothing_prints_no_resolve_command() {
    let dir = project(&bound());

    for format in ["text", "agent", "json"] {
        for detail in ["compact", "full"] {
            let out = output(
                dir.path(),
                &[
                    "check",
                    "--no-store",
                    "--format",
                    format,
                    "--detail",
                    detail,
                ],
            );
            let text = String::from_utf8(out.stdout).unwrap();
            assert!(!text.contains("resolve"), "{format} {detail}: {text}");
        }
    }
}

#[test]
fn a_judgment_on_a_model_finding_outlives_a_run_that_could_not_ask() {
    let dir = project(&bound());
    let report = check(&dir, &[]);
    let found = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["message"] == "maybe_bad is banned")
        .unwrap();
    let fingerprint = found["fingerprint"].as_str().unwrap().to_owned();
    judge(&dir, &fingerprint, &["pass"]);
    let config = read(&dir, "lighthouse.toml");
    write(
        dir.path(),
        "lighthouse.toml",
        config.replace(
            "\"classification\" =",
            "\"budget\" = 0, \"classification\" =",
        ),
    );

    let refused = check(&dir, &[]);
    assert!(!refused.to_string().contains("expired"), "{refused}");
    assert!(
        !refused.to_string().contains("maybe_bad is banned"),
        "{refused}"
    );
    write(dir.path(), "lighthouse.toml", config);
    let after = check(&dir, &[]);

    assert!(
        !after.to_string().contains("maybe_bad is banned"),
        "{after}"
    );
}

#[test]
fn a_run_that_asks_no_model_leaves_what_a_model_was_asked_open() {
    let dir = project(&bound());
    let subjects = open(&check(&dir, &[]));
    let failed = task_of(&dir, "maybe_bad is banned");
    let checked = task_of(&dir, "bad_one is banned");

    for _ in ["cold", "warm"] {
        stdout(lighthouse(dir.path()).args(["check", "--no-models"]));

        for fingerprint in subjects.iter().chain([&failed]) {
            assert!(listed(&dir, fingerprint), "{fingerprint}");
        }
    }
    let lib = read(&dir, "src/lib.rs");
    write(
        dir.path(),
        "src/lib.rs",
        lib.replace("pub fn bad_one() {}\n", ""),
    );
    stdout(lighthouse(dir.path()).args(["check", "--no-models"]));
    assert!(
        !listed(&dir, &checked),
        "a check decided it, and it is gone"
    );

    let lib = read(&dir, "src/lib.rs");
    write(
        dir.path(),
        "src/lib.rs",
        lib.replace("pub fn maybe_bad() {}\n", ""),
    );
    stdout(lighthouse(dir.path()).arg("check"));
    assert!(!listed(&dir, &failed), "a run that asks sees it is gone");
}

/// The fingerprint of the open task whose message is `message`.
fn task_of(dir: &TempDir, message: &str) -> String {
    let tasks = listing(dir, "open");
    let found = tasks.iter().find(|f| f["message"] == message);
    found.unwrap_or_else(|| panic!("{tasks:?}"))["fingerprint"]
        .as_str()
        .unwrap()
        .to_owned()
}
