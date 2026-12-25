//! What a check says of fixes: which rule is fixable, by whom and how to
//! apply it. It computes none; a fix run shows the diff.

use crate::support::{CARGO, lighthouse, read};
use lighthouse_test_support::entry;

use serde_json::{Value, json};
use tempfile::TempDir;

const MISORDERED: &str = "pub fn run() -> u8 {\n    1\n}\n\npub struct Store;\n";
const BANNER: &str = "// ===== Types =====\n\npub struct Store;\n";
const DOC: &str = "pub fn undocumented() {}\n";

fn project(source: &str) -> TempDir {
    let config = format!(
        "plugins = [{}]\nextends = [\"design/recommended\"]\n",
        entry(&lighthouse_test_support::lang_rust())
    );
    crate::support::project(&config, &[("Cargo.toml", CARGO), ("src/lib.rs", source)])
}

fn check(dir: &TempDir, args: &[&str]) -> String {
    let out = lighthouse(dir.path())
        .args(["check", "--no-store"])
        .args(args)
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap()
}

/// The report of a check that records its findings: only those have a brief.
fn recorded(dir: &TempDir) -> Value {
    let out = lighthouse(dir.path())
        .args(["check", "--format", "json"])
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout).unwrap()
}

fn group(report: &Value, rule: &str) -> Value {
    report["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["rule"] == rule)
        .unwrap_or_else(|| panic!("{rule} in {report}"))
        .clone()
}

fn instance(group: &Value) -> Value {
    group["files"]["src/lib.rs"][0].clone()
}

fn report(dir: &TempDir, extra: &[&str]) -> Value {
    let mut args = vec!["--format", "json"];
    args.extend(extra);
    serde_json::from_str(&check(dir, &args)).unwrap()
}

#[test]
fn a_check_marks_what_is_fixable_and_computes_no_fix() {
    let dir = project(MISORDERED);
    let report = report(&dir, &[]);
    let group = group(&report, "design/declaration-groups");
    assert!(instance(&group).as_array().unwrap().len() == 3, "{group}");
    assert_eq!(
        group["fix"],
        json!({
            "by": "cel",
            "safety": "safe",
            "runs": true,
            "apply": "lighthouse check --fix --rule design/declaration-groups",
            "tool": {"name": "fix", "arguments": {"rule": ["design/declaration-groups"]}}
        }),
        "{group}"
    );
    assert_eq!(group["check"], json!({"by": "cel", "runs": true}));
    assert!(group.get("brief").is_none(), "a safe fix needs no brief");
    assert_eq!(read(&dir, "src/lib.rs"), MISORDERED);

    let full = check(&dir, &["--format", "json", "--detail", "full"]);
    let report: Value = serde_json::from_str(full.trim()).unwrap();
    let record = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["rule"] == "design/declaration-groups")
        .unwrap();
    assert!(record.get("fix").is_none(), "{record}");
    let agent = check(&dir, &["--format", "agent"]);
    assert!(!agent.contains("@@ -"), "{agent}");
}

#[test]
fn an_unsafe_fix_is_marked_with_whether_it_is_written_and_a_brief() {
    let dir = project(BANNER);
    let compact = report(&dir, &[]);
    let group = group(&compact, "design/no-noise-comment");
    assert_eq!(group["fix"]["safety"], "unsafe", "{group}");
    assert_eq!(group["fix"]["written"], false, "{group}");
    assert!(
        group["fix"]["tool"]["arguments"]
            .get("unsafeFixes")
            .is_none()
    );
    assert!(
        group["fix"]["apply"]
            .as_str()
            .unwrap()
            .starts_with("lighthouse check --fix --rule ")
    );
    assert!(group.get("brief").is_none(), "nothing is recorded: {group}");
    let kept = self::group(&recorded(&dir), "design/no-noise-comment");
    assert_eq!(kept["brief"], true, "an unsafe fix has a brief");
    assert_eq!(instance(&group).as_array().unwrap().len(), 3, "{group}");
}

#[test]
fn a_finding_without_a_fix_has_a_brief() {
    let dir = project(DOC);
    let undocumented = group(&recorded(&dir), "design/exported-doc");
    assert_eq!(instance(&undocumented).as_array().unwrap().len(), 3);
    assert!(undocumented.get("fix").is_none());
    assert_eq!(
        undocumented["brief"], true,
        "no fix: review_show has a brief"
    );
}

const SHOUT: &str = "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/shout\nspec:\n  title: Notes are upper case\n  context: Notes are read from far away.\n  scope:\n    subject: file\n  requirement: A note MUST be written in upper case.\n  severity: error\n  check:\n    type: cel\n    select: file\n    where: \"object.path.endsWith(\\\".txt\\\") && object.lines > 0\"\n    message: \"{{ object.path }} is not shouting\"\n    evidence:\n      path: object.path\n  fix:\n    safety: safe\n    type: command\n    command: [sh, \"-c\", \"tr a-z A-Z < \\\"$1\\\"\", sh, \"{{ request.file.path }}\"]\n    output: stdout\n  examples:\n    - name: quiet\n      language: text\n      kind: invalid\n      files:\n        - path: a.txt\n          body: hello\n      expect:\n        - line: 1\n      fixed:\n        - path: a.txt\n          body: HELLO\n    - name: loud\n      language: text\n      kind: valid\n      files:\n        - path: a.txt\n          body: HELLO\n";

#[test]
fn a_command_fix_that_runs_has_no_brief() {
    // The sandbox is off, so that the command fix runs on a machine whose
    // sandbox does not work.
    let dir = crate::support::project(
        "plugins = []\n[sandbox]\nenabled = false\n[rules]\n\"local/shout\" = \"error\"\n",
        &[
            (".lighthouse/rules/shout.yaml", SHOUT),
            ("a.txt", "hello\n"),
        ],
    );
    let out = lighthouse(dir.path())
        .args(["check", "--no-store", "--format", "json"])
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let shout = group(&report, "local/shout");
    assert_eq!(
        shout["fix"],
        json!({
            "by": "command",
            "safety": "safe",
            "runs": true,
            "apply": "lighthouse check --fix --rule local/shout",
            "tool": {"name": "fix", "arguments": {"rule": ["local/shout"]}}
        }),
        "{shout}"
    );
    assert!(
        shout.get("brief").is_none(),
        "a safe fix that runs needs no brief: {shout}"
    );
    assert_eq!(
        shout["files"]["a.txt"][0].as_array().unwrap().len(),
        3,
        "{shout}"
    );
}
